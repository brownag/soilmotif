//! Single-profile fits: search the shape parameters, solve for the two levels
//!
//! A profile is modelled as `lower + (upper - lower) * shape(depth)`, with
//! `upper >= lower` so that the direction of the shape has a meaning. For given
//! shape parameters the best levels have a closed form, so only the shape
//! parameters are searched. "uniform" is the exception: its one parameter is the
//! level, and the scale is the range of the data.

use crate::objective::{mae, r_squared, rmse, sse};
use crate::shape_functions::{eval_shape, eval_shape_gradient};
use crate::uncertainty::{covariance_from_curvature, UncertaintyResult};
use argmin::core::*;
use argmin::solver::neldermead::NelderMead;
use rayon::prelude::*;
use std::sync::Arc;

/// Algorithm types available for optimization
#[derive(Debug, Clone, PartialEq)]
pub enum AlgorithmType {
    /// Nelder-Mead simplex method (gradient-free, robust)
    NelderMead,
    /// Simulated Annealing (probabilistic, escapes local minima)
    SimulatedAnnealing,
    /// L-BFGS quasi-Newton method (gradient-based, fast convergence)
    LBFGS,
    /// Particle Swarm Optimization (population-based, global search)
    ParticleSwarm,
    /// Newton-CG method (gradient + Hessian, very fast for smooth problems)
    NewtonCG,
}

/// Lower and upper level of a fitted curve
pub type Levels = (f64, f64);

/// Result of a fit
#[derive(Debug, Clone)]
pub struct OptimResult {
    pub params: Vec<f64>,
    pub levels: Levels,
    pub fitted: Vec<f64>,
    /// Objective in the units of the data
    pub final_cost: f64,
    pub converged: bool,
    /// The data run against the shape, so the best curve is a constant
    pub flat: bool,
    pub uncertainty: Option<UncertaintyResult>,
}

/// Trait for pluggable objective functions
///
/// Any type implementing this trait can be used with the optimizer.
/// This allows swapping between RMSE, SSE, MAE, R^2, and custom objectives
/// without modifying optimizer code.
pub trait ObjectiveFunction: Send + Sync {
    /// Compute objective (cost) for given predicted vs observed data
    ///
    /// Lower cost is better (for minimization problems)
    fn cost(&self, observed: &[f64], predicted: &[f64], depths: &[f64]) -> f64;

    /// Get name of objective for logging/diagnostics
    fn name(&self) -> &'static str;
}

/// RMSE (Root Mean Squared Error) objective
pub struct RmseObjective;

impl ObjectiveFunction for RmseObjective {
    fn cost(&self, observed: &[f64], predicted: &[f64], _depths: &[f64]) -> f64 {
        rmse(observed, predicted)
    }

    fn name(&self) -> &'static str {
        "RMSE"
    }
}

/// SSE (Sum of Squared Errors) objective
pub struct SseObjective;

impl ObjectiveFunction for SseObjective {
    fn cost(&self, observed: &[f64], predicted: &[f64], _depths: &[f64]) -> f64 {
        sse(observed, predicted)
    }

    fn name(&self) -> &'static str {
        "SSE"
    }
}

/// MAE (Mean Absolute Error) objective
pub struct MaeObjective;

impl ObjectiveFunction for MaeObjective {
    fn cost(&self, observed: &[f64], predicted: &[f64], _depths: &[f64]) -> f64 {
        mae(observed, predicted)
    }

    fn name(&self) -> &'static str {
        "MAE"
    }
}

/// R^2 (Coefficient of Determination) objective
///
/// Note: For maximization, cost is (1.0 - r2) so we can minimize
pub struct R2Objective;

impl ObjectiveFunction for R2Objective {
    fn cost(&self, observed: &[f64], predicted: &[f64], _depths: &[f64]) -> f64 {
        // Convert to minimization: minimize (1 - r^2)
        1.0 - r_squared(observed, predicted)
    }

    fn name(&self) -> &'static str {
        "R2-inverse"
    }
}

/// Create objective function by name
///
/// # Arguments
/// * `objective_name` - Name of objective: "rmse", "sse", "mae", "r2"
///
/// # Returns
/// Arc-wrapped trait object, or error for unknown objective
pub fn create_objective(objective_name: &str) -> Result<Arc<dyn ObjectiveFunction>, String> {
    match objective_name.to_lowercase().as_str() {
        "rmse" => Ok(Arc::new(RmseObjective)),
        "sse" => Ok(Arc::new(SseObjective)),
        "mae" => Ok(Arc::new(MaeObjective)),
        "r2" => Ok(Arc::new(R2Objective)),
        _ => Err(format!(
            "Unknown objective: {} with given parameters",
            objective_name
        )),
    }
}

