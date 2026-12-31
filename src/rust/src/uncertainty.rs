use crate::optimizer::{create_objective, fit_shape, n_fitted, refit_shape, Levels, OptimResult};
use rand::prelude::*;
use rand_pcg::Pcg64;
use rayon::prelude::*;

// ============================================================================
// Uncertainty Quantification Structures
// ============================================================================

/// Result from uncertainty quantification computation
#[derive(Debug, Clone)]
pub struct UncertaintyResult {
    pub std_errors: Vec<f64>, // Parameter standard errors, NaN if not estimated
    pub level_errors: Vec<f64>, // Standard errors of the lower and upper level
    pub cov_matrix: Vec<Vec<f64>>, // Covariance of the parameters
    pub correlations: Vec<Vec<f64>>, // Correlations of the parameters
}

impl UncertaintyResult {
    /// From the covariance of the parameters followed by the two levels
    pub fn new(covariance: Vec<Vec<f64>>, n_params: usize) -> Self {
        let errors: Vec<f64> = (0..covariance.len())
            .map(|i| covariance[i][i].sqrt())
            .collect();
        let cov_matrix: Vec<Vec<f64>> = covariance[..n_params]
            .iter()
            .map(|row| row[..n_params].to_vec())
            .collect();
        UncertaintyResult {
            correlations: compute_correlations(&cov_matrix, &errors[..n_params]),
            std_errors: errors[..n_params].to_vec(),
            level_errors: errors[n_params..].to_vec(),
            cov_matrix,
        }
    }
}

// ============================================================================
// Uncertainty Computation Functions
// ============================================================================

/// Parameter covariance `scale * curvature^-1`
///
/// Fails if the matrix is singular or a variance is negative (not a minimum).
pub fn covariance_from_curvature(
    curvature: &[Vec<f64>],
    scale: f64,
) -> Result<Vec<Vec<f64>>, String> {
    let n_params = curvature.len();

    if n_params == 0 {
        return Err("Empty curvature matrix".to_string());
    }
    for row in curvature {
        if row.len() != n_params {
            return Err("Curvature matrix is not square".to_string());
        }
    }

    let mut covariance = invert_matrix(curvature)?;
    for v in covariance.iter_mut().flatten() {
        *v *= scale;
    }
    if (0..n_params).any(|i| covariance[i][i] < 0.0) {
        return Err("Curvature matrix is not positive definite".to_string());
    }

    Ok(covariance)
}

/// Invert a matrix using Gaussian elimination with partial pivoting
/// Returns the inverted matrix or error if singular
fn invert_matrix(matrix: &[Vec<f64>]) -> Result<Vec<Vec<f64>>, String> {
    let n = matrix.len();

    let largest = matrix.iter().flatten().fold(0.0_f64, |m, v| m.max(v.abs()));

    // Create augmented matrix [A | I]
    let mut augmented = vec![vec![0.0; 2 * n]; n];

    for i in 0..n {
        for j in 0..n {
            augmented[i][j] = matrix[i][j];
        }
        augmented[i][n + i] = 1.0;
    }

    // Forward elimination with partial pivoting
    for col in 0..n {
        // Find pivot
        let mut max_row = col;
        let mut max_val = augmented[col][col].abs();

        for row in (col + 1)..n {
            let val = augmented[row][col].abs();
            if val > max_val {
                max_val = val;
                max_row = row;
            }
        }

        // Check for singular matrix
        if !(max_val > 1e-12 * largest) {
            return Err(format!(
                "Matrix is singular or ill-conditioned (pivot at ({},{}) is {})",
                col, col, max_val
            ));
        }

        // Swap rows
        augmented.swap(col, max_row);

        // Eliminate column
        let pivot = augmented[col][col];
        for j in 0..(2 * n) {
            augmented[col][j] /= pivot;
        }

        for row in 0..n {
            if row != col {
                let factor = augmented[row][col];
                for j in 0..(2 * n) {
                    augmented[row][j] -= factor * augmented[col][j];
                }
            }
        }
    }

    // Extract inverse from right side of augmented matrix
    let mut inverse = vec![vec![0.0; n]; n];
    for i in 0..n {
        for j in 0..n {
            inverse[i][j] = augmented[i][n + j];
        }
    }

    Ok(inverse)
}

