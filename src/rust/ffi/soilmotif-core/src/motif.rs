//! Scalar sigmoid-staircase motif evaluation and integration.
//!
//! A motif holds one value below every boundary and one more above each of
//! them. Crossing boundary `bounds[k]` adds the jump `vals[k + 1] - vals[k]`
//! scaled by a logistic function of `(z - bounds[k]) * inv_sigma[k]`. Sigmoid
//! arguments are clamped to `[-20, 20]`: every transition is exactly constant
//! beyond twenty inverse widths from its boundary, and a zero inverse width is
//! the half-step limit. Depths, values, and widths are f64.

use libm::{exp, log1p};

/// Sigmoid arguments are clamped to `[-CLAMP, CLAMP]`.
const CLAMP: f64 = 20.0;

/// Parameters of a sigmoid staircase.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Motif<'a> {
    /// Values below each boundary and above the last one.
    pub vals: &'a [f64],
    /// Nondecreasing transition depths, shared by every value jump.
    pub bounds: &'a [f64],
    /// Nonnegative inverse transition widths, one per boundary.
    pub inv_sigma: &'a [f64],
}

/// Invalid motif parameters or evaluation queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotifError {
    /// `vals` does not hold exactly one more entry than `bounds` and `inv_sigma`.
    InvalidDimensions,
    /// A value, boundary, or inverse width is not finite.
    NonFiniteInput,
    /// Boundaries are decreasing.
    InvalidGeometry,
    /// An inverse width is negative.
    InvalidWidth,
    /// An evaluation point or integration limit is not finite.
    NonFiniteQuery,
    /// Horizon-mean observations do not define valid fitting intervals.
    InvalidFitData,
    /// Fitting options are outside their supported range.
    InvalidFitOptions,
}

impl Motif<'_> {
    /// Check the parameter slices once, ahead of repeated unchecked evaluation.
    pub(crate) fn validate(&self) -> Result<(), MotifError> {
        let Self {
            vals,
            bounds,
            inv_sigma,
        } = *self;
        if vals.len() != bounds.len() + 1 || bounds.len() != inv_sigma.len() {
            return Err(MotifError::InvalidDimensions);
        }
        if !vals
            .iter()
            .chain(bounds)
            .chain(inv_sigma)
            .all(|x| x.is_finite())
        {
            return Err(MotifError::NonFiniteInput);
        }
        if inv_sigma.iter().any(|&width| width < 0.0) {
            return Err(MotifError::InvalidWidth);
        }
        if bounds.windows(2).any(|pair| pair[0] > pair[1]) {
            return Err(MotifError::InvalidGeometry);
        }
        Ok(())
    }
}

/// Evaluate the staircase at depth `z`.
pub fn evaluate(z: f64, motif: Motif<'_>) -> Result<f64, MotifError> {
    motif.validate()?;
    if !z.is_finite() {
        return Err(MotifError::NonFiniteQuery);
    }
    Ok(value(z, motif))
}

/// Evaluate a validated motif at a finite depth.
pub(crate) fn value(z: f64, motif: Motif<'_>) -> f64 {
    let Motif {
        vals,
        bounds,
        inv_sigma,
    } = motif;
    let mut result = vals[0];
    for index in 0..bounds.len() {
        let argument = if inv_sigma[index] == 0.0 {
            // The half step holds at any depth, even one whose offset from
            // the boundary overflows.
            0.0
        } else {
            (z - bounds[index]) * inv_sigma[index]
        };
        result += (vals[index + 1] - vals[index]) * sigmoid(argument);
    }
    result
}

/// Integrate the staircase exactly between two depths.
///
/// The area is the base value times the interval length plus each value jump
/// times the area under its clamped sigmoid. A zero-length interval gives
/// zero, swapping the limits negates the result exactly, and limits of any
/// finite magnitude are integrated without overflowing.
pub fn integral(z0: f64, z1: f64, motif: Motif<'_>) -> Result<f64, MotifError> {
    motif.validate()?;
    if !z0.is_finite() || !z1.is_finite() {
        return Err(MotifError::NonFiniteQuery);
    }
    if z0 == z1 {
        return Ok(0.0);
    }
    let Motif {
        vals,
        bounds,
        inv_sigma,
    } = motif;
    let mut result = scaled_length(vals[0], z0, z1);
    for index in 0..bounds.len() {
        let jump = vals[index + 1] - vals[index];
        result += jump * sigmoid_integral(z0, z1, bounds[index], inv_sigma[index]);
    }
    Ok(result)
}

