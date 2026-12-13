//! Allocation-free spline depth-shape evaluation and depth derivatives.
//!
//! Implements two spline families over flattened `[depth_0, value_0, ...]`
//! control points (`k >= 2` knots with strictly increasing depths):
//!
//! - **Monotone cubic Hermite spline** (Fritsch–Carlson): clamps outside
//!   `[depth_0, depth_{k-1}]` to endpoint values (depth derivative `0.0` outside)
//!   and uses harmonic-mean tangents where neighboring secant slopes share a
//!   strictly positive product.
//! - **Natural restricted cubic spline (RCS)**: solves the natural cubic
//!   spline tridiagonal system (`M[0] = M[k-1] = 0`) and linearly extrapolates
//!   with endpoint secant slopes for `k >= 3`. For `k == 2`, preserves R's
//!   endpoint-clamped value behavior (with matching `0.0` depth derivative
//!   outside `(depth_0, depth_1)`).
//!
//! # Scratch requirements
//!
//! All functions are `#![no_std]`, allocation-free, and accept caller-owned
//! `&mut [f64]` scratch slices with no fixed knot cap:
//!
//! - Monotone evaluation, depth derivatives and parameter Jacobian require
//!   [`monotone_spline_scratch_len`]`(k) = k` elements (for knot tangents
//!   `tangents[0..k]`).
//! - RCS evaluation and depth derivatives require
//!   [`restricted_spline_scratch_len`]`(k) = 2 * k - 1` elements (`k` slots for
//!   second derivatives `m[0..k]`, updated in place from forward-sweep RHS `z`,
//!   plus `k - 1` slots for upper-diagonal Thomas multipliers `mu[0..k - 1]`).
//! - RCS parameter Jacobian requires [`restricted_spline_jacobian_scratch_len`]`(k)
//!   = 3 * k - 1` elements: the RCS layout above plus `k` slots for the
//!   per-query adjoint vector.
//!
//! # Error semantics
//!
//! All inputs, geometry, scratch capacity, queries, and output capacity are
//! validated before any output or scratch slot is modified. On `Err`, `out` is
//! left untouched.

use crate::shape::{
    jacobian_index, validate_eval_buffers, validate_grad_buffers, validate_spline_knots,
    ShapeError, ShapeKind,
};

/// Minimum scratch slice length (in `f64` elements) required by
/// [`eval_monotone_cubic_spline`] and [`monotone_cubic_spline_depth_deriv`]
/// for `knots` control points (`knots >= 2`).
#[inline]
pub const fn monotone_spline_scratch_len(knots: usize) -> usize {
    knots
}

/// Minimum scratch slice length (in `f64` elements) required by
/// [`eval_restricted_cubic_spline`] and [`restricted_cubic_spline_depth_deriv`]
/// for `knots` control points (`knots >= 2`).
///
/// Allocates `knots` elements for second derivatives `m` (filled in place
/// during forward/back substitution) and `knots - 1` elements for Thomas
/// upper-diagonal multipliers `mu`, totaling `2 * knots - 1`.
#[inline]
pub const fn restricted_spline_scratch_len(knots: usize) -> usize {
    knots.saturating_mul(2).saturating_sub(1)
}

#[inline]
fn knot_depth(control_points: &[f64], index: usize) -> f64 {
    control_points[2 * index]
}

#[inline]
fn knot_value(control_points: &[f64], index: usize) -> f64 {
    control_points[2 * index + 1]
}

fn validate_spline_eval(
    depths: &[f64],
    control_points: &[f64],
    out: &[f64],
    scratch: &[f64],
    scratch_len: fn(usize) -> usize,
) -> Result<usize, ShapeError> {
    let knots = validate_spline_knots(control_points)?;
    if scratch.len() < scratch_len(knots) {
        return Err(ShapeError::ScratchCapacityExceeded);
    }
    validate_eval_buffers(depths, out)?;
    Ok(knots)
}