/// Recommend optimization algorithm based on problem characteristics
///
/// # Arguments
/// * `n_params` - Number of parameters to optimize
/// * `n_obs` - Number of observations
/// * `objective_type` - Type of objective function ("rmse", "weighted_rmse", etc.)
///
/// # Returns
/// Recommended AlgorithmType
///
/// # Selection Logic
/// - **1 param**: Nelder-Mead (simple, grid search fallback available)
/// - **2-3 params, smooth objective**: L-BFGS (fast gradient-based convergence)
/// - **2-3 params, complex objective**: Nelder-Mead (robust gradient-free)
/// - **4 params, smooth objective**: L-BFGS (scales well with gradients)
/// - **4 params, complex objective**: Particle Swarm (global population-based search)
/// - **5+ params, any objective**: Particle Swarm (handles high-dimensional spaces)
pub fn recommend_algorithm(n_params: usize, _n_obs: usize, objective_type: &str) -> AlgorithmType {
    // Check for complex objectives that might have multiple local minima
    let is_complex_objective = matches!(
        objective_type.to_lowercase().as_str(),
        "huber" | "quantile" | "ordinal" | "bounded"
    );

    // Selection logic based on problem characteristics
    match (n_params, is_complex_objective) {
        // 1D problems: Use Nelder-Mead (has grid search fallback in optimize_with_fallback)
        (1, _) => AlgorithmType::NelderMead,

        // 2-3 params with smooth objectives: L-BFGS for fast convergence
        (2..=3, false) => AlgorithmType::LBFGS,

        // 2-3 params with complex objectives: Nelder-Mead is robust
        (2..=3, true) => AlgorithmType::NelderMead,

        // 4 params with smooth objectives: L-BFGS scales well
        (4, false) => AlgorithmType::LBFGS,

        // 4 params with complex objectives: Particle Swarm for global search
        (4, true) => AlgorithmType::ParticleSwarm,

        // 5+ params: Particle Swarm handles high-dimensional spaces well
        (5.., _) => AlgorithmType::ParticleSwarm,

        // Default fallback
        _ => AlgorithmType::NelderMead,
    }
}

/// Cost of an unusable parameter set; finite because the simplex sorts and averages costs
const REJECTED: f64 = 1e100;

/// Number of quantities fitted to the data, levels included
pub fn n_fitted(shape_type: &str, n_params: usize) -> usize {
    match shape_type {
        "uniform" => 1,
        "exponential" => 3, // the surface value cancels against the levels
        "gradational" | "wetting_front" | "sigmoid" | "peak" => 4,
        "abrupt" => n_params.min(2) + 2,
        "minimax" => 6,
        _ => n_params + 2,
    }
}

fn value_range(v: &[f64]) -> (f64, f64) {
    v.iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &a| {
            (lo.min(a), hi.max(a))
        })
}

/// Least-squares levels with `upper >= lower`
fn fit_levels(observed: &[f64], shape: &[f64]) -> Levels {
    let n = observed.len() as f64;
    let mean_y = observed.iter().sum::<f64>() / n;
    let mean_s = shape.iter().sum::<f64>() / n;
    let (mut ss, mut sy) = (0.0, 0.0);
    for (y, s) in observed.iter().zip(shape) {
        ss += (s - mean_s) * (s - mean_s);
        sy += (s - mean_s) * (y - mean_y);
    }
    // no slope to estimate, or the data run against the shape: a flat line
    if !(ss > 1e-12 * n) || sy <= 0.0 {
        return (mean_y, mean_y);
    }
    let slope = sy / ss;
    let lower = mean_y - slope * mean_s;
    (lower, lower + slope)
}

fn curve(shape: &[f64], (lower, upper): Levels) -> Vec<f64> {
    if lower == upper {
        return vec![lower; shape.len()];
    }
    shape.iter().map(|s| lower + (upper - lower) * s).collect()
}

/// Reflect `v` at the ends of a range. Unlike a clamp, this gives a search a
/// slope to come back from outside.
fn reflect(v: f64, lo: f64, hi: f64) -> f64 {
    let width = hi - lo;
    if v >= lo && v <= hi {
        v
    } else if width <= 0.0 {
        lo
    } else {
        let t = (v - lo).rem_euclid(2.0 * width);
        lo + if t > width { 2.0 * width - t } else { t }
    }
}

/// One profile and the shape to fit to it
#[derive(Clone)]
struct Profile<'a> {
    observed: &'a [f64],
    x: &'a [f64],
    shape_type: &'a str,
    ascending: bool,
    objective: Arc<dyn ObjectiveFunction>,
    x_range: (f64, f64),
    /// Levels of "uniform"
    y_range: Levels,
    spread: f64,
    /// Depth left out of `observed` (jackknife). The shape is still evaluated
    /// there, because several shapes are normalized over their depths.
    left_out: Option<usize>,
}

impl<'a> Profile<'a> {
    fn new(
        observed: &'a [f64],
        x: &'a [f64],
        shape_type: &'a str,
        ascending: bool,
        objective: Arc<dyn ObjectiveFunction>,
    ) -> Result<Self, String> {
        if observed.len() != x.len() {
            return Err(format!(
                "{} observed values for {} depths",
                observed.len(),
                x.len()
            ));
        }
        if observed.is_empty() {
            return Err("no observed values".to_string());
        }
        if !observed.iter().chain(x).all(|v| v.is_finite()) {
            return Err("observed values and depths must be finite".to_string());
        }
        let (lo, hi) = value_range(observed);
        Ok(Profile {
            observed,
            x,
            shape_type,
            ascending,
            objective,
            x_range: value_range(x),
            y_range: (lo, hi),
            spread: hi - lo,
            left_out: None,
        })
    }

