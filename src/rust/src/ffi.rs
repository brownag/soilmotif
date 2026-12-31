//! savvy wrappers exposed to R.
//!
//! Numeric arguments use `NumericSexp` / `NumericScalar` so integer or double
//! inputs both work (savvy scalars are otherwise strict).

use ndarray::{Array2, ShapeBuilder};
use savvy::{
    savvy, ListSexp, NullSexp, NumericScalar, NumericSexp, OwnedIntegerSexp, OwnedListSexp,
    OwnedLogicalSexp, OwnedRealSexp, OwnedStringSexp, Sexp,
};

use crate::{batch, horizons, objective, optimizer, shape_functions, uncertainty};

// --- helpers -------------------------------------------------------------

fn real(v: f64) -> savvy::Result<Sexp> {
    Ok(OwnedRealSexp::try_from_scalar(v)?.into())
}

fn reals(v: &[f64]) -> savvy::Result<Sexp> {
    Ok(OwnedRealSexp::try_from_slice(v)?.into())
}

fn string(s: &str) -> savvy::Result<Sexp> {
    Ok(OwnedStringSexp::try_from_scalar(s)?.into())
}

fn logical(b: bool) -> savvy::Result<Sexp> {
    Ok(OwnedLogicalSexp::try_from_scalar(b)?.into())
}

fn named_list(items: Vec<(&str, Sexp)>) -> savvy::Result<Sexp> {
    let mut out = OwnedListSexp::new(items.len(), true)?;
    for (i, (name, value)) in items.into_iter().enumerate() {
        out.set_name_and_value(i, name, value)?;
    }
    Ok(out.into())
}

/// Column-major matrix sexp from an `Array2`.
fn matrix_sexp(a: &Array2<f64>) -> savvy::Result<Sexp> {
    let (nr, nc) = a.dim();
    let mut out = OwnedRealSexp::new(nr * nc)?;
    for j in 0..nc {
        for i in 0..nr {
            out.set_elt(j * nr + i, a[[i, j]])?;
        }
    }
    out.set_dim(&[nr, nc])?;
    Ok(out.into())
}

/// Column-major matrix sexp from row-major nested vectors; 0x0 when `None`.
fn nested_matrix_sexp(m: Option<&Vec<Vec<f64>>>, n: usize) -> savvy::Result<Sexp> {
    let (nr, nc) = if m.is_some() { (n, n) } else { (0, 0) };
    let mut out = OwnedRealSexp::new(nr * nc)?;
    if let Some(m) = m {
        for j in 0..nc {
            for (i, row) in m.iter().enumerate() {
                out.set_elt(j * nr + i, row[j])?;
            }
        }
    }
    out.set_dim(&[nr, nc])?;
    Ok(out.into())
}

fn to_array2(m: &NumericSexp) -> savvy::Result<Array2<f64>> {
    let dim = m
        .get_dim()
        .filter(|d| d.len() == 2)
        .ok_or_else(|| savvy::Error::new("expected a numeric matrix"))?;
    let (nr, nc) = (dim[0] as usize, dim[1] as usize);
    // R matrices are column-major.
    Array2::from_shape_vec((nr, nc).f(), m.as_slice_f64().to_vec())
        .map_err(|e| savvy::Error::new(e.to_string()))
}

fn list_of_vecs(l: &ListSexp, what: &str) -> savvy::Result<Vec<Vec<f64>>> {
    let mut out = Vec::with_capacity(l.len());
    for v in l.values_iter() {
        match NumericSexp::try_from(v) {
            Ok(n) => out.push(n.as_slice_f64().to_vec()),
            Err(_) => {
                return Err(savvy::Error::new(format!(
                    "Failed to convert {} to numeric vector",
                    what
                )))
            }
        }
    }
    Ok(out)
}

// --- exports --------------------------------------------------------------

