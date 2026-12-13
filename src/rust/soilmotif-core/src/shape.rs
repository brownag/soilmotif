//! Shared scalar depth-shape API, parameter layouts, and validation contract.
//!
//! # Allocation-free `no_std` contract
//!
//! All production code in `soilmotif-core` operates in `#![no_std]` with `f64`
//! scalar arithmetic and `libm` transcendental functions. Shape evaluators,
//! parameter-gradient kernels, spline depth-derivative kernels, and typed
//! dispatchers never allocate on the heap or depend on `std`.
//!
//! # Caller-owned output and scratch slices
//!
//! - **Value and depth-derivative outputs:** Callers supply `out: &mut [f64]`
//!   with `out.len() >= depths.len()`. Results are written to
//!   `out[..depths.len()]`; trailing elements `out[depths.len()..]` are left
//!   untouched.
//! - **Parameter-gradient (Jacobian) outputs:** Callers supply
//!   `out_grad: &mut [f64]` with `out_grad.len() >= depths.len() * parameter_count`.
//!   Results are stored in **point-major row-major** order: the partial
//!   derivative at depth index `i` with respect to parameter index `j` sits at
//!   `out_grad[i * parameter_count + j]` (see [`jacobian_index`]). Trailing
//!   elements are left untouched.
//! - **Spline scratch buffers:** Spline value, depth-derivative, and
//!   parameter-Jacobian operations accept caller-owned `&mut [f64]` working
//!   slices. There is no compile-time or fixed maximum knot count; minimum
//!   scratch requirements scale with the knot count `k = params.len() / 2` and
//!   are documented on each spline operation.
//!
//! # Validation and error semantics
//!
//! Consistent with [`crate::spline`] and [`crate::motif`], evaluators validate
//! parameter dimensions, finiteness, geometric constraints, spline scratch
//! capacity, and output capacity before mutating any output slot. Whenever an
//! `Err(ShapeError)` is returned, all caller output slices remain untouched.
//! Empty query slices (`depths.is_empty()`) still validate parameters (and
//! spline geometry or scratch when applicable), write zero outputs, and return
//! `Ok`.
//!
//! # Parameter layouts by family
//!
//! | [`ShapeKind`] | Count | Layout |
//! |---|---|---|
//! | `Uniform` | `1` | `[level]` |
//! | `Gradational` | `2` | `[start_depth, end_depth]` |
//! | `Exponential` | `2` | `[c0, k]` |
//! | `Sigmoid` / `WettingFront` | `2` | `[start_depth, end_depth]` (aliases for one family) |
//! | `Abrupt` | `1` or `2` | `[depth_discontinuity]` or `[depth_discontinuity, transition_width]` (omitted width defaults to `0.0`) |
//! | `Peak` | `2` | `[depth_max, width]` |
//! | `Minimax` | `4` | `[depth_min, width_min, depth_max, width_max]` |
//! | `MonotoneCubicSpline` | `2 * k` (`k >= 2`) | `[depth_0, value_0, depth_1, value_1, ...]`, strictly increasing `depth`s |
//! | `RestrictedCubicSpline` | `2 * k` (`k >= 2`) | `[depth_0, value_0, depth_1, value_1, ...]`, strictly increasing `depth`s |
//!
//! `Abrupt` Jacobians have as many columns as `params.len()` (1 or 2); every
//! other family uses its fixed count, and spline Jacobians have `2 * k` columns.
//!
//! # Typed dispatch
//!
//! [`eval_shape`], [`shape_param_gradient`], and [`shape_depth_deriv`] are thin
//! `match`es on [`ShapeKind`] (no strings, no allocation). They share one
//! `scratch` slice argument: curve families ignore it (`&mut []` works), spline
//! families validate it against [`shape_eval_scratch_len`] /
//! [`shape_grad_scratch_len`]. Splines ignore `ascending` (they have no
//! inversion; the R value dispatcher uses it only for direction validation),
//! and [`shape_depth_deriv`] therefore takes no `ascending` argument.