    /// Keep the search where the parameters mean something: ordered depths,
    /// positive widths and rates, centers inside the profile
    fn canonical(&self, params: &[f64]) -> Vec<f64> {
        let mut p = params.to_vec();
        let (lo, hi) = self.x_range;
        let width = hi - lo;
        match (self.shape_type, p.len()) {
            ("gradational" | "wetting_front", 2..) => {
                if p[0] > p[1] {
                    p.swap(0, 1);
                }
                // a ramp that starts or ends outside the profile is the same
                // line with other levels
                let beyond = if self.shape_type == "gradational" {
                    0.0
                } else {
                    width
                };
                p[0] = reflect(p[0], lo - beyond, hi);
                p[1] = reflect(p[1], lo, hi + beyond);
                if p[0] > p[1] {
                    p.swap(0, 1);
                }
            }
            ("exponential", 2..) => {
                // the levels take the place of the surface value
                p[0] = 1.0;
                let (from, to) = self.rate_limits();
                p[1] = reflect(p[1].abs(), from, to);
            }
            ("abrupt", 1) => p[0] = reflect(p[0], lo, hi),
            ("abrupt" | "peak" | "minimax", 2..) => {
                let used = if self.shape_type == "minimax" { 4 } else { 2 };
                let floor = if self.shape_type == "abrupt" {
                    0.1
                } else {
                    1e-6
                };
                for (i, v) in p.iter_mut().take(used).enumerate() {
                    *v = if i % 2 == 0 {
                        reflect(*v, lo, hi)
                    } else {
                        reflect(v.abs(), floor, (2.0 * width).max(floor))
                    };
                }
            }
            _ => {}
        }
        p
    }

    /// Decay rates that show in this profile
    fn rate_limits(&self) -> (f64, f64) {
        let width = (self.x_range.1 - self.x_range.0).max(1e-9);
        (1e-2 / width, 1e3 / width)
    }

    /// Is parameter `k` where a small step would leave the search range?
    fn at_limit(&self, params: &[f64], k: usize) -> bool {
        let scale = if self.shape_type == "exponential" {
            params[k].abs()
        } else {
            self.x_range.1 - self.x_range.0
        };
        let step = 1e-4 * scale;
        [step, -step].iter().any(|d| {
            let mut p = params.to_vec();
            p[k] += d;
            self.canonical(&p)[k] != p[k]
        })
    }

    /// Shape at the depths of `observed`
    fn shape(&self, params: &[f64]) -> Result<Vec<f64>, String> {
        let mut shape = eval_shape(
            self.shape_type,
            self.x,
            &self.canonical(params),
            self.ascending,
        )?;
        if let Some(i) = self.left_out {
            shape.remove(i);
        }
        Ok(shape)
    }

    fn evaluate(&self, params: &[f64]) -> Result<(Levels, Vec<f64>), String> {
        let shape = self.shape(params)?;
        let levels = if self.shape_type == "uniform" {
            self.y_range
        } else {
            fit_levels(self.observed, &shape)
        };
        let fitted = curve(&shape, levels);
        Ok((levels, fitted))
    }

    fn cost_of(&self, params: &[f64]) -> f64 {
        match self.evaluate(params) {
            Ok((_, fitted)) => {
                let cost = self.objective.cost(self.observed, &fitted, self.x);
                if cost.is_finite() {
                    cost
                } else {
                    REJECTED
                }
            }
            Err(_) => REJECTED,
        }
    }

    /// The level that minimizes the objective of a constant curve
    fn center(&self) -> f64 {
        let n = self.observed.len();
        if self.objective.name() != "MAE" {
            return self.observed.iter().sum::<f64>() / n as f64;
        }
        let mut v = self.observed.to_vec();
        v.sort_by(f64::total_cmp);
        (v[(n - 1) / 2] + v[n / 2]) / 2.0
    }

    /// Cost of shape parameters followed by lower and upper level
    fn cost_with_levels(&self, all: &[f64]) -> f64 {
        let (p, l) = all.split_at(all.len() - 2);
        if l[1] < l[0] {
            return REJECTED;
        }
        match self.shape(p) {
            Ok(shape) => {
                let fitted = curve(&shape, (l[0], l[1]));
                let cost = self.objective.cost(self.observed, &fitted, self.x);
                if cost.is_finite() {
                    cost
                } else {
                    REJECTED
                }
            }
            Err(_) => REJECTED,
        }
    }

    fn steps(&self, params: &[f64]) -> Vec<f64> {
        let width = self.x_range.1 - self.x_range.0;
        params
            .iter()
            .map(|p| (0.1 * p.abs()).max(0.05 * width).max(1e-3))
            .collect()
    }

    /// Nelder-Mead from `start`, restarted once so that a collapsed simplex
    /// does not pass for an optimum
    fn simplex(
        &self,
        start: &[f64],
        steps: &[f64],
        with_levels: bool,
    ) -> Result<(Vec<f64>, bool), String> {
        let size_of = |v: f64| self.objective.cost(&[0.0], &[v], &[0.0]).abs();
        let largest = self.y_range.0.abs().max(self.y_range.1.abs());
        let tolerance = if self.spread > 0.0 {
            // not finer than the rounding errors of data with a large offset
            size_of(self.spread) * (1e-14 * largest / self.spread).max(1e-10)
        } else {
            size_of(1e-14 * largest)
        }
        .max(f64::MIN_POSITIVE);
        let mut best = start.to_vec();
        let mut converged = false;
        for _ in 0..2 {
            let mut points = vec![best.clone()];
            for (i, step) in steps.iter().enumerate() {
                let mut p = best.clone();
                p[i] += step;
                points.push(p);
            }
            let solver = NelderMead::<Vec<f64>, f64>::new(points)
                .with_sd_tolerance(tolerance)
                .map_err(|e| e.to_string())?;
            let search = Search {
                profile: self.clone(),
                with_levels,
            };
            let result = Executor::new(search, solver)
                .configure(|state| state.max_iters(2000))
                .run()
                .map_err(|e| e.to_string())?;
            let state = result.state();
            converged = matches!(
                state.get_termination_status(),
                TerminationStatus::Terminated(TerminationReason::SolverConverged)
            );
            if let Some(p) = state.get_best_param() {
                best = p.clone();
            }
        }
        Ok((best, converged))
    }

