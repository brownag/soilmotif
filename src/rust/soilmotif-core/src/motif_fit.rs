//! Allocation-free Levenberg–Marquardt fitting for sigmoid-staircase motifs.

use crate::motif::{evaluate, integral, Motif, MotifError};

const MAX_INV_SIGMA: f64 = 1e6;
const FD_SCALE: f64 = 1e-5;
const INITIAL_DAMPING: f64 = 1e-3;
const MAX_DAMPING_TRIALS: u32 = 12;

/// Fixed-capacity motif parameters; fitting requires `MAX_H >= 2`.
///
/// Only the first `len` values and first `len - 1` bounds and inverse widths
/// are active; trailing entries are ignored. `len == 1` represents a constant.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotifParams<const MAX_H: usize> {
    pub values: [f64; MAX_H],
    pub bounds: [f64; MAX_H],
    pub inv_sigma: [f64; MAX_H],
    pub len: usize,
}

/// Controls the Levenberg–Marquardt motif fit.
///
/// `rel_tolerance` must be positive and finite. A zero iteration limit returns
/// the initial cost and unchanged parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotifFitOptions {
    pub fix_geometry: bool,
    pub max_iterations: u32,
    pub rel_tolerance: f64,
}

/// Observation data accepted by [`fit_motif_1d`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MotifObservations<'a> {
    /// Mean values over depth intervals.
    HorizonMeans {
        tops: &'a [f64],
        bottoms: &'a [f64],
        means: &'a [f64],
    },
    /// Point values at arbitrary depths.
    DepthPoints { z: &'a [f64], values: &'a [f64] },
}

/// Outcome and final unweighted sum-of-squared residuals of a fit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MotifFitReport {
    Converged { iterations: u32, cost: f64 },
    MaxIterations { iterations: u32, cost: f64 },
}

/// Fit a motif to horizon means, updating `params` only when a trial improves
/// the objective. Parameter storage and all solver scratch live on the stack.
pub fn fit_horizon_means<const MAX_H: usize>(
    params: &mut MotifParams<MAX_H>,
    tops: &[f64],
    bottoms: &[f64],
    means: &[f64],
    options: MotifFitOptions,
) -> Result<MotifFitReport, MotifError> {
    fit_observations(
        params,
        MotifObservations::HorizonMeans {
            tops,
            bottoms,
            means,
        },
        options,
    )
}

/// Fit a motif to depth-point observations.
pub fn fit_depth_points<const MAX_H: usize>(
    params: &mut MotifParams<MAX_H>,
    z: &[f64],
    observations: &[f64],
    options: MotifFitOptions,
) -> Result<MotifFitReport, MotifError> {
    fit_observations(
        params,
        MotifObservations::DepthPoints {
            z,
            values: observations,
        },
        options,
    )
}

/// Fit a motif to horizon means or depth-point observations.
pub fn fit_motif_1d<const MAX_H: usize>(
    params: &mut MotifParams<MAX_H>,
    observations: MotifObservations<'_>,
    options: MotifFitOptions,
) -> Result<MotifFitReport, MotifError> {
    fit_observations(params, observations, options)
}

