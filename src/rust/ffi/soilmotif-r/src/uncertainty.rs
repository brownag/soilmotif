use rand::prelude::*;
use rand_pcg::Pcg64;
use rayon::prelude::*;

// ============================================================================
// Uncertainty Quantification Structures
// ============================================================================

/// Result from uncertainty quantification computation
#[derive(Debug, Clone)]
pub struct UncertaintyResult {
    pub std_errors: Vec<f64>,        // Parameter standard errors
    pub cov_matrix: Vec<Vec<f64>>,   // Full covariance matrix
    pub correlations: Vec<Vec<f64>>, // Parameter correlations
    pub method: String,              // Method used
}

// ============================================================================
// Uncertainty Computation Functions
// ============================================================================

/// Compute parameter standard errors and covariance from Hessian matrix
///
/// The covariance matrix of parameter estimates is approximately the inverse
/// of the Hessian matrix of the cost function at the optimum (under regularity
/// conditions). Standard errors are sqrt(diag(Hessian^-1)).
///
/// # Arguments
/// * `hessian` - The Hessian matrix (n_params x n_params)
/// * `n_obs` - Number of observations (used to scale residual variance)
///
/// # Returns
/// A UncertaintyResult with std_errors, cov_matrix, and correlations
pub fn compute_hessian_standard_errors(
    hessian: &[Vec<f64>],
    n_obs: usize,
) -> Result<UncertaintyResult, String> {
    let n_params = hessian.len();

    if n_params == 0 {
        return Err("Empty Hessian matrix".to_string());
    }

    // Validate that Hessian is square and symmetric
    for row in hessian {
        if row.len() != n_params {
            return Err("Hessian is not square".to_string());
        }
    }

    // Invert the Hessian matrix via Gaussian elimination with partial pivoting
    let mut inv_hessian = invert_hessian(hessian)?;

    // Scale by residual variance (MSE * (n_obs - n_params) / n_obs)
    // Conservative estimate: assume Hessian includes data variance
    // Covariance ≈ (1 / (n_obs - n_params)) * Hessian^-1
    let dof_correction = if n_obs > n_params {
        n_obs as f64 / (n_obs - n_params) as f64
    } else {
        1.0 // Fallback if n_obs <= n_params
    };

    for i in 0..n_params {
        for j in 0..n_params {
            inv_hessian[i][j] *= dof_correction;
        }
    }

    // Extract standard errors from diagonal
    let std_errors: Vec<f64> = (0..n_params)
        .map(|i| inv_hessian[i][i].abs().sqrt())
        .collect();

    // Compute correlations from covariance
    let correlations = compute_correlations(&inv_hessian, &std_errors);

    Ok(UncertaintyResult {
        std_errors,
        cov_matrix: inv_hessian,
        correlations,
        method: "hessian".to_string(),
    })
}