/// Consume a nanoarrow horizon stream and write unweighted spline segments
/// to an empty nanoarrow stream. The same lambda is used for all profiles.
// savvy-cli reads source without evaluating Cargo cfgs. Register the same
// symbol in both builds; only the Arrow build can dereference stream pointers.
#[savvy]
fn mpspline_fit_arrow_stream(
    input: Sexp,
    output: Sexp,
    lambda: NumericScalar,
) -> savvy::Result<()> {
    #[cfg(feature = "arrow")]
    {
        crate::arrow::fit_nanoarrow(input, output, lambda.as_f64())
    }
    #[cfg(not(feature = "arrow"))]
    {
        let _ = (input, output, lambda);
        Err(savvy::Error::new(
            "the Rust backend was built without Arrow support",
        ))
    }
}

/// Check that the Rust backend is available.
#[savvy]
fn check_rust_backend() -> savvy::Result<savvy::Sexp> {
    let mut out = savvy::OwnedStringSexp::new(1)?;
    out.set_elt(0, "Rust backend available")?;
    Ok(out.into())
}

/// Recommend optimization algorithm based on problem characteristics.
///
/// @keywords internal
#[savvy]
fn recommend_optimizer_rust(
    n_params: i32,
    n_obs: i32,
    objective_type: &str,
) -> savvy::Result<Sexp> {
    let name =
        match optimizer::recommend_algorithm(n_params as usize, n_obs as usize, objective_type) {
            optimizer::AlgorithmType::NelderMead => "nelder_mead",
            optimizer::AlgorithmType::LBFGS => "lbfgs",
            optimizer::AlgorithmType::ParticleSwarm => "particle_swarm",
            optimizer::AlgorithmType::SimulatedAnnealing => "simulated_annealing",
            optimizer::AlgorithmType::NewtonCG => "newton_cg",
        };
    string(name)
}

/// Compute RMSE between observed and predicted.
///
/// @keywords internal
#[savvy]
fn objective_rmse_rust(x: NumericSexp, y: NumericSexp) -> savvy::Result<Sexp> {
    real(objective::rmse(x.as_slice_f64(), y.as_slice_f64()))
}

/// Compute SSE between observed and predicted.
///
/// @keywords internal
#[savvy]
fn objective_sse_rust(x: NumericSexp, y: NumericSexp) -> savvy::Result<Sexp> {
    real(objective::sse(x.as_slice_f64(), y.as_slice_f64()))
}

/// Compute MAE between observed and predicted.
///
/// @keywords internal
#[savvy]
fn objective_mae_rust(x: NumericSexp, y: NumericSexp) -> savvy::Result<Sexp> {
    real(objective::mae(x.as_slice_f64(), y.as_slice_f64()))
}

/// Compute R-squared between observed and predicted.
///
/// @keywords internal
#[savvy]
fn objective_r2_rust(x: NumericSexp, y: NumericSexp) -> savvy::Result<Sexp> {
    real(objective::r_squared(x.as_slice_f64(), y.as_slice_f64()))
}

/// Compute weighted RMSE.
///
/// @keywords internal
#[savvy]
fn objective_weighted_rmse_rust(
    observed: NumericSexp,
    predicted: NumericSexp,
    depths: NumericSexp,
    target_depth: NumericScalar,
    weight_factor: NumericScalar,
) -> savvy::Result<Sexp> {
    real(objective::weighted_rmse(
        observed.as_slice_f64(),
        predicted.as_slice_f64(),
        depths.as_slice_f64(),
        target_depth.as_f64(),
        weight_factor.as_f64(),
    ))
}

/// Compute ordinal error.
///
/// @keywords internal
#[savvy]
fn objective_ordinal_rust(
    observed: NumericSexp,
    predicted: NumericSexp,
    depths: NumericSexp,
    underpredict_penalty: NumericScalar,
    overpredict_penalty: NumericScalar,
) -> savvy::Result<Sexp> {
    real(objective::ordinal_error(
        observed.as_slice_f64(),
        predicted.as_slice_f64(),
        depths.as_slice_f64(),
        underpredict_penalty.as_f64(),
        overpredict_penalty.as_f64(),
    ))
}

/// Compute bounded error.
///
/// @keywords internal
#[savvy]
fn objective_bounded_rust(
    observed: NumericSexp,
    predicted: NumericSexp,
    depths: NumericSexp,
    obs_min: NumericScalar,
    obs_max: NumericScalar,
    penalty_factor: NumericScalar,
) -> savvy::Result<Sexp> {
    real(objective::bounded_error(
        observed.as_slice_f64(),
        predicted.as_slice_f64(),
        depths.as_slice_f64(),
        obs_min.as_f64(),
        obs_max.as_f64(),
        penalty_factor.as_f64(),
    ))
}

