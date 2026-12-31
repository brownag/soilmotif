//! R's opt-in Arrow C Stream boundary for the unweighted grouped spline fit.

use std::cmp::Ordering;
use std::sync::Arc;

use arrow_array::ffi_stream::FFI_ArrowArrayStream;
use arrow_array::{RecordBatch, RecordBatchReader};
use arrow_schema::{DataType, Field, Schema};
use savvy::{ExternalPointerSexp, Sexp};
use soilmotif_arrow::{
    export_stream, fit_batch, fit_to_record_batch, horizons_to_csr, import_stream_from_raw,
    ArrowAdapterError, IdColumn,
};
use soilmotif_core::SplineFidelity::Unweighted;

type Stream = FFI_ArrowArrayStream;

fn stream_pointer(value: Sexp) -> savvy::Result<*mut Stream> {
    if !value
        .get_class()
        .is_some_and(|classes| classes.contains(&"nanoarrow_array_stream"))
    {
        return Err(savvy::Error::new("expected a nanoarrow_array_stream"));
    }
    let pointer = ExternalPointerSexp::try_from(value)?;
    // The native caller must supply a stream allocated by nanoarrow (or storage
    // with the same ABI and lifetime).
    Ok(unsafe { pointer.cast_mut_unchecked() })
}

pub(crate) fn fit_nanoarrow(input: Sexp, output: Sexp, lambda: f64) -> savvy::Result<()> {
    let input = stream_pointer(input)?;
    let output = stream_pointer(output)?;
    // The two external pointers stay rooted for the duration of this R call.
    unsafe { fit_stream(input, output, lambda) }.map_err(|err| savvy::Error::new(err.to_string()))
}

/// Move the producer out of `input` and publish the result to `output` only
/// on success. The caller owns both slots and must release a published output.
///
/// # Safety
///
/// Non-null pointers must refer to initialized, writable stream slots with
/// no concurrent users. The producer callbacks must obey the C Stream ABI.
unsafe fn fit_stream(
    input: *mut Stream,
    output: *mut Stream,
    lambda: f64,
) -> Result<(), ArrowAdapterError> {
    if input.is_null()
        || output.is_null()
        || !input.is_aligned()
        || !output.is_aligned()
        || input == output
    {
        return Err(ArrowAdapterError::Arrow(
            "expected distinct, aligned input and output stream slots".into(),
        ));
    }
    let producer = unsafe { &*input };
    if producer.release().is_none()
        || producer.get_schema().is_none()
        || producer.get_next().is_none()
    {
        return Err(ArrowAdapterError::Arrow(
            "input stream is released or missing a required callback".into(),
        ));
    }
    if unsafe { &*output }.release().is_some() {
        return Err(ArrowAdapterError::Arrow(
            "output stream is not empty".into(),
        ));
    }

    let reader = unsafe { import_stream_from_raw(input) }?;
    let result = fit_reader(reader, lambda)?;
    // The empty slot has no live release callback to invoke before publishing.
    unsafe { output.write(result) };
    Ok(())
}