use crate::shape_curves::{
    eval_abrupt, eval_exponential, eval_gradational, eval_minimax, eval_peak, eval_sigmoid,
    eval_uniform, grad_abrupt, grad_exponential, grad_gradational, grad_minimax, grad_peak,
    grad_sigmoid, grad_uniform,
};
use crate::shape_splines::{
    eval_monotone_cubic_spline, eval_restricted_cubic_spline, monotone_cubic_spline_depth_deriv,
    monotone_cubic_spline_param_jacobian, monotone_spline_scratch_len,
    restricted_cubic_spline_depth_deriv, restricted_cubic_spline_param_jacobian,
    restricted_spline_jacobian_scratch_len, restricted_spline_scratch_len,
};

/// Supported scalar depth-shape families.
///
/// [`ShapeKind::Sigmoid`] and [`ShapeKind::WettingFront`] are aliases for the
/// same piecewise-quadratic S-curve family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeKind {
    /// Constant profile `[level]`.
    Uniform,
    /// Linear ramp `[start_depth, end_depth]`.
    Gradational,
    /// Depth-normalized exponential profile `[c0, k]`.
    Exponential,
    /// Piecewise-quadratic S-curve `[start_depth, end_depth]`.
    Sigmoid,
    /// Alias for [`ShapeKind::Sigmoid`].
    WettingFront,
    /// Hard-step or smooth logistic step `[depth_discontinuity]` or
    /// `[depth_discontinuity, transition_width]`.
    Abrupt,
    /// Depth-normalized Gaussian peak or valley `[depth_max, width]`.
    Peak,
    /// Depth-normalized valley-and-peak profile
    /// `[depth_min, width_min, depth_max, width_max]`.
    Minimax,
    /// Fritsch–Carlson monotone cubic Hermite spline over flattened
    /// `[depth_0, value_0, ...]` control points (`k >= 2` knots).
    MonotoneCubicSpline,
    /// Natural restricted cubic spline over flattened
    /// `[depth_0, value_0, ...]` control points (`k >= 2` knots).
    RestrictedCubicSpline,
}

/// Errors returned when validating or evaluating a scalar depth shape.
///
/// Validation runs before writing any output buffer, so outputs remain
/// untouched when any `ShapeError` is returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeError {
    /// Parameter slice length does not match the family's required layout
    /// (for example, wrong count or odd/short spline control points).
    InvalidDimensions,
    /// A shape parameter or spline control-point entry is NaN or infinite.
    NonFiniteInput,
    /// An evaluation depth in `depths` is NaN or infinite.
    NonFiniteQuery,
    /// Geometric invariant violated (for example, non-strictly-increasing spline
    /// knot depths).
    InvalidGeometry,
    /// A width or scale parameter is outside its valid domain.
    InvalidWidth,
    /// Caller-provided output slice is shorter than required.
    OutputCapacityExceeded,
    /// Caller-provided spline scratch slice is shorter than required for the
    /// knot count.
    ScratchCapacityExceeded,
    /// Requested operation is not supported for the given [`ShapeKind`]
    /// (for example, spline depth derivatives on a non-spline family).
    UnsupportedShape,
}

impl ShapeKind {
    /// Return the canonical [`ShapeKind`], mapping [`ShapeKind::WettingFront`]
    /// to [`ShapeKind::Sigmoid`].
    pub const fn canonical(self) -> Self {
        match self {
            Self::WettingFront => Self::Sigmoid,
            other => other,
        }
    }

    /// Return `true` for spline families (`MonotoneCubicSpline` and
    /// `RestrictedCubicSpline`).
    pub const fn is_spline(self) -> bool {
        matches!(
            self,
            Self::MonotoneCubicSpline | Self::RestrictedCubicSpline
        )
    }

    /// Minimum number of `f64` entries required in `params` for this family.
    pub const fn min_params(self) -> usize {
        match self {
            Self::Uniform => 1,
            Self::Gradational
            | Self::Exponential
            | Self::Sigmoid
            | Self::WettingFront
            | Self::Peak => 2,
            Self::Abrupt => 1,
            Self::Minimax => 4,
            Self::MonotoneCubicSpline | Self::RestrictedCubicSpline => 4,
        }
    }