/// Compute Huber loss.
///
/// @keywords internal
#[savvy]
fn objective_huber_rust(
    observed: NumericSexp,
    predicted: NumericSexp,
    depths: NumericSexp,
    delta: NumericScalar,
) -> savvy::Result<Sexp> {
    real(objective::huber_loss(
        observed.as_slice_f64(),
        predicted.as_slice_f64(),
        depths.as_slice_f64(),
        delta.as_f64(),
    ))
}

/// Compute quantile loss.
///
/// @keywords internal
#[savvy]
fn objective_quantile_rust(
    observed: NumericSexp,
    predicted: NumericSexp,
    depths: NumericSexp,
    quantile: NumericScalar,
) -> savvy::Result<Sexp> {
    real(objective::quantile_loss(
        observed.as_slice_f64(),
        predicted.as_slice_f64(),
        depths.as_slice_f64(),
        quantile.as_f64(),
    ))
}

/// Evaluate a shape function.
///
/// @keywords internal
#[savvy]
fn shape_eval_rust(
    shape_type: &str,
    x: NumericSexp,
    params: NumericSexp,
    ascending: bool,
) -> savvy::Result<Sexp> {
    match shape_functions::eval_shape(
        shape_type,
        x.as_slice_f64(),
        params.as_slice_f64(),
        ascending,
    ) {
        Ok(r) => reals(&r),
        Err(e) => Err(savvy::Error::new(format!("Shape evaluation error: {}", e))),
    }
}

/// Optimize with uncertainty quantification.
///
/// @keywords internal
#[savvy]
fn optimize_with_uncertainty_rust(
    observed: NumericSexp,
    x: NumericSexp,
    initial_params: NumericSexp,
    shape_type: &str,
    ascending: bool,
    objective_type: &str,
    uncertainty_method: &str,
) -> savvy::Result<Sexp> {
    let init = initial_params.as_slice_f64();
    let objective = optimizer::create_objective(objective_type).map_err(savvy::Error::new)?;
    let r = optimizer::optimize_with_uncertainty(
        observed.as_slice_f64(),
        x.as_slice_f64(),
        init,
        shape_type,
        ascending,
        objective,
        uncertainty_method,
    )
    .map_err(savvy::Error::new)?;
    let n = r.params.len();
    let u = r.uncertainty.as_ref();
    named_list(vec![
        ("params", reals(&r.params)?),
        ("levels", reals(&[r.levels.0, r.levels.1])?),
        (
            "std_errors",
            reals(u.map_or(&[][..], |u| &u.std_errors[..]))?,
        ),
        (
            "level_errors",
            reals(u.map_or(&[][..], |u| &u.level_errors[..]))?,
        ),
        (
            "cov_matrix",
            nested_matrix_sexp(u.map(|u| &u.cov_matrix), n)?,
        ),
        (
            "correlations",
            nested_matrix_sexp(u.map(|u| &u.correlations), n)?,
        ),
        ("converged", logical(r.converged)?),
        ("final_cost", real(r.final_cost)?),
    ])
}