fn fit_reader(reader: impl RecordBatchReader, lambda: f64) -> Result<Stream, ArrowAdapterError> {
    let schema = reader.schema();
    let id_type = validate_schema(&schema)?;
    let mut pending = Vec::<RecordBatch>::new();
    let mut fitted = Vec::new();
    let mut row_offset = 0;

    for batch in reader {
        let batch = batch?;
        if batch.num_rows() == 0 {
            continue;
        }
        let csr = horizons_to_csr(&batch, Unweighted)?;
        let mut start = 0;
        if let Some(last) = pending.last() {
            let previous = horizons_to_csr(last, Unweighted)?;
            let last_row = last.num_rows() - 1;
            match compare_ids(previous.ids, last_row, csr.ids) {
                Ordering::Greater => {
                    return Err(ArrowAdapterError::Unsorted {
                        column: "id",
                        row: row_offset,
                    });
                }
                Ordering::Equal => {
                    let previous_top = previous.top[last_row];
                    let next_top = csr.top[0];
                    if previous_top.is_finite() && next_top.is_finite() && next_top < previous_top {
                        return Err(ArrowAdapterError::Unsorted {
                            column: "top",
                            row: row_offset,
                        });
                    }
                    start = csr.group_offsets[1];
                    pending.push(batch.slice(0, start));
                }
                Ordering::Less => {}
            }
            if start == batch.num_rows() {
                row_offset += batch.num_rows();
                continue;
            }
            fitted.push(fit_pending(&schema, &mut pending, lambda)?);
        }

        let trailing = csr.group_offsets[csr.n_profiles() - 1];
        if start < trailing {
            fitted.push(fit_rows(&batch.slice(start, trailing - start), lambda)?);
        }
        pending.push(batch.slice(trailing, batch.num_rows() - trailing));
        row_offset += batch.num_rows();
    }

    if !pending.is_empty() {
        fitted.push(fit_pending(&schema, &mut pending, lambda)?);
    }
    let output_schema = fitted.first().map_or_else(
        || {
            Arc::new(Schema::new(
                std::iter::once(Field::new("id", id_type, false))
                    .chain(
                        ["seg_top", "seg_bottom", "c0", "c1", "c2"]
                            .map(|name| Field::new(name, DataType::Float64, false)),
                    )
                    .collect::<Vec<_>>(),
            ))
        },
        RecordBatch::schema,
    );
    export_stream(fitted, output_schema)
}

fn fit_pending(
    schema: &arrow_schema::SchemaRef,
    pending: &mut Vec<RecordBatch>,
    lambda: f64,
) -> Result<RecordBatch, ArrowAdapterError> {
    let batch = if pending.len() == 1 {
        pending.pop().unwrap()
    } else {
        let joined = arrow_select::concat::concat_batches(schema, pending.iter())?;
        pending.clear();
        joined
    };
    fit_rows(&batch, lambda)
}

fn fit_rows(batch: &RecordBatch, lambda: f64) -> Result<RecordBatch, ArrowAdapterError> {
    let csr = horizons_to_csr(batch, Unweighted)?;
    fit_to_record_batch(&fit_batch(&csr, &[lambda], Unweighted)?)
}

fn compare_ids(previous: IdColumn<'_>, row: usize, next: IdColumn<'_>) -> Ordering {
    // The reader enforces the advertised stream schema for every batch.
    match (previous, next) {
        (IdColumn::Int32(a), IdColumn::Int32(b)) => a[row].cmp(&b[0]),
        (IdColumn::Int64(a), IdColumn::Int64(b)) => a[row].cmp(&b[0]),
        (IdColumn::Utf8(a), IdColumn::Utf8(b)) => a.value(row).cmp(b.value(0)),
        _ => unreachable!("ID type cannot change within an Arrow stream"),
    }
}

