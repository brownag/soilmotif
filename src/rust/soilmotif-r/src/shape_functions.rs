//! Shape function implementations
//!
//! Each shape function maps a depth vector to normalized `[0, 1]` values.
//! The math lives in `soilmotif_core::shape`; this module keeps the legacy
//! `Vec`-returning, string-dispatched API used by the optimizer, batch and
//! uncertainty code, allocating output and scratch locally per call.
//!
//! Legacy compatibility shims: uniform stays unclamped (level and gradient 1),
//! extra trailing parameters are ignored, abrupt
//! widths below `1e-6` are hard steps and larger widths are floored at `0.1`,
//! and peak/minimax widths are floored at `1e-6` instead of erroring.

use soilmotif_core::shape::{
    eval_shape as core_eval_shape, shape_depth_deriv, shape_eval_scratch_len, shape_param_gradient,
    ShapeKind,
};

fn kind_of(shape_type: &str) -> Option<ShapeKind> {
    Some(match shape_type {
        "uniform" => ShapeKind::Uniform,
        "gradational" => ShapeKind::Gradational,
        "exponential" => ShapeKind::Exponential,
        "wetting_front" => ShapeKind::WettingFront,
        "abrupt" => ShapeKind::Abrupt,
        "peak" => ShapeKind::Peak,
        "minimax" => ShapeKind::Minimax,
        "monotone_cubic_spline" => ShapeKind::MonotoneCubicSpline,
        "restricted_cubic_spline" => ShapeKind::RestrictedCubicSpline,
        _ => return None,
    })
}

/// Parameters as the core expects them: legacy extras dropped, legacy width
/// handling applied. Splines pass through unchanged.
fn legacy_params(kind: ShapeKind, params: &[f64]) -> Vec<f64> {
    let take = match kind {
        ShapeKind::Uniform => 1,
        ShapeKind::Gradational
        | ShapeKind::Exponential
        | ShapeKind::Sigmoid
        | ShapeKind::WettingFront
        | ShapeKind::Abrupt
        | ShapeKind::Peak => 2,
        ShapeKind::Minimax => 4,
        _ => params.len(),
    };
    let mut p = params[..take.min(params.len())].to_vec();
    match kind {
        ShapeKind::Abrupt if p.len() == 2 => {
            p[1] = if p[1].abs() <= 1e-6 {
                0.0
            } else {
                p[1].max(0.1)
            };
        }
        ShapeKind::Peak => p[1] = p[1].max(1e-6),
        ShapeKind::Minimax => {
            p[1] = p[1].max(1e-6);
            p[3] = p[3].max(1e-6);
        }
        _ => {}
    }
    p
}

/// Legacy spline input checks, with the legacy error strings.
fn check_spline_points(control_points: &[f64]) -> Result<(), String> {
    if control_points.is_empty() {
        return Err("control_points cannot be empty".to_string());
    }
    if control_points.len() % 2 != 0 {
        return Err(format!(
            "control_points length must be even, got {}",
            control_points.len()
        ));
    }
    let n = control_points.len() / 2;
    for i in 1..n {
        let (a, b) = (control_points[2 * (i - 1)], control_points[2 * i]);
        if b <= a {
            return Err(format!(
                "control point depths must be strictly sorted (depth[{}]={} <= depth[{}]={})",
                i - 1,
                a,
                i,
                b
            ));
        }
    }
    Ok(())
}

/// Legacy wetting front, verbatim (piecewise quadratic, no exp/tanh).
// legacy compat: R and the legacy optimizer accept start >= end
fn legacy_wetting_front(x: &[f64], params: &[f64], ascending: bool) -> Vec<f64> {
    let start = params[0];
    let end = params[1];
    let midpoint = (start + end) / 2.0;
    let range = end - start;
    x.iter()
        .map(|&xi| {
            let val = if xi < midpoint {
                let norm = (xi - start) / range;
                let clamped_norm = norm.max(0.0).min(1.0);
                2.0 * clamped_norm * clamped_norm
            } else {
                let norm = (xi - end) / range;
                let clamped_norm = norm.max(-1.0).min(0.0);
                1.0 - 2.0 * clamped_norm * clamped_norm
            };
            let final_val = val.max(0.0).min(1.0);
            if ascending {
                final_val
            } else {
                1.0 - final_val
            }
        })
        .collect()
}