    /// Maximum number of `f64` entries accepted in `params`, or `None` for
    /// variable-length spline families.
    pub const fn max_params(self) -> Option<usize> {
        match self {
            Self::Uniform => Some(1),
            Self::Gradational
            | Self::Exponential
            | Self::Sigmoid
            | Self::WettingFront
            | Self::Abrupt
            | Self::Peak => Some(2),
            Self::Minimax => Some(4),
            Self::MonotoneCubicSpline | Self::RestrictedCubicSpline => None,
        }
    }

    /// Validate that `params` has a valid parameter length for `self` and
    /// return the active parameter count (`params.len()`).
    pub fn parameter_count(self, params: &[f64]) -> Result<usize, ShapeError> {
        let len = params.len();
        if len < self.min_params() {
            return Err(ShapeError::InvalidDimensions);
        }
        if let Some(max) = self.max_params() {
            if len > max {
                return Err(ShapeError::InvalidDimensions);
            }
        }
        if self.is_spline() && len % 2 != 0 {
            return Err(ShapeError::InvalidDimensions);
        }
        Ok(len)
    }
}

/// Compute the flat point-major row-major index for Jacobian output at
/// `(depth_index, param_index)` with `param_count` parameters per point.
#[inline]
pub const fn jacobian_index(depth_index: usize, param_index: usize, param_count: usize) -> usize {
    depth_index * param_count + param_index
}

/// Validate that all entries in `params` are finite `f64` values.
pub fn validate_finite_params(params: &[f64]) -> Result<(), ShapeError> {
    if params.iter().all(|x| x.is_finite()) {
        Ok(())
    } else {
        Err(ShapeError::NonFiniteInput)
    }
}

/// Validate that all query `depths` are finite and `out` can hold
/// `depths.len()` values.
pub fn validate_eval_buffers(depths: &[f64], out: &[f64]) -> Result<(), ShapeError> {
    if !depths.iter().all(|x| x.is_finite()) {
        return Err(ShapeError::NonFiniteQuery);
    }
    if out.len() < depths.len() {
        return Err(ShapeError::OutputCapacityExceeded);
    }
    Ok(())
}

/// Validate parameter layout, parameter finiteness, query finiteness, and
/// row-major gradient output capacity, returning the active parameter count.
pub fn validate_grad_buffers(
    kind: ShapeKind,
    depths: &[f64],
    params: &[f64],
    out_grad: &[f64],
) -> Result<usize, ShapeError> {
    let param_count = kind.parameter_count(params)?;
    validate_finite_params(params)?;
    if !depths.iter().all(|x| x.is_finite()) {
        return Err(ShapeError::NonFiniteQuery);
    }
    let required = depths
        .len()
        .checked_mul(param_count)
        .ok_or(ShapeError::OutputCapacityExceeded)?;
    if out_grad.len() < required {
        return Err(ShapeError::OutputCapacityExceeded);
    }
    Ok(param_count)
}

/// Validate flattened spline `[depth_0, value_0, ...]` control points and
/// return the knot count `k >= 2`.
///
/// Control points must have even length `>= 4`, finite entries, and strictly
/// increasing knot depths (`depth[i + 1] > depth[i]`). There is no fixed
/// maximum knot count.
pub fn validate_spline_knots(control_points: &[f64]) -> Result<usize, ShapeError> {
    let len = control_points.len();
    if len < 4 || len % 2 != 0 {
        return Err(ShapeError::InvalidDimensions);
    }
    validate_finite_params(control_points)?;
    let knots = len / 2;
    for i in 1..knots {
        if control_points[2 * i] <= control_points[2 * (i - 1)] {
            return Err(ShapeError::InvalidGeometry);
        }
    }
    Ok(knots)
}

/// Scratch length needed by [`eval_shape`] and [`shape_depth_deriv`] for
/// `kind` with `params_len` parameters (`0` for curve families).
pub const fn shape_eval_scratch_len(kind: ShapeKind, params_len: usize) -> usize {
    match kind {
        ShapeKind::MonotoneCubicSpline => monotone_spline_scratch_len(params_len / 2),
        ShapeKind::RestrictedCubicSpline => restricted_spline_scratch_len(params_len / 2),
        _ => 0,
    }
}

