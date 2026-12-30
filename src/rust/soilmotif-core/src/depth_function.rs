//! Physically parameterized depth functions in property units.
//!
//! Four families cover six profile motifs: `Constant` (`[value]`), `Linear`
//! (`[surface, slope]`), `Exponential` (`[baseline, amplitude, length]`,
//! `baseline + amplitude * exp(-z / length)`) and `Gaussian`
//! (`[baseline, amplitude, center, width]`,
//! `baseline + amplitude * exp(-((z - center) / width)^2 / 2)`). Slope and
//! amplitude are signed; `length` and `width` must be greater than zero.
//!
//! Depths, tops and bottoms are physical depths in the caller's units; the
//! functions return values in the property's units. Any finite depth is
//! accepted. Each call handles one profile: `depths` (or `tops`/`bottoms`) and
//! `out` are parallel slices, and results occupy `out[..len]`.
//!
//! Each row is computed from its own inputs only, so a value never depends on
//! the other depths in the query. A row whose depth, top or bottom is NaN or
//! infinite gives `NaN` for that row only; so does `top > bottom`. A
//! zero-thickness interval (`top == bottom`) has `NaN` mean and integral
//! `0.0`. Parameter and buffer errors fail the whole call before any write.
//! Callers track profile limits and missing coverage themselves.
//!
//! Unlike the normalized curve families in [`crate::shape`], which work on a
//! 0–1 scale and may depend on the whole query, these functions are physical
//! and query-independent.
//!
//! Extreme magnitudes are not guarded. If any intermediate value overflows the
//! `f64` range (magnitudes near 1e308), the result is unreliable: it can be
//! non-finite, or finite but wrong, even when the true value is finite.

use core::f64::consts::FRAC_1_SQRT_2;
use libm::{erf, erfc, exp, expm1};

const SQRT_PI_OVER_2: f64 = 1.253_314_137_315_500_3;

/// Depth function family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DepthFunctionKind {
    /// `[value]`.
    Constant,
    /// `[surface, slope]`.
    Linear,
    /// `[baseline, amplitude, length]`.
    Exponential,
    /// `[baseline, amplitude, center, width]`.
    Gaussian,
}

impl DepthFunctionKind {
    /// Number of flat parameters the family takes.
    pub const fn parameter_count(self) -> usize {
        match self {
            Self::Constant => 1,
            Self::Linear => 2,
            Self::Exponential => 3,
            Self::Gaussian => 4,
        }
    }
}

/// Invalid depth-function call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DepthFunctionError {
    /// Wrong parameter count, or `tops` and `bottoms` differ in length.
    InvalidDimensions,
    /// A parameter is NaN or infinite.
    NonFiniteInput,
    /// `length` or `width` is zero or negative.
    InvalidScale,
    /// `out` is shorter than the query.
    OutputCapacityExceeded,
}

/// Point values at `depths`.
///
/// A NaN or infinite depth gives `NaN` for that row.
pub fn evaluate(
    kind: DepthFunctionKind,
    depths: &[f64],
    params: &[f64],
    out: &mut [f64],
) -> Result<(), DepthFunctionError> {
    validate(kind, params, depths.len(), out.len())?;
    let out = &mut out[..depths.len()];
    for (o, &z) in out.iter_mut().zip(depths) {
        *o = point(kind, z, params);
    }
    Ok(())
}

/// Interval means over `[tops[i], bottoms[i]]`.
///
/// Rows with a non-finite top or bottom, or `top >= bottom`, give `NaN`.
pub fn interval_mean(
    kind: DepthFunctionKind,
    tops: &[f64],
    bottoms: &[f64],
    params: &[f64],
    out: &mut [f64],
) -> Result<(), DepthFunctionError> {
    check_intervals(kind, tops, bottoms, params, out)?;
    let out = &mut out[..tops.len()];
    for ((o, &a), &b) in out.iter_mut().zip(tops).zip(bottoms) {
        *o = row_mean(kind, a, b, params);
    }
    Ok(())
}

/// Interval integrals (`mean * (bottom - top)`) over the same intervals.
///
/// Rows with a non-finite top or bottom, or `top > bottom`, give `NaN`;
/// zero-thickness rows give `0.0`.
pub fn interval_integral(
    kind: DepthFunctionKind,
    tops: &[f64],
    bottoms: &[f64],
    params: &[f64],
    out: &mut [f64],
) -> Result<(), DepthFunctionError> {
    check_intervals(kind, tops, bottoms, params, out)?;
    let out = &mut out[..tops.len()];
    for ((o, &a), &b) in out.iter_mut().zip(tops).zip(bottoms) {
        *o = row_integral(kind, a, b, params);
    }
    Ok(())
}