/// Compute parameter correlations from covariance matrix and standard errors
fn compute_correlations(cov_matrix: &[Vec<f64>], std_errors: &[f64]) -> Vec<Vec<f64>> {
    let n = std_errors.len();
    let mut correlations = vec![vec![0.0; n]; n];

    for i in 0..n {
        for j in 0..n {
            if std_errors[i] > 0.0 && std_errors[j] > 0.0 {
                correlations[i][j] = cov_matrix[i][j] / (std_errors[i] * std_errors[j]);
            } else {
                correlations[i][j] = 0.0;
            }
        }
    }

    correlations
}

/// How the residuals of the fit are resampled
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Resampling {
    /// Independently
    Parametric,
    /// Innovations of an AR(1) model; `fallback` to `Parametric` if it fails
    Sieve { fallback: bool },
    /// Contiguous blocks of `size` residuals, by default `ceil(sqrt(n))`
    Block { size: Option<usize> },
}

#[derive(Debug, Clone)]
pub struct BootstrapEngineResult {
    pub fit: Option<OptimResult>, // fit to the original data
    pub samples: Vec<BootstrapSample>,
    pub failed_indices: Vec<i32>, // 0-based
    pub message: String,
    pub ar1_coef: f64,   // NAN unless an AR(1) model was used
    pub ar1_sigma2: f64, // NAN unless an AR(1) model was used
}

#[derive(Debug, Clone, PartialEq)]
pub struct BootstrapSample {
    pub params: Vec<f64>,
    pub levels: Levels,
    pub rmse: f64,
    pub r2: f64,
    pub aic: f64,
}

#[derive(Debug, Clone)]
struct AR1Model {
    phi: f64,    // AR(1) coefficient
    sigma2: f64, // Variance of innovations
}

/// Fit AR(1) model to residuals using Yule-Walker equations
/// Returns None if AR fitting fails, Some(AR1Model) if successful
fn fit_ar1_model(residuals: &[f64]) -> Option<AR1Model> {
    if residuals.len() < 3 {
        return None;
    }

    let n = residuals.len() as f64;
    let mean = residuals.iter().sum::<f64>() / n;

    // Compute centered residuals
    let centered: Vec<f64> = residuals.iter().map(|r| r - mean).collect();

    // Compute autocovariances
    let gamma0: f64 = centered.iter().map(|r| r * r).sum::<f64>() / n;
    if gamma0 <= 0.0 {
        return None; // No variance
    }

    let gamma1: f64 = centered
        .iter()
        .zip(centered.iter().skip(1))
        .map(|(r1, r2)| r1 * r2)
        .sum::<f64>()
        / n;

    // Yule-Walker estimate for AR(1): phi = gamma1 / gamma0
    let phi = gamma1 / gamma0;

    // Check stationarity condition
    if phi.abs() >= 1.0 || !phi.is_finite() {
        return None;
    }

    // Innovations variance
    let sigma2 = gamma0 * (1.0 - phi * phi);
    if sigma2 <= 0.0 {
        return None;
    }

    Some(AR1Model { phi, sigma2 })
}

/// Residuals of an AR(1) process with resampled innovations
fn resample_ar1(residuals: &[f64], phi: f64, rng: &mut impl Rng) -> Vec<f64> {
    let innovations: Vec<f64> = residuals.windows(2).map(|w| w[1] - phi * w[0]).collect();
    // let the process forget its start at zero
    let burn_in = 100;
    let mut value = 0.0;
    let mut out = Vec::with_capacity(residuals.len() + burn_in);
    for _ in 0..residuals.len() + burn_in {
        value = phi * value + innovations.choose(rng).unwrap_or(&0.0);
        out.push(value);
    }
    out.split_off(burn_in)
}