fn fit_observations<const MAX_H: usize>(
    params: &mut MotifParams<MAX_H>,
    observations: MotifObservations<'_>,
    options: MotifFitOptions,
) -> Result<MotifFitReport, MotifError> {
    validate::<MAX_H>(params, observations, options)?;
    let mut current = *params;
    let mut cost = objective(&current, observations)?;
    let convergence_cost = options.rel_tolerance * options.rel_tolerance * cost.max(1.0);
    if cost == 0.0 {
        return Ok(MotifFitReport::Converged {
            iterations: 0,
            cost,
        });
    }

    for iteration in 0..options.max_iterations {
        let parameter_count = parameter_count(&current, options.fix_geometry);
        let mut damping = INITIAL_DAMPING;
        let mut accepted = None;

        for _ in 0..MAX_DAMPING_TRIALS {
            let mut normal = [[[0.0; MAX_H]; MAX_H]; 9];
            let mut rhs = [[0.0; MAX_H]; 3];
            accumulate_normal_equations(
                &current,
                observations,
                options.fix_geometry,
                &mut normal,
                &mut rhs,
            )?;

            for index in 0..parameter_count {
                let slot = parameter_slot(&current, index, options.fix_geometry);
                let diagonal = matrix_get(&normal, slot, slot);
                matrix_set(
                    &mut normal,
                    slot,
                    slot,
                    diagonal + damping * abs(diagonal).max(1e-12),
                );
            }

            if solve(&mut normal, &mut rhs, &current, parameter_count) {
                let mut candidate = current;
                for index in 0..parameter_count {
                    let slot = parameter_slot(&current, index, options.fix_geometry);
                    let delta = rhs[slot.group][slot.index];
                    let value = get_parameter(&candidate, slot);
                    set_parameter(&mut candidate, slot, value + delta);
                }
                clamp_widths(&mut candidate);
                if valid_trial(&candidate, observations.domain()) {
                    if let Ok(candidate_cost) = objective(&candidate, observations) {
                        if candidate_cost.is_finite() && candidate_cost < cost {
                            accepted = Some((candidate, candidate_cost));
                            break;
                        }
                    }
                }
            }
            damping *= 10.0;
        }

        if let Some((candidate, candidate_cost)) = accepted {
            current = candidate;
            cost = candidate_cost;
            let iterations = iteration + 1;
            if cost == 0.0 || cost <= convergence_cost {
                *params = current;
                return Ok(MotifFitReport::Converged { iterations, cost });
            }
        } else {
            if cost <= convergence_cost {
                *params = current;
                return Ok(MotifFitReport::Converged {
                    iterations: iteration + 1,
                    cost,
                });
            }
            *params = current;
            return Ok(MotifFitReport::MaxIterations {
                iterations: iteration + 1,
                cost,
            });
        }
    }

    *params = current;
    Ok(MotifFitReport::MaxIterations {
        iterations: options.max_iterations,
        cost,
    })
}

fn validate<const MAX_H: usize>(
    params: &MotifParams<MAX_H>,
    observations: MotifObservations<'_>,
    options: MotifFitOptions,
) -> Result<(), MotifError> {
    if MAX_H < 2 || params.len == 0 || params.len > MAX_H {
        return Err(MotifError::InvalidDimensions);
    }
    observations.validate()?;
    if !options.rel_tolerance.is_finite() {
        return Err(MotifError::NonFiniteInput);
    }
    if options.rel_tolerance <= 0.0 {
        return Err(MotifError::InvalidFitOptions);
    }
    let transition_count = params.len - 1;
    let motif = Motif {
        vals: &params.values[..params.len],
        bounds: &params.bounds[..transition_count],
        inv_sigma: &params.inv_sigma[..transition_count],
    };
    motif.validate()?;
    if motif.bounds.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(MotifError::InvalidGeometry);
    }
    if motif.inv_sigma.iter().any(|&width| width > MAX_INV_SIGMA) {
        return Err(MotifError::InvalidWidth);
    }
    let domain = observations.domain();
    if motif
        .bounds
        .iter()
        .any(|&bound| bound <= domain.0 || bound >= domain.1)
    {
        return Err(MotifError::InvalidGeometry);
    }
    if objective(params, observations)?.is_finite() {
        Ok(())
    } else {
        Err(MotifError::NonFiniteInput)
    }
}