    /// Decay rate of "exponential": scan the range, then narrow the best interval
    fn decay_rate(&self, start: &[f64]) -> Vec<f64> {
        let with_rate = |log_rate: f64| {
            let mut p = start.to_vec();
            p[1] = log_rate.exp();
            p
        };
        let limits = self.rate_limits();
        let (from, to, n) = (limits.0.ln(), limits.1.ln(), 60);
        let step = (to - from) / n as f64;
        let best = (0..=n)
            .map(|i| from + i as f64 * step)
            .map(|r| (r, self.cost_of(&with_rate(r))))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map_or(from, |b| b.0);
        // golden section
        let ratio = (5.0_f64.sqrt() - 1.0) / 2.0;
        let (mut a, mut b) = (best - step, best + step);
        for _ in 0..50 {
            let (c, d) = (b - ratio * (b - a), a + ratio * (b - a));
            if self.cost_of(&with_rate(c)) <= self.cost_of(&with_rate(d)) {
                b = d;
            } else {
                a = c;
            }
        }
        with_rate((a + b) / 2.0)
    }

    /// Starting points that cover the profile, for shapes with several optima
    fn candidates(&self, start: &[f64]) -> Vec<Vec<f64>> {
        let (lo, hi) = self.x_range;
        let width = hi - lo;
        // closer together near the ends, where a narrow transition has few depths
        let at = [
            0.0, 0.02, 0.05, 0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875, 0.95, 0.98, 1.0,
        ]
        .map(|k| lo + width * k);
        let widths = [width / 40.0, width / 15.0, width / 6.0, width / 2.5];
        let mut out: Vec<Vec<f64>> = Vec::new();
        match self.shape_type {
            "gradational" | "wetting_front" => {
                for i in 0..at.len() {
                    for j in (i + 1)..at.len() {
                        out.push(vec![at[i], at[j]]);
                    }
                }
            }
            "abrupt" | "peak" => {
                // a thin layer shows only from a center close to it
                let between = (1..24).map(|k| lo + width * k as f64 / 24.0);
                for center in at.into_iter().chain(between) {
                    out.extend(widths.iter().map(|&w| vec![center, w]));
                }
            }
            "minimax" => {
                for i in 0..at.len() {
                    for j in (0..at.len()).filter(|&j| j != i) {
                        for w in &widths[1..3] {
                            out.push(vec![at[i], *w, at[j], *w]);
                        }
                    }
                }
            }
            _ => {}
        }
        // parameters that the shapes do not use yet are passed through
        for p in &mut out {
            let used = p.len();
            p.extend(start.iter().skip(used));
        }
        out
    }

    /// The best candidates that differ: the best one for each width of a single
    /// layer, else the best three from different parts of the profile
    fn best_candidates(&self, start: &[f64]) -> Vec<Vec<f64>> {
        let tenth = (self.x_range.1 - self.x_range.0) / 10.0;
        let (at, apart, most): (&[usize], f64, usize) = match self.shape_type {
            "minimax" => (&[0, 2], tenth, 3),
            "abrupt" | "peak" => (&[1], 0.0, 4),
            _ => (&[0, 1], tenth, 3),
        };
        let mut all: Vec<(f64, Vec<f64>)> = self
            .candidates(start)
            .into_iter()
            .map(|p| (self.cost_of(&p), p))
            .collect();
        all.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut chosen: Vec<Vec<f64>> = Vec::new();
        for (_, p) in all {
            let is_new = |q: &Vec<f64>| at.iter().any(|&k| (p[k] - q[k]).abs() > apart);
            if chosen.iter().all(is_new) {
                chosen.push(p);
                if chosen.len() == most {
                    break;
                }
            }
        }
        chosen
    }