/// Bootstrap engine.
///
/// `config` is a named list: shape_type, objective_name, n_bootstrap, seed
/// (negative = random), fallback, method ("parametric", "sieve" or "block"),
/// parallel, ascending (optional, default false).
///
/// @keywords internal
#[savvy]
fn bootstrap_engine_rust(
    observed: NumericSexp,
    depths: NumericSexp,
    initial_params: NumericSexp,
    config: ListSexp,
) -> savvy::Result<Sexp> {
    let mut shape_type = "sigmoid".to_string();
    let mut objective_name = "rmse".to_string();
    let mut n_bootstrap = 100usize;
    let mut seed = -1i32;
    let mut fallback = true;
    let mut method = "parametric".to_string();
    let mut parallel = false;
    let mut ascending = false;

    // Bad types are ignored (defaults kept), as in the legacy wrapper.
    fn flag(v: Sexp) -> Option<bool> {
        if v.is_logical() {
            bool::try_from(v).ok()
        } else {
            NumericScalar::try_from(v).ok().map(|n| n.as_f64() != 0.0)
        }
    }
    fn int(v: Sexp) -> Option<i32> {
        NumericScalar::try_from(v)
            .ok()
            .and_then(|n| n.as_i32().ok())
    }
    for (name, value) in config.iter() {
        match name {
            "shape_type" => {
                if let Ok(s) = <&str>::try_from(value) {
                    shape_type = s.to_string();
                }
            }
            "objective_name" => {
                if let Ok(s) = <&str>::try_from(value) {
                    objective_name = s.to_string();
                }
            }
            "method" => {
                if let Ok(s) = <&str>::try_from(value) {
                    method = s.to_string();
                }
            }
            "n_bootstrap" => {
                if let Some(v) = int(value) {
                    n_bootstrap = v as usize;
                }
            }
            "seed" => {
                if let Some(v) = int(value) {
                    seed = v;
                }
            }
            "fallback" => {
                if let Some(v) = flag(value) {
                    fallback = v;
                }
            }
            "parallel" => {
                if let Some(v) = flag(value) {
                    parallel = v;
                }
            }
            "ascending" => {
                if let Some(v) = flag(value) {
                    ascending = v;
                }
            }
            _ => {}
        }
    }

    let seed_opt = if seed < 0 { None } else { Some(seed as u64) };
    let resampling = match method.as_str() {
        "sieve" => uncertainty::Resampling::Sieve { fallback },
        "block" => uncertainty::Resampling::Block { size: None },
        _ => uncertainty::Resampling::Parametric,
    };
    let res = uncertainty::bootstrap(
        observed.as_slice_f64(),
        depths.as_slice_f64(),
        initial_params.as_slice_f64(),
        &shape_type,
        ascending,
        &objective_name,
        resampling,
        n_bootstrap,
        seed_opt,
        parallel,
    )
    .map_err(savvy::Error::new)?;

    let n_successful = res.samples.len() as i32;
    let n_failed = res.failed_indices.len() as i32;

    let mut samples = OwnedListSexp::new(res.samples.len(), false)?;
    let mut levels = OwnedListSexp::new(res.samples.len(), false)?;
    for (i, s) in res.samples.iter().enumerate() {
        samples.set_value(i, reals(&s.params)?)?;
        levels.set_value(i, reals(&[s.levels.0, s.levels.1])?)?;
    }
    let column = |f: fn(&uncertainty::BootstrapSample) -> f64| {
        reals(&res.samples.iter().map(f).collect::<Vec<f64>>())
    };
    let (fitted_params, fitted_levels, converged) = match &res.fit {
        Some(f) => (f.params.clone(), vec![f.levels.0, f.levels.1], f.converged),
        None => (vec![], vec![], false),
    };

    named_list(vec![
        ("fitted_params", reals(&fitted_params)?),
        ("fitted_levels", reals(&fitted_levels)?),
        ("converged", logical(converged)?),
        ("parameter_samples", samples.into()),
        ("level_samples", levels.into()),
        ("rmse_samples", column(|s| s.rmse)?),
        ("r2_samples", column(|s| s.r2)?),
        ("aic_samples", column(|s| s.aic)?),
        (
            "failed_indices",
            OwnedIntegerSexp::try_from_slice(&res.failed_indices)?.into(),
        ),
        (
            "n_successful",
            OwnedIntegerSexp::try_from_scalar(n_successful)?.into(),
        ),
        (
            "n_failed",
            OwnedIntegerSexp::try_from_scalar(n_failed)?.into(),
        ),
        ("message", string(&res.message)?),
        ("ar1_coef", real(res.ar1_coef)?),
        ("ar1_sigma2", reals(&[res.ar1_sigma2])?),
    ])
}