impl MotifObservations<'_> {
    fn validate(self) -> Result<(), MotifError> {
        match self {
            Self::HorizonMeans {
                tops,
                bottoms,
                means,
            } => {
                if tops.is_empty() || tops.len() != bottoms.len() || tops.len() != means.len() {
                    return Err(MotifError::InvalidDimensions);
                }
                if !tops
                    .iter()
                    .chain(bottoms)
                    .chain(means)
                    .all(|value| value.is_finite())
                {
                    return Err(MotifError::NonFiniteInput);
                }
                if tops
                    .iter()
                    .zip(bottoms)
                    .any(|(&top, &bottom)| top >= bottom)
                {
                    return Err(MotifError::InvalidFitData);
                }
            }
            Self::DepthPoints { z, values } => {
                if z.is_empty() || z.len() != values.len() {
                    return Err(MotifError::InvalidDimensions);
                }
                if !z.iter().chain(values).all(|value| value.is_finite()) {
                    return Err(MotifError::NonFiniteInput);
                }
            }
        }
        Ok(())
    }

    fn len(self) -> usize {
        match self {
            Self::HorizonMeans { tops, .. } => tops.len(),
            Self::DepthPoints { z, .. } => z.len(),
        }
    }

    fn domain(self) -> (f64, f64) {
        match self {
            Self::HorizonMeans { tops, bottoms, .. } => {
                let mut low = tops[0];
                let mut high = bottoms[0];
                for (&top, &bottom) in tops.iter().zip(bottoms) {
                    low = low.min(top);
                    high = high.max(bottom);
                }
                (low, high)
            }
            Self::DepthPoints { z, .. } => {
                let mut low = z[0];
                let mut high = z[0];
                for &depth in z.iter().skip(1) {
                    low = low.min(depth);
                    high = high.max(depth);
                }
                (low, high)
            }
        }
    }

    fn residual<const MAX_H: usize>(
        self,
        params: &MotifParams<MAX_H>,
        index: usize,
    ) -> Result<f64, MotifError> {
        let transitions = params.len - 1;
        let motif = Motif {
            vals: &params.values[..params.len],
            bounds: &params.bounds[..transitions],
            inv_sigma: &params.inv_sigma[..transitions],
        };
        let residual = match self {
            Self::HorizonMeans {
                tops,
                bottoms,
                means,
            } => {
                integral(tops[index], bottoms[index], motif)? / (bottoms[index] - tops[index])
                    - means[index]
            }
            Self::DepthPoints { z, values } => evaluate(z[index], motif)? - values[index],
        };
        if residual.is_finite() {
            Ok(residual)
        } else {
            Err(MotifError::NonFiniteInput)
        }
    }
}

fn objective<const MAX_H: usize>(
    params: &MotifParams<MAX_H>,
    observations: MotifObservations<'_>,
) -> Result<f64, MotifError> {
    let mut cost = 0.0;
    for index in 0..observations.len() {
        let residual = observations.residual(params, index)?;
        cost += residual * residual;
        if !cost.is_finite() {
            return Err(MotifError::NonFiniteInput);
        }
    }
    Ok(cost)
}

#[derive(Clone, Copy)]
struct Slot {
    group: usize,
    index: usize,
}

fn parameter_count<const MAX_H: usize>(params: &MotifParams<MAX_H>, fix_geometry: bool) -> usize {
    if fix_geometry {
        params.len
    } else {
        3 * params.len - 2
    }
}

fn parameter_slot<const MAX_H: usize>(
    params: &MotifParams<MAX_H>,
    parameter: usize,
    fix_geometry: bool,
) -> Slot {
    if parameter < params.len {
        Slot {
            group: 0,
            index: parameter,
        }
    } else if fix_geometry || parameter < 2 * params.len - 1 {
        Slot {
            group: 1,
            index: parameter - params.len,
        }
    } else {
        Slot {
            group: 2,
            index: parameter - (2 * params.len - 1),
        }
    }
}

fn get_parameter<const MAX_H: usize>(params: &MotifParams<MAX_H>, slot: Slot) -> f64 {
    match slot.group {
        0 => params.values[slot.index],
        1 => params.bounds[slot.index],
        _ => params.inv_sigma[slot.index],
    }
}

fn set_parameter<const MAX_H: usize>(params: &mut MotifParams<MAX_H>, slot: Slot, value: f64) {
    match slot.group {
        0 => params.values[slot.index] = value,
        1 => params.bounds[slot.index] = value,
        _ => params.inv_sigma[slot.index] = value,
    }
}