    /// Best shape parameters: near `start` only, or over the whole profile
    fn search(&self, start: &[f64], whole_profile: bool) -> Result<OptimResult, String> {
        if !start.iter().all(|v| v.is_finite()) {
            return Err("starting parameters must be finite".to_string());
        }
        // argmin panics when a cost fails, so report bad parameters here
        self.shape(start)?;

        let (params, mut converged) = match (self.shape_type, start.len()) {
            ("uniform", _) => {
                let (lo, hi) = self.y_range;
                let level = if hi > lo {
                    (self.center() - lo) / (hi - lo)
                } else {
                    0.5
                };
                let mut p = start.to_vec();
                p[0] = if self.ascending { level } else { 1.0 - level };
                (p, true)
            }
            ("exponential", _) => (self.decay_rate(start), true),
            // a hard step changes the fit only at the depths of the data
            ("abrupt", 1) => {
                let best = self
                    .x
                    .iter()
                    .map(|&d| (d, self.cost_of(&[d])))
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map_or(start[0], |b| b.0);
                (vec![best], true)
            }
            _ => {
                let mut starts = vec![start.to_vec()];
                if whole_profile {
                    starts.extend(self.best_candidates(start));
                }
                let mut best: Option<(f64, Vec<f64>, bool)> = None;
                let ramp = matches!(self.shape_type, "gradational" | "wetting_front");
                for (i, s) in starts.iter().enumerate() {
                    let mut steps = self.steps(s);
                    if ramp && i > 0 {
                        // small first steps for a narrow transition
                        let step = (s[1] - s[0]) / 4.0;
                        steps[..2].fill(step);
                    }
                    let (p, converged) = self.simplex(s, &steps, false)?;
                    let cost = self.cost_of(&p);
                    if best.as_ref().map_or(true, |b| cost < b.0) {
                        best = Some((cost, p, converged));
                    }
                }
                best.map(|b| (b.1, b.2)).ok_or("no starting point")?
            }
        };
        let params = self.canonical(&params);
        let (mut levels, mut fitted) = self.evaluate(&params)?;
        let mut params = params;
        if self.objective.name() == "MAE" && self.shape_type != "uniform" {
            // the levels above are the least-squares ones: move all together
            let mut all = params.clone();
            all.extend([levels.0, levels.1]);
            let steps = self
                .steps(&params)
                .into_iter()
                .chain([0.05 * self.spread; 2])
                .collect::<Vec<f64>>();
            let (best, together) = self.simplex(&all, &steps, true)?;
            converged = together;
            let (p, l) = best.split_at(params.len());
            params = self.canonical(p);
            levels = (l[0], l[1]);
            fitted = curve(&self.shape(p)?, levels);
        }
        // parameters that the shape does not use keep their value
        let used = match self.shape_type {
            "uniform" => 1,
            "minimax" => 4,
            _ => 2,
        }
        .min(params.len());
        params[used..].copy_from_slice(&start[used..]);
        let final_cost = self.objective.cost(self.observed, &fitted, self.x);
        let varies = self.spread > 1e-12 * self.y_range.0.abs().max(self.y_range.1.abs());
        let (low, high) = value_range(&fitted);
        let flat = varies && self.shape_type != "uniform" && high - low <= 1e-6 * self.spread;
        Ok(OptimResult {
            params,
            levels,
            final_cost,
            converged: converged && fitted.iter().all(|v| v.is_finite()) && !flat,
            flat,
            fitted,
            uncertainty: None,
        })
    }
}

struct Search<'a> {
    profile: Profile<'a>,
    with_levels: bool,
}

impl CostFunction for Search<'_> {
    type Param = Vec<f64>;
    type Output = f64;

    fn cost(&self, param: &Self::Param) -> Result<Self::Output, Error> {
        Ok(if self.with_levels {
            self.profile.cost_with_levels(param)
        } else {
            self.profile.cost_of(param)
        })
    }
}

/// Fit a shape and its levels, searching the whole profile and near `initial_params`
pub fn fit_shape(
    observed: &[f64],
    x: &[f64],
    initial_params: &[f64],
    shape_type: &str,
    ascending: bool,
    objective: Arc<dyn ObjectiveFunction>,
) -> Result<OptimResult, String> {
    Profile::new(observed, x, shape_type, ascending, objective)?.search(initial_params, true)
}

/// Refit perturbed data near an existing fit; "uniform" keeps its range
pub fn refit_shape(
    observed: &[f64],
    x: &[f64],
    fit: &OptimResult,
    shape_type: &str,
    ascending: bool,
    objective: Arc<dyn ObjectiveFunction>,
) -> Result<OptimResult, String> {
    let mut profile = Profile::new(observed, x, shape_type, ascending, objective)?;
    profile.y_range = fit.levels;
    profile.search(&fit.params, false)
}

/// `fit_shape` with standard errors by "hessian", "fisher" or "jackknife"
///
/// A failed estimate leaves `uncertainty` empty; the caller reports it.
pub fn optimize_with_uncertainty(
    observed: &[f64],
    x: &[f64],
    initial_params: &[f64],
    shape_type: &str,
    ascending: bool,
    objective: Arc<dyn ObjectiveFunction>,
    uncertainty_method: &str,
) -> Result<OptimResult, String> {
    let profile = Profile::new(observed, x, shape_type, ascending, objective)?;
    let mut fit = profile.search(initial_params, true)?;
    fit.uncertainty = match (uncertainty_method, shape_type) {
        ("hessian", _) => least_squares_uncertainty(&profile, &fit, true).ok(),
        // the jackknife of a mean is its usual standard error
        ("fisher", _) | ("jackknife", "uniform") => {
            least_squares_uncertainty(&profile, &fit, false).ok()
        }
        ("jackknife", _) => jackknife_uncertainty(&profile, &fit).ok(),
        _ => None,
    };
    Ok(fit)
}

