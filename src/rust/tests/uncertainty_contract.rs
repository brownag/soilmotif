use serde_json::Value;
use soilmotif_core::shape::{eval_shape as core_eval_shape, shape_eval_scratch_len, ShapeKind};
use soilmotif_r::shape_functions::eval_shape as r_eval_shape;
use soilmotif_r::uncertainty::parametric_bootstrap;

fn golden() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/golden/uncertainty_draws.json"
    );
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn f64_vec(v: &Value) -> Vec<f64> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_f64().unwrap())
        .collect()
}

fn approx_eq(actual: f64, expected: f64, atol: f64, rtol: f64) -> bool {
    (actual - expected).abs() <= atol + rtol * expected.abs()
}

fn shape_kind_from_str(family: &str) -> ShapeKind {
    match family {
        "uniform" => ShapeKind::Uniform,
        "gradational" => ShapeKind::Gradational,
        "exponential" => ShapeKind::Exponential,
        "sigmoid" => ShapeKind::Sigmoid,
        "wetting_front" => ShapeKind::WettingFront,
        "abrupt" => ShapeKind::Abrupt,
        "peak" => ShapeKind::Peak,
        "minimax" => ShapeKind::Minimax,
        "monotone_cubic_spline" => ShapeKind::MonotoneCubicSpline,
        "restricted_cubic_spline" => ShapeKind::RestrictedCubicSpline,
        other => panic!("unsupported shape_family: {other}"),
    }
}

fn scale_proportional(norm: &[f64], obs_min: f64, obs_max: f64) -> Vec<f64> {
    let obs_range = obs_max - obs_min;
    if obs_range < 1e-10 {
        vec![obs_min; norm.len()]
    } else {
        norm.iter().map(|&f| obs_min + f * obs_range).collect()
    }
}