fn validate_schema(schema: &Schema) -> Result<DataType, ArrowAdapterError> {
    let data_type = |column| {
        schema
            .field_with_name(column)
            .map(Field::data_type)
            .map_err(|_| ArrowAdapterError::MissingColumn { column })
    };
    let id = data_type("id")?;
    if !matches!(id, DataType::Int32 | DataType::Int64 | DataType::Utf8) {
        return Err(ArrowAdapterError::InvalidColumnType {
            column: "id",
            expected: "Int32, Int64 or Utf8",
            actual: id.clone(),
        });
    }
    let mut columns = vec!["top", "bottom", "value"];
    if schema.index_of("bd").is_ok() && schema.index_of("rf").is_ok() {
        columns.extend(["bd", "rf"]);
    }
    for column in columns {
        let actual = data_type(column)?;
        if *actual != DataType::Float64 {
            return Err(ArrowAdapterError::InvalidColumnType {
                column,
                expected: "Float64",
                actual: actual.clone(),
            });
        }
    }
    Ok(id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use arrow_array::ffi_stream::RecordBatchStreamReader;
    use arrow_array::{Float64Array, Int32Array, RecordBatchIterator};
    use arrow_schema::{ArrowError, SchemaRef};
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    struct CountedReader {
        reader: RecordBatchIterator<std::vec::IntoIter<Result<RecordBatch, ArrowError>>>,
        releases: Arc<AtomicUsize>,
    }

    impl Iterator for CountedReader {
        type Item = Result<RecordBatch, ArrowError>;

        fn next(&mut self) -> Option<Self::Item> {
            self.reader.next()
        }
    }

    impl RecordBatchReader for CountedReader {
        fn schema(&self) -> SchemaRef {
            self.reader.schema()
        }
    }

    impl Drop for CountedReader {
        fn drop(&mut self) {
            self.releases.fetch_add(1, Relaxed);
        }
    }

    fn batch(ids: Vec<i32>, top: Vec<f64>) -> RecordBatch {
        let bottom: Vec<_> = top.iter().map(|depth| depth + 10.0).collect();
        let value: Vec<_> = top.iter().map(|depth| 20.0 - depth / 2.0).collect();
        RecordBatch::try_from_iter([
            (
                "id",
                Arc::new(Int32Array::from(ids)) as arrow_array::ArrayRef,
            ),
            ("top", Arc::new(Float64Array::from(top))),
            ("bottom", Arc::new(Float64Array::from(bottom))),
            ("value", Arc::new(Float64Array::from(value))),
        ])
        .unwrap()
    }

    fn transfer(
        schema: SchemaRef,
        items: Vec<Result<RecordBatch, ArrowError>>,
    ) -> Result<Stream, ArrowAdapterError> {
        let releases = Arc::new(AtomicUsize::new(0));
        let mut input = Stream::new(Box::new(CountedReader {
            reader: RecordBatchIterator::new(items.into_iter(), schema),
            releases: releases.clone(),
        }));
        let mut output = Stream::empty();
        let result = unsafe { fit_stream(&mut input, &mut output, 0.1) };
        assert!(input.release().is_none());
        drop(input);
        assert_eq!(releases.load(Relaxed), 1);
        assert_eq!(output.release().is_some(), result.is_ok());
        result.map(|()| output)
    }

    #[test]
    fn split_profile_matches_unsplit_fit() {
        let whole = batch(vec![1, 2, 2, 2, 3, 4], vec![0., 0., 10., 20., 0., 0.]);
        let expected = fit_rows(&whole, 0.1).unwrap();
        let pieces = [
            whole.slice(0, 2),
            whole.slice(2, 0),
            whole.slice(2, 1),
            whole.slice(3, 3),
        ];
        let output = transfer(whole.schema(), pieces.into_iter().map(Ok).collect()).unwrap();
        let reader = RecordBatchStreamReader::try_new(output).unwrap();
        let schema = reader.schema();
        let actual = reader.collect::<Result<Vec<_>, _>>().unwrap();
        assert_eq!(
            arrow_select::concat::concat_batches(&schema, &actual).unwrap(),
            expected
        );
    }

    #[test]
    fn rejects_boundary_disorder_and_producer_errors() {
        let first = batch(vec![2], vec![10.]);
        for (column, second) in [
            ("id", batch(vec![1], vec![10.])),
            ("top", batch(vec![2], vec![0.])),
        ] {
            let err = transfer(first.schema(), vec![Ok(first.clone()), Ok(second)]).unwrap_err();
            assert_eq!(err, ArrowAdapterError::Unsorted { column, row: 1 });
        }

        let error = ArrowError::ComputeError("producer failed".into());
        let err = transfer(first.schema(), vec![Ok(first), Err(error)]).unwrap_err();
        assert!(err.to_string().contains("producer failed"));
    }

    #[test]
    fn validates_empty_input_schema_and_exports_empty_fit() {
        let horizons = batch(vec![1], vec![0.]);
        let expected_schema = fit_rows(&horizons, 0.1).unwrap().schema();
        let empty = horizons.slice(0, 0);
        let output = transfer(empty.schema(), vec![Ok(empty)]).unwrap();
        let mut reader = RecordBatchStreamReader::try_new(output).unwrap();
        assert_eq!(reader.schema(), expected_schema);
        assert!(reader.next().is_none());

        let err = transfer(Arc::new(Schema::empty()), vec![]).unwrap_err();
        assert_eq!(err, ArrowAdapterError::MissingColumn { column: "id" });
    }
}