/// Scratch length needed by [`shape_param_gradient`] for `kind` with
/// `params_len` parameters (`0` for curve families).
pub const fn shape_grad_scratch_len(kind: ShapeKind, params_len: usize) -> usize {
    match kind {
        ShapeKind::MonotoneCubicSpline => monotone_spline_scratch_len(params_len / 2),
        ShapeKind::RestrictedCubicSpline => restricted_spline_jacobian_scratch_len(params_len / 2),
        _ => 0,
    }
}

/// Evaluate shape `kind` at `depths` into `out[..depths.len()]`.
///
/// `Sigmoid` and `WettingFront` share one evaluator. Curves honor `ascending`
/// (`!ascending` gives `1 - value`) and ignore `scratch`; splines ignore
/// `ascending` and require [`shape_eval_scratch_len`] scratch. On `Err` no
/// output is modified.
pub fn eval_shape(
    kind: ShapeKind,
    depths: &[f64],
    params: &[f64],
    ascending: bool,
    out: &mut [f64],
    scratch: &mut [f64],
) -> Result<(), ShapeError> {
    match kind {
        ShapeKind::Uniform => eval_uniform(depths, params, ascending, out),
        ShapeKind::Gradational => eval_gradational(depths, params, ascending, out),
        ShapeKind::Exponential => eval_exponential(depths, params, ascending, out),
        ShapeKind::Sigmoid | ShapeKind::WettingFront => {
            eval_sigmoid(depths, params, ascending, out)
        }
        ShapeKind::Abrupt => eval_abrupt(depths, params, ascending, out),
        ShapeKind::Peak => eval_peak(depths, params, ascending, out),
        ShapeKind::Minimax => eval_minimax(depths, params, ascending, out),
        ShapeKind::MonotoneCubicSpline => eval_monotone_cubic_spline(depths, params, out, scratch),
        ShapeKind::RestrictedCubicSpline => {
            eval_restricted_cubic_spline(depths, params, out, scratch)
        }
    }
}

/// Parameter Jacobian of shape `kind`, row-major `out_grad[i * p + j]` with
/// `p = params.len()` (see [`jacobian_index`]).
///
/// Same `ascending`/`scratch` conventions as [`eval_shape`], with scratch
/// sized by [`shape_grad_scratch_len`]. On `Err` no output is modified.
pub fn shape_param_gradient(
    kind: ShapeKind,
    depths: &[f64],
    params: &[f64],
    ascending: bool,
    out_grad: &mut [f64],
    scratch: &mut [f64],
) -> Result<(), ShapeError> {
    match kind {
        ShapeKind::Uniform => grad_uniform(depths, params, ascending, out_grad),
        ShapeKind::Gradational => grad_gradational(depths, params, ascending, out_grad),
        ShapeKind::Exponential => grad_exponential(depths, params, ascending, out_grad),
        ShapeKind::Sigmoid | ShapeKind::WettingFront => {
            grad_sigmoid(depths, params, ascending, out_grad)
        }
        ShapeKind::Abrupt => grad_abrupt(depths, params, ascending, out_grad),
        ShapeKind::Peak => grad_peak(depths, params, ascending, out_grad),
        ShapeKind::Minimax => grad_minimax(depths, params, ascending, out_grad),
        ShapeKind::MonotoneCubicSpline => {
            monotone_cubic_spline_param_jacobian(depths, params, out_grad, scratch)
        }
        ShapeKind::RestrictedCubicSpline => {
            restricted_cubic_spline_param_jacobian(depths, params, out_grad, scratch)
        }
    }
}

/// Depth derivative `d value / d depth` for spline kinds, written to
/// `out[..depths.len()]`; scratch sized by [`shape_eval_scratch_len`].
///
/// Every non-spline kind returns [`ShapeError::UnsupportedShape`] without
/// touching `out`.
pub fn shape_depth_deriv(
    kind: ShapeKind,
    depths: &[f64],
    params: &[f64],
    out: &mut [f64],
    scratch: &mut [f64],
) -> Result<(), ShapeError> {
    match kind {
        ShapeKind::MonotoneCubicSpline => {
            monotone_cubic_spline_depth_deriv(depths, params, out, scratch)
        }
        ShapeKind::RestrictedCubicSpline => {
            restricted_cubic_spline_depth_deriv(depths, params, out, scratch)
        }
        _ => Err(ShapeError::UnsupportedShape),
    }
}
