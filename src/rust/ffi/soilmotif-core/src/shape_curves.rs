//! Allocation-free value evaluators for the parametric shape families.
//!
//! Every evaluator has the signature
//! `fn(depths: &[f64], params: &[f64], ascending: bool, out: &mut [f64]) -> Result<(), ShapeError>`
//! and follows the contract in [`crate::shape`]: parameters, queries, and
//! output capacity are validated before any write, results occupy
//! `out[..depths.len()]`, and `!ascending` returns `1 - value`.
//!
//! Intentional deviations from the R reference (`R/shape.R`):
//! - `exponential` normalizes in a log-shifted space and returns `0.0` (before
//!   inversion) when the normalization range is zero, instead of `NaN`.
//! - `sigmoid`/`wetting_front` reject `start_depth >= end_depth` with
//!   [`ShapeError::InvalidGeometry`].
//! - `abrupt` rejects negative widths; `peak`/`minimax` reject widths `<= 0`
//!   with [`ShapeError::InvalidWidth`]. `peak` normalizes in log space so it
//!   never yields `0 / 0`.

use crate::shape::{
    validate_eval_buffers, validate_finite_params, validate_grad_buffers, ShapeError, ShapeKind,
};

const WIDTH_FLOOR: f64 = 1e-6;
const INV_SQRT_2PI: f64 = 0.398_942_280_401_432_7;

fn validate(
    kind: ShapeKind,
    depths: &[f64],
    params: &[f64],
    out: &[f64],
) -> Result<(), ShapeError> {
    kind.parameter_count(params)?;
    validate_finite_params(params)?;
    validate_eval_buffers(depths, out)
}

fn depth_range(depths: &[f64]) -> (f64, f64) {
    depths
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &d| {
            (lo.min(d), hi.max(d))
        })
}

fn clamp_to_range(x: f64, lo: f64, hi: f64) -> f64 {
    lo.max(hi.min(x))
}

fn dnorm(x: f64, mean: f64, sd: f64) -> f64 {
    let z = (x - mean) / sd;
    INV_SQRT_2PI / sd * libm::exp(-0.5 * z * z)
}

fn plogis(x: f64, location: f64, scale: f64) -> f64 {
    let z = (x - location) / scale;
    if z >= 0.0 {
        1.0 / (1.0 + libm::exp(-z))
    } else {
        let e = libm::exp(z);
        e / (1.0 + e)
    }
}

fn finish(out: &mut [f64], ascending: bool) {
    if !ascending {
        for v in out.iter_mut() {
            *v = 1.0 - *v;
        }
    }
}

/// Constant profile `[level]`, clamped to `[0, 1]` after inversion.
pub fn eval_uniform(
    depths: &[f64],
    params: &[f64],
    ascending: bool,
    out: &mut [f64],
) -> Result<(), ShapeError> {
    validate(ShapeKind::Uniform, depths, params, out)?;
    let level = if ascending {
        params[0]
    } else {
        1.0 - params[0]
    };
    let level = level.clamp(0.0, 1.0);
    out[..depths.len()].fill(level);
    Ok(())
}

/// Linear ramp `[start_depth, end_depth]` clamped to `[0, 1]`.
pub fn eval_gradational(
    depths: &[f64],
    params: &[f64],
    ascending: bool,
    out: &mut [f64],
) -> Result<(), ShapeError> {
    validate(ShapeKind::Gradational, depths, params, out)?;
    let start = params[0];
    let mut range = params[1] - start;
    if libm::fabs(range) < 1e-10 {
        range = 1.0;
    }
    let out = &mut out[..depths.len()];
    for (o, &d) in out.iter_mut().zip(depths) {
        *o = ((d - start) / range).clamp(0.0, 1.0);
    }
    finish(out, ascending);
    Ok(())
}