/// Contiguous blocks of residuals, drawn with replacement
fn resample_blocks(residuals: &[f64], block_size: usize, rng: &mut impl Rng) -> Vec<f64> {
    let blocks: Vec<&[f64]> = residuals.chunks(block_size).collect();
    let mut out = Vec::with_capacity(residuals.len() + block_size);
    while out.len() < residuals.len() {
        out.extend_from_slice(blocks[rng.random_range(0..blocks.len())]);
    }
    out.truncate(residuals.len());
    out
}

/// Refit the curve plus resampled residuals `n_bootstrap` times
///
/// Residuals are centered and scaled by `sqrt(n / (n - p))`, so that the
/// samples vary around the fit as much as the data do. A refit that does not
/// converge counts as failed.
#[allow(clippy::too_many_arguments)]
pub fn bootstrap(
    observed: &[f64],
    depths: &[f64],
    initial_params: &[f64],
    shape_family: &str,
    ascending: bool,
    objective: &str,
    resampling: Resampling,
    n_bootstrap: usize,
    seed: Option<u64>,
    parallel: bool,
) -> Result<BootstrapEngineResult, String> {
    let objective = create_objective(objective)?;
    let mut result = BootstrapEngineResult {
        fit: None,
        samples: Vec::new(),
        failed_indices: Vec::new(),
        message: String::new(),
        ar1_coef: f64::NAN,
        ar1_sigma2: f64::NAN,
    };

    let fit = match fit_shape(
        observed,
        depths,
        initial_params,
        shape_family,
        ascending,
        objective.clone(),
    ) {
        Ok(fit) => fit,
        Err(e) => {
            result.message = format!("Initial optimization failed: {}", e);
            return Ok(result);
        }
    };
    result.fit = Some(fit.clone());
    if !fit.converged {
        result.message = if fit.levels.0 == fit.levels.1 {
            format!(
                "The fit is flat: the data do not follow the shape with ascending = {ascending}"
            )
        } else {
            "The fit to the original data did not converge".to_string()
        };
        return Ok(result);
    }

    let n = observed.len();
    let n_estimated = n_fitted(shape_family, fit.params.len());
    let raw: Vec<f64> = observed
        .iter()
        .zip(&fit.fitted)
        .map(|(o, f)| o - f)
        .collect();
    let mean = raw.iter().sum::<f64>() / n as f64;

    let mut resampling = resampling;
    if let Resampling::Sieve { fallback } = resampling {
        match fit_ar1_model(&raw) {
            Some(model) => {
                result.ar1_coef = model.phi;
                result.ar1_sigma2 = model.sigma2;
            }
            None if fallback => resampling = Resampling::Parametric,
            None => {
                result.message =
                    "Sieve bootstrap: AR(1) model fitting failed and fallback disabled".to_string();
                return Ok(result);
            }
        }
    }
    let inflate = if n > n_estimated {
        (n as f64 / (n - n_estimated) as f64).sqrt()
    } else {
        1.0
    };
    let residuals: Vec<f64> = raw.iter().map(|r| (r - mean) * inflate).collect();
    let phi = result.ar1_coef;

    let run_iter = |i: usize| -> Option<BootstrapSample> {
        let mut rng =
            Pcg64::seed_from_u64(seed.map_or_else(rand::random, |s| s.wrapping_add(i as u64)));
        let noise = match resampling {
            Resampling::Parametric => (0..n)
                .map(|_| *residuals.choose(&mut rng).unwrap_or(&0.0))
                .collect(),
            Resampling::Sieve { .. } => resample_ar1(&residuals, phi, &mut rng),
            Resampling::Block { size } => {
                let size = size.unwrap_or_else(|| (n as f64).sqrt().ceil() as usize);
                resample_blocks(&residuals, size.max(1), &mut rng)
            }
        };
        let synthetic: Vec<f64> = fit.fitted.iter().zip(noise).map(|(f, r)| f + r).collect();
        let refit = refit_shape(
            &synthetic,
            depths,
            &fit,
            shape_family,
            ascending,
            objective.clone(),
        )
        .ok()
        .filter(|r| r.converged)?;
        let rmse = crate::objective::rmse(&synthetic, &refit.fitted);
        Some(BootstrapSample {
            rmse,
            r2: crate::objective::r_squared(&synthetic, &refit.fitted),
            aic: compute_aic(rmse, n, n_estimated),
            params: refit.params,
            levels: refit.levels,
        })
    };
    let refits: Vec<Option<BootstrapSample>> = if parallel {
        (0..n_bootstrap).into_par_iter().map(run_iter).collect()
    } else {
        (0..n_bootstrap).map(run_iter).collect()
    };
    for (i, sample) in refits.into_iter().enumerate() {
        match sample {
            Some(s) => result.samples.push(s),
            None => result.failed_indices.push(i as i32),
        }
    }
    let (name, detail) = match resampling {
        Resampling::Parametric => ("Parametric", String::new()),
        Resampling::Sieve { .. } => (
            "Sieve",
            format!(
                " (AR1 phi = {:.4}, sigma2 = {:.6})",
                result.ar1_coef, result.ar1_sigma2
            ),
        ),
        Resampling::Block { .. } => ("Block", String::new()),
    };
    result.message = format!(
        "{} bootstrap completed: {} successful, {} failed{}",
        name,
        result.samples.len(),
        result.failed_indices.len(),
        detail
    );
    Ok(result)
}