/// Integrate the staircase by splitting at its boundaries and applying
/// three-point Gauss–Legendre quadrature on each piece.
///
/// Swapping the limits negates the result exactly.
pub fn integral_split_gl3(z0: f64, z1: f64, motif: Motif<'_>) -> Result<f64, MotifError> {
    motif.validate()?;
    if !z0.is_finite() || !z1.is_finite() {
        return Err(MotifError::NonFiniteQuery);
    }
    let (lo, hi) = if z0 <= z1 { (z0, z1) } else { (z1, z0) };
    let mut total = 0.0;
    let mut left = lo;
    // Bounds are nondecreasing, so clamping them keeps the cuts sorted.
    for &boundary in motif.bounds {
        let right = boundary.max(lo).min(hi);
        total += gl3_piece(left, right, motif);
        left = right;
    }
    total += gl3_piece(left, hi, motif);
    Ok(if z0 <= z1 { total } else { -total })
}

/// Logistic function of a sigmoid argument, clamped to `[-CLAMP, CLAMP]`.
fn sigmoid(x: f64) -> f64 {
    let x = x.clamp(-CLAMP, CLAMP);
    if x >= 0.0 {
        1.0 / (1.0 + exp(-x))
    } else {
        let e = exp(x);
        e / (1.0 + e)
    }
}

/// `logaddexp(0, x)`: the softplus antiderivative of the unclamped logistic.
fn softplus(x: f64) -> f64 {
    // `-|x|` by sign: `f64::abs` is missing from `core` on Rust 1.80.
    let negative = if x < 0.0 { x } else { -x };
    x.max(0.0) + log1p(exp(negative))
}

/// `scale * (z1 - z0)`, kept finite when the signed length itself overflows.
fn scaled_length(scale: f64, z0: f64, z1: f64) -> f64 {
    let length = z1 - z0;
    if length.is_finite() {
        scale * length
    } else {
        scale * z1 - scale * z0
    }
}

/// Integral of one clamped sigmoid between two depths.
///
/// This is the x-space primitive difference `(P(x1) - P(x0)) / inv_sigma`,
/// where `P` is softplus for `-CLAMP <= x <= CLAMP` and continues linearly
/// with the clamped sigmoid slopes beyond it. The difference is taken
/// piecewise with the constant tails measured in depths, so extreme limits
/// neither overflow the argument nor subtract two infinite primitives.
fn sigmoid_integral(z0: f64, z1: f64, boundary: f64, inv_sigma: f64) -> f64 {
    if inv_sigma == 0.0 {
        return scaled_length(0.5, z0, z1);
    }
    let (lo, hi) = if z0 <= z1 { (z0, z1) } else { (z1, z0) };
    // Depth offsets from the boundary; the softplus zone spans [-span, span].
    let span = CLAMP / inv_sigma;
    let start = lo - boundary;
    let end = hi - boundary;
    let first = start.max(-span).min(span);
    let last = end.max(-span).min(span);
    // Depths of the ordered interval lying in each constant tail.
    let lower = if start < -span {
        end.min(-span) - start
    } else {
        0.0
    };
    let upper = if end > span {
        end - start.max(span)
    } else {
        0.0
    };
    let central = (softplus((last * inv_sigma).clamp(-CLAMP, CLAMP))
        - softplus((first * inv_sigma).clamp(-CLAMP, CLAMP)))
        / inv_sigma;
    let area = sigmoid(-CLAMP) * lower + central + sigmoid(CLAMP) * upper;
    if z0 <= z1 {
        area
    } else {
        -area
    }
}