fn linear_quantile(sorted: &[f64], q: f64) -> f64 {
    assert!(!sorted.is_empty());
    assert!((0.0..=1.0).contains(&q));
    if sorted.len() == 1 {
        return sorted[0];
    }
    let pos = q * (sorted.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    let frac = pos - lo as f64;
    sorted[lo] * (1.0 - frac) + sorted[hi] * frac
}

#[test]
fn golden_uncertainty_draws_schema_is_complete() {
    let g = golden();
    assert_eq!(g["schema_version"].as_str(), Some("soilmotif.draws.v1"));
    assert_eq!(g["shape_family"].as_str(), Some("wetting_front"));
    assert_eq!(g["ascending"].as_bool(), Some(false));
    assert_eq!(g["scale_method"].as_str(), Some("proportional"));
    assert_eq!(g["depth_units"].as_str(), Some("cm"));
    assert_eq!(g["value_units"].as_str(), Some("g C/kg"));
    assert_eq!(g["dtype"].as_str(), Some("f64"));
    assert_eq!(g["layout"].as_str(), Some("row_major"));
    assert_eq!(g["seed"].as_u64(), Some(42));
    assert_eq!(g["method"].as_str(), Some("parametric"));

    let atol = g["atol"].as_f64().unwrap();
    let rtol = g["rtol"].as_f64().unwrap();
    assert!(atol > 0.0 && atol <= 1e-12);
    assert!(rtol > 0.0 && rtol <= 1e-12);

    let draw_index = g["draw_index"].as_array().unwrap();
    let valid_mask = g["valid_mask"].as_array().unwrap();
    let param_names = g["param_names"].as_array().unwrap();
    let param_values = f64_vec(&g["param_values"]);
    let depths = f64_vec(&g["depths"]);
    let observed = f64_vec(&g["inputs"]["observed"]);

    let n_draws = draw_index.len();
    let n_params = param_names.len();
    assert!(n_draws > 0);
    assert_eq!(n_params, 2);
    assert_eq!(
        param_names
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["start_depth", "end_depth"]
    );
    assert_eq!(valid_mask.len(), n_draws);
    assert_eq!(param_values.len(), n_draws * n_params);
    assert_eq!(depths.len(), observed.len());
    assert!(depths
        .windows(2)
        .all(|w| w[0].is_finite() && w[1].is_finite() && w[0] < w[1]));

    for (i, idx) in draw_index.iter().enumerate() {
        assert_eq!(idx.as_u64(), Some(i as u64));
        assert!(valid_mask[i].as_bool().is_some());
        if valid_mask[i].as_bool().unwrap() {
            let row = &param_values[i * n_params..(i + 1) * n_params];
            assert!(row.iter().all(|x| x.is_finite()));
            assert!(
                row[0] < row[1],
                "draw {i} must satisfy start_depth < end_depth"
            );
        }
    }

    let obs_min = g["obs_min"].as_f64().unwrap();
    let obs_max = g["obs_max"].as_f64().unwrap();
    let actual_min = observed.iter().copied().fold(f64::INFINITY, f64::min);
    let actual_max = observed.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    assert!(approx_eq(obs_min, actual_min, atol, rtol));
    assert!(approx_eq(obs_max, actual_max, atol, rtol));
}

#[test]
fn golden_uncertainty_draws_replay_matches_fixture() {
    let g = golden();
    let depths = f64_vec(&g["depths"]);
    let observed = f64_vec(&g["inputs"]["observed"]);
    let initial_params = f64_vec(&g["inputs"]["initial_params"]);
    let shape_family = g["shape_family"].as_str().unwrap();
    let ascending = g["ascending"].as_bool().unwrap();
    let method = g["method"].as_str().unwrap();
    assert_eq!(method, "parametric");

    let objective = g["inputs"]["objective"].as_str().unwrap();
    let optimizer = g["inputs"]["optimizer"].as_str().unwrap();
    let fallback_strategy = g["inputs"]["fallback_strategy"].as_str().unwrap();
    let max_retries = g["inputs"]["max_retries"].as_u64().unwrap() as usize;
    let n_bootstrap = g["inputs"]["n_bootstrap"].as_u64().unwrap() as usize;
    let seed = g["seed"].as_u64();

    let expected_values = f64_vec(&g["param_values"]);
    let valid_mask: Vec<bool> = g["valid_mask"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_bool().unwrap())
        .collect();
    let n_params = g["param_names"].as_array().unwrap().len();
    let atol = g["atol"].as_f64().unwrap();

    for parallel in [false, true] {
        let res = parametric_bootstrap(
            &observed,
            &depths,
            &initial_params,
            shape_family,
            ascending,
            objective,
            optimizer,
            n_bootstrap,
            seed,
            fallback_strategy,
            max_retries,
            parallel,
        )
        .unwrap();

        assert_eq!(res.parameter_samples.len(), n_bootstrap);
        assert!(res.failed_indices.is_empty());
        assert!((res.success_rate - 1.0).abs() <= atol);

        for (i, draw) in res.parameter_samples.iter().enumerate() {
            assert!(valid_mask[i]);
            assert_eq!(draw.len(), n_params);
            for (j, &val) in draw.iter().enumerate() {
                let expected = expected_values[i * n_params + j];
                assert!(
                    approx_eq(val, expected, 1e-6, 1e-6),
                    "parallel={parallel} draw={i} param={j}: got {val}, expected {expected}"
                );
            }
        }
    }
}

#[test]
fn golden_uncertainty_draws_consumable_by_core_quantiles() {
    let g = golden();
    let depths = f64_vec(&g["depths"]);
    let shape_family = g["shape_family"].as_str().unwrap();
    let kind = shape_kind_from_str(shape_family);
    let ascending = g["ascending"].as_bool().unwrap();
    let obs_min = g["obs_min"].as_f64().unwrap();
    let obs_max = g["obs_max"].as_f64().unwrap();
    let atol = g["atol"].as_f64().unwrap();
    let rtol = g["rtol"].as_f64().unwrap();

    let param_values = f64_vec(&g["param_values"]);
    let n_params = g["param_names"].as_array().unwrap().len();
    let valid_mask: Vec<bool> = g["valid_mask"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_bool().unwrap())
        .collect();

    let n_depths = depths.len();
    let mut per_depth: Vec<Vec<f64>> = vec![Vec::new(); n_depths];
    let mut core_norm = vec![0.0; n_depths];
    let mut scratch = vec![0.0; shape_eval_scratch_len(kind, n_params)];

    for (i, &is_valid) in valid_mask.iter().enumerate() {
        if !is_valid {
            continue;
        }
        let params = &param_values[i * n_params..(i + 1) * n_params];
        core_eval_shape(
            kind,
            &depths,
            params,
            ascending,
            &mut core_norm,
            &mut scratch,
        )
        .unwrap();
        let core_scaled = scale_proportional(&core_norm, obs_min, obs_max);

        let r_norm = r_eval_shape(shape_family, &depths, params, ascending).unwrap();
        let r_scaled = scale_proportional(&r_norm, obs_min, obs_max);

        for d in 0..n_depths {
            assert!(
                approx_eq(core_scaled[d], r_scaled[d], atol, rtol),
                "draw={i} depth_idx={d}: core={} vs r={}",
                core_scaled[d],
                r_scaled[d]
            );
            per_depth[d].push(core_scaled[d]);
        }
    }

    let mut p10 = Vec::with_capacity(n_depths);
    let mut p50 = Vec::with_capacity(n_depths);
    let mut p90 = Vec::with_capacity(n_depths);
    for col in &mut per_depth {
        assert!(!col.is_empty());
        col.sort_by(|a, b| a.total_cmp(b));
        let q10 = linear_quantile(col, 0.10);
        let q50 = linear_quantile(col, 0.50);
        let q90 = linear_quantile(col, 0.90);
        assert!(q10.is_finite() && q50.is_finite() && q90.is_finite());
        assert!(obs_min - atol <= q10 && q10 <= q50 && q50 <= q90 && q90 <= obs_max + atol);
        p10.push(q10);
        p50.push(q50);
        p90.push(q90);
    }

    assert!(p50[0] > p50[n_depths - 1]);
    assert!(p90[5] - p10[5] > 0.0);
}
/// Reference: R 4.6 `nls()` on the same data and model,
/// `summary(fit)$coefficients` = 30.00741 (1.048788), 69.71425 (1.047090).
#[test]
fn standard_errors_match_r_nls() {
    use soilmotif_r::optimizer::{create_objective, optimize_with_uncertainty};

    let g = golden();
    let depths = f64_vec(&g["depths"]);
    let observed = f64_vec(&g["inputs"]["observed"]);
    let run = |objective: &str, method: &str| {
        optimize_with_uncertainty(
            &observed,
            &depths,
            &[30.0, 70.0],
            "wetting_front",
            false,
            create_objective(objective).unwrap(),
            method,
        )
        .unwrap()
    };
    for objective in ["rmse", "sse"] {
        let fit = run(objective, "fisher");
        let se = fit.std_errors.unwrap();
        assert!((fit.params[0] - 30.00741).abs() < 1e-3);
        assert!((fit.params[1] - 69.71425).abs() < 1e-3);
        assert!((se[0] - 1.048788).abs() < 1e-3, "{objective}: {se:?}");
        assert!((se[1] - 1.047090).abs() < 1e-3, "{objective}: {se:?}");
        // second-order term of a small-residual problem
        for (h, f) in run(objective, "hessian").std_errors.unwrap().iter().zip(se) {
            assert!((h / f - 1.0).abs() < 0.1, "{h} vs {f}");
        }
    }
}
#[test]
fn bootstrap_spread_matches_the_standard_errors() {
    let g = golden();
    let depths = f64_vec(&g["depths"]);
    let observed = f64_vec(&g["inputs"]["observed"]);
    let res = parametric_bootstrap(
        &observed,
        &depths,
        &[30.0, 70.0],
        "wetting_front",
        false,
        "rmse",
        "auto",
        2000,
        Some(1),
        "strict",
        3,
        true,
    )
    .unwrap();
    // nls estimates and standard errors, see standard_errors_match_r_nls
    for (j, (est, se)) in [(30.00741, 1.048788), (69.71425, 1.047090)]
        .iter()
        .enumerate()
    {
        let v: Vec<f64> = res.parameter_samples.iter().map(|p| p[j]).collect();
        let n = v.len() as f64;
        let mean = v.iter().sum::<f64>() / n;
        let sd = (v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n).sqrt();
        assert!((res.fitted_params[j] - est).abs() < 1e-3);
        assert!((mean - est).abs() < 0.5 * se, "{mean} vs {est}");
        assert!((sd / se - 1.0).abs() < 0.25, "{sd} vs {se}");
    }
}