fn compute_aic(rmse: f64, n_obs: usize, n_params: usize) -> f64 {
    let log_likelihood =
        -0.5 * (n_obs as f64) * (1.0 + (2.0 * std::f64::consts::PI * rmse * rmse).ln());
    2.0 * (n_params as f64) - 2.0 * log_likelihood
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::optimizer::optimize_with_uncertainty;

    fn wetting_front_profile(ascending: bool, with_ripple: bool) -> (Vec<f64>, Vec<f64>) {
        let depths: Vec<f64> = (0..12).map(|i| 5.0 + i as f64 * 8.0).collect();
        let base =
            crate::shape_functions::eval_shape("wetting_front", &depths, &[30.0, 70.0], ascending)
                .unwrap();
        let ripple = [
            0.09, 0.06, -0.05, -0.08, 0.04, 0.07, -0.04, -0.07, 0.03, 0.06, -0.03, -0.05,
        ];
        let observed = base
            .iter()
            .enumerate()
            .map(|(i, &y)| {
                let scaled = 1.0 + 4.0 * y;
                if with_ripple {
                    scaled + ripple[i]
                } else {
                    scaled
                }
            })
            .collect();
        (observed, depths)
    }

    #[test]
    fn covariance_is_the_scaled_inverse() {
        // inv([[4, 1], [1, 4]]) = [[4/15, -1/15], [-1/15, 4/15]]
        let c = covariance_from_curvature(&[vec![4.0, 1.0], vec![1.0, 4.0]], 1.2).unwrap();
        assert!((c[0][0] - 1.2 * 4.0 / 15.0).abs() < 1e-12);
        assert!((c[0][1] + 1.2 / 15.0).abs() < 1e-12);
        let u = UncertaintyResult::new(c, 2);
        assert!((u.correlations[0][1] + 0.25).abs() < 1e-12);
        assert!((u.std_errors[1] - (1.2_f64 * 4.0 / 15.0).sqrt()).abs() < 1e-12);

        for bad in [
            vec![],
            vec![vec![1.0, 0.0], vec![0.0]],
            vec![vec![1.0, 2.0], vec![2.0, 4.0]],
        ] {
            assert!(covariance_from_curvature(&bad, 1.0).is_err());
        }
    }

    #[test]
    fn every_uncertainty_method_gives_finite_errors() {
        let (observed, depths) = wetting_front_profile(false, true);
        for method in ["hessian", "fisher", "jackknife", "none"] {
            let fit = optimize_with_uncertainty(
                &observed,
                &depths,
                &[25.0, 75.0],
                "wetting_front",
                false,
                create_objective("rmse").unwrap(),
                method,
            )
            .unwrap();
            if method == "none" {
                assert!(fit.uncertainty.is_none());
                continue;
            }
            let u = fit.uncertainty.unwrap();
            assert_eq!((u.std_errors.len(), u.level_errors.len()), (2, 2));
            assert!(u.std_errors.iter().chain(&u.level_errors).all(|v| *v > 0.0));
            assert!(u.correlations.iter().flatten().all(|v| v.is_finite()));
        }
    }

    fn run(
        observed: &[f64],
        depths: &[f64],
        ascending: bool,
        resampling: Resampling,
        seed: u64,
        parallel: bool,
    ) -> BootstrapEngineResult {
        bootstrap(
            observed,
            depths,
            &[30.0, 70.0],
            "wetting_front",
            ascending,
            "rmse",
            resampling,
            8,
            Some(seed),
            parallel,
        )
        .unwrap()
    }

    const ALL: [Resampling; 3] = [
        Resampling::Parametric,
        Resampling::Sieve { fallback: false },
        Resampling::Block { size: None },
    ];

    #[test]
    fn a_seed_repeats_in_sequence_and_in_parallel() {
        let (observed, depths) = wetting_front_profile(false, true);
        for method in ALL {
            let a = run(&observed, &depths, false, method, 42, false);
            assert_eq!(a.samples.len(), 8, "{method:?} {}", a.message);
            assert_eq!(
                a.samples,
                run(&observed, &depths, false, method, 42, true).samples
            );
            assert_ne!(
                a.samples,
                run(&observed, &depths, false, method, 99, false).samples
            );
            assert_eq!(
                a.ar1_coef.is_finite(),
                matches!(method, Resampling::Sieve { .. })
            );
        }
    }

    #[test]
    fn the_wrong_direction_gives_no_samples() {
        let (observed, depths) = wetting_front_profile(true, true);
        for method in ALL {
            assert_eq!(
                run(&observed, &depths, true, method, 7, false)
                    .samples
                    .len(),
                8
            );
            let wrong = run(&observed, &depths, false, method, 7, false);
            assert!(wrong.samples.is_empty());
            assert!(wrong.message.contains("ascending = false"));
        }
    }

    #[test]
    fn a_sieve_without_residuals_falls_back_only_if_allowed() {
        let (_, depths) = wetting_front_profile(false, false);
        let flat = vec![2.5; depths.len()];
        let strict = run(
            &flat,
            &depths,
            false,
            Resampling::Sieve { fallback: false },
            1,
            false,
        );
        assert!(strict.samples.is_empty() && strict.message.contains("fallback disabled"));
        let loose = run(
            &flat,
            &depths,
            false,
            Resampling::Sieve { fallback: true },
            1,
            false,
        );
        assert_eq!(loose.samples.len(), 8);
        assert!(loose.ar1_coef.is_nan());
    }

    #[test]
    fn resampled_ar1_residuals_keep_their_variance_at_the_surface() {
        let mut rng = Pcg64::seed_from_u64(3);
        let mut r = vec![0.0; 400];
        for i in 1..r.len() {
            r[i] = 0.9 * r[i - 1] + if (i * 7919) % 13 < 6 { 1.0 } else { -6.0 / 7.0 };
        }
        let var = |v: &[f64]| v.iter().map(|a| a * a).sum::<f64>() / v.len() as f64;
        let first: Vec<f64> = (0..2000)
            .map(|_| resample_ar1(&r, 0.9, &mut rng)[0])
            .collect();
        let expected = var(&r.windows(2).map(|w| w[1] - 0.9 * w[0]).collect::<Vec<_>>()) / 0.19;
        assert!((var(&first) / expected - 1.0).abs() < 0.15);
    }
}