/// Least-squares covariance `s^2 A^-1` of the parameters and levels
///
/// `A` is half the Hessian of the sum of squared errors, or `J^T J` (Fisher).
/// Parameters without effect on the curve, or at a limit of their search range,
/// get a standard error of NaN; the others are then conditional on them.
fn least_squares_uncertainty(
    profile: &Profile,
    fit: &OptimResult,
    second_derivatives: bool,
) -> Result<UncertaintyResult, String> {
    let n_params = fit.params.len();
    let uniform = profile.shape_type == "uniform";
    let mut at = fit.params.clone();
    at.extend([fit.levels.0, fit.levels.1]);

    // residuals and Jacobian for parameters followed by lower and upper level
    let model = |v: &[f64]| -> Result<(Vec<f64>, Vec<Vec<f64>>), String> {
        let (p, l) = v.split_at(n_params);
        let shape = eval_shape(profile.shape_type, profile.x, p, profile.ascending)?;
        let slopes = eval_shape_gradient(profile.shape_type, profile.x, p, profile.ascending)?;
        let residuals = curve(&shape, (l[0], l[1]))
            .iter()
            .zip(profile.observed)
            .map(|(f, o)| f - o)
            .collect();
        let jacobian = shape
            .iter()
            .zip(slopes)
            .map(|(s, slope)| {
                let mut row: Vec<f64> = (0..n_params)
                    .map(|k| slope.get(k).map_or(0.0, |d| d * (l[1] - l[0])))
                    .collect();
                row.extend(if uniform { [0.0, 0.0] } else { [1.0 - s, *s] });
                row
            })
            .collect();
        Ok((residuals, jacobian))
    };

    let (residuals, jacobian) = model(&at)?;
    let size = |k: usize| jacobian.iter().map(|row| row[k].abs()).fold(0.0, f64::max);
    let steps: Vec<f64> = at.iter().map(|v| 1e-6 * (1.0 + v.abs())).collect();
    // a column that moves the curve by less than rounding is not estimated
    let used: Vec<usize> = (0..at.len())
        .filter(|&k| size(k) * at[k].abs().max(1.0) > 1e-9 * profile.spread)
        .filter(|&k| k >= n_params || !profile.at_limit(&fit.params, k))
        .collect();
    let (n, m) = (profile.observed.len(), used.len());
    if m == 0 || (!uniform && !used.contains(&n_params)) || n <= m {
        return Err("too little information for standard errors".to_string());
    }
    if !(0..n_params).any(|k| used.contains(&k)) {
        return Err("no shape parameter can be estimated".to_string());
    }

    let mut a = vec![vec![0.0; m]; m];
    // a ramp has kinks at its ends, where second derivatives mean nothing
    if second_derivatives && profile.shape_type != "gradational" {
        let half_gradient = |v: &[f64]| -> Result<Vec<f64>, String> {
            let (r, j) = model(v)?;
            Ok(used
                .iter()
                .map(|&k| r.iter().zip(&j).map(|(ri, row)| ri * row[k]).sum())
                .collect())
        };
        for (c, &k) in used.iter().enumerate() {
            let (mut up, mut down) = (at.clone(), at.clone());
            up[k] += steps[k];
            down[k] -= steps[k];
            let (g_up, g_down) = (half_gradient(&up)?, half_gradient(&down)?);
            for i in 0..m {
                // average with the transpose to keep the matrix symmetric
                let d = (g_up[i] - g_down[i]) / (2.0 * steps[k]);
                a[i][c] += 0.5 * d;
                a[c][i] += 0.5 * d;
            }
        }
    } else {
        for row in &jacobian {
            for i in 0..m {
                for k in 0..m {
                    a[i][k] += row[used[i]] * row[used[k]];
                }
            }
        }
    }
    let variance = residuals.iter().map(|r| r * r).sum::<f64>() / (n - m) as f64;
    let covariance = covariance_from_curvature(&a, variance)?;
    let mut full = vec![vec![f64::NAN; at.len()]; at.len()];
    for i in 0..m {
        for k in 0..m {
            full[used[i]][used[k]] = covariance[i][k];
        }
    }
    Ok(UncertaintyResult::new(full, n_params))
}

