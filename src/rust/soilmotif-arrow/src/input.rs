//! Borrowed Arrow horizon table validation and CSR conversion.

use std::cmp::Ordering;
use std::sync::Arc;

use arrow_array::builder::StringBuilder;
use arrow_array::{
    Array, ArrayRef, Float64Array, Int32Array, Int64Array, RecordBatch, StringArray,
};
use arrow_schema::DataType;
use soilmotif_core::csr::CsrRef;
use soilmotif_core::SplineFidelity;

use crate::ArrowAdapterError;

/// Borrowed profile identifier column preserving the input Arrow `DataType`.
#[derive(Debug, Clone, Copy)]
pub enum IdColumn<'a> {
    Int32(&'a [i32]),
    Int64(&'a [i64]),
    Utf8(&'a StringArray),
}

impl<'a> IdColumn<'a> {
    /// Arrow `DataType` of this `id` column.
    pub fn data_type(&self) -> DataType {
        match self {
            Self::Int32(_) => DataType::Int32,
            Self::Int64(_) => DataType::Int64,
            Self::Utf8(_) => DataType::Utf8,
        }
    }

    fn cmp_rows(&self, a: usize, b: usize) -> Ordering {
        match self {
            Self::Int32(s) => s[a].cmp(&s[b]),
            Self::Int64(s) => s[a].cmp(&s[b]),
            Self::Utf8(arr) => arr.value(a).cmp(arr.value(b)),
        }
    }

    pub(crate) fn repeat_for_profiles(
        &self,
        profile_rows: &[usize],
        counts: impl Iterator<Item = usize> + Clone,
    ) -> ArrayRef {
        let total: usize = counts.clone().sum();
        match self {
            Self::Int32(s) => {
                let mut out = Vec::with_capacity(total);
                for (&row, count) in profile_rows.iter().zip(counts) {
                    out.resize(out.len() + count, s[row]);
                }
                Arc::new(Int32Array::from(out))
            }
            Self::Int64(s) => {
                let mut out = Vec::with_capacity(total);
                for (&row, count) in profile_rows.iter().zip(counts) {
                    out.resize(out.len() + count, s[row]);
                }
                Arc::new(Int64Array::from(out))
            }
            Self::Utf8(arr) => {
                let bytes: usize = profile_rows
                    .iter()
                    .zip(counts.clone())
                    .map(|(&row, count)| arr.value(row).len() * count)
                    .sum();
                let mut builder = StringBuilder::with_capacity(total, bytes);
                for (&row, count) in profile_rows.iter().zip(counts) {
                    let val = arr.value(row);
                    for _ in 0..count {
                        builder.append_value(val);
                    }
                }
                Arc::new(builder.finish())
            }
        }
    }
}

/// Borrowed CSR view of an Arrow horizon table with derived profile offsets
/// and borrowed `id` column.
#[derive(Debug, Clone)]
pub struct CsrBatch<'a> {
    pub ids: IdColumn<'a>,
    pub top: &'a [f64],
    pub bottom: &'a [f64],
    pub value: &'a [f64],
    pub group_offsets: Vec<usize>,
    pub bd: Option<&'a [f64]>,
    pub rf: Option<&'a [f64]>,
}

impl CsrBatch<'_> {
    /// Number of profiles in the batch.
    pub fn n_profiles(&self) -> usize {
        self.group_offsets.len().saturating_sub(1)
    }

    /// Borrow as a `soilmotif_core::csr::CsrRef`.
    pub fn as_csr_ref(&self) -> CsrRef<'_> {
        CsrRef {
            top: self.top,
            bottom: self.bottom,
            value: self.value,
            group_offsets: &self.group_offsets,
            bd: self.bd,
            rf: self.rf,
        }
    }
}

fn first_null_row(arr: &dyn Array) -> Option<usize> {
    if arr.null_count() == 0 {
        return None;
    }
    (0..arr.len()).find(|&row| arr.is_null(row))
}

fn require_column<'a>(
    batch: &'a RecordBatch,
    name: &'static str,
) -> Result<&'a ArrayRef, ArrowAdapterError> {
    batch
        .column_by_name(name)
        .ok_or(ArrowAdapterError::MissingColumn { column: name })
}