/// Optimize multiple profiles in batch.
///
/// Returns a list: profile_ids, params, levels, rmse_values, converged, errors,
/// method, summary, failed_count.
///
/// @keywords internal
#[savvy]
fn batch_optimize_profiles_rust(
    profiles_list: ListSexp,
    params_list: ListSexp,
    x: NumericSexp,
    shape_type: &str,
    ascending: bool,
    objective_type: &str,
) -> savvy::Result<Sexp> {
    let profiles = list_of_vecs(&profiles_list, "profile")?;
    let params = list_of_vecs(&params_list, "parameter set")?;
    let objective = optimizer::create_objective(objective_type).map_err(|e| {
        savvy::Error::new(format!(
            "Failed to create objective '{}': {}",
            objective_type, e
        ))
    })?;
    let result = batch::batch_optimize_sequential(
        &profiles,
        &params,
        x.as_slice_f64(),
        shape_type,
        ascending,
        objective,
        false,
    )
    .map_err(|e| savvy::Error::new(format!("Batch optimization failed: {}", e)))?;

    let ids: Vec<f64> = result.profile_ids.iter().map(|&i| i as f64).collect();

    let mut plist = OwnedListSexp::new(result.params.len(), false)?;
    for (i, p) in result.params.iter().enumerate() {
        let v = match p {
            Some(p) => reals(p)?,
            None => reals(&[f64::NAN])?,
        };
        plist.set_value(i, v)?;
    }

    let mut levels = OwnedListSexp::new(result.levels.len(), false)?;
    for (i, l) in result.levels.iter().enumerate() {
        let (lower, upper) = l.unwrap_or((f64::NAN, f64::NAN));
        levels.set_value(i, reals(&[lower, upper])?)?;
    }

    let errors: Vec<String> = result
        .errors
        .iter()
        .map(|e| e.clone().unwrap_or_default())
        .collect();
    let mut errs = OwnedStringSexp::new(errors.len())?;
    for (i, e) in errors.iter().enumerate() {
        errs.set_elt(i, e)?;
    }
    let mut conv = OwnedLogicalSexp::new(result.converged.len())?;
    for (i, c) in result.converged.iter().enumerate() {
        conv.set_elt(i, *c)?;
    }

    named_list(vec![
        ("profile_ids", reals(&ids)?),
        ("params", plist.into()),
        ("levels", levels.into()),
        ("rmse_values", reals(&result.rmse_values)?),
        ("converged", conv.into()),
        ("errors", errs.into()),
        ("method", string(&result.method)?),
        ("summary", string(&result.summary())?),
        ("failed_count", real(result.failed_count as f64)?),
    ])
}

/// Mahalanobis distance boundary detection.
///
/// @param element_matrix Matrix of element concentrations (n_depths x n_elements)
/// @param depths Vector of depth values
/// @param window_size Window size in depth units
///
/// @keywords internal
#[savvy]
fn mahalanobis_boundary_detection_rust(
    element_matrix: NumericSexp,
    depths: NumericSexp,
    window_size: NumericScalar,
) -> savvy::Result<Sexp> {
    let arr = to_array2(&element_matrix)?;
    let depths = ndarray::Array1::from_vec(depths.as_slice_f64().to_vec());
    let d = horizons::mahalanobis_boundary_detection(&arr, &depths, window_size.as_f64());
    reals(&d.to_vec())
}

/// Fuzzy k-means clustering.
///
/// @param data Data matrix (n_samples x n_features)
/// @param k Number of clusters
/// @param m Fuzziness exponent
/// @param max_iter Maximum iterations
/// @param tol Convergence tolerance
/// @param centers_init Initial cluster centers
///
/// @keywords internal
#[savvy]
fn fuzzy_kmeans_rust(
    data: NumericSexp,
    k: NumericScalar,
    m: NumericScalar,
    max_iter: NumericScalar,
    tol: NumericScalar,
    centers_init: NumericSexp,
) -> savvy::Result<Sexp> {
    let data = to_array2(&data)?;
    let centers_init = to_array2(&centers_init)?;
    let (centers, memberships, converged, iterations) = horizons::fuzzy_kmeans(
        &data,
        k.as_usize()?,
        m.as_f64(),
        max_iter.as_usize()?,
        tol.as_f64(),
        &centers_init,
    );
    let entropy = horizons::compute_entropy(&memberships);
    named_list(vec![
        ("centers", matrix_sexp(&centers)?),
        ("memberships", matrix_sexp(&memberships)?),
        ("entropy", reals(&entropy.to_vec())?),
        ("converged", logical(converged)?),
        ("iterations", real(iterations as f64)?),
    ])
}