/// Depth-normalized exponential `[c0, k]`: `c0 * exp(-k d)` min-max scaled.
pub fn eval_exponential(
    depths: &[f64],
    params: &[f64],
    ascending: bool,
    out: &mut [f64],
) -> Result<(), ShapeError> {
    validate(ShapeKind::Exponential, depths, params, out)?;
    let (c0, k) = (params[0], params[1]);
    let out = &mut out[..depths.len()];
    // Shift exponents by their maximum so the largest term is exactly 1.
    let shift = depths.iter().fold(f64::NEG_INFINITY, |m, &d| m.max(-k * d));
    let e_min = depths
        .iter()
        .fold(f64::INFINITY, |m, &d| m.min(libm::exp(-k * d - shift)));
    let span = 1.0 - e_min;
    for (o, &d) in out.iter_mut().zip(depths) {
        *o = if c0 == 0.0 || !(span > 0.0) {
            0.0
        } else {
            let e = libm::exp(-k * d - shift);
            if c0 > 0.0 {
                (e - e_min) / span
            } else {
                (1.0 - e) / span
            }
        };
    }
    finish(out, ascending);
    Ok(())
}

/// Piecewise-quadratic S-curve `[start_depth, end_depth]`
/// (requires `start_depth < end_depth`).
pub fn eval_sigmoid(
    depths: &[f64],
    params: &[f64],
    ascending: bool,
    out: &mut [f64],
) -> Result<(), ShapeError> {
    validate(ShapeKind::Sigmoid, depths, params, out)?;
    let (a, b) = (params[0], params[1]);
    if a >= b {
        return Err(ShapeError::InvalidGeometry);
    }
    let mid = (a + b) / 2.0;
    let w = b - a;
    let out = &mut out[..depths.len()];
    for (o, &d) in out.iter_mut().zip(depths) {
        *o = if d < a {
            0.0
        } else if d > b {
            1.0
        } else if d < mid {
            let t = (d - a) / w;
            2.0 * t * t
        } else {
            let t = (d - b) / w;
            1.0 - 2.0 * t * t
        };
    }
    finish(out, ascending);
    Ok(())
}

/// Alias of [`eval_sigmoid`].
pub fn eval_wetting_front(
    depths: &[f64],
    params: &[f64],
    ascending: bool,
    out: &mut [f64],
) -> Result<(), ShapeError> {
    eval_sigmoid(depths, params, ascending, out)
}

/// Hard (`width <= 1e-6` or omitted) or logistic step
/// `[depth_discontinuity, width?]`; the discontinuity is clamped to the depth range.
pub fn eval_abrupt(
    depths: &[f64],
    params: &[f64],
    ascending: bool,
    out: &mut [f64],
) -> Result<(), ShapeError> {
    validate(ShapeKind::Abrupt, depths, params, out)?;
    let width = params.get(1).copied().unwrap_or(0.0);
    if width < 0.0 {
        return Err(ShapeError::InvalidWidth);
    }
    let (lo, hi) = depth_range(depths);
    let disc = clamp_to_range(params[0], lo, hi);
    let out = &mut out[..depths.len()];
    let hard = width <= WIDTH_FLOOR;
    for (o, &d) in out.iter_mut().zip(depths) {
        *o = if hard {
            if d >= disc {
                1.0
            } else {
                0.0
            }
        } else {
            plogis(d, disc, width)
        };
    }
    finish(out, ascending);
    Ok(())
}

/// Gaussian peak `[depth_max, width]` normalized to a maximum of 1.
pub fn eval_peak(
    depths: &[f64],
    params: &[f64],
    ascending: bool,
    out: &mut [f64],
) -> Result<(), ShapeError> {
    validate(ShapeKind::Peak, depths, params, out)?;
    if params[1] <= 0.0 {
        return Err(ShapeError::InvalidWidth);
    }
    let width = params[1].max(WIDTH_FLOOR);
    let (lo, hi) = depth_range(depths);
    let mu = clamp_to_range(params[0], lo, hi);
    // dnorm(d) / max(dnorm) == exp(-(z^2 - min z^2) / 2); never 0 / 0.
    let z2_min = depths.iter().fold(f64::INFINITY, |m, &d| {
        let z = (d - mu) / width;
        m.min(z * z)
    });
    let out = &mut out[..depths.len()];
    for (o, &d) in out.iter_mut().zip(depths) {
        let z = (d - mu) / width;
        *o = libm::exp(-0.5 * (z * z - z2_min));
    }
    finish(out, ascending);
    Ok(())
}

