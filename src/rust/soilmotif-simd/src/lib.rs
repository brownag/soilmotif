//! SIMD batch kernels for soilmotif (fearless_simd), with scalar fallback.
//!
//! # Dispatch pattern
//!
//! Each public batch function `name(..)` calls `name_with(level(), ..)`. With the
//! `simd` feature, `name_with` runs one `dispatch!(level, simd => name_simd(simd, ..))`
//! into an `#[inline(always)]` generic function that matches on the horizon
//! count `h`: `1..=8` call a const-generic kernel (fully unrolled), `9..=MAX_H`
//! call the same body with a runtime `h`, and larger values return
//! [`SimdError::TooManyHorizons`]. Without `simd` a scalar loop is used.
//! Lanes are profiles; SoA arrays are h-major (`[j * n + p]`).
#![no_std]

#[cfg(feature = "std")]
extern crate std;

pub mod exp;
pub mod mapping;
pub mod spline;

pub use soilmotif_core::csr::MAX_H;

/// SIMD level token. Unit stub (always scalar) without the `simd` feature.
#[cfg(feature = "simd")]
pub use fearless_simd::Level;

/// Scalar-only stand-in for `fearless_simd::Level`.
#[cfg(not(feature = "simd"))]
#[derive(Clone, Copy, Debug)]
pub struct Level;

/// Best level for this CPU: runtime detection with `std` (or on wasm32),
/// otherwise the static baseline.
#[cfg(feature = "simd")]
pub fn level() -> Level {
    #[cfg(any(feature = "std", target_arch = "wasm32"))]
    return Level::new();
    #[cfg(not(any(feature = "std", target_arch = "wasm32")))]
    return Level::try_detect().unwrap_or(Level::baseline());
}

/// Scalar-only build: the unit level.
#[cfg(not(feature = "simd"))]
pub fn level() -> Level {
    Level
}

/// Errors from batch kernels (data errors never panic).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SimdError {
    /// Slice lengths disagree.
    LengthMismatch,
    /// Horizon count exceeds [`MAX_H`].
    TooManyHorizons,
}