fn finite_difference_step<const MAX_H: usize>(
    params: &MotifParams<MAX_H>,
    slot: Slot,
    domain: (f64, f64),
) -> (f64, bool) {
    let value = get_parameter(params, slot);
    let base = FD_SCALE * abs(value).max(1.0);
    if slot.group == 0 {
        return (base, true);
    }
    if slot.group == 1 {
        let left = if slot.index == 0 {
            value - domain.0
        } else {
            value - params.bounds[slot.index - 1]
        };
        let right = if slot.index + 1 == params.len - 1 {
            domain.1 - value
        } else {
            params.bounds[slot.index + 1] - value
        };
        return (base.min(0.45 * left.min(right)), true);
    }

    if value >= base && value <= MAX_INV_SIGMA - base {
        (base, true)
    } else if value < base {
        (base.min(MAX_INV_SIGMA - value), false)
    } else {
        (base.min(value), false)
    }
}

fn perturbed_residual<const MAX_H: usize>(
    params: &MotifParams<MAX_H>,
    slot: Slot,
    delta: f64,
    observations: MotifObservations<'_>,
    index: usize,
) -> Result<f64, MotifError> {
    let mut perturbed = *params;
    set_parameter(&mut perturbed, slot, get_parameter(params, slot) + delta);
    observations.residual(&perturbed, index)
}

fn accumulate_normal_equations<const MAX_H: usize>(
    params: &MotifParams<MAX_H>,
    observations: MotifObservations<'_>,
    fix_geometry: bool,
    normal: &mut [[[f64; MAX_H]; MAX_H]; 9],
    rhs: &mut [[f64; MAX_H]; 3],
) -> Result<(), MotifError> {
    let count = parameter_count(params, fix_geometry);
    let domain = observations.domain();

    for observation in 0..observations.len() {
        let base = observations.residual(params, observation)?;
        let mut derivatives = [[0.0; MAX_H]; 3];
        for parameter in 0..count {
            let slot = parameter_slot(params, parameter, fix_geometry);
            let (step, central) = finite_difference_step(params, slot, domain);
            if step <= 0.0 || !step.is_finite() {
                return Err(MotifError::InvalidGeometry);
            }
            let derivative = if central {
                let plus = perturbed_residual(params, slot, step, observations, observation)?;
                let minus = perturbed_residual(params, slot, -step, observations, observation)?;
                (plus - minus) / (2.0 * step)
            } else if get_parameter(params, slot) <= MAX_INV_SIGMA / 2.0 {
                let plus = perturbed_residual(params, slot, step, observations, observation)?;
                (plus - base) / step
            } else {
                let minus = perturbed_residual(params, slot, -step, observations, observation)?;
                (base - minus) / step
            };
            if !derivative.is_finite() {
                return Err(MotifError::NonFiniteInput);
            }
            derivatives[slot.group][slot.index] = derivative;
            rhs[slot.group][slot.index] -= derivative * base;
        }

        for row in 0..count {
            let row_slot = parameter_slot(params, row, fix_geometry);
            for col in 0..=row {
                let col_slot = parameter_slot(params, col, fix_geometry);
                let value = derivatives[row_slot.group][row_slot.index]
                    * derivatives[col_slot.group][col_slot.index];
                matrix_set(
                    normal,
                    row_slot,
                    col_slot,
                    matrix_get(normal, row_slot, col_slot) + value,
                );
                if row != col {
                    matrix_set(
                        normal,
                        col_slot,
                        row_slot,
                        matrix_get(normal, col_slot, row_slot) + value,
                    );
                }
            }
        }
    }
    Ok(())
}

fn matrix_get<const MAX_H: usize>(
    matrix: &[[[f64; MAX_H]; MAX_H]; 9],
    row: Slot,
    col: Slot,
) -> f64 {
    matrix[row.group * 3 + col.group][row.index][col.index]
}

fn matrix_set<const MAX_H: usize>(
    matrix: &mut [[[f64; MAX_H]; MAX_H]; 9],
    row: Slot,
    col: Slot,
    value: f64,
) {
    matrix[row.group * 3 + col.group][row.index][col.index] = value;
}