/// Valley-and-peak `[depth_min, width_min, depth_max, width_max]`:
/// `(1 - dnorm_valley + dnorm_peak) / 2`, divided by its maximum when `> 1e-10`.
pub fn eval_minimax(
    depths: &[f64],
    params: &[f64],
    ascending: bool,
    out: &mut [f64],
) -> Result<(), ShapeError> {
    validate(ShapeKind::Minimax, depths, params, out)?;
    if params[1] <= 0.0 || params[3] <= 0.0 {
        return Err(ShapeError::InvalidWidth);
    }
    let (lo, hi) = depth_range(depths);
    let mu_min = clamp_to_range(params[0], lo, hi);
    let mu_max = clamp_to_range(params[2], lo, hi);
    let w_min = params[1].max(WIDTH_FLOOR);
    let w_max = params[3].max(WIDTH_FLOOR);
    let combined = |d: f64| (1.0 - dnorm(d, mu_min, w_min) + dnorm(d, mu_max, w_max)) / 2.0;
    let max_c = depths
        .iter()
        .fold(f64::NEG_INFINITY, |m, &d| m.max(combined(d)));
    let out = &mut out[..depths.len()];
    for (o, &d) in out.iter_mut().zip(depths) {
        let c = combined(d);
        *o = if max_c > 1e-10 { c / max_c } else { c };
    }
    finish(out, ascending);
    Ok(())
}

// ---------------------------------------------------------------------------
// Analytical gradients. `grad_*(depths, params, ascending, out)` writes
// d value / d param into `out[i * p + j]` (`p = params.len()`, point-major
// row-major) and leaves `out` untouched on error. `!ascending` negates every
// entry. Conventions: clamped centers/levels have zero gradient (clamped means
// strictly outside the range; boundaries use the interior derivative); hard
// abrupt steps and floored widths have zero gradient; extrema ties use the
// first depth; exponential `c0` has zero gradient (sign-only).
// ---------------------------------------------------------------------------

/// Zero the `n * p` Jacobian block, run `row` per point, then apply inversion.
fn fill_rows(
    depths: &[f64],
    p: usize,
    ascending: bool,
    out: &mut [f64],
    mut row: impl FnMut(usize, f64, &mut [f64]),
) {
    let out = &mut out[..depths.len() * p];
    out.fill(0.0);
    for (i, (r, &d)) in out.chunks_exact_mut(p).zip(depths).enumerate() {
        row(i, d, r);
        if !ascending {
            for v in r.iter_mut() {
                *v = 0.0 - *v;
            }
        }
    }
}

fn first_argmax(depths: &[f64], f: impl Fn(f64) -> f64) -> usize {
    let mut best = 0;
    for (i, &d) in depths.iter().enumerate() {
        if f(d) > f(depths[best]) {
            best = i;
        }
    }
    best
}

/// Gradient of [`eval_uniform`]: `[d/dlevel]`.
pub fn grad_uniform(
    depths: &[f64],
    params: &[f64],
    ascending: bool,
    out: &mut [f64],
) -> Result<(), ShapeError> {
    let p = validate_grad_buffers(ShapeKind::Uniform, depths, params, out)?;
    let level = if ascending {
        params[0]
    } else {
        1.0 - params[0]
    };
    let inside = level > 0.0 && level < 1.0;
    // Chain through the inversion: d(1 - level)/dlevel is folded in by the
    // sign flip in `fill_rows`, so the ascending-space derivative is 1.
    fill_rows(depths, p, ascending, out, |_, _, r| {
        r[0] = if inside { 1.0 } else { 0.0 };
    });
    Ok(())
}