/// GL3 over one piece of a validated motif; empty pieces contribute zero.
fn gl3_piece(left: f64, right: f64, motif: Motif<'_>) -> f64 {
    if left < right {
        gl3(left, right, |z| value(z, motif))
    } else {
        0.0
    }
}

const GL3_NODES: [f64; 3] = [-0.774_596_669_241_483_4, 0.0, 0.774_596_669_241_483_4];
const GL3_WEIGHTS: [f64; 3] = [5.0 / 9.0, 8.0 / 9.0, 5.0 / 9.0];

/// Three-point Gauss–Legendre rule, exact through degree five. The nodes
/// stay inside the piece for limits of any finite magnitude.
fn gl3(left: f64, right: f64, integrand: impl Fn(f64) -> f64) -> f64 {
    // Half the length and the midpoint, each formed without overflow.
    let half = 0.5 * right - 0.5 * left;
    let middle = 0.5 * right + 0.5 * left;
    let mut sum = 0.0;
    for (node, weight) in GL3_NODES.into_iter().zip(GL3_WEIGHTS) {
        sum += weight * integrand(middle + half * node);
    }
    half * sum
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn gl3_integrates_monomials_through_degree_five() {
        let (lower, upper) = (0.25_f64, 1.75_f64);
        for degree in 0..=5 {
            let expected =
                (upper.powi(degree + 1) - lower.powi(degree + 1)) / f64::from(degree + 1);
            let actual = gl3(lower, upper, |x| x.powi(degree));
            assert!(
                (actual - expected).abs() <= 1e-14 * expected,
                "degree {degree}: {actual} vs {expected}"
            );
        }
    }

    #[test]
    fn gl3_nodes_are_the_legendre_roots() {
        assert_eq!(GL3_NODES[2], (3.0_f64 / 5.0).sqrt());
        assert_eq!(GL3_NODES[0], -GL3_NODES[2]);
    }

    proptest! {
        #[test]
        fn exact_integral_is_the_antiderivative_of_the_evaluator(
            mut vals in prop::collection::vec(-8.0_f64..8.0, 1..=5),
            mut inv_sigma in prop::collection::vec(0.0_f64..=4.0, 0..=4),
            mut bounds in prop::collection::vec(-12.0_f64..12.0, 0..=4),
            z in -40.0_f64..40.0,
            length in 0.0_f64..30.0,
        ) {
            bounds.sort_unstable_by(f64::total_cmp);
            let count = bounds.len().min(inv_sigma.len()).min(vals.len() - 1);
            bounds.truncate(count);
            inv_sigma.truncate(count);
            vals.truncate(count + 1);
            let motif = Motif { vals: &vals, bounds: &bounds, inv_sigma: &inv_sigma };

            // Compare against the effective length, which carries the
            // rounding of the right limit.
            let length = (z + length) - z;

            let forward = integral(z, z + length, motif).unwrap();
            prop_assert_eq!(integral(z, z, motif).unwrap(), 0.0);
            prop_assert_eq!(integral(z + length, z, motif).unwrap(), -forward);

            // Each jump contributes between zero and its full magnitude, or
            // exactly half of it at a zero-width boundary.
            let jumps: f64 = vals.windows(2).map(|pair| pair[1] - pair[0]).map(f64::abs).sum();
            let margin = 1e-12 * length * (1.0 + jumps);
            let (base, spread) = (vals[0] * length, jumps * length);
            prop_assert!((base - spread - margin..=base + spread + margin).contains(&forward));
            let quadrature = integral_split_gl3(z, z + length, motif).unwrap();
            prop_assert!(quadrature.is_finite());
            prop_assert!(
                (base - spread - margin..=base + spread + margin).contains(&quadrature)
            );
            prop_assert_eq!(integral_split_gl3(z + length, z, motif).unwrap(), -quadrature);

            // A central difference of the exact integral recovers the evaluator.
            let half = 1e-4;
            let slope = integral(z - half, z + half, motif).unwrap() / (2.0 * half);
            prop_assert!((slope - value(z, motif)).abs() <= 1e-6 * (1.0 + jumps));
        }
    }
}
