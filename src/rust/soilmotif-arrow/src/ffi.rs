//! Arrow C Data Interface and C Stream Interface import/export helpers.

use std::sync::Arc;

use arrow_array::ffi::{from_ffi_and_data_type, FFI_ArrowArray, FFI_ArrowSchema};
use arrow_array::ffi_stream::{FFI_ArrowArrayStream, RecordBatchStreamReader};
use arrow_array::{Array, RecordBatch, RecordBatchIterator, RecordBatchOptions, StructArray};
use arrow_schema::{DataType, Schema, SchemaRef};
use soilmotif_core::SplineFidelity;

use crate::input::horizons_to_csr;
use crate::ArrowAdapterError;

/// Export a [`RecordBatch`] to the Arrow C Data Interface (`FFI_ArrowArray` and
/// `FFI_ArrowSchema`) without copying underlying buffers.
pub fn export_record_batch(
    batch: &RecordBatch,
) -> Result<(FFI_ArrowArray, FFI_ArrowSchema), ArrowAdapterError> {
    let struct_array = StructArray::from(batch.clone());
    let data = struct_array.into_data();
    let ffi_array = FFI_ArrowArray::new(&data);
    let ffi_schema = FFI_ArrowSchema::try_from(batch.schema().as_ref())?;
    Ok((ffi_array, ffi_schema))
}

/// Import a [`RecordBatch`] from the Arrow C Data Interface without copying
/// aligned numeric buffers.
///
/// # Safety
///
/// `array` and `schema` must form a valid, initialized Arrow C Data Interface
/// struct-typed record batch whose buffers remain valid until `array`'s release
/// callback is invoked.
pub unsafe fn import_record_batch(
    array: FFI_ArrowArray,
    schema: &FFI_ArrowSchema,
) -> Result<RecordBatch, ArrowAdapterError> {
    let parsed_schema = Schema::try_from(schema)?;
    let struct_type = DataType::Struct(parsed_schema.fields().clone());
    // SAFETY: The caller guarantees `array` and `schema` form a valid,
    // initialized C Data Interface struct array matching `parsed_schema`.
    let data = unsafe { from_ffi_and_data_type(array, struct_type) }?;
    if data.null_count() != 0 {
        return Err(ArrowAdapterError::Arrow(
            "imported struct array contains top-level nulls".into(),
        ));
    }

    let row_count = data.len();
    let struct_array = StructArray::from(data);
    let (_, columns, _) = struct_array.into_parts();
    RecordBatch::try_new_with_options(
        Arc::new(parsed_schema),
        columns,
        &RecordBatchOptions::new().with_row_count(Some(row_count)),
    )
    .map_err(ArrowAdapterError::from)
}

/// Import a horizon [`RecordBatch`] from the Arrow C Data Interface and
/// validate it against `fidelity`.
///
/// # Safety
///
/// Same safety requirements as [`import_record_batch`].
pub unsafe fn import_horizon_batch(
    array: FFI_ArrowArray,
    schema: &FFI_ArrowSchema,
    fidelity: SplineFidelity,
) -> Result<RecordBatch, ArrowAdapterError> {
    // SAFETY: Caller upholds the `import_record_batch` contract for `array` and `schema`.
    let batch = unsafe { import_record_batch(array, schema) }?;
    horizons_to_csr(&batch, fidelity)?;
    Ok(batch)
}

/// Export a sequence of [`RecordBatch`]es sharing `schema` as an
/// [`FFI_ArrowArrayStream`] without copying underlying buffers.
pub fn export_stream(
    batches: Vec<RecordBatch>,
    schema: SchemaRef,
) -> Result<FFI_ArrowArrayStream, ArrowAdapterError> {
    for (idx, batch) in batches.iter().enumerate() {
        if batch.schema() != schema {
            return Err(ArrowAdapterError::Arrow(format!(
                "batch {idx} schema does not match stream schema"
            )));
        }
    }
    let reader = RecordBatchIterator::new(batches.into_iter().map(Ok), schema);
    Ok(FFI_ArrowArrayStream::new(Box::new(reader)))
}

/// Import a [`RecordBatchStreamReader`] from an owned [`FFI_ArrowArrayStream`].
///
/// # Safety
///
/// `stream` must be a valid, initialized C Stream Interface producer whose
/// `get_schema`, `get_next`, `get_last_error`, and `release` callbacks uphold
/// the Arrow C Stream Interface contract.
pub unsafe fn import_stream(
    mut stream: FFI_ArrowArrayStream,
) -> Result<RecordBatchStreamReader, ArrowAdapterError> {
    // SAFETY: The caller guarantees `stream` is valid and properly initialized;
    // `from_raw` moves its callbacks out and marks the local `stream` released.
    unsafe { RecordBatchStreamReader::from_raw(&mut stream) }.map_err(ArrowAdapterError::from)
}

/// Import a [`RecordBatchStreamReader`] from a raw `*mut FFI_ArrowArrayStream`.
///
/// # Safety
///
/// `raw_stream` must be non-null, aligned, valid for reads and writes, and
/// point to an initialized [`FFI_ArrowArrayStream`] upholding the C Stream
/// Interface contract.
pub unsafe fn import_stream_from_raw(
    raw_stream: *mut FFI_ArrowArrayStream,
) -> Result<RecordBatchStreamReader, ArrowAdapterError> {
    if raw_stream.is_null() {
        return Err(ArrowAdapterError::Arrow(
            "null FFI_ArrowArrayStream pointer".into(),
        ));
    }
    // SAFETY: Non-null check above and caller contract ensure `raw_stream` is
    // valid for reads/writes and points to an initialized C Stream struct.
    unsafe { RecordBatchStreamReader::from_raw(raw_stream) }.map_err(ArrowAdapterError::from)
}

/// Import all horizon [`RecordBatch`]es from an [`FFI_ArrowArrayStream`] and
/// validate each batch against `fidelity`.
///
/// # Safety
///
/// Same safety requirements as [`import_stream`].
pub unsafe fn import_horizon_stream(
    stream: FFI_ArrowArrayStream,
    fidelity: SplineFidelity,
) -> Result<Vec<RecordBatch>, ArrowAdapterError> {
    // SAFETY: Caller upholds the `import_stream` contract for `stream`.
    let reader = unsafe { import_stream(stream) }?;
    let mut batches = Vec::new();
    for item in reader {
        let batch = item?;
        horizons_to_csr(&batch, fidelity)?;
        batches.push(batch);
    }
    Ok(batches)
}