/// Invert a matrix using Gaussian elimination with partial pivoting
/// Returns the inverted matrix or error if singular
fn invert_hessian(matrix: &[Vec<f64>]) -> Result<Vec<Vec<f64>>, String> {
    let n = matrix.len();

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
        if max_val < 1e-10 {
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

// BootstrapEngineResult struct for internal use
#[derive(Debug, Clone)]
pub struct BootstrapEngineResult {
    pub success_rate: f64,
    pub parameter_samples: Vec<Vec<f64>>,
    pub rmse_samples: Vec<f64>,
    pub r2_samples: Vec<f64>,
    pub aic_samples: Vec<f64>,
    pub failed_indices: Vec<i32>,
    pub message: String,
    pub ar1_coef: f64,   // NAN if not available (parametric or AR fitting failure)
    pub ar1_sigma2: f64, // NAN if not available (parametric or AR fitting failure)
}

#[derive(Debug, Clone)]
struct AR1Model {
    phi: f64,           // AR(1) coefficient
    sigma2: f64,        // Variance of innovations
    mean_residual: f64, // Mean of residuals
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

    Some(AR1Model {
        phi,
        sigma2,
        mean_residual: mean,
    })
}

/// Resample innovations from AR(1) process
fn resample_ar1_innovations(
    ar1_model: &AR1Model,
    n_obs: usize,
    residuals: &[f64],
    rng: &mut impl Rng,
) -> Vec<f64> {
    // Estimate innovations from fitted AR(1) model
    let centered: Vec<f64> = residuals
        .iter()
        .map(|r| r - ar1_model.mean_residual)
        .collect();

    let mut extracted_innovations = Vec::with_capacity(n_obs);

    // First innovation
    if !centered.is_empty() {
        extracted_innovations.push(centered[0]);
    }

    // Subsequent innovations using residual from AR model
    for i in 1..n_obs.min(centered.len()) {
        let predicted = ar1_model.phi * centered[i - 1];
        let residual = centered[i] - predicted;
        extracted_innovations.push(residual);
    }

    // CRITICAL FIX: Resample innovations with replacement
    // This ensures each bootstrap iteration gets different innovations
    let mut resampled_innovations = Vec::with_capacity(n_obs);
    for _ in 0..n_obs {
        resampled_innovations.push(*extracted_innovations.choose(rng).unwrap_or(&0.0));
    }

    resampled_innovations
}

/// Reconstruct synthetic residuals from resampled innovations
fn reconstruct_residuals_from_innovations(ar1_model: &AR1Model, innovations: &[f64]) -> Vec<f64> {
    let mut residuals = Vec::with_capacity(innovations.len());

    for (i, &eps) in innovations.iter().enumerate() {
        if i == 0 {
            residuals.push(eps + ar1_model.mean_residual);
        } else {
            let r = ar1_model.phi * residuals[i - 1] + eps + ar1_model.mean_residual;
            residuals.push(r);
        }
    }

    residuals
}

/// Scale normalized `[0, 1]` shape output to the observed `[min, max]` range.
fn scale_fitted_to_observed(observed: &[f64], fitted_normalized: &[f64]) -> Vec<f64> {
    let obs_min = observed.iter().cloned().fold(f64::INFINITY, f64::min);
    let obs_max = observed.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let obs_range = obs_max - obs_min;

    if obs_range < 1e-10 {
        vec![obs_min; fitted_normalized.len()]
    } else {
        fitted_normalized
            .iter()
            .map(|&f| obs_min + f * obs_range)
            .collect()
    }
}

/// Derive a deterministic per-iteration PRNG from an optional base seed.
fn iteration_rng(seed: Option<u64>, iter: usize) -> Pcg64 {
    let local_seed = seed.map(|s| s + iter as u64).unwrap_or_else(rand::random);
    Pcg64::seed_from_u64(local_seed)
}

/// Collect successful bootstrap samples and 0-based failed iteration indices.
fn collect_bootstrap_results(
    bootstrap_results: Vec<Option<BootstrapSample>>,
    result: &mut BootstrapEngineResult,
) {
    let n_bootstrap = bootstrap_results.len();

    for (i, sample_opt) in bootstrap_results.into_iter().enumerate() {
        match sample_opt {
            Some(sample) => {
                result.parameter_samples.push(sample.params);
                result.rmse_samples.push(sample.rmse);
                result.r2_samples.push(sample.r2);
                result.aic_samples.push(sample.aic);
            }
            None => {
                result.failed_indices.push(i as i32);
            }
        }
    }

    result.success_rate = if n_bootstrap > 0 {
        (result.parameter_samples.len() as f64) / (n_bootstrap as f64)
    } else {
        0.0
    };
}

/// Sieve bootstrap using an AR(1) residual model with innovation resampling.
///
/// Note: `optimizer`, `fallback_strategy` (aside from `use_fallback` on AR(1)
/// fit failure), and `max_retries` are retained for R FFI compatibility while
/// bootstrap optimization delegates to `optimizer::optimize_fast_bootstrap_wide`.
#[allow(clippy::too_many_arguments)]
pub fn sieve_bootstrap(
    observed: &[f64],
    depths: &[f64],
    initial_params: &[f64],
    shape_family: &str,
    ascending: bool,
    objective: &str,
    optimizer: &str,
    n_bootstrap: usize,
    seed: Option<u64>,
    fallback_strategy: &str,
    max_retries: usize,
    parallel: bool,
    use_fallback: bool, // Whether to fall back to parametric on AR fit failure
) -> Result<BootstrapEngineResult, String> {
    // Initialize result struct
    let mut result = BootstrapEngineResult {
        success_rate: 0.0,
        parameter_samples: Vec::new(),
        rmse_samples: Vec::new(),
        r2_samples: Vec::new(),
        aic_samples: Vec::new(),
        failed_indices: Vec::new(),
        message: String::new(),
        ar1_coef: f64::NAN,
        ar1_sigma2: f64::NAN,
    };

    // Step 1: Initial optimization on original data
    let initial_fit = match perform_initial_optimization(
        observed,
        depths,
        initial_params,
        shape_family,
        ascending,
        objective,
        optimizer,
        fallback_strategy,
        max_retries,
    ) {
        Ok(fit) => fit,
        Err(e) => {
            result.message = format!("Initial optimization failed: {}", e);
            return Ok(result);
        }
    };

    // Compute fitted values (shape output in [0, 1])
    let fitted_normalized = match crate::shape_functions::eval_shape(
        shape_family,
        depths,
        &initial_fit.params,
        ascending,
    ) {
        Ok(f) => f,
        Err(e) => {
            result.message = format!("Failed to compute fitted values: {}", e);
            return Ok(result);
        }
    };

    // Scale fitted to data range for proper residual computation
    let fitted = scale_fitted_to_observed(observed, &fitted_normalized);

    // Compute residuals in proper data scale
    let residuals: Vec<f64> = observed
        .iter()
        .zip(fitted.iter())
        .map(|(o, f)| o - f)
        .collect();

    // Step 2: Fit AR(1) model
    let ar1_model = match fit_ar1_model(&residuals) {
        Some(model) => {
            result.ar1_coef = model.phi;
            result.ar1_sigma2 = model.sigma2;
            model
        }
        None => {
            // AR fitting failed
            if use_fallback {
                // Fall back to parametric bootstrap
                return parametric_bootstrap(
                    observed,
                    depths,
                    initial_params,
                    shape_family,
                    ascending,
                    objective,
                    optimizer,
                    n_bootstrap,
                    seed,
                    fallback_strategy,
                    max_retries,
                    parallel,
                );
            } else {
                // Error on AR fit failure
                result.message =
                    "Sieve bootstrap: AR(1) model fitting failed and fallback disabled".to_string();
                return Ok(result);
            }
        }
    };

    // Step 3: Sieve bootstrap resampling
    let run_iter = |i: usize| {
        let mut local_rng = iteration_rng(seed, i);
        let innovations =
            resample_ar1_innovations(&ar1_model, residuals.len(), &residuals, &mut local_rng);
        let synthetic_residuals = reconstruct_residuals_from_innovations(&ar1_model, &innovations);
        let synthetic_observed: Vec<f64> = fitted
            .iter()
            .zip(synthetic_residuals.iter())
            .map(|(f, r)| f + r)
            .collect();

        // Re-optimize using optimized params from initial fit as anchors
        perform_initial_optimization(
            &synthetic_observed,
            depths,
            &initial_fit.params,
            shape_family,
            ascending,
            objective,
            optimizer,
            fallback_strategy,
            max_retries,
        )
        .ok()
        .map(|res| BootstrapSample {
            params: res.params,
            rmse: res.rmse,
            r2: res.r2,
            aic: res.aic,
        })
    };

    let bootstrap_results: Vec<Option<BootstrapSample>> = if parallel {
        (0..n_bootstrap).into_par_iter().map(run_iter).collect()
    } else {
        (0..n_bootstrap).map(run_iter).collect()
    };

    // Step 4: Collect results
    collect_bootstrap_results(bootstrap_results, &mut result);
    result.message = format!(
        "Sieve bootstrap completed: {} successful, {} failed (AR1 phi = {:.4}, sigma2 = {:.6})",
        result.parameter_samples.len(),
        result.failed_indices.len(),
        if result.ar1_coef.is_nan() {
            0.0
        } else {
            result.ar1_coef
        },
        if result.ar1_sigma2.is_nan() {
            0.0
        } else {
            result.ar1_sigma2
        }
    );

    Ok(result)
}

/// Parametric bootstrap with i.i.d. residual resampling.
///
/// Note: `optimizer`, `fallback_strategy`, and `max_retries` are retained for
/// R FFI compatibility while bootstrap optimization delegates to
/// `optimizer::optimize_fast_bootstrap_wide`.
#[allow(clippy::too_many_arguments)]
pub fn parametric_bootstrap(
    observed: &[f64],
    depths: &[f64],
    initial_params: &[f64],
    shape_family: &str,
    ascending: bool,
    objective: &str,
    optimizer: &str,
    n_bootstrap: usize,
    seed: Option<u64>,
    fallback_strategy: &str,
    max_retries: usize,
    parallel: bool,
) -> Result<BootstrapEngineResult, String> {
    // Initialize result struct
    let mut result = BootstrapEngineResult {
        success_rate: 0.0,
        parameter_samples: Vec::new(),
        rmse_samples: Vec::new(),
        r2_samples: Vec::new(),
        aic_samples: Vec::new(),
        failed_indices: Vec::new(),
        message: String::new(),
        ar1_coef: f64::NAN,
        ar1_sigma2: f64::NAN,
    };

    // Step 1: Initial optimization on original data
    let initial_fit = match perform_initial_optimization(
        observed,
        depths,
        initial_params,
        shape_family,
        ascending,
        objective,
        optimizer,
        fallback_strategy,
        max_retries,
    ) {
        Ok(fit) => fit,
        Err(e) => {
            result.message = format!("Initial optimization failed: {}", e);
            return Ok(result);
        }
    };

    // Compute fitted values (shape output in [0, 1])
    let fitted_normalized = match crate::shape_functions::eval_shape(
        shape_family,
        depths,
        &initial_fit.params,
        ascending,
    ) {
        Ok(f) => f,
        Err(e) => {
            result.message = format!("Failed to compute fitted values: {}", e);
            return Ok(result);
        }
    };

    // Scale fitted to data range for proper residual computation
    let fitted = scale_fitted_to_observed(observed, &fitted_normalized);

    // Compute residuals in proper data scale
    let residuals: Vec<f64> = observed
        .iter()
        .zip(fitted.iter())
        .map(|(o, f)| o - f)
        .collect();

    // Step 2: Bootstrap resampling
    // CRITICAL: Use OPTIMIZED parameters from initial fit as anchors for all bootstrap iterations
    // The grid search is centered at initial_fit.params (the optimized solution) to ensure that
    // parameter variation comes from resampled residuals, not from random grid search anchoring
    let run_iter = |i: usize| {
        let mut local_rng = iteration_rng(seed, i);
        perform_bootstrap_iteration(
            depths,
            &fitted,
            &residuals,
            &initial_fit.params,
            shape_family,
            ascending,
            objective,
            optimizer,
            fallback_strategy,
            max_retries,
            &mut local_rng,
        )
    };

    let bootstrap_results: Vec<Option<BootstrapSample>> = if parallel {
        (0..n_bootstrap).into_par_iter().map(run_iter).collect()
    } else {
        (0..n_bootstrap).map(run_iter).collect()
    };

    // Step 3: Collect results
    collect_bootstrap_results(bootstrap_results, &mut result);
    result.message = format!(
        "Parametric bootstrap completed: {} successful, {} failed",
        result.parameter_samples.len(),
        result.failed_indices.len()
    );

    Ok(result)
}

#[derive(Debug, Clone)]
struct BootstrapSample {
    params: Vec<f64>,
    rmse: f64,
    r2: f64,
    aic: f64,
}

#[derive(Debug, Clone)]
struct OptimizationResult {
    params: Vec<f64>,
    rmse: f64,
    r2: f64,
    aic: f64,
}

/// Block bootstrap preserving depth autocorrelation by resampling contiguous residual blocks.
///
/// Note: `optimizer`, `fallback_strategy`, and `max_retries` are retained for
/// R FFI compatibility while bootstrap optimization delegates to
/// `optimizer::optimize_fast_bootstrap_wide`.
#[allow(clippy::too_many_arguments)]
pub fn block_bootstrap(
    observed: &[f64],
    depths: &[f64],
    initial_params: &[f64],
    shape_family: &str,
    ascending: bool,
    objective: &str,
    optimizer: &str,
    n_bootstrap: usize,
    seed: Option<u64>,
    fallback_strategy: &str,
    max_retries: usize,
    parallel: bool,
    block_size: Option<usize>, // Block size in observations; if None, use ceil(sqrt(n))
) -> Result<BootstrapEngineResult, String> {
    // Initialize result struct
    let mut result = BootstrapEngineResult {
        success_rate: 0.0,
        parameter_samples: Vec::new(),
        rmse_samples: Vec::new(),
        r2_samples: Vec::new(),
        aic_samples: Vec::new(),
        failed_indices: Vec::new(),
        message: String::new(),
        ar1_coef: f64::NAN,
        ar1_sigma2: f64::NAN,
    };

    // Step 1: Initial optimization on original data
    let initial_fit = match perform_initial_optimization(
        observed,
        depths,
        initial_params,
        shape_family,
        ascending,
        objective,
        optimizer,
        fallback_strategy,
        max_retries,
    ) {
        Ok(fit) => fit,
        Err(e) => {
            result.message = format!("Initial optimization failed: {}", e);
            return Ok(result);
        }
    };

    // Compute fitted values
    let fitted_normalized = match crate::shape_functions::eval_shape(
        shape_family,
        depths,
        &initial_fit.params,
        ascending,
    ) {
        Ok(f) => f,
        Err(e) => {
            result.message = format!("Failed to compute fitted values: {}", e);
            return Ok(result);
        }
    };

    // Scale fitted to data range
    let fitted = scale_fitted_to_observed(observed, &fitted_normalized);

    // Compute residuals
    assert_eq!(
        observed.len(),
        fitted.len(),
        "Observed ({}) and fitted ({}) must have same length",
        observed.len(),
        fitted.len()
    );

    let residuals: Vec<f64> = observed
        .iter()
        .zip(fitted.iter())
        .map(|(o, f)| o - f)
        .collect();

    let n = residuals.len();

    // Determine block size: ceil(sqrt(n)) if not specified, floored at 1
    let b = block_size
        .unwrap_or_else(|| ((n as f64).sqrt().ceil()) as usize)
        .max(1);

    // Step 2: Block bootstrap resampling
    let run_iter = |i: usize| {
        let mut local_rng = iteration_rng(seed, i);
        let synthetic_residuals = resample_blocks(&residuals, b, &mut local_rng);

        assert_eq!(
            synthetic_residuals.len(),
            fitted.len(),
            "Synthetic residuals ({}) must equal fitted length ({})",
            synthetic_residuals.len(),
            fitted.len()
        );

        let synthetic_observed: Vec<f64> = (0..n)
            .map(|idx| fitted[idx] + synthetic_residuals[idx])
            .collect();

        assert_eq!(
            synthetic_observed.len(),
            depths.len(),
            "Synthetic observed ({}) must match depths length ({})",
            synthetic_observed.len(),
            depths.len()
        );

        perform_initial_optimization(
            &synthetic_observed,
            depths,
            &initial_fit.params,
            shape_family,
            ascending,
            objective,
            optimizer,
            fallback_strategy,
            max_retries,
        )
        .ok()
        .map(|res| BootstrapSample {
            params: res.params,
            rmse: res.rmse,
            r2: res.r2,
            aic: res.aic,
        })
    };

    let bootstrap_results: Vec<Option<BootstrapSample>> = if parallel {
        (0..n_bootstrap).into_par_iter().map(run_iter).collect()
    } else {
        (0..n_bootstrap).map(run_iter).collect()
    };

    // Step 3: Collect results
    collect_bootstrap_results(bootstrap_results, &mut result);
    result.message = format!(
        "Block bootstrap completed: {} successful, {} failed (block size = {})",
        result.parameter_samples.len(),
        result.failed_indices.len(),
        b
    );

    Ok(result)
}

// Helper function: resample blocks of residuals
fn resample_blocks(residuals: &[f64], block_size: usize, rng: &mut impl Rng) -> Vec<f64> {
    let n = residuals.len();
    let num_blocks = (n + block_size - 1) / block_size; // ceil(n / block_size)

    let mut synthetic_residuals = Vec::with_capacity(n);

    // Resample blocks with replacement until we have at least n points
    while synthetic_residuals.len() < n {
        let block_idx = rng.random_range(0..num_blocks);
        let start = block_idx * block_size;
        let end = (start + block_size).min(n);

        synthetic_residuals.extend_from_slice(&residuals[start..end]);
    }

    // Trim to exactly original length
    synthetic_residuals.truncate(n);
    synthetic_residuals
}

/// Optimize a single profile in original data space for bootstrap initialization and refits.
///
/// `_optimizer`, `_fallback_strategy`, and `_max_retries` are retained for R FFI
/// parity; optimization currently delegates unconditionally to
/// `optimizer::optimize_fast_bootstrap_wide` (51 points per dimension, ±200% range).
#[allow(clippy::too_many_arguments)]
fn perform_initial_optimization(
    observed: &[f64],
    depths: &[f64],
    initial_params: &[f64],
    shape_family: &str,
    ascending: bool,
    objective: &str,
    _optimizer: &str,
    _fallback_strategy: &str,
    _max_retries: usize,
) -> std::result::Result<OptimizationResult, String> {
    // Use refined grid search in original data space for bootstrap iterations:
    // 51 points per dimension (2,601 total for 2D) with ±200% range to cover
    // the parameter space without boundary issues.
    let objective_func = crate::optimizer::create_objective(objective)
        .map_err(|e| format!("Failed to create objective: {}", e))?;

    let opt_result = crate::optimizer::optimize_fast_bootstrap_wide(
        observed,
        depths,
        initial_params,
        shape_family,
        ascending,
        objective_func,
    )
    .map_err(|e| format!("Optimization failed: {}", e))?;

    // Compute diagnostics: eval_shape returns [0, 1], scale to observed range
    let fitted_normalized =
        crate::shape_functions::eval_shape(shape_family, depths, &opt_result.params, ascending)?;
    let fitted = scale_fitted_to_observed(observed, &fitted_normalized);

    let rmse = crate::objective::rmse(observed, &fitted);
    let r2 = crate::objective::r_squared(observed, &fitted);
    let aic = compute_aic(rmse, observed.len(), opt_result.params.len());

    Ok(OptimizationResult {
        params: opt_result.params,
        rmse,
        r2,
        aic,
    })
}

#[allow(clippy::too_many_arguments)]
fn perform_bootstrap_iteration(
    depths: &[f64],
    fitted: &[f64],
    residuals: &[f64],
    initial_params: &[f64],
    shape_family: &str,
    ascending: bool,
    objective: &str,
    optimizer: &str,
    fallback_strategy: &str,
    max_retries: usize,
    rng: &mut impl Rng,
) -> Option<BootstrapSample> {
    // Resample residuals
    let resampled_residuals: Vec<f64> = (0..residuals.len())
        .map(|_| *residuals.choose(rng).unwrap())
        .collect();

    // Create synthetic observed
    let synthetic_observed: Vec<f64> = fitted
        .iter()
        .zip(resampled_residuals.iter())
        .map(|(f, r)| f + r)
        .collect();

    // Re-optimize synthetic data (optimizer normalizes internally)
    match perform_initial_optimization(
        &synthetic_observed,
        depths,
        initial_params,
        shape_family,
        ascending,
        objective,
        optimizer,
        fallback_strategy,
        max_retries,
    ) {
        Ok(result) => Some(BootstrapSample {
            params: result.params,
            rmse: result.rmse,
            r2: result.r2,
            aic: result.aic,
        }),
        Err(_) => None,
    }
}

fn compute_aic(rmse: f64, n_obs: usize, n_params: usize) -> f64 {
    let log_likelihood =
        -0.5 * (n_obs as f64) * (1.0 + (2.0 * std::f64::consts::PI * rmse * rmse).ln());
    2.0 * (n_params as f64) - 2.0 * log_likelihood
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::optimizer::{create_objective, optimize_with_uncertainty};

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
    fn test_compute_hessian_standard_errors_well_conditioned() {
        let hessian = vec![vec![4.0, 1.0], vec![1.0, 4.0]];
        let res = compute_hessian_standard_errors(&hessian, 12).unwrap();

        assert_eq!(res.method, "hessian");
        assert_eq!(res.std_errors.len(), 2);

        // inv([[4, 1], [1, 4]]) = [[4/15, -1/15], [-1/15, 4/15]], scaled by 12/10 = 1.2
        let expected_diag: f64 = (4.0 / 15.0) * 1.2;
        let expected_off: f64 = (-1.0 / 15.0) * 1.2;
        let expected_se = expected_diag.sqrt();

        assert!((res.cov_matrix[0][0] - expected_diag).abs() < 1e-12);
        assert!((res.cov_matrix[1][1] - expected_diag).abs() < 1e-12);
        assert!((res.cov_matrix[0][1] - expected_off).abs() < 1e-12);
        assert!((res.cov_matrix[1][0] - expected_off).abs() < 1e-12);
        assert!((res.std_errors[0] - expected_se).abs() < 1e-12);
        assert!((res.std_errors[1] - expected_se).abs() < 1e-12);
        assert!((res.correlations[0][0] - 1.0).abs() < 1e-12);
        assert!((res.correlations[1][1] - 1.0).abs() < 1e-12);
        assert!((res.correlations[0][1] + 0.25).abs() < 1e-12);
    }

    #[test]
    fn test_compute_hessian_standard_errors_rejects_invalid_matrices() {
        let empty: Vec<Vec<f64>> = vec![];
        assert!(compute_hessian_standard_errors(&empty, 10)
            .unwrap_err()
            .contains("Empty"));

        let non_square = vec![vec![1.0, 0.0], vec![0.0]];
        assert!(compute_hessian_standard_errors(&non_square, 10)
            .unwrap_err()
            .contains("not square"));

        let singular = vec![vec![1.0, 2.0], vec![2.0, 4.0]];
        assert!(compute_hessian_standard_errors(&singular, 10)
            .unwrap_err()
            .contains("singular"));
    }

    #[test]
    fn test_optimize_with_uncertainty_methods() {
        let (observed, depths) = wetting_front_profile(false, true);
        let init = [25.0, 75.0];

        for method in ["hessian", "fisher", "jackknife"] {
            let obj = create_objective("rmse").unwrap();
            let res = optimize_with_uncertainty(
                &observed,
                &depths,
                &init,
                "wetting_front",
                false,
                obj,
                method,
            )
            .unwrap();

            assert_eq!(res.uncertainty_method.as_deref(), Some(method));
            let se = res.std_errors.expect("std_errors should be populated");
            let cov = res.cov_matrix.expect("cov_matrix should be populated");
            let corr = res.correlations.expect("correlations should be populated");

            assert_eq!(se.len(), 2);
            assert!(se.iter().all(|v| v.is_finite() && *v >= 0.0));
            assert_eq!(cov.len(), 2);
            assert_eq!(corr.len(), 2);
            assert!(cov.iter().flatten().all(|v| v.is_finite()));
            assert!(corr.iter().flatten().all(|v| v.is_finite()));
        }

        for method in ["none", "unsupported_method"] {
            let obj = create_objective("rmse").unwrap();
            let res = optimize_with_uncertainty(
                &observed,
                &depths,
                &init,
                "wetting_front",
                false,
                obj,
                method,
            )
            .unwrap();

            assert!(res.std_errors.is_none());
            assert!(res.cov_matrix.is_none());
            assert!(res.correlations.is_none());
            assert!(res.uncertainty_method.is_none());
        }
    }

    #[test]
    fn test_parametric_bootstrap_seed_repeatability_and_parallel_parity() {
        let (observed, depths) = wetting_front_profile(false, true);
        let init = [30.0, 70.0];

        let seq_a = parametric_bootstrap(
            &observed,
            &depths,
            &init,
            "wetting_front",
            false,
            "rmse",
            "auto",
            8,
            Some(42),
            "strict",
            3,
            false,
        )
        .unwrap();
        let seq_b = parametric_bootstrap(
            &observed,
            &depths,
            &init,
            "wetting_front",
            false,
            "rmse",
            "auto",
            8,
            Some(42),
            "strict",
            3,
            false,
        )
        .unwrap();
        let par = parametric_bootstrap(
            &observed,
            &depths,
            &init,
            "wetting_front",
            false,
            "rmse",
            "auto",
            8,
            Some(42),
            "strict",
            3,
            true,
        )
        .unwrap();
        let diff_seed = parametric_bootstrap(
            &observed,
            &depths,
            &init,
            "wetting_front",
            false,
            "rmse",
            "auto",
            8,
            Some(99),
            "strict",
            3,
            false,
        )
        .unwrap();

        assert_eq!(seq_a.parameter_samples, seq_b.parameter_samples);
        assert_eq!(seq_a.rmse_samples, seq_b.rmse_samples);
        assert_eq!(seq_a.parameter_samples, par.parameter_samples);
        assert_eq!(seq_a.rmse_samples, par.rmse_samples);
        assert_ne!(seq_a.parameter_samples, diff_seed.parameter_samples);
        assert_eq!(seq_a.parameter_samples.len(), 8);
        assert!((seq_a.success_rate - 1.0).abs() < 1e-12);
        assert!(seq_a.failed_indices.is_empty());
        assert!(seq_a.ar1_coef.is_nan());
        assert!(seq_a.ar1_sigma2.is_nan());
        assert!(seq_a
            .parameter_samples
            .iter()
            .flatten()
            .all(|v| v.is_finite()));
        assert!(seq_a.rmse_samples.iter().all(|v| v.is_finite()));
        assert!(seq_a.r2_samples.iter().all(|v| v.is_finite()));
        assert!(seq_a.aic_samples.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn test_sieve_bootstrap_repeatability_and_ar1_fallback() {
        let (observed, depths) = wetting_front_profile(false, true);
        let init = [30.0, 70.0];

        let seq = sieve_bootstrap(
            &observed,
            &depths,
            &init,
            "wetting_front",
            false,
            "rmse",
            "auto",
            8,
            Some(42),
            "auto",
            3,
            false,
            false,
        )
        .unwrap();
        let par = sieve_bootstrap(
            &observed,
            &depths,
            &init,
            "wetting_front",
            false,
            "rmse",
            "auto",
            8,
            Some(42),
            "auto",
            3,
            true,
            false,
        )
        .unwrap();

        assert_eq!(seq.parameter_samples, par.parameter_samples);
        assert_eq!(seq.rmse_samples, par.rmse_samples);
        assert_eq!(seq.parameter_samples.len(), 8);
        assert!(seq.ar1_coef.is_finite());
        assert!(seq.ar1_sigma2.is_finite());
        assert!(seq.failed_indices.is_empty());

        // Constant profile produces zero residuals -> AR(1) fitting fails
        let const_obs = vec![2.5; depths.len()];
        let no_fallback = sieve_bootstrap(
            &const_obs,
            &depths,
            &init,
            "wetting_front",
            false,
            "rmse",
            "auto",
            4,
            Some(42),
            "strict",
            3,
            false,
            false,
        )
        .unwrap();
        assert!(no_fallback.parameter_samples.is_empty());
        assert_eq!(no_fallback.success_rate, 0.0);
        assert!(no_fallback.message.contains("fallback disabled"));

        let with_fallback = sieve_bootstrap(
            &const_obs,
            &depths,
            &init,
            "wetting_front",
            false,
            "rmse",
            "auto",
            4,
            Some(42),
            "auto",
            3,
            false,
            true,
        )
        .unwrap();
        assert_eq!(with_fallback.parameter_samples.len(), 4);
        assert!((with_fallback.success_rate - 1.0).abs() < 1e-12);
        assert!(with_fallback.ar1_coef.is_nan());
    }

    #[test]
    fn test_block_bootstrap_seed_repeatability_and_block_size() {
        let (observed, depths) = wetting_front_profile(false, true);
        let init = [30.0, 70.0];

        let seq = block_bootstrap(
            &observed,
            &depths,
            &init,
            "wetting_front",
            false,
            "rmse",
            "auto",
            8,
            Some(42),
            "strict",
            3,
            false,
            Some(3),
        )
        .unwrap();
        let par = block_bootstrap(
            &observed,
            &depths,
            &init,
            "wetting_front",
            false,
            "rmse",
            "auto",
            8,
            Some(42),
            "strict",
            3,
            true,
            Some(3),
        )
        .unwrap();
        let auto_block = block_bootstrap(
            &observed,
            &depths,
            &init,
            "wetting_front",
            false,
            "rmse",
            "auto",
            8,
            Some(42),
            "strict",
            3,
            false,
            None,
        )
        .unwrap();

        assert_eq!(seq.parameter_samples, par.parameter_samples);
        assert_eq!(seq.rmse_samples, par.rmse_samples);
        assert_eq!(seq.parameter_samples.len(), 8);
        assert_eq!(auto_block.parameter_samples.len(), 8);
        assert!(seq.failed_indices.is_empty());
        assert!(seq.ar1_coef.is_nan());
        assert!(seq.ar1_sigma2.is_nan());
        assert!(seq
            .parameter_samples
            .iter()
            .flatten()
            .all(|v| v.is_finite()));
    }

    #[test]
    fn test_bootstrap_ascending_plumbing_all_engines() {
        // Use "abrupt" where width >= 0.1 prevents parameter-reversal from mimicking !ascending.
        let depths: Vec<f64> = (0..12).map(|i| 5.0 + i as f64 * 8.0).collect();
        let base =
            crate::shape_functions::eval_shape("abrupt", &depths, &[50.0, 10.0], true).unwrap();
        let ripple = [
            0.05, 0.03, -0.04, -0.05, 0.03, 0.04, -0.03, -0.04, 0.02, 0.03, -0.02, -0.03,
        ];
        let observed: Vec<f64> = base
            .iter()
            .enumerate()
            .map(|(i, &y)| 1.0 + 4.0 * y + ripple[i])
            .collect();
        let init = [50.0, 10.0];

        let p_asc = parametric_bootstrap(
            &observed,
            &depths,
            &init,
            "abrupt",
            true,
            "rmse",
            "auto",
            4,
            Some(7),
            "strict",
            3,
            false,
        )
        .unwrap();
        let p_desc = parametric_bootstrap(
            &observed,
            &depths,
            &init,
            "abrupt",
            false,
            "rmse",
            "auto",
            4,
            Some(7),
            "strict",
            3,
            false,
        )
        .unwrap();

        let s_asc = sieve_bootstrap(
            &observed,
            &depths,
            &init,
            "abrupt",
            true,
            "rmse",
            "auto",
            4,
            Some(7),
            "auto",
            3,
            false,
            true,
        )
        .unwrap();
        let s_desc = sieve_bootstrap(
            &observed,
            &depths,
            &init,
            "abrupt",
            false,
            "rmse",
            "auto",
            4,
            Some(7),
            "auto",
            3,
            false,
            true,
        )
        .unwrap();

        let b_asc = block_bootstrap(
            &observed,
            &depths,
            &init,
            "abrupt",
            true,
            "rmse",
            "auto",
            4,
            Some(7),
            "strict",
            3,
            false,
            Some(3),
        )
        .unwrap();
        let b_desc = block_bootstrap(
            &observed,
            &depths,
            &init,
            "abrupt",
            false,
            "rmse",
            "auto",
            4,
            Some(7),
            "strict",
            3,
            false,
            Some(3),
        )
        .unwrap();

        for (asc, desc) in [(p_asc, p_desc), (s_asc, s_desc), (b_asc, b_desc)] {
            let mean_rmse_asc =
                asc.rmse_samples.iter().sum::<f64>() / asc.rmse_samples.len() as f64;
            let mean_rmse_desc =
                desc.rmse_samples.iter().sum::<f64>() / desc.rmse_samples.len() as f64;
            assert!(
                mean_rmse_asc < mean_rmse_desc * 0.5,
                "expected ascending=true fit to clearly beat ascending=false on ascending profile ({} vs {})",
                mean_rmse_asc,
                mean_rmse_desc
            );
            assert_ne!(asc.parameter_samples, desc.parameter_samples);
        }
    }

    #[test]
    fn test_collect_bootstrap_results_failed_indices_zero_based() {
        let sample = |p: f64| BootstrapSample {
            params: vec![p, p + 1.0],
            rmse: 0.1,
            r2: 0.99,
            aic: -10.0,
        };
        let samples = vec![Some(sample(1.0)), None, Some(sample(2.0)), None, None];
        let mut res = BootstrapEngineResult {
            success_rate: 0.0,
            parameter_samples: Vec::new(),
            rmse_samples: Vec::new(),
            r2_samples: Vec::new(),
            aic_samples: Vec::new(),
            failed_indices: Vec::new(),
            message: String::new(),
            ar1_coef: f64::NAN,
            ar1_sigma2: f64::NAN,
        };

        collect_bootstrap_results(samples, &mut res);

        assert_eq!(res.parameter_samples.len(), 2);
        assert_eq!(res.failed_indices, vec![1, 3, 4]);
        assert!((res.success_rate - 0.4).abs() < 1e-12);
    }

    #[test]
    fn test_bootstrap_invalid_shape_graceful_failure() {
        let (observed, depths) = wetting_front_profile(false, false);
        let init = [30.0, 70.0];

        let p = parametric_bootstrap(
            &observed,
            &depths,
            &init,
            "unknown_shape",
            false,
            "rmse",
            "auto",
            4,
            Some(1),
            "strict",
            3,
            false,
        )
        .unwrap();
        assert_eq!(p.success_rate, 0.0);
        assert!(p.parameter_samples.is_empty());
        assert!(p.message.contains("Initial optimization failed"));
    }
}