/// Gradient of [`eval_gradational`]: `[d/dstart, d/dend]`.
pub fn grad_gradational(
    depths: &[f64],
    params: &[f64],
    ascending: bool,
    out: &mut [f64],
) -> Result<(), ShapeError> {
    let p = validate_grad_buffers(ShapeKind::Gradational, depths, params, out)?;
    let (start, end) = (params[0], params[1]);
    let degenerate = libm::fabs(end - start) < 1e-10;
    let range = if degenerate { 1.0 } else { end - start };
    fill_rows(depths, p, ascending, out, |_, d, r| {
        let t = (d - start) / range;
        if t > 0.0 && t < 1.0 {
            if degenerate {
                r[0] = -1.0;
            } else {
                r[0] = (d - end) / (range * range);
                r[1] = -(d - start) / (range * range);
            }
        }
    });
    Ok(())
}

/// Gradient of [`eval_exponential`]: `[0 (c0, sign-only), d/dk]`.
pub fn grad_exponential(
    depths: &[f64],
    params: &[f64],
    ascending: bool,
    out: &mut [f64],
) -> Result<(), ShapeError> {
    let p = validate_grad_buffers(ShapeKind::Exponential, depths, params, out)?;
    let (c0, k) = (params[0], params[1]);
    // Active extrema of the exponent -k d: first max (shift) and first min.
    let a = first_argmax(depths, |d| -k * d);
    let m = first_argmax(depths, |d| k * d);
    let (da, dm) = (
        depths.first().map(|_| depths[a]),
        depths.first().map(|_| depths[m]),
    );
    let (shift, e_min) = match (da, dm) {
        (Some(da), Some(dm)) => (-k * da, libm::exp(-k * dm + k * da)),
        _ => (0.0, 1.0),
    };
    let span = 1.0 - e_min;
    let active = c0 != 0.0 && span > 0.0;
    let (da, dm) = (da.unwrap_or(0.0), dm.unwrap_or(0.0));
    let d_emin = e_min * (da - dm);
    fill_rows(depths, p, ascending, out, |_, d, r| {
        if active {
            let e = libm::exp(-k * d - shift);
            let de = e * (da - d);
            r[1] = if c0 > 0.0 {
                (de - d_emin) / span + (e - e_min) * d_emin / (span * span)
            } else {
                -de / span + (1.0 - e) * d_emin / (span * span)
            };
        }
    });
    Ok(())
}

/// Gradient of [`eval_sigmoid`]: `[d/dstart, d/dend]`.
pub fn grad_sigmoid(
    depths: &[f64],
    params: &[f64],
    ascending: bool,
    out: &mut [f64],
) -> Result<(), ShapeError> {
    let p = validate_grad_buffers(ShapeKind::Sigmoid, depths, params, out)?;
    let (a, b) = (params[0], params[1]);
    if a >= b {
        return Err(ShapeError::InvalidGeometry);
    }
    let mid = (a + b) / 2.0;
    let w = b - a;
    fill_rows(depths, p, ascending, out, |_, d, r| {
        if d < a || d > b {
            return;
        }
        if d < mid {
            let t = (d - a) / w;
            r[0] = 4.0 * t * (d - b) / (w * w);
            r[1] = -4.0 * t * (d - a) / (w * w);
        } else {
            let t = (d - b) / w;
            r[0] = -4.0 * t * (d - b) / (w * w);
            r[1] = 4.0 * t * (d - a) / (w * w);
        }
    });
    Ok(())
}

/// Alias of [`grad_sigmoid`].
pub fn grad_wetting_front(
    depths: &[f64],
    params: &[f64],
    ascending: bool,
    out: &mut [f64],
) -> Result<(), ShapeError> {
    grad_sigmoid(depths, params, ascending, out)
}

/// Gradient of [`eval_abrupt`]: `[d/ddisc, d/dwidth?]`; zero for a hard step.
pub fn grad_abrupt(
    depths: &[f64],
    params: &[f64],
    ascending: bool,
    out: &mut [f64],
) -> Result<(), ShapeError> {
    let p = validate_grad_buffers(ShapeKind::Abrupt, depths, params, out)?;
    let width = params.get(1).copied().unwrap_or(0.0);
    if width < 0.0 {
        return Err(ShapeError::InvalidWidth);
    }
    let (lo, hi) = depth_range(depths);
    let disc = clamp_to_range(params[0], lo, hi);
    let center_free = params[0] >= lo && params[0] <= hi;
    let hard = width <= WIDTH_FLOOR;
    fill_rows(depths, p, ascending, out, |_, d, r| {
        if hard {
            return;
        }
        let s = plogis(d, disc, width);
        let g = s * (1.0 - s);
        if center_free {
            r[0] = -g / width;
        }
        r[1] = -g * (d - disc) / (width * width);
    });
    Ok(())
}

