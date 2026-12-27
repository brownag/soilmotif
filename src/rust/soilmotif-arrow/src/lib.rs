//! Zero-copy Arrow adapters for `soilmotif-core` CSR spline fitting,
//! evaluation, and carbon stock integration.

pub mod ffi;
pub mod input;
pub mod output;

use std::fmt;

use arrow_schema::{ArrowError, DataType};
use soilmotif_core::csr::{CsrError, CsrErrorKind, CsrRef, MAX_H};

pub use ffi::{
    export_record_batch, export_stream, import_horizon_batch, import_horizon_stream,
    import_record_batch, import_stream, import_stream_from_raw,
};
pub use input::{horizons_to_csr, CsrBatch, IdColumn};
pub use output::{
    eval_to_record_batch, fit_batch, fit_to_record_batch, interval_mean_to_record_batch,
    stock_to_record_batch, FitBatch,
};

/// Error returned when validating Arrow inputs or running core CSR kernels.
#[derive(Debug, Clone, PartialEq)]
pub enum ArrowAdapterError {
    EmptyBatch,
    MissingColumn {
        column: &'static str,
    },
    InvalidColumnType {
        column: &'static str,
        expected: &'static str,
        actual: DataType,
    },
    NullValue {
        column: &'static str,
        row: usize,
    },
    Unsorted {
        column: &'static str,
        row: usize,
    },
    Core {
        source: CsrError,
        message: String,
    },
    Arrow(String),
}

impl ArrowAdapterError {
    pub(crate) fn from_csr(
        err: CsrError,
        csr: Option<&CsrRef<'_>>,
        lambda: Option<&[f64]>,
    ) -> Self {
        let message = match err.kind {
            CsrErrorKind::InvalidGroupOffsetsLength => {
                "group_offsets must have length n_profiles + 1 (>= 2)".into()
            }
            CsrErrorKind::ColumnLengthMismatch => {
                "top, bottom and value must have equal length".into()
            }
            CsrErrorKind::BdLengthMismatch => "bd must have the same length as value".into(),
            CsrErrorKind::RfLengthMismatch => "rf must have the same length as value".into(),
            CsrErrorKind::OffsetsStartNonZero => "profile 0: group_offsets must start at 0".into(),
            CsrErrorKind::OffsetsEndMismatch => match csr {
                Some(c) => format!(
                    "group_offsets must end at {}, got {}",
                    c.value.len(),
                    c.group_offsets[c.group_offsets.len() - 1]
                ),
                None => "group_offsets end mismatch".into(),
            },
            CsrErrorKind::DecreasingOffsets => {
                format!("profile {}: group_offsets decrease", err.profile)
            }
            CsrErrorKind::EmptyProfile => format!("profile {}: no horizons", err.profile),
            CsrErrorKind::HorizonCapacityExceeded => match csr {
                Some(c) => {
                    let count = c.group_offsets[err.profile + 1] - c.group_offsets[err.profile];
                    format!("profile {}: {count} horizons exceeds {MAX_H}", err.profile)
                }
                None => format!("profile {}: horizon count exceeds {MAX_H}", err.profile),
            },
            CsrErrorKind::NonFiniteInput => format!("profile {}: non-finite input", err.profile),
            CsrErrorKind::InvalidLambdaLength => {
                let l = lambda.map_or(0, |v| v.len());
                let n = csr.map_or(0, |c| c.n_profiles());
                format!("lambda has length {l}, expected 1 or {n}")
            }
            CsrErrorKind::MissingMassColumns => {
                format!("profile {}: mass_weighted needs bd and rf", err.profile)
            }
            CsrErrorKind::InconsistentFit => {
                "inconsistent fit: segment offsets, coefficients and bounds disagree".into()
            }
            CsrErrorKind::NonContiguousStockProfile => format!(
                "profile {}: horizons must be contiguous and start at depth 0 for stock",
                err.profile
            ),
            CsrErrorKind::ZeroHorizonMass => {
                format!("profile {}: horizon has zero fine-earth mass", err.profile)
            }
            CsrErrorKind::OutputCapacityExceeded => "output buffer capacity exceeded".into(),
            CsrErrorKind::Spline(e) => format!("profile {}: {e:?}", err.profile),
            CsrErrorKind::Mapping(e) => format!("profile {}: {e:?}", err.profile),
            CsrErrorKind::Integration(e) => format!("profile {}: {e:?}", err.profile),
        };
        Self::Core {
            source: err,
            message,
        }
    }
}

impl fmt::Display for ArrowAdapterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyBatch => f.write_str("input RecordBatch has 0 rows"),
            Self::MissingColumn { column } => write!(f, "missing required column '{column}'"),
            Self::InvalidColumnType {
                column,
                expected,
                actual,
            } => write!(
                f,
                "column '{column}' has type {actual:?}, expected {expected}"
            ),
            Self::NullValue { column, row } => {
                write!(f, "column '{column}' contains null at row {row}")
            }
            Self::Unsorted { column, row } => {
                write!(f, "column '{column}' is not sorted at row {row}")
            }
            Self::Core { message, .. } => f.write_str(message),
            Self::Arrow(msg) => write!(f, "arrow error: {msg}"),
        }
    }
}

impl std::error::Error for ArrowAdapterError {}

impl From<ArrowError> for ArrowAdapterError {
    fn from(err: ArrowError) -> Self {
        Self::Arrow(err.to_string())
    }
}