/// Jackknife covariance: refit without each observation in turn
fn jackknife_uncertainty(
    profile: &Profile,
    fit: &OptimResult,
) -> Result<UncertaintyResult, String> {
    let n = profile.observed.len();
    let refits = (0..n)
        .into_par_iter()
        .map(|i| {
            let mut others = profile.observed.to_vec();
            others.remove(i);
            let r = Profile {
                observed: &others,
                left_out: Some(i),
                ..profile.clone()
            }
            .search(&fit.params, false)?;
            if !r.converged {
                return Err("a refit did not converge".to_string());
            }
            let mut v = r.params;
            v.extend([r.levels.0, r.levels.1]);
            Ok(v)
        })
        .collect::<Result<Vec<Vec<f64>>, String>>()?;

    let m = fit.params.len() + 2;
    let mean: Vec<f64> = (0..m)
        .map(|k| refits.iter().map(|v| v[k]).sum::<f64>() / n as f64)
        .collect();
    let scale = (n - 1) as f64 / n as f64;
    let mut covariance = vec![vec![0.0; m]; m];
    for v in &refits {
        for i in 0..m {
            for k in 0..m {
                covariance[i][k] += scale * (v[i] - mean[i]) * (v[k] - mean[k]);
            }
        }
    }
    for i in 0..fit.params.len() {
        if profile.at_limit(&fit.params, i) {
            for k in 0..m {
                covariance[i][k] = f64::NAN;
                covariance[k][i] = f64::NAN;
            }
        }
    }
    Ok(UncertaintyResult::new(covariance, fit.params.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_create_objective_rmse() {
        let result = create_objective("rmse");
        assert!(result.is_ok());
        let obj = result.unwrap();
        assert_eq!(obj.name(), "RMSE");
    }

    #[test]
    fn test_create_objective_sse() {
        let result = create_objective("sse");
        assert!(result.is_ok());
        let obj = result.unwrap();
        assert_eq!(obj.name(), "SSE");
    }

    #[test]
    fn test_create_objective_unknown() {
        let result = create_objective("unknown_objective");
        assert!(result.is_err());
    }

    #[test]
    fn test_rmse_objective() {
        let obs = vec![1.0, 2.0, 3.0];
        let pred = vec![1.1, 2.1, 3.1];
        let depths = vec![1.0, 2.0, 3.0];
        let obj = RmseObjective;
        let cost = obj.cost(&obs, &pred, &depths);
        assert!((cost - 0.1).abs() < 1e-10);
    }

    #[test]
    fn test_sse_objective() {
        let obs = vec![1.0, 2.0, 3.0];
        let pred = vec![1.1, 2.1, 3.1];
        let depths = vec![1.0, 2.0, 3.0];
        let obj = SseObjective;
        let cost = obj.cost(&obs, &pred, &depths);
        assert!((cost - 0.03).abs() < 1e-10);
    }

    #[test]
    fn test_mae_objective() {
        let obs = vec![1.0, 2.0, 3.0];
        let pred = vec![1.1, 2.1, 3.1];
        let depths = vec![1.0, 2.0, 3.0];
        let obj = MaeObjective;
        let cost = obj.cost(&obs, &pred, &depths);
        assert!((cost - 0.1).abs() < 1e-10);
    }

    #[test]
    fn test_recommend_algorithm_updated() {
        // Test new recommendation logic with all algorithms
        // 1D problem -> Nelder-Mead
        assert_eq!(
            recommend_algorithm(1, 100, "rmse"),
            AlgorithmType::NelderMead
        );

        // 2-3 params, smooth -> L-BFGS
        assert_eq!(recommend_algorithm(2, 100, "rmse"), AlgorithmType::LBFGS);
        assert_eq!(recommend_algorithm(3, 100, "sse"), AlgorithmType::LBFGS);

        // 2-3 params, complex -> Nelder-Mead
        assert_eq!(
            recommend_algorithm(2, 100, "huber"),
            AlgorithmType::NelderMead
        );

        // 4 params, smooth -> L-BFGS
        assert_eq!(recommend_algorithm(4, 100, "rmse"), AlgorithmType::LBFGS);

        // 4 params, complex -> Particle Swarm
        assert_eq!(
            recommend_algorithm(4, 100, "quantile"),
            AlgorithmType::ParticleSwarm
        );

        // 5+ params -> Particle Swarm
        assert_eq!(
            recommend_algorithm(5, 100, "rmse"),
            AlgorithmType::ParticleSwarm
        );
        assert_eq!(
            recommend_algorithm(6, 100, "huber"),
            AlgorithmType::ParticleSwarm
        );
    }

    fn rmse_objective() -> Arc<dyn ObjectiveFunction> {
        create_objective("rmse").unwrap()
    }

    #[test]
    fn levels_match_a_regression_line_and_never_flip() {
        let (lower, upper) = fit_levels(&[1.0, 2.0, 6.0], &[0.0, 0.5, 1.0]);
        assert!((lower - 0.5).abs() < 1e-12 && (upper - 5.5).abs() < 1e-12);
        assert_eq!(fit_levels(&[3.0, 2.0, 1.0], &[0.0, 0.5, 1.0]), (2.0, 2.0));
    }

    #[test]
    fn exact_curves_are_recovered_from_a_poor_start() {
        let x: Vec<f64> = (1..=200).map(f64::from).collect();
        let cases: [(&str, &[f64], &[f64]); 5] = [
            ("gradational", &[40.0, 120.0], &[100.0, 20.0]),
            ("wetting_front", &[40.0, 120.0], &[180.0, 190.0]),
            ("abrupt", &[90.0, 8.0], &[10.0, 1.0]),
            ("peak", &[90.0, 25.0], &[10.0, 2.0]),
            ("exponential", &[1.0, 0.02], &[1.0, 0.5]),
        ];
        for (shape, truth, start) in cases {
            for ascending in [true, false] {
                let s = eval_shape(shape, &x, truth, ascending).unwrap();
                let y = curve(&s, (10.0, 40.0));
                let fit = fit_shape(&y, &x, start, shape, ascending, rmse_objective()).unwrap();
                assert!(fit.converged, "{shape}");
                assert!((fit.levels.0 - 10.0).abs() < 0.01, "{shape} {fit:?}");
                assert!((fit.levels.1 - 40.0).abs() < 0.01, "{shape} {fit:?}");
                for (p, t) in fit.params.iter().zip(truth) {
                    assert!((p / t - 1.0).abs() < 1e-3, "{shape} {:?}", fit.params);
                }
            }
        }
    }

    #[test]
    fn no_objective_reverses_a_shape() {
        let x: Vec<f64> = (1..=100).map(f64::from).collect();
        for shape in ["exponential", "gradational", "wetting_front", "abrupt"] {
            for start in [[1.0, 0.02], [-1.0, 0.02], [40.0, 42.0], [42.0, 40.0]] {
                let s = eval_shape(shape, &x, &[30.0, 60.0], true).unwrap();
                let s = if shape == "exponential" {
                    eval_shape(shape, &x, &[1.0, 0.03], true).unwrap()
                } else {
                    s
                };
                let y: Vec<f64> = (0..100)
                    .map(|i| 40.0 - 30.0 * s[i] + ((i * 37) % 11) as f64 / 5.0)
                    .collect();
                for objective in ["rmse", "sse", "mae", "r2"] {
                    let run = |up| {
                        let o = create_objective(objective).unwrap();
                        fit_shape(&y, &x, &start, shape, up, o).unwrap()
                    };
                    let (wrong, right) = (run(true), run(false));
                    assert!(
                        wrong.flat && !wrong.converged,
                        "{shape} {objective} {wrong:?}"
                    );
                    assert!(right.converged && right.levels.1 - right.levels.0 > 20.0);
                }
            }
        }
    }

    #[test]
    fn narrow_transitions_at_the_ends_are_found() {
        let x: Vec<f64> = (1..=100).map(f64::from).collect();
        for (shape, truth) in [
            ("wetting_front", [1.0, 3.0]),
            ("wetting_front", [96.0, 100.0]),
            ("wetting_front", [97.3, 100.0]),
            ("gradational", [90.0, 98.0]),
            ("gradational", [94.0, 96.0]),
            ("peak", [98.0, 2.0]),
            ("peak", [98.0, 8.0]),
            ("peak", [2.0, 2.0]),
        ] {
            let s = eval_shape(shape, &x, &truth, true).unwrap();
            let y = curve(&s, (10.0, 40.0));
            for start in [[20.0, 80.0], [50.0, 15.0]] {
                let f = fit_shape(&y, &x, &start, shape, true, rmse_objective()).unwrap();
                assert!(
                    f.final_cost < 1e-3,
                    "{shape} {truth:?} {start:?} {:?}",
                    f.params
                );
            }
        }
    }

    #[test]
    fn a_thin_layer_is_found() {
        let x: Vec<f64> = (1..=150).map(f64::from).collect();
        let y: Vec<f64> = (0..150)
            .map(|i| match i {
                0..=64 => 20.0,
                65..=74 => 8.0,
                _ => 24.0,
            })
            .collect();
        for start in [[75.0, 20.0, 0.0], [70.0, 15.0, 0.0], [20.0, 5.0, 0.0]] {
            let f = fit_shape(&y, &x, &start, "peak", false, rmse_objective()).unwrap();
            assert!((f.params[0] - 70.1).abs() < 0.5, "{start:?} {:?}", f.params);
            assert_eq!(f.params[2], 0.0);
        }
    }

    #[test]
    fn parameters_at_a_limit_have_no_standard_error() {
        // the ramp starts at the surface and the peak lies above it
        let x: Vec<f64> = (1..=100).map(f64::from).collect();
        let noise = |i: usize| ((i * 37) % 11) as f64 / 5.0 - 1.0;
        let ramp: Vec<f64> = (0..100)
            .map(|i| 10.0 + 30.0 * (x[i] / 60.0).min(1.0) + noise(i))
            .collect();
        let peak: Vec<f64> = (0..100)
            .map(|i| 10.0 + 30.0 * (-((x[i] + 15.0) / 30.0_f64).powi(2) / 2.0).exp() + noise(i))
            .collect();
        for (shape, y) in [("gradational", &ramp), ("peak", &peak)] {
            let run = |method: &str| {
                optimize_with_uncertainty(
                    y,
                    &x,
                    &[20.0, 50.0],
                    shape,
                    true,
                    rmse_objective(),
                    method,
                )
                .unwrap()
            };
            assert!((run("none").params[0] - 1.0).abs() < 1e-3, "{shape}");
            for method in ["hessian", "fisher", "jackknife"] {
                let se = run(method).uncertainty.unwrap().std_errors;
                assert!(se[0].is_nan() && se[1] > 0.1, "{shape} {method} {se:?}");
            }
        }
    }

    #[test]
    fn the_scale_of_the_data_does_not_matter() {
        let x: Vec<f64> = (1..=100).map(f64::from).collect();
        let y: Vec<f64> = (0..100)
            .map(|i| ((x[i] - 50.0) / 9.0).tanh() + ((i * 37) % 11) as f64 / 20.0)
            .collect();
        let run = |(k, offset): (f64, f64)| {
            let y: Vec<f64> = y.iter().map(|v| v * k + offset).collect();
            let o = create_objective("sse").unwrap();
            fit_shape(&y, &x, &[20.0, 90.0], "wetting_front", true, o).unwrap()
        };
        let reference = run((1.0, 0.0)).params;
        for k in [(1e-8, 0.0), (1e8, 0.0), (1.0, 1e7)] {
            for (a, b) in run(k).params.iter().zip(&reference) {
                assert!((a - b).abs() < 1e-2, "{k:?} {a} {b}");
            }
        }
    }

    #[test]
    fn uniform_is_the_mean() {
        for ascending in [true, false] {
            let fit = fit_shape(
                &[10.0, 25.0, 30.0],
                &[1.0, 2.0, 3.0],
                &[0.5],
                "uniform",
                ascending,
                rmse_objective(),
            )
            .unwrap();
            assert!(fit.fitted.iter().all(|f| (f - 65.0 / 3.0).abs() < 1e-9));
        }
    }

    #[test]
    fn bad_input_is_an_error_not_a_panic() {
        let run = |obs: &[f64], init: &[f64]| {
            let x: Vec<f64> = (1..=4).map(f64::from).collect();
            fit_shape(obs, &x, init, "minimax", true, rmse_objective())
        };
        assert!(run(&[1.0, 2.0, 3.0, 4.0], &[1.0, 2.0, 3.0]).is_err());
        assert!(run(&[1.0, 2.0, 3.0], &[1.0, 1.0, 3.0, 1.0]).is_err());
        assert!(run(&[1.0, f64::NAN, 3.0, 4.0], &[1.0, 1.0, 3.0, 1.0]).is_err());
        assert!(run(&[2.0, 2.0, 2.0, 2.0], &[1.0, 1.0, 3.0, 1.0]).is_ok());
    }
}