fn is_reversed_wetting_front(kind: ShapeKind, p: &[f64]) -> bool {
    kind == ShapeKind::WettingFront && p[0] >= p[1]
}

fn run_eval(
    kind: ShapeKind,
    x: &[f64],
    params: &[f64],
    ascending: bool,
) -> Result<Vec<f64>, String> {
    // Legacy uniform ignored `ascending`.
    let ascending = ascending || kind == ShapeKind::Uniform;
    let p = legacy_params(kind, params);
    if kind == ShapeKind::Uniform {
        // Legacy level is unclamped; core clamps to [0, 1], which makes the
        // optimizer cost flat outside that range (simulated annealing drifts).
        return Ok(vec![p[0]; x.len()]);
    }
    // legacy compat: R and the legacy optimizer accept start >= end
    if is_reversed_wetting_front(kind, &p) {
        return Ok(legacy_wetting_front(x, &p, ascending));
    }
    let mut out = vec![0.0; x.len()];
    let mut scratch = vec![0.0; shape_eval_scratch_len(kind, p.len())];
    core_eval_shape(kind, x, &p, ascending, &mut out, &mut scratch)
        .map_err(|e| format!("{:?}", e))?;
    Ok(out)
}

fn run_gradient(
    kind: ShapeKind,
    x: &[f64],
    params: &[f64],
    ascending: bool,
) -> Result<Vec<Vec<f64>>, String> {
    // Legacy uniform ignored `ascending`.
    let ascending = ascending || kind == ShapeKind::Uniform;
    let p = legacy_params(kind, params);
    if kind == ShapeKind::Uniform {
        return Ok(vec![vec![1.0]; x.len()]);
    }
    // legacy compat: R and the legacy optimizer accept start >= end
    if is_reversed_wetting_front(kind, &p) {
        // Forward finite differences, as legacy did.
        let eps = 1e-6;
        let f0 = legacy_wetting_front(x, &p, ascending);
        let mut g = vec![vec![0.0; p.len()]; x.len()];
        for j in 0..p.len() {
            let mut q = p.clone();
            q[j] += eps;
            let f1 = legacy_wetting_front(x, &q, ascending);
            for i in 0..x.len() {
                g[i][j] = (f1[i] - f0[i]) / eps;
            }
        }
        return Ok(g);
    }
    if matches!(
        kind,
        ShapeKind::MonotoneCubicSpline | ShapeKind::RestrictedCubicSpline
    ) {
        // Legacy semantics: d value / d depth, one column.
        let mut out = vec![0.0; x.len()];
        let mut scratch = vec![0.0; shape_eval_scratch_len(kind, p.len())];
        shape_depth_deriv(kind, x, &p, &mut out, &mut scratch).map_err(|e| format!("{:?}", e))?;
        return Ok(out.into_iter().map(|d| vec![d]).collect());
    }
    let cols = p.len();
    let mut out = vec![0.0; x.len() * cols];
    let mut scratch = vec![0.0; soilmotif_core::shape::shape_grad_scratch_len(kind, cols)];
    shape_param_gradient(kind, x, &p, ascending, &mut out, &mut scratch)
        .map_err(|e| format!("{:?}", e))?;
    Ok(out
        .chunks(cols.max(1))
        .take(x.len())
        .map(<[f64]>::to_vec)
        .collect())
}

fn eval_or_panic(kind: ShapeKind, x: &[f64], params: &[f64], ascending: bool) -> Vec<f64> {
    run_eval(kind, x, params, ascending).unwrap_or_else(|e| panic!("{}", e))
}

/// Uniform shape: constant `params[0]` (level in `[0, 1]`) at every depth.
pub fn uniform(x: &[f64], params: &[f64]) -> Vec<f64> {
    assert!(!params.is_empty(), "uniform requires at least 1 parameter");
    eval_or_panic(ShapeKind::Uniform, x, params, true)
}