/// Binary-search the interval `idx` (`0 <= idx <= knots - 2`) with
/// `depth[idx] <= x < depth[idx + 1]` for `depth[0] < x < depth[knots - 1]`.
pub(crate) fn find_spline_interval(control_points: &[f64], knots: usize, x: f64) -> usize {
    let mut lo = 0usize;
    let mut hi = knots - 1;
    while lo + 1 < hi {
        let mid = lo + (hi - lo) / 2;
        if knot_depth(control_points, mid) <= x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

/// Compute Fritsch–Carlson knot tangents into `tangents[..knots]`.
///
/// Uses one-sided secant slopes at endpoints and the weighted harmonic mean
/// where `prev_slope * next_slope > 0.0` (setting `0.0` otherwise).
pub(crate) fn compute_monotone_tangents(
    control_points: &[f64],
    knots: usize,
    tangents: &mut [f64],
) {
    let mut prev_h = knot_depth(control_points, 1) - knot_depth(control_points, 0);
    let mut prev_slope = (knot_value(control_points, 1) - knot_value(control_points, 0)) / prev_h;
    tangents[0] = prev_slope;

    for i in 1..(knots - 1) {
        let next_h = knot_depth(control_points, i + 1) - knot_depth(control_points, i);
        let next_slope =
            (knot_value(control_points, i + 1) - knot_value(control_points, i)) / next_h;
        tangents[i] = if prev_slope * next_slope > 0.0 {
            let w_prev = 2.0 * next_h + prev_h;
            let w_next = next_h + 2.0 * prev_h;
            (w_prev + w_next) / (w_prev / prev_slope + w_next / next_slope)
        } else {
            0.0
        };
        prev_h = next_h;
        prev_slope = next_slope;
    }

    tangents[knots - 1] = prev_slope;
}

/// Solve the natural cubic spline tridiagonal system (`M[0] = M[knots - 1] = 0`)
/// into `m[..knots]` using `mu[..knots - 1]` for upper-diagonal multipliers.
pub(crate) fn solve_natural_cubic_second_derivs(
    control_points: &[f64],
    knots: usize,
    m: &mut [f64],
    mu: &mut [f64],
) {
    m[0] = 0.0;
    mu[0] = 0.0;
    m[knots - 1] = 0.0;

    let mut prev_h = knot_depth(control_points, 1) - knot_depth(control_points, 0);
    let mut prev_slope = (knot_value(control_points, 1) - knot_value(control_points, 0)) / prev_h;

    for i in 1..(knots - 1) {
        let next_h = knot_depth(control_points, i + 1) - knot_depth(control_points, i);
        let next_slope =
            (knot_value(control_points, i + 1) - knot_value(control_points, i)) / next_h;
        let mut l_i = 2.0 * (prev_h + next_h) - prev_h * mu[i - 1];
        if libm::fabs(l_i) < 1e-15 {
            l_i = 1e-15;
        }
        mu[i] = next_h / l_i;
        m[i] = (6.0 * (next_slope - prev_slope) - prev_h * m[i - 1]) / l_i;
        prev_h = next_h;
        prev_slope = next_slope;
    }

    for i in (0..(knots - 1)).rev() {
        m[i] -= mu[i] * m[i + 1];
    }
}

/// Evaluate a Fritsch–Carlson monotone cubic Hermite spline at `depths`.
///
/// Writes `depths.len()` values into `out[..depths.len()]`, leaving any
/// trailing slots untouched. Requires `scratch.len() >= monotone_spline_scratch_len(k)`
/// where `k = control_points.len() / 2`.
pub fn eval_monotone_cubic_spline(
    depths: &[f64],
    control_points: &[f64],
    out: &mut [f64],
    scratch: &mut [f64],
) -> Result<(), ShapeError> {
    let knots = validate_spline_eval(
        depths,
        control_points,
        out,
        scratch,
        monotone_spline_scratch_len,
    )?;
    if depths.is_empty() {
        return Ok(());
    }

    let tangents = &mut scratch[..knots];
    compute_monotone_tangents(control_points, knots, tangents);

    let first_d = knot_depth(control_points, 0);
    let first_v = knot_value(control_points, 0);
    let last_d = knot_depth(control_points, knots - 1);
    let last_v = knot_value(control_points, knots - 1);

    for (slot, &x) in out[..depths.len()].iter_mut().zip(depths) {
        *slot = if x <= first_d {
            first_v
        } else if x >= last_d {
            last_v
        } else {
            let idx = find_spline_interval(control_points, knots, x);
            let d0 = knot_depth(control_points, idx);
            let d1 = knot_depth(control_points, idx + 1);
            let h = d1 - d0;
            let t = (x - d0) / h;
            let t2 = t * t;
            let t3 = t2 * t;

            let y0 = knot_value(control_points, idx);
            let y1 = knot_value(control_points, idx + 1);
            let m0 = tangents[idx];
            let m1 = tangents[idx + 1];

            let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
            let h10 = t3 - 2.0 * t2 + t;
            let h01 = -2.0 * t3 + 3.0 * t2;
            let h11 = t3 - t2;

            h00 * y0 + h10 * h * m0 + h01 * y1 + h11 * h * m1
        };
    }

    Ok(())
}

/// Evaluate the derivative with respect to depth (`df/dx`) of a Fritsch–Carlson
/// monotone cubic Hermite spline at `depths`.
///
/// Outside `(depth_0, depth_{k-1})` (including `x <= depth_0` and
/// `x >= depth_{k-1}`), the spline is clamped to endpoint values so its depth
/// derivative is `0.0`. Requires `scratch.len() >= monotone_spline_scratch_len(k)`.
pub fn monotone_cubic_spline_depth_deriv(
    depths: &[f64],
    control_points: &[f64],
    out: &mut [f64],
    scratch: &mut [f64],
) -> Result<(), ShapeError> {
    let knots = validate_spline_eval(
        depths,
        control_points,
        out,
        scratch,
        monotone_spline_scratch_len,
    )?;
    if depths.is_empty() {
        return Ok(());
    }

    let tangents = &mut scratch[..knots];
    compute_monotone_tangents(control_points, knots, tangents);

    let first_d = knot_depth(control_points, 0);
    let last_d = knot_depth(control_points, knots - 1);

    for (slot, &x) in out[..depths.len()].iter_mut().zip(depths) {
        *slot = if x <= first_d || x >= last_d {
            0.0
        } else {
            let idx = find_spline_interval(control_points, knots, x);
            let d0 = knot_depth(control_points, idx);
            let d1 = knot_depth(control_points, idx + 1);
            let h = d1 - d0;
            let t = (x - d0) / h;

            let y0 = knot_value(control_points, idx);
            let y1 = knot_value(control_points, idx + 1);
            let m0 = tangents[idx];
            let m1 = tangents[idx + 1];

            let dh00_dt = 6.0 * t * (t - 1.0);
            let dh10_dt = 3.0 * t * t - 4.0 * t + 1.0;
            let dh01_dt = 6.0 * t * (1.0 - t);
            let dh11_dt = 3.0 * t * t - 2.0 * t;

            (dh00_dt * y0 + dh10_dt * h * m0 + dh01_dt * y1 + dh11_dt * h * m1) / h
        };
    }

    Ok(())
}

// ---- Monotone cubic spline parameter Jacobian (4.3.2) ----

/// Partials of knot tangent `m_i` with respect to the six local parameters
/// `[d_{i-1}, v_{i-1}, d_i, v_i, d_{i+1}, v_{i+1}]`. Slots for neighbours that
/// do not exist (`i == 0` or `i == knots - 1`) are `0.0`. On the zero-tangent
/// branch (`s_prev * s_next <= 0`) all partials are `0.0`, matching the
/// evaluator.
fn monotone_tangent_partials(cp: &[f64], knots: usize, i: usize) -> [f64; 6] {
    let mut p = [0.0; 6];
    // Secant partials w.r.t. its four params (d_a, v_a, d_b, v_b), placed at `off`.
    let secant = |a: usize| {
        let h = knot_depth(cp, a + 1) - knot_depth(cp, a);
        let s = (knot_value(cp, a + 1) - knot_value(cp, a)) / h;
        (h, s, [s / h, -1.0 / h, -s / h, 1.0 / h])
    };
    if i == 0 {
        p[2..6].copy_from_slice(&secant(0).2);
    } else if i == knots - 1 {
        p[0..4].copy_from_slice(&secant(i - 1).2);
    } else {
        let (h1, s1, ds1) = secant(i - 1);
        let (h2, s2, ds2) = secant(i);
        if s1 * s2 > 0.0 {
            let w1 = 2.0 * h2 + h1;
            let w2 = h2 + 2.0 * h1;
            let d = w1 / s1 + w2 / s2;
            let m = 3.0 * (h1 + h2) / d;
            // Local partials of h1, h2, s1, s2 over the six slots.
            let dh1 = [-1.0, 0.0, 1.0, 0.0, 0.0, 0.0];
            let dh2 = [0.0, 0.0, -1.0, 0.0, 1.0, 0.0];
            let mut ds1_6 = [0.0; 6];
            let mut ds2_6 = [0.0; 6];
            ds1_6[0..4].copy_from_slice(&ds1);
            ds2_6[2..6].copy_from_slice(&ds2);
            for j in 0..6 {
                let dw1 = 2.0 * dh2[j] + dh1[j];
                let dw2 = dh2[j] + 2.0 * dh1[j];
                let dd =
                    dw1 / s1 + dw2 / s2 - w1 * ds1_6[j] / (s1 * s1) - w2 * ds2_6[j] / (s2 * s2);
                p[j] = (3.0 * (dh1[j] + dh2[j]) - m * dd) / d;
            }
        }
    }
    p
}

/// Analytical parameter Jacobian of the monotone cubic spline at `depths`.
///
/// Parameters are the flattened control points `[d_0, v_0, d_1, v_1, ...]`
/// (`2k` of them). Row `i` is `out_grad[i * 2k..(i + 1) * 2k]` (point-major,
/// see [`crate::shape::jacobian_index`]); rows beyond `depths.len()` are left
/// untouched. Requires `scratch.len() >= monotone_spline_scratch_len(k)`
/// (knot tangents only); per-query tangent partials are computed on the fly.
///
/// Conventions match [`eval_monotone_cubic_spline`]: `x <= d_0` gives
/// `df/dv_0 = 1` and `x >= d_{k-1}` gives `df/dv_{k-1} = 1` (all else `0`,
/// including at exact endpoints); at an exact interior knot `d_i` the
/// derivative is `df/dd_i = -m_i`, `df/dv_i = 1`. Where the tangent uses the
/// zero branch (`s_prev * s_next <= 0`) that tangent's partials are `0`.
///
/// All inputs, scratch and output capacity are validated before any write; on
/// `Err` neither `out_grad` nor `scratch` is modified.
pub fn monotone_cubic_spline_param_jacobian(
    depths: &[f64],
    control_points: &[f64],
    out_grad: &mut [f64],
    scratch: &mut [f64],
) -> Result<(), ShapeError> {
    let knots = validate_spline_knots(control_points)?;
    if scratch.len() < monotone_spline_scratch_len(knots) {
        return Err(ShapeError::ScratchCapacityExceeded);
    }
    let pc = validate_grad_buffers(
        ShapeKind::MonotoneCubicSpline,
        depths,
        control_points,
        out_grad,
    )?;
    if depths.is_empty() {
        return Ok(());
    }

    let tangents = &mut scratch[..knots];
    compute_monotone_tangents(control_points, knots, tangents);
    let first_d = knot_depth(control_points, 0);
    let last_d = knot_depth(control_points, knots - 1);

    for (q, &x) in depths.iter().enumerate() {
        let row = &mut out_grad[jacobian_index(q, 0, pc)..jacobian_index(q + 1, 0, pc)];
        row.fill(0.0);
        if x <= first_d {
            row[1] = 1.0;
            continue;
        }
        if x >= last_d {
            row[pc - 1] = 1.0;
            continue;
        }
        let idx = find_spline_interval(control_points, knots, x);
        let d0 = knot_depth(control_points, idx);
        let h = knot_depth(control_points, idx + 1) - d0;
        let t = (x - d0) / h;
        let t2 = t * t;
        let t3 = t2 * t;
        let y0 = knot_value(control_points, idx);
        let y1 = knot_value(control_points, idx + 1);
        let (m0, m1) = (tangents[idx], tangents[idx + 1]);

        let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
        let h10 = t3 - 2.0 * t2 + t;
        let h01 = -2.0 * t3 + 3.0 * t2;
        let h11 = t3 - t2;
        let dh00 = 6.0 * t2 - 6.0 * t;
        let dh10 = 3.0 * t2 - 4.0 * t + 1.0;
        let dh11 = 3.0 * t2 - 2.0 * t;

        // df/dt, and df/dh at fixed t.
        let df_dt = dh00 * y0 + dh10 * h * m0 - dh00 * y1 + dh11 * h * m1;
        let df_dh = h10 * m0 + h11 * m1;
        row[2 * idx] += df_dt * (t - 1.0) / h - df_dh;
        row[2 * idx + 2] += df_dt * (-t / h) + df_dh;
        row[2 * idx + 1] += h00;
        row[2 * idx + 3] += h01;

        for (i, coef) in [(idx, h * h10), (idx + 1, h * h11)] {
            let p = monotone_tangent_partials(control_points, knots, i);
            for (j, pj) in p.iter().enumerate() {
                // Param index of slot j is 2*(i-1)+j; out-of-range slots are 0.
                if let Some(c) = (2 * i + j).checked_sub(2) {
                    if c < pc {
                        row[c] += coef * pj;
                    }
                }
            }
        }
    }
    Ok(())
}

/// Evaluate a natural restricted cubic spline (RCS) at `depths`.
///
/// For `k >= 3` knots, uses natural boundary conditions (`M[0] = M[k-1] = 0`)
/// with secant-slope linear extrapolation beyond `[depth_0, depth_{k-1}]`.
/// For `k == 2` knots, preserves R's endpoint-clamped piecewise linear
/// evaluation. Requires `scratch.len() >= restricted_spline_scratch_len(k)`.
pub fn eval_restricted_cubic_spline(
    depths: &[f64],
    control_points: &[f64],
    out: &mut [f64],
    scratch: &mut [f64],
) -> Result<(), ShapeError> {
    let knots = validate_spline_eval(
        depths,
        control_points,
        out,
        scratch,
        restricted_spline_scratch_len,
    )?;
    if depths.is_empty() {
        return Ok(());
    }

    let first_d = knot_depth(control_points, 0);
    let first_v = knot_value(control_points, 0);
    let last_d = knot_depth(control_points, knots - 1);
    let last_v = knot_value(control_points, knots - 1);

    if knots == 2 {
        let slope = (last_v - first_v) / (last_d - first_d);
        for (slot, &x) in out[..depths.len()].iter_mut().zip(depths) {
            *slot = if x <= first_d {
                first_v
            } else if x >= last_d {
                last_v
            } else {
                first_v + slope * (x - first_d)
            };
        }
        return Ok(());
    }

    let (m, rest) = scratch.split_at_mut(knots);
    let mu = &mut rest[..knots - 1];
    solve_natural_cubic_second_derivs(control_points, knots, m, mu);

    let left_slope =
        (knot_value(control_points, 1) - first_v) / (knot_depth(control_points, 1) - first_d);
    let right_slope = (last_v - knot_value(control_points, knots - 2))
        / (last_d - knot_depth(control_points, knots - 2));

    for (slot, &x) in out[..depths.len()].iter_mut().zip(depths) {
        *slot = if x <= first_d {
            first_v + left_slope * (x - first_d)
        } else if x >= last_d {
            last_v + right_slope * (x - last_d)
        } else {
            let idx = find_spline_interval(control_points, knots, x);
            let d0 = knot_depth(control_points, idx);
            let d1 = knot_depth(control_points, idx + 1);
            let h_i = d1 - d0;
            let a = (d1 - x) / h_i;
            let b = (x - d0) / h_i;
            let y0 = knot_value(control_points, idx);
            let y1 = knot_value(control_points, idx + 1);

            a * y0
                + b * y1
                + (a * a * a - a) / 6.0 * m[idx] * h_i * h_i
                + (b * b * b - b) / 6.0 * m[idx + 1] * h_i * h_i
        };
    }

    Ok(())
}

/// Evaluate the derivative with respect to depth (`df/dx`) of a natural
/// restricted cubic spline (RCS) at `depths`.
///
/// For `k >= 3`, returns the endpoint secant slopes for `x <= depth_0` and
/// `x >= depth_{k-1}` and the analytic cubic derivative on interior intervals.
/// For `k == 2`, matches the endpoint-clamped value evaluator (`0.0` outside
/// `(depth_0, depth_1)` and the secant slope inside). Requires
/// `scratch.len() >= restricted_spline_scratch_len(k)`.
pub fn restricted_cubic_spline_depth_deriv(
    depths: &[f64],
    control_points: &[f64],
    out: &mut [f64],
    scratch: &mut [f64],
) -> Result<(), ShapeError> {
    let knots = validate_spline_eval(
        depths,
        control_points,
        out,
        scratch,
        restricted_spline_scratch_len,
    )?;
    if depths.is_empty() {
        return Ok(());
    }

    let first_d = knot_depth(control_points, 0);
    let first_v = knot_value(control_points, 0);
    let last_d = knot_depth(control_points, knots - 1);
    let last_v = knot_value(control_points, knots - 1);

    if knots == 2 {
        let slope = (last_v - first_v) / (last_d - first_d);
        for (slot, &x) in out[..depths.len()].iter_mut().zip(depths) {
            *slot = if x <= first_d || x >= last_d {
                0.0
            } else {
                slope
            };
        }
        return Ok(());
    }

    let (m, rest) = scratch.split_at_mut(knots);
    let mu = &mut rest[..knots - 1];
    solve_natural_cubic_second_derivs(control_points, knots, m, mu);

    let left_slope =
        (knot_value(control_points, 1) - first_v) / (knot_depth(control_points, 1) - first_d);
    let right_slope = (last_v - knot_value(control_points, knots - 2))
        / (last_d - knot_depth(control_points, knots - 2));

    for (slot, &x) in out[..depths.len()].iter_mut().zip(depths) {
        *slot = if x <= first_d {
            left_slope
        } else if x >= last_d {
            right_slope
        } else {
            let idx = find_spline_interval(control_points, knots, x);
            let d0 = knot_depth(control_points, idx);
            let d1 = knot_depth(control_points, idx + 1);
            let h_i = d1 - d0;
            let a = (d1 - x) / h_i;
            let b = (x - d0) / h_i;
            let da_dx = -1.0 / h_i;
            let db_dx = 1.0 / h_i;
            let slope =
                (knot_value(control_points, idx + 1) - knot_value(control_points, idx)) / h_i;

            slope
                + (3.0 * a * a - 1.0) / 6.0 * da_dx * m[idx] * h_i * h_i
                + (3.0 * b * b - 1.0) / 6.0 * db_dx * m[idx + 1] * h_i * h_i
        };
    }

    Ok(())
}

// ---- Restricted cubic spline parameter Jacobian (4.4) ----

/// Minimum scratch slice length (in `f64` elements) required by
/// [`restricted_cubic_spline_param_jacobian`] for `knots` control points
/// (`knots >= 2`): `m[knots]`, `mu[knots - 1]` (as in
/// [`restricted_spline_scratch_len`]) plus `lam[knots]` for the adjoint solve,
/// totaling `3 * knots - 1`.
#[inline]
pub const fn restricted_spline_jacobian_scratch_len(knots: usize) -> usize {
    knots.saturating_mul(3).saturating_sub(1)
}

/// Analytical Jacobian of the natural restricted cubic spline with respect to
/// every flattened control-point parameter `[d_0, v_0, d_1, v_1, ...]`.
///
/// `out_grad` is row-major (`query * 2k + parameter`); every row is fully
/// written. Requires `scratch.len() >= restricted_spline_jacobian_scratch_len(k)`.
///
/// The natural-spline second derivatives solve `A M = r(d, v)` with `A`
/// symmetric tridiagonal. For each query one adjoint solve `A lam = df/dM`
/// reuses the stored Thomas multipliers (`O(k)` time per query, `O(k)`
/// scratch), then `df/dtheta = direct + lam^T d(r - A M)/dtheta`. The
/// `|l_i| < 1e-15` Thomas guard is reproduced in the adjoint sweep but not
/// differentiated (it only fires for depth gaps near `1e-15`).
///
/// Conventions match [`eval_restricted_cubic_spline`]: `x <= d_0` and
/// `x >= d_{k-1}` use the endpoint-secant extrapolation formulas (so exact
/// endpoints give `dv = 1` and `dd = -secant slope`); at an interior knot
/// `d_i` the right interval is used (`dv_i = 1`, `dd_i = -f'(d_i)`, all other
/// entries `0`). For `k == 2` the evaluator clamps: `x <= d_0` gives
/// `dv_0 = 1`, `x >= d_1` gives `dv_1 = 1`, everything else `0`.
///
/// All inputs, scratch and output capacity are validated before any write; on
/// `Err` neither `out_grad` nor `scratch` is modified.
pub fn restricted_cubic_spline_param_jacobian(
    depths: &[f64],
    control_points: &[f64],
    out_grad: &mut [f64],
    scratch: &mut [f64],
) -> Result<(), ShapeError> {
    let knots = validate_spline_knots(control_points)?;
    if scratch.len() < restricted_spline_jacobian_scratch_len(knots) {
        return Err(ShapeError::ScratchCapacityExceeded);
    }
    let pc = validate_grad_buffers(
        ShapeKind::RestrictedCubicSpline,
        depths,
        control_points,
        out_grad,
    )?;
    if depths.is_empty() {
        return Ok(());
    }

    let cp = control_points;
    let k = knots;
    let first_d = knot_depth(cp, 0);
    let last_d = knot_depth(cp, k - 1);

    if k == 2 {
        let h = last_d - first_d;
        let s = (knot_value(cp, 1) - knot_value(cp, 0)) / h;
        for (q, &x) in depths.iter().enumerate() {
            let row = &mut out_grad[jacobian_index(q, 0, pc)..jacobian_index(q + 1, 0, pc)];
            row.fill(0.0);
            if x <= first_d {
                row[1] = 1.0;
            } else if x >= last_d {
                row[3] = 1.0;
            } else {
                let t = x - first_d;
                row[0] = -s + t * s / h;
                row[1] = 1.0 - t / h;
                row[2] = -t * s / h;
                row[3] = t / h;
            }
        }
        return Ok(());
    }

    let (m, rest) = scratch.split_at_mut(k);
    let (mu, rest) = rest.split_at_mut(k - 1);
    let lam = &mut rest[..k];
    solve_natural_cubic_second_derivs(cp, k, m, mu);

    let h_at = |i: usize| knot_depth(cp, i + 1) - knot_depth(cp, i);
    let s_at = |i: usize| (knot_value(cp, i + 1) - knot_value(cp, i)) / h_at(i);

    for (q, &x) in depths.iter().enumerate() {
        let row = &mut out_grad[jacobian_index(q, 0, pc)..jacobian_index(q + 1, 0, pc)];
        row.fill(0.0);
        if x <= first_d {
            let (h, s, t) = (h_at(0), s_at(0), x - first_d);
            row[0] = -s + t * s / h;
            row[1] = 1.0 - t / h;
            row[2] = -t * s / h;
            row[3] = t / h;
            continue;
        }
        if x >= last_d {
            let (h, s, t) = (h_at(k - 2), s_at(k - 2), x - last_d);
            row[2 * (k - 2)] = t * s / h;
            row[2 * (k - 2) + 1] = -t / h;
            row[2 * (k - 1)] = -s - t * s / h;
            row[2 * (k - 1) + 1] = 1.0 + t / h;
            continue;
        }

        let idx = find_spline_interval(cp, k, x);
        let d0 = knot_depth(cp, idx);
        let d1 = knot_depth(cp, idx + 1);
        let h = d1 - d0;
        let a = (d1 - x) / h;
        let b = (x - d0) / h;
        let (y0, y1) = (knot_value(cp, idx), knot_value(cp, idx + 1));
        let (m0, m1) = (m[idx], m[idx + 1]);
        let p = (a * a * a - a) * m0 + (b * b * b - b) * m1;
        let (ca, cb) = ((3.0 * a * a - 1.0) * m0, (3.0 * b * b - 1.0) * m1);

        row[2 * idx + 1] += a;
        row[2 * idx + 3] += b;
        row[2 * idx] += (a / h) * y0
            + (-a / h) * y1
            + ((ca * (a / h) + cb * (-a / h)) * h * h + p * (-2.0 * h)) / 6.0;
        row[2 * idx + 2] += (b / h) * y0
            + (-b / h) * y1
            + ((ca * (b / h) + cb * (-b / h)) * h * h + p * (2.0 * h)) / 6.0;

        // Adjoint: lam = A^-1 g, g = df/dM on interior unknowns 1..k-2.
        lam.fill(0.0);
        if idx >= 1 {
            lam[idx] = (a * a * a - a) * h * h / 6.0;
        }
        if idx + 1 <= k - 2 {
            lam[idx + 1] = (b * b * b - b) * h * h / 6.0;
        }
        for i in 1..(k - 1) {
            let (h_p, h_n) = (h_at(i - 1), h_at(i));
            let mut l_i = 2.0 * (h_p + h_n) - h_p * mu[i - 1];
            if libm::fabs(l_i) < 1e-15 {
                l_i = 1e-15;
            }
            lam[i] = (lam[i] - h_p * lam[i - 1]) / l_i;
        }
        for i in (1..(k - 1)).rev() {
            lam[i] -= mu[i] * lam[i + 1];
        }

        for i in 1..(k - 1) {
            let (h_p, h_n) = (h_at(i - 1), h_at(i));
            let (s_p, s_n) = (s_at(i - 1), s_at(i));
            let l = lam[i];
            row[2 * (i - 1) + 1] += l * 6.0 / h_p;
            row[2 * i + 1] -= l * 6.0 * (1.0 / h_p + 1.0 / h_n);
            row[2 * (i + 1) + 1] += l * 6.0 / h_n;
            let gp = l * (6.0 * s_p / h_p - m[i - 1] - 2.0 * m[i]);
            let gn = l * (-6.0 * s_n / h_n - 2.0 * m[i] - m[i + 1]);
            row[2 * (i - 1)] -= gp;
            row[2 * i] += gp - gn;
            row[2 * (i + 1)] += gn;
        }
    }
    Ok(())
}