fn solve<const MAX_H: usize>(
    matrix: &mut [[[f64; MAX_H]; MAX_H]; 9],
    rhs: &mut [[f64; MAX_H]; 3],
    params: &MotifParams<MAX_H>,
    count: usize,
) -> bool {
    for column in 0..count {
        let mut pivot_row = column;
        let mut pivot_abs = abs(matrix_get(
            matrix,
            parameter_slot(params, column, false),
            parameter_slot(params, column, false),
        ));
        for row in column + 1..count {
            let row_slot = parameter_slot(params, row, false);
            let col_slot = parameter_slot(params, column, false);
            let candidate = abs(matrix_get(matrix, row_slot, col_slot));
            if candidate > pivot_abs {
                pivot_abs = candidate;
                pivot_row = row;
            }
        }
        if !pivot_abs.is_finite() || pivot_abs <= f64::EPSILON * 1e-12 {
            return false;
        }
        if pivot_row != column {
            let a = parameter_slot(params, pivot_row, false);
            let b = parameter_slot(params, column, false);
            for col in 0..count {
                let col_slot = parameter_slot(params, col, false);
                let av = matrix_get(matrix, a, col_slot);
                let bv = matrix_get(matrix, b, col_slot);
                matrix_set(matrix, a, col_slot, bv);
                matrix_set(matrix, b, col_slot, av);
            }
            let rhs_a = rhs[a.group][a.index];
            rhs[a.group][a.index] = rhs[b.group][b.index];
            rhs[b.group][b.index] = rhs_a;
        }

        let pivot_slot = parameter_slot(params, column, false);
        let pivot = matrix_get(matrix, pivot_slot, pivot_slot);
        for row in column + 1..count {
            let row_slot = parameter_slot(params, row, false);
            let factor = matrix_get(matrix, row_slot, pivot_slot) / pivot;
            matrix_set(matrix, row_slot, pivot_slot, 0.0);
            for col in column + 1..count {
                let col_slot = parameter_slot(params, col, false);
                let value = matrix_get(matrix, row_slot, col_slot)
                    - factor * matrix_get(matrix, pivot_slot, col_slot);
                matrix_set(matrix, row_slot, col_slot, value);
            }
            rhs[row_slot.group][row_slot.index] -= factor * rhs[pivot_slot.group][pivot_slot.index];
        }
    }

    for row in (0..count).rev() {
        let row_slot = parameter_slot(params, row, false);
        let mut value = rhs[row_slot.group][row_slot.index];
        for col in row + 1..count {
            let col_slot = parameter_slot(params, col, false);
            value -= matrix_get(matrix, row_slot, col_slot) * rhs[col_slot.group][col_slot.index];
        }
        let diagonal = matrix_get(matrix, row_slot, row_slot);
        if !diagonal.is_finite() || diagonal == 0.0 {
            return false;
        }
        rhs[row_slot.group][row_slot.index] = value / diagonal;
        if !rhs[row_slot.group][row_slot.index].is_finite() {
            return false;
        }
    }
    true
}

fn abs(value: f64) -> f64 {
    if value < 0.0 {
        -value
    } else {
        value
    }
}

fn clamp_widths<const MAX_H: usize>(params: &mut MotifParams<MAX_H>) {
    for width in &mut params.inv_sigma[..params.len - 1] {
        *width = width.clamp(0.0, MAX_INV_SIGMA);
    }
}

fn valid_trial<const MAX_H: usize>(params: &MotifParams<MAX_H>, domain: (f64, f64)) -> bool {
    params.values[..params.len]
        .iter()
        .all(|value| value.is_finite())
        && params.bounds[..params.len - 1]
            .iter()
            .all(|bound| bound.is_finite() && *bound > domain.0 && *bound < domain.1)
        && params.bounds[..params.len - 1]
            .windows(2)
            .all(|pair| pair[0] < pair[1])
        && params.inv_sigma[..params.len - 1]
            .iter()
            .all(|width| width.is_finite() && (0.0..=MAX_INV_SIGMA).contains(width))
}
