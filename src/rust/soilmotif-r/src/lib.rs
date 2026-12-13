//! soilmotif R backend
//!
//! Optimization, batch processing and spline fitting for soil depth functions.
//! R bindings (savvy) are compiled only with the `ffi` feature.
//!
//! - `objective`: RMSE and SSQ calculations
//! - `shape_functions`: shape evaluation
//! - `optimizer`: single-profile fitting
//! - `batch`: batch processing with optional rayon parallelization
//! - `uncertainty`, `horizons`: bootstrap and boundary detection
//! - `mpspline`: CSR spline and stock bindings

pub mod batch;
pub mod horizons;
pub mod mpspline;
pub mod objective;
pub mod optimizer;
pub mod shape_functions;
pub mod uncertainty;

#[cfg(feature = "ffi")]
mod ffi;