/// Gradational shape: linear ramp over `[start_depth, end_depth]`.
pub fn gradational(x: &[f64], params: &[f64], ascending: bool) -> Vec<f64> {
    assert!(params.len() >= 2, "gradational requires 2 parameters");
    eval_or_panic(ShapeKind::Gradational, x, params, ascending)
}

/// Exponential shape `[C0, k]`, min-max normalized.
pub fn exponential(x: &[f64], params: &[f64], ascending: bool) -> Vec<f64> {
    assert!(params.len() >= 2, "exponential requires 2 parameters");
    eval_or_panic(ShapeKind::Exponential, x, params, ascending)
}

/// Wetting front shape `[start_depth, end_depth]`: piecewise-quadratic S-curve.
pub fn wetting_front(x: &[f64], params: &[f64], ascending: bool) -> Vec<f64> {
    assert!(params.len() >= 2, "wetting_front requires 2 parameters");
    eval_or_panic(ShapeKind::WettingFront, x, params, ascending)
}

/// Abrupt shape `[depth_transition, width?]`: hard step or logistic transition.
pub fn abrupt(x: &[f64], params: &[f64], ascending: bool) -> Vec<f64> {
    assert!(!params.is_empty(), "abrupt requires at least 1 parameter");
    eval_or_panic(ShapeKind::Abrupt, x, params, ascending)
}

/// Peak shape `[depth_max, width]`: normalized Gaussian bump.
pub fn peak(x: &[f64], params: &[f64], ascending: bool) -> Vec<f64> {
    assert!(params.len() >= 2, "peak requires 2 parameters");
    eval_or_panic(ShapeKind::Peak, x, params, ascending)
}

/// MiniMax shape `[depth_min, width_min, depth_max, width_max]`.
pub fn minimax(x: &[f64], params: &[f64], ascending: bool) -> Vec<f64> {
    assert!(params.len() >= 4, "minimax requires 4 parameters");
    eval_or_panic(ShapeKind::Minimax, x, params, ascending)
}

/// Monotone cubic spline (Fritsch-Carlson) through flattened
/// `[depth1, val1, depth2, val2, ...]` control points.
pub fn monotone_cubic_spline(x: &[f64], control_points: &[f64]) -> Result<Vec<f64>, String> {
    check_spline_points(control_points)?;
    run_eval(ShapeKind::MonotoneCubicSpline, x, control_points, true)
}

/// Restricted (natural) cubic spline with linear extrapolation through
/// flattened `[depth1, val1, depth2, val2, ...]` control points.
pub fn restricted_cubic_spline(x: &[f64], control_points: &[f64]) -> Result<Vec<f64>, String> {
    check_spline_points(control_points)?;
    run_eval(ShapeKind::RestrictedCubicSpline, x, control_points, true)
}

/// Depth derivative of the monotone cubic spline (n x 1).
pub fn monotone_cubic_spline_gradient(
    x: &[f64],
    control_points: &[f64],
) -> Result<Vec<Vec<f64>>, String> {
    run_gradient(ShapeKind::MonotoneCubicSpline, x, control_points, true)
}

/// Depth derivative of the restricted cubic spline (n x 1).
pub fn restricted_cubic_spline_gradient(
    x: &[f64],
    control_points: &[f64],
) -> Result<Vec<Vec<f64>>, String> {
    run_gradient(ShapeKind::RestrictedCubicSpline, x, control_points, true)
}

/// Gradient of the uniform shape: constant 1 in a single column.
pub fn uniform_gradient(x: &[f64], params: &[f64]) -> Vec<Vec<f64>> {
    run_gradient(ShapeKind::Uniform, x, params, true).unwrap_or_else(|e| panic!("{}", e))
}

/// Parameter gradient of the gradational shape (n x 2).
pub fn gradational_gradient(x: &[f64], params: &[f64], ascending: bool) -> Vec<Vec<f64>> {
    run_gradient(ShapeKind::Gradational, x, params, ascending).unwrap_or_else(|e| panic!("{}", e))
}