fn check_intervals(
    kind: DepthFunctionKind,
    tops: &[f64],
    bottoms: &[f64],
    params: &[f64],
    out: &[f64],
) -> Result<(), DepthFunctionError> {
    if tops.len() != bottoms.len() {
        return Err(DepthFunctionError::InvalidDimensions);
    }
    validate(kind, params, tops.len(), out.len())
}

/// Shared checks, in order: parameter count, finite parameters, scale, output
/// capacity. Runs before any write.
fn validate(
    kind: DepthFunctionKind,
    params: &[f64],
    query_len: usize,
    out_len: usize,
) -> Result<(), DepthFunctionError> {
    if params.len() != kind.parameter_count() {
        return Err(DepthFunctionError::InvalidDimensions);
    }
    if !params.iter().all(|v| v.is_finite()) {
        return Err(DepthFunctionError::NonFiniteInput);
    }
    let scale = match kind {
        DepthFunctionKind::Exponential => Some(params[2]),
        DepthFunctionKind::Gaussian => Some(params[3]),
        DepthFunctionKind::Constant | DepthFunctionKind::Linear => None,
    };
    if scale.is_some_and(|s| s <= 0.0) {
        return Err(DepthFunctionError::InvalidScale);
    }
    if out_len < query_len {
        return Err(DepthFunctionError::OutputCapacityExceeded);
    }
    Ok(())
}

fn point(kind: DepthFunctionKind, z: f64, p: &[f64]) -> f64 {
    if !z.is_finite() {
        return f64::NAN;
    }
    match kind {
        DepthFunctionKind::Constant => p[0],
        DepthFunctionKind::Linear => p[0] + p[1] * z,
        DepthFunctionKind::Exponential => {
            if p[1] == 0.0 {
                p[0]
            } else {
                p[0] + p[1] * exp(-z / p[2])
            }
        }
        DepthFunctionKind::Gaussian => {
            if p[1] == 0.0 {
                p[0]
            } else {
                let x = (z - p[2]) / p[3];
                p[0] + p[1] * exp(-0.5 * x * x)
            }
        }
    }
}

fn row_mean(kind: DepthFunctionKind, a: f64, b: f64, p: &[f64]) -> f64 {
    if !(a.is_finite() && b.is_finite()) || a >= b {
        return f64::NAN;
    }
    match kind {
        DepthFunctionKind::Constant => p[0],
        DepthFunctionKind::Linear => p[0] + p[1] * (0.5 * a + 0.5 * b),
        DepthFunctionKind::Exponential => exponential_mean(a, b, p),
        DepthFunctionKind::Gaussian => gaussian_mean(a, b, p),
    }
}

fn row_integral(kind: DepthFunctionKind, a: f64, b: f64, p: &[f64]) -> f64 {
    if !(a.is_finite() && b.is_finite()) || a > b {
        return f64::NAN;
    }
    if a == b {
        return 0.0;
    }
    row_mean(kind, a, b, p) * (b - a)
}

fn exponential_mean(a: f64, b: f64, p: &[f64]) -> f64 {
    let (baseline, amplitude, length) = (p[0], p[1], p[2]);
    if amplitude == 0.0 {
        return baseline;
    }
    let t = (b - a) / length;
    let r = if t == 0.0 { 1.0 } else { -expm1(-t) / t };
    baseline + amplitude * exp(-a / length) * r
}

fn gaussian_mean(a: f64, b: f64, p: &[f64]) -> f64 {
    let (baseline, amplitude, center, width) = (p[0], p[1], p[2], p[3]);
    if amplitude == 0.0 {
        return baseline;
    }
    let t = (b - a) / width;
    let mid = 0.5 * a + 0.5 * b;
    // Below 1e-2 the erf difference loses precision for thin intervals, so the
    // series is used there. Its absolute truncation error is negligible below the
    // switch; the relative error grows in the far tail.
    let u = if t < 1e-2 {
        let x = (mid - center) / width;
        let g = exp(-0.5 * x * x);
        if g == 0.0 {
            // Required: for a far center the bracket is inf and 0 * inf is NaN.
            0.0
        } else {
            let x2 = x * x;
            let t2 = t * t;
            g * (1.0 + (x2 - 1.0) * t2 / 24.0 + (x2 * x2 - 6.0 * x2 + 3.0) * t2 * t2 / 1920.0)
        }
    } else {
        let lower = (a - center) / width * FRAC_1_SQRT_2;
        let upper = (b - center) / width * FRAC_1_SQRT_2;
        // Choose the erfc form that keeps precision in the tails.
        let d = if lower >= 0.0 {
            erfc(lower) - erfc(upper)
        } else if upper <= 0.0 {
            erfc(-upper) - erfc(-lower)
        } else {
            erf(upper) - erf(lower)
        };
        SQRT_PI_OVER_2 * d / t
    };
    baseline + amplitude * u
}