fn downcast_array<'a, T: 'static>(
    col: &'a ArrayRef,
    column: &'static str,
    expected: &'static str,
) -> Result<&'a T, ArrowAdapterError> {
    col.as_any()
        .downcast_ref::<T>()
        .ok_or_else(|| ArrowAdapterError::InvalidColumnType {
            column,
            expected,
            actual: col.data_type().clone(),
        })
}

fn borrow_id_column<'a>(batch: &'a RecordBatch) -> Result<IdColumn<'a>, ArrowAdapterError> {
    let col = require_column(batch, "id")?;
    if let Some(row) = first_null_row(col.as_ref()) {
        return Err(ArrowAdapterError::NullValue { column: "id", row });
    }
    let expected = "Int32, Int64, or Utf8";
    match col.data_type() {
        DataType::Int32 => {
            let arr = downcast_array::<Int32Array>(col, "id", expected)?;
            Ok(IdColumn::Int32(arr.values().as_ref()))
        }
        DataType::Int64 => {
            let arr = downcast_array::<Int64Array>(col, "id", expected)?;
            Ok(IdColumn::Int64(arr.values().as_ref()))
        }
        DataType::Utf8 => {
            let arr = downcast_array::<StringArray>(col, "id", expected)?;
            Ok(IdColumn::Utf8(arr))
        }
        other => Err(ArrowAdapterError::InvalidColumnType {
            column: "id",
            expected,
            actual: other.clone(),
        }),
    }
}

fn borrow_f64_column<'a>(
    batch: &'a RecordBatch,
    name: &'static str,
) -> Result<&'a [f64], ArrowAdapterError> {
    let col = require_column(batch, name)?;
    if *col.data_type() != DataType::Float64 {
        return Err(ArrowAdapterError::InvalidColumnType {
            column: name,
            expected: "Float64",
            actual: col.data_type().clone(),
        });
    }
    if let Some(row) = first_null_row(col.as_ref()) {
        return Err(ArrowAdapterError::NullValue { column: name, row });
    }
    let arr = downcast_array::<Float64Array>(col, name, "Float64")?;
    Ok(arr.values().as_ref())
}

/// Validate a flat, sorted Arrow horizon table and borrow its `Float64` buffers
/// into a [`CsrBatch`] without copying numeric values.
///
/// Required columns: `id` (`Int32`, `Int64`, or `Utf8`), `top`, `bottom`,
/// `value` (`Float64`). `MassWeighted` additionally requires `bd` and `rf`
/// (`Float64`). Under `Unweighted`, if both `bd` and `rf` are present they are
/// also validated and borrowed.
pub fn horizons_to_csr(
    batch: &RecordBatch,
    fidelity: SplineFidelity,
) -> Result<CsrBatch<'_>, ArrowAdapterError> {
    let n_rows = batch.num_rows();
    if n_rows == 0 {
        return Err(ArrowAdapterError::EmptyBatch);
    }

    let ids = borrow_id_column(batch)?;
    let top = borrow_f64_column(batch, "top")?;
    let bottom = borrow_f64_column(batch, "bottom")?;
    let value = borrow_f64_column(batch, "value")?;

    let (bd, rf) = match fidelity {
        SplineFidelity::MassWeighted => (
            Some(borrow_f64_column(batch, "bd")?),
            Some(borrow_f64_column(batch, "rf")?),
        ),
        SplineFidelity::Unweighted => {
            if batch.column_by_name("bd").is_some() && batch.column_by_name("rf").is_some() {
                (
                    Some(borrow_f64_column(batch, "bd")?),
                    Some(borrow_f64_column(batch, "rf")?),
                )
            } else {
                (None, None)
            }
        }
    };

    let mut group_offsets = vec![0usize];
    for row in 1..n_rows {
        match ids.cmp_rows(row - 1, row) {
            Ordering::Greater => {
                return Err(ArrowAdapterError::Unsorted { column: "id", row });
            }
            Ordering::Less => group_offsets.push(row),
            Ordering::Equal => {
                // Leave non-finite values to core validation so they report NonFiniteInput.
                if top[row - 1].is_finite() && top[row].is_finite() && top[row] < top[row - 1] {
                    return Err(ArrowAdapterError::Unsorted { column: "top", row });
                }
            }
        }
    }
    group_offsets.push(n_rows);

    Ok(CsrBatch {
        ids,
        top,
        bottom,
        value,
        group_offsets,
        bd,
        rf,
    })
}