/// Parameter gradient of the wetting front shape (n x 2).
pub fn wetting_front_gradient(x: &[f64], params: &[f64], ascending: bool) -> Vec<Vec<f64>> {
    run_gradient(ShapeKind::WettingFront, x, params, ascending).unwrap_or_else(|e| panic!("{}", e))
}

/// Dispatch to shape gradient by name.
///
/// Returns `[depth][column]`. For curve families the columns are the
/// parameter partials (analytic, from `soilmotif_core`). For the spline kinds
/// (`monotone_cubic_spline`, `restricted_cubic_spline`) the result is the
/// depth derivative d value / d depth with a single column (n x 1), NOT a
/// parameter Jacobian; this preserves the legacy API.
pub fn eval_shape_gradient(
    shape_type: &str,
    x: &[f64],
    params: &[f64],
    ascending: bool,
) -> Result<Vec<Vec<f64>>, String> {
    let kind = kind_of(shape_type).ok_or_else(|| format!("Unknown shape type: {}", shape_type))?;
    if matches!(
        kind,
        ShapeKind::MonotoneCubicSpline | ShapeKind::RestrictedCubicSpline
    ) {
        check_spline_points(params)?;
    }
    run_gradient(kind, x, params, ascending)
}

/// Dispatch to shape function by name ("uniform", "gradational",
/// "exponential", "wetting_front", "abrupt", "peak", "minimax",
/// "monotone_cubic_spline", "restricted_cubic_spline").
///
/// Returns `[0, 1]` values (splines are unclamped) or a legacy error string.
pub fn eval_shape(
    shape_type: &str,
    x: &[f64],
    params: &[f64],
    ascending: bool,
) -> Result<Vec<f64>, String> {
    let kind = kind_of(shape_type).ok_or_else(|| format!("Unknown shape type: {}", shape_type))?;
    let need = |n: usize, msg: &str| {
        if params.len() < n {
            Err(msg.to_string())
        } else {
            Ok(())
        }
    };
    match kind {
        ShapeKind::Uniform => need(1, "uniform requires 1 parameter")?,
        ShapeKind::Gradational => need(2, "gradational requires 2 parameters")?,
        ShapeKind::Exponential => need(2, "exponential requires 2 parameters")?,
        ShapeKind::WettingFront => need(2, "wetting_front requires 2 parameters")?,
        ShapeKind::Abrupt => need(1, "abrupt requires at least 1 parameter")?,
        ShapeKind::Peak => need(2, "peak requires 2 parameters")?,
        ShapeKind::Minimax => need(4, "minimax requires 4 parameters")?,
        _ => {
            if params.len() < 4 || params.len() % 2 != 0 {
                return Err(format!("{} requires even-length parameter vector (at least 4 for 2 control points), got {}", shape_type, params.len()));
            }
            check_spline_points(params)?;
        }
    }
    run_eval(kind, x, params, ascending)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_uniform() {
        let x = vec![1.0, 50.0, 100.0, 200.0];
        let params = vec![0.5];
        let result = uniform(&x, &params);
        assert_eq!(result.len(), 4);
        assert!(result.iter().all(|&v| (v - 0.5).abs() < 1e-10));
    }

    #[test]
    fn test_gradational_ascending() {
        let x = vec![1.0, 100.0, 200.0];
        let params = vec![50.0, 150.0];
        let result = gradational(&x, &params, true);
        assert_eq!(result.len(), 3);
        assert!(result[0] < result[1]);
        assert!(result[1] < result[2]);
    }

    #[test]
    fn test_gradational_descending() {
        let x = vec![1.0, 100.0, 200.0];
        let params = vec![50.0, 150.0];
        let result = gradational(&x, &params, false);
        assert_eq!(result.len(), 3);
        assert!(result[0] > result[1]);
        assert!(result[1] > result[2]);
    }

    #[test]
    fn test_wetting_front_sigmoid() {
        let x = vec![1.0, 100.0, 200.0];
        let params = vec![50.0, 150.0];
        let result = wetting_front(&x, &params, true);
        assert_eq!(result.len(), 3);
        assert!(result[0] < result[1]); // increases through transition
        assert!(result[1] < result[2]);
    }

    #[test]
    fn test_abrupt_hard_step() {
        let x = vec![1.0, 50.0, 100.0];
        let params = vec![75.0, 0.0]; // width = 0 -> hard step
        let result = abrupt(&x, &params, true);
        assert_eq!(result[0], 0.0);
        assert_eq!(result[2], 1.0);
    }

    #[test]
    fn test_peak_bell_curve() {
        let x = vec![1.0, 100.0, 200.0];
        let params = vec![100.0, 30.0];
        let result = peak(&x, &params, true);
        assert_eq!(result.len(), 3);
        assert!(result[1] > result[0]); // peak at x_peak
        assert!(result[1] > result[2]);
    }

    #[test]
    fn test_minimax_two_peaks() {
        let x = vec![1.0, 50.0, 100.0, 150.0, 200.0];
        let params = vec![40.0, 15.0, 160.0, 15.0];
        let result = minimax(&x, &params, true);
        assert_eq!(result.len(), 5);
        // Result should be bimodal
        assert!(result.iter().all(|&v| v >= 0.0 && v <= 1.0));
    }

    #[test]
    fn test_eval_shape_dispatch_uniform() {
        let x = vec![1.0, 100.0, 200.0];
        let params = vec![0.5];
        let result = eval_shape("uniform", &x, &params, true);
        assert!(result.is_ok());
        let values = result.unwrap();
        assert!(values.iter().all(|&v| (v - 0.5).abs() < 1e-10));
    }

    #[test]
    fn test_eval_shape_unknown() {
        let x = vec![1.0, 2.0, 3.0];
        let params = vec![];
        let result = eval_shape("unknown_shape", &x, &params, true);
        assert!(result.is_err());
    }

    #[test]
    fn test_exponential() {
        let x = vec![1.0, 50.0, 100.0];
        let params = vec![1.0, 0.05];
        let result = exponential(&x, &params, true);
        assert_eq!(result.len(), 3);
        // Exponential decay should be descending initially then level off
        assert!(result.iter().all(|&v| v >= 0.0 && v <= 1.0));
    }

    #[test]
    fn test_uniform_gradient() {
        let x = vec![1.0, 50.0, 100.0];
        let params = vec![0.5];
        let grad = uniform_gradient(&x, &params);
        assert_eq!(grad.len(), 3);
        assert!(grad
            .iter()
            .all(|g| g.len() == 1 && (g[0] - 1.0).abs() < 1e-10));
    }

    #[test]
    fn test_gradational_gradient() {
        let x = vec![50.0, 100.0, 150.0];
        let params = vec![50.0, 150.0];
        let grad = gradational_gradient(&x, &params, true);
        assert_eq!(grad.len(), 3);
        // Each gradient should have 2 components (df/dstart, df/dend)
        assert!(grad.iter().all(|g| g.len() == 2));
        // Gradients should be finite
        assert!(grad.iter().all(|g| g.iter().all(|&gi| gi.is_finite())));
    }

    #[test]
    fn test_eval_shape_gradient() {
        let x = vec![1.0, 50.0, 100.0];
        let params = vec![0.5];
        let result = eval_shape_gradient("uniform", &x, &params, true);
        assert!(result.is_ok());
        let grad = result.unwrap();
        assert_eq!(grad.len(), 3);
    }

    #[test]
    fn test_finite_difference_gradient() {
        // Test that finite differences work for complex shapes
        let x = vec![50.0, 100.0, 150.0];
        let params = vec![100.0, 30.0];
        let result = eval_shape_gradient("peak", &x, &params, true);
        assert!(result.is_ok());
        let grad = result.unwrap();
        assert_eq!(grad.len(), 3);
        assert!(grad.iter().all(|g| g.len() == 2));
        // Gradients should be finite
        assert!(grad.iter().all(|g| g.iter().all(|&gi| gi.is_finite())));
    }
}