/// Gradient of [`eval_peak`]: `[d/dmu, d/dwidth]`.
pub fn grad_peak(
    depths: &[f64],
    params: &[f64],
    ascending: bool,
    out: &mut [f64],
) -> Result<(), ShapeError> {
    let p = validate_grad_buffers(ShapeKind::Peak, depths, params, out)?;
    if params[1] <= 0.0 {
        return Err(ShapeError::InvalidWidth);
    }
    let width = params[1].max(WIDTH_FLOOR);
    let w_free = params[1] >= WIDTH_FLOOR;
    let (lo, hi) = depth_range(depths);
    let mu = clamp_to_range(params[0], lo, hi);
    let mu_free = params[0] >= lo && params[0] <= hi;
    // First argmin of z^2 == first argmin of |d - mu|.
    let m = first_argmax(depths, |d| -libm::fabs(d - mu));
    let dm = depths.get(m).copied().unwrap_or(0.0);
    let zm = (dm - mu) / width;
    let z2_min = zm * zm;
    fill_rows(depths, p, ascending, out, |_, d, r| {
        let z = (d - mu) / width;
        let v = libm::exp(-0.5 * (z * z - z2_min));
        if mu_free {
            r[0] = v * -0.5 * (-2.0 * z / width + 2.0 * zm / width);
        }
        if w_free {
            r[1] = v * -0.5 * (-2.0 * z * z / width + 2.0 * z2_min / width);
        }
    });
    Ok(())
}

/// Gradient of [`eval_minimax`]: `[d/dmu_min, d/dw_min, d/dmu_max, d/dw_max]`.
pub fn grad_minimax(
    depths: &[f64],
    params: &[f64],
    ascending: bool,
    out: &mut [f64],
) -> Result<(), ShapeError> {
    let p = validate_grad_buffers(ShapeKind::Minimax, depths, params, out)?;
    if params[1] <= 0.0 || params[3] <= 0.0 {
        return Err(ShapeError::InvalidWidth);
    }
    let (lo, hi) = depth_range(depths);
    let free = |x: f64| x >= lo && x <= hi;
    let (m1, m2) = (
        clamp_to_range(params[0], lo, hi),
        clamp_to_range(params[2], lo, hi),
    );
    let (w1, w2) = (params[1].max(WIDTH_FLOOR), params[3].max(WIDTH_FLOOR));
    let mask = [
        free(params[0]),
        params[1] >= WIDTH_FLOOR,
        free(params[2]),
        params[3] >= WIDTH_FLOOR,
    ];
    let combined = |d: f64| (1.0 - dnorm(d, m1, w1) + dnorm(d, m2, w2)) / 2.0;
    // Partials of c(d) w.r.t. [m1, w1, m2, w2].
    let partials = |d: f64| {
        let (z1, z2) = ((d - m1) / w1, (d - m2) / w2);
        let (n1, n2) = (dnorm(d, m1, w1), dnorm(d, m2, w2));
        [
            -0.5 * n1 * z1 / w1,
            -0.5 * n1 * (z1 * z1 - 1.0) / w1,
            0.5 * n2 * z2 / w2,
            0.5 * n2 * (z2 * z2 - 1.0) / w2,
        ]
    };
    let a = first_argmax(depths, combined);
    let max_c = depths.get(a).map_or(0.0, |&d| combined(d));
    let (norm, da) = if max_c > 1e-10 {
        (true, partials(depths[a]))
    } else {
        (false, [0.0; 4])
    };
    fill_rows(depths, p, ascending, out, |_, d, r| {
        let c = combined(d);
        let dc = partials(d);
        for j in 0..4 {
            if mask[j] {
                r[j] = if norm {
                    dc[j] / max_c - c * da[j] / (max_c * max_c)
                } else {
                    dc[j]
                };
            }
        }
    });
    Ok(())
}
