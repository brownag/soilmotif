//! Scalar gapped equal-area spline fitting and evaluation.

use crate::{ClampPolicy, QuadCoeffs, SplineFidelity};

/// Errors from fitting or evaluating a scalar spline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoilMotifError {
    InvalidDimensions,
    InvalidGeometry,
    NonFiniteInput,
    InvalidLambda,
    InvalidWeights,
    HorizonCapacityExceeded,
    OutputCapacityExceeded,
    NonFiniteFit,
    InvalidCoordinate,
    InvalidClampBounds,
}

/// Fit sampled horizons and bridge each positive interior gap with a line.
///
/// `MassWeighted` uses the sampled coordinate widths as weights. `MAX_H`
/// limits the number of sampled horizons, not the number of output segments.
/// Success returns the segment count and fills that many coefficients and
/// one more edge, starting at the first top. Extra slots and, on error, both
/// entire output slices are left untouched.
pub fn fit_equal_area_quad_gapped<const MAX_H: usize>(
    tops: &[f32],
    bottoms: &[f32],
    means: &[f32],
    lambda: f32,
    fidelity: SplineFidelity,
    out_segments: &mut [QuadCoeffs],
    out_bounds: &mut [f32],
) -> Result<usize, SoilMotifError> {
    let weights = match fidelity {
        SplineFidelity::Unweighted => Weights::Unweighted,
        SplineFidelity::MassWeighted => Weights::Widths,
    };
    fit::<MAX_H>(
        tops,
        bottoms,
        means,
        lambda,
        weights,
        out_segments,
        out_bounds,
    )
}

/// Fit a mass-weighted spline with a finite positive weight per sampled horizon.
///
/// The weights can differ from the coordinate widths. Output lengths and
/// error behavior are the same as for [`fit_equal_area_quad_gapped`].
pub fn fit_equal_area_quad_gapped_with_weights<const MAX_H: usize>(
    tops: &[f32],
    bottoms: &[f32],
    means: &[f32],
    lambda: f32,
    weights: &[f32],
    out_segments: &mut [QuadCoeffs],
    out_bounds: &mut [f32],
) -> Result<usize, SoilMotifError> {
    fit::<MAX_H>(
        tops,
        bottoms,
        means,
        lambda,
        Weights::Explicit(weights),
        out_segments,
        out_bounds,
    )
}

#[derive(Clone, Copy)]
enum Weights<'a> {
    Unweighted,
    Widths,
    Explicit(&'a [f32]),
}

fn fit<const MAX_H: usize>(
    tops: &[f32],
    bottoms: &[f32],
    means: &[f32],
    lambda: f32,
    weights: Weights<'_>,
    out_segments: &mut [QuadCoeffs],
    out_bounds: &mut [f32],
) -> Result<usize, SoilMotifError> {
    use SoilMotifError::*;

    let n = tops.len();
    if n == 0 || bottoms.len() != n || means.len() != n {
        return Err(InvalidDimensions);
    }
    if n > MAX_H {
        return Err(HorizonCapacityExceeded);
    }
    if !tops
        .iter()
        .chain(bottoms)
        .chain(means)
        .all(|x| x.is_finite())
    {
        return Err(NonFiniteInput);
    }
    if !lambda.is_finite() || lambda < 0.0 {
        return Err(InvalidLambda);
    }
    if let Weights::Explicit(weights) = weights {
        if weights.len() != n || !weights.iter().all(|w| w.is_finite() && *w > 0.0) {
            return Err(InvalidWeights);
        }
    }
    if tops.iter().zip(bottoms).any(|(top, bottom)| top >= bottom) {
        return Err(InvalidGeometry);
    }
    let mut count = n;
    for (&bottom, &next_top) in bottoms.iter().zip(&tops[1..]) {
        if bottom > next_top {
            return Err(InvalidGeometry);
        }
        count += usize::from(bottom < next_top);
    }
    if out_segments.len() < count || out_bounds.len() <= count {
        return Err(OutputCapacityExceeded);
    }

    let sampled = fit_sampled::<MAX_H>(tops, bottoms, means, f64::from(lambda), weights)?;
    let segments = || {
        sampled[..n].iter().enumerate().flat_map(|(i, horizon)| {
            let bottom = bottoms[i];
            let gap = tops.get(i + 1).filter(|&&next_top| next_top > bottom);
            let bridge = gap.map(|&next_top| {
                let width = f64::from(bottom) - f64::from(tops[i]);
                let start = polynomial(horizon.coefficients, width);
                (next_top, [start, sampled[i + 1].coefficients[1], 0.0])
            });
            [Some((bottom, horizon.coefficients)), bridge]
                .into_iter()
                .flatten()
        })
    };

    // Check the same stream we will write, including the coefficients of gaps.
    if segments().any(|(_, c)| c.iter().any(|&x| !(x as f32).is_finite())) {
        return Err(NonFiniteFit);
    }
    out_bounds[0] = tops[0];
    for (i, (end, [c0, c1, c2])) in segments().enumerate() {
        out_segments[i] = QuadCoeffs {
            c0: c0 as f32,
            c1: c1 as f32,
            c2: c2 as f32,
        };
        out_bounds[i + 1] = end;
    }
    Ok(count)
}

#[derive(Clone, Copy, Default)]
struct SampledHorizon {
    mean: f64,
    coefficients: [f64; 3],
}

fn fit_sampled<const MAX_H: usize>(
    tops: &[f32],
    bottoms: &[f32],
    means: &[f32],
    lambda: f64,
    weights: Weights<'_>,
) -> Result<[SampledHorizon; MAX_H], SoilMotifError> {
    let n = tops.len();
    let width = |i: usize| f64::from(bottoms[i]) - f64::from(tops[i]);
    let mut alpha = [0.0; MAX_H];
    match weights {
        Weights::Unweighted => alpha[..n].fill(lambda * n as f64),
        Weights::Widths | Weights::Explicit(_) => {
            let weight = |i| match weights {
                Weights::Explicit(weights) => f64::from(weights[i]),
                _ => width(i),
            };
            let scaled_total = lambda * (0..n).map(weight).sum::<f64>();
            for (i, value) in alpha[..n].iter_mut().enumerate() {
                *value = scaled_total / weight(i);
            }
        }
    }

    let off_diagonal = |row: usize| width(row + 1) / 6.0 - alpha[row + 1];
    let mut diagonal = [0.0; MAX_H];
    // The RHS is overwritten with the interior slopes; endpoint slopes are implicit zeroes.
    let mut slopes = [0.0; MAX_H];
    let interior = n - 1;
    for row in 0..interior {
        let gap = f64::from(tops[row + 1]) - f64::from(bottoms[row]);
        // The continuity-derived geometric diagonal uses /3 (Python reference).
        diagonal[row] = (width(row) + width(row + 1)) / 3.0 + gap + alpha[row] + alpha[row + 1];
        slopes[row] = f64::from(means[row + 1]) - f64::from(means[row]);
        if row > 0 {
            let off = off_diagonal(row - 1);
            let factor = off / diagonal[row - 1];
            diagonal[row] -= factor * off;
            slopes[row] -= factor * slopes[row - 1];
        }
        if !diagonal[row].is_finite() || diagonal[row] <= 0.0 {
            return Err(SoilMotifError::NonFiniteFit);
        }
    }
    for row in (0..interior).rev() {
        if row + 1 < interior {
            slopes[row] -= off_diagonal(row) * slopes[row + 1];
        }
        slopes[row] /= diagonal[row];
    }

    let mut sampled = [SampledHorizon::default(); MAX_H];
    for (i, horizon) in sampled[..n].iter_mut().enumerate() {
        let left = if i == 0 { 0.0 } else { slopes[i - 1] };
        let right = if i == interior { 0.0 } else { slopes[i] };
        let change = right - left;
        let width = width(i);
        *horizon = SampledHorizon {
            mean: f64::from(means[i]) + alpha[i] * change,
            coefficients: [0.0, left, change / (2.0 * width)],
        };
        horizon.coefficients[0] = horizon.mean - width / 6.0 * (2.0 * left + right);
    }
    Ok(sampled)
}

fn polynomial([c0, c1, c2]: [f64; 3], offset: f64) -> f64 {
    c0 + offset * (c1 + offset * c2)
}

/// Evaluate a local quadratic in the closed domain of a fitted spline.
///
/// Pass the populated output prefixes from the fitter. At an interior knot
/// the segment to its right is used. Physical bounds, if requested, apply
/// only to the returned value.
pub fn evaluate(
    segments: &[QuadCoeffs],
    bounds: &[f32],
    coordinate: f64,
    clamp: ClampPolicy,
) -> Result<f64, SoilMotifError> {
    use SoilMotifError::*;

    if segments.is_empty() || bounds.len().checked_sub(1) != Some(segments.len()) {
        return Err(InvalidDimensions);
    }
    if !bounds.iter().all(|edge| edge.is_finite()) {
        return Err(NonFiniteInput);
    }
    if bounds.windows(2).any(|edges| edges[0] >= edges[1]) {
        return Err(InvalidGeometry);
    }
    if !coordinate.is_finite()
        || coordinate < f64::from(bounds[0])
        || coordinate > f64::from(bounds[segments.len()])
    {
        return Err(InvalidCoordinate);
    }
    let i = bounds[1..segments.len()].partition_point(|&edge| f64::from(edge) <= coordinate);
    let QuadCoeffs { c0, c1, c2 } = segments[i];
    let coefficients = [f64::from(c0), f64::from(c1), f64::from(c2)];
    if !coefficients.iter().all(|c| c.is_finite()) {
        return Err(NonFiniteInput);
    }
    let value = polynomial(coefficients, coordinate - f64::from(bounds[i]));
    match clamp {
        ClampPolicy::None => Ok(value),
        ClampPolicy::ClampEval { vlow, vhigh }
            if vlow.is_finite() && vhigh.is_finite() && vlow <= vhigh =>
        {
            Ok(value.clamp(f64::from(vlow), f64::from(vhigh)))
        }
        ClampPolicy::ClampEval { .. } => Err(InvalidClampBounds),
    }
}

/// Analytical mean of a fitted spline over the closed interval
/// `[z_top, z_bottom]`.
///
/// Integrates each overlapping quadratic segment exactly and divides by the
/// interval width. Returns `f64::NAN` when the interval is non-finite, empty or
/// reversed, or is not fully inside the fitted extent
/// `[bounds[0], bounds[segments.len()]]`.
pub fn interval_mean(
    segments: &[QuadCoeffs],
    bounds: &[f32],
    z_top: f64,
    z_bottom: f64,
) -> Result<f64, SoilMotifError> {
    use SoilMotifError::*;

    if segments.is_empty() || bounds.len().checked_sub(1) != Some(segments.len()) {
        return Err(InvalidDimensions);
    }
    if !bounds.iter().all(|edge| edge.is_finite()) {
        return Err(NonFiniteInput);
    }
    if bounds.windows(2).any(|edges| edges[0] >= edges[1]) {
        return Err(InvalidGeometry);
    }
    if segments
        .iter()
        .any(|s| !(s.c0.is_finite() && s.c1.is_finite() && s.c2.is_finite()))
    {
        return Err(NonFiniteInput);
    }
    let lo = f64::from(bounds[0]);
    let hi = f64::from(bounds[segments.len()]);
    if !z_top.is_finite()
        || !z_bottom.is_finite()
        || z_top >= z_bottom
        || z_top < lo
        || z_bottom > hi
    {
        return Ok(f64::NAN);
    }

    let mut area = 0.0f64;
    for (k, seg) in segments.iter().enumerate() {
        let seg_top = f64::from(bounds[k]);
        let seg_bottom = f64::from(bounds[k + 1]);
        let a = z_top.max(seg_top);
        let b = z_bottom.min(seg_bottom);
        if b <= a {
            continue;
        }
        let u0 = a - seg_top;
        let h = b - a;
        // Integral of c0 + c1*u + c2*u^2 over u in [u0, u0 + h].
        let c0 = f64::from(seg.c0);
        let c1 = f64::from(seg.c1);
        let c2 = f64::from(seg.c2);
        area += h * (c0 + c1 * (u0 + h / 2.0) + c2 * (u0 * u0 + u0 * h + h * h / 3.0));
    }
    Ok(area / (z_bottom - z_top))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn seg(c0: f32, c1: f32, c2: f32) -> QuadCoeffs {
        QuadCoeffs { c0, c1, c2 }
    }

    #[test]
    fn recovers_constant_linear_and_quadratic_profiles_exactly() {
        // Constant 5 on [0, 10].
        let constant = [seg(5.0, 0.0, 0.0)];
        let bounds = [0.0f32, 10.0];
        let mean = interval_mean(&constant, &bounds, 2.0, 7.0).unwrap();
        assert!((mean - 5.0).abs() < 1e-12);

        // Linear f(z) = 1 + 2z on [0, 10]; mean over [1, 5] = (3 + 11) / 2 = 7.
        let linear = [seg(1.0, 2.0, 0.0)];
        let mean = interval_mean(&linear, &bounds, 1.0, 5.0).unwrap();
        assert!((mean - 7.0).abs() < 1e-12);

        // Quadratic f(z) = z^2 on [0, 3]; mean over [1, 3] = (27 - 1) / (3 * 2) = 13/3.
        let quadratic = [seg(0.0, 0.0, 1.0)];
        let bounds = [0.0f32, 3.0];
        let mean = interval_mean(&quadratic, &bounds, 1.0, 3.0).unwrap();
        assert!((mean - 13.0 / 3.0).abs() < 1e-12);
    }

    #[test]
    fn integrates_across_multiple_segments() {
        // Segment 0 on [0, 2]: f(z) = 2 (constant).
        // Segment 1 on [2, 5]: f(z) = 4 + 3*(z - 2) (linear from 4 to 13).
        let segments = [seg(2.0, 0.0, 0.0), seg(4.0, 3.0, 0.0)];
        let bounds = [0.0f32, 2.0, 5.0];
        let expected = (2.0 * 2.0 + (4.0 + 13.0) / 2.0 * 3.0) / 5.0;
        let mean = interval_mean(&segments, &bounds, 0.0, 5.0).unwrap();
        assert!((mean - expected).abs() < 1e-12);
        // Sub-interval crossing the knot.
        let expected = (2.0 * 1.0 + (4.0 + 8.5) / 2.0 * 1.5) / 2.5;
        let mean = interval_mean(&segments, &bounds, 1.0, 3.5).unwrap();
        assert!((mean - expected).abs() < 1e-12);
    }

    #[test]
    fn invalid_or_out_of_extent_intervals_return_nan() {
        let segments = [seg(1.0, 2.0, 0.0)];
        let bounds = [0.0f32, 10.0];
        for (top, bottom) in [
            (-1.0, 5.0),
            (5.0, 11.0),
            (5.0, 5.0),
            (6.0, 5.0),
            (f64::NAN, 5.0),
            (0.0, f64::INFINITY),
        ] {
            assert!(interval_mean(&segments, &bounds, top, bottom)
                .unwrap()
                .is_nan());
        }
    }

    #[test]
    fn structural_errors_match_evaluate() {
        let segments = [seg(1.0, 2.0, 0.0)];
        assert_eq!(
            interval_mean(&[], &[0.0], 0.0, 1.0),
            Err(SoilMotifError::InvalidDimensions)
        );
        assert_eq!(
            interval_mean(&segments, &[0.0, 1.0, 2.0], 0.0, 1.0),
            Err(SoilMotifError::InvalidDimensions)
        );
        assert_eq!(
            interval_mean(&segments, &[0.0, f32::NAN], 0.0, 1.0),
            Err(SoilMotifError::NonFiniteInput)
        );
        assert_eq!(
            interval_mean(&segments, &[2.0, 1.0], 0.0, 1.0),
            Err(SoilMotifError::InvalidGeometry)
        );
        assert_eq!(
            interval_mean(&[seg(f32::NAN, 0.0, 0.0)], &[0.0, 1.0], 0.0, 1.0),
            Err(SoilMotifError::NonFiniteInput)
        );
    }

    #[test]
    fn fitted_horizon_intervals_preserve_mass() {
        let tops = [0.0f32, 20.0, 50.0];
        let bottoms = [20.0f32, 50.0, 100.0];
        let means = [30.0f32, 12.5, 4.0];
        let mut out_segments = [QuadCoeffs::default(); 6];
        let mut out_bounds = [0.0f32; 7];
        let n_segs = fit_equal_area_quad_gapped::<16>(
            &tops,
            &bottoms,
            &means,
            0.0,
            SplineFidelity::Unweighted,
            &mut out_segments,
            &mut out_bounds,
        )
        .unwrap();
        let segs = &out_segments[..n_segs];
        let bnds = &out_bounds[..=n_segs];
        for i in 0..tops.len() {
            let got = interval_mean(segs, bnds, f64::from(tops[i]), f64::from(bottoms[i])).unwrap();
            assert!(
                (got - f64::from(means[i])).abs() < 1e-4,
                "horizon {i}: {got} vs {}",
                means[i]
            );
        }

        // Mass-weighted fits conserve the width-weighted mean for any lambda.
        let widths: Vec<f32> = tops.iter().zip(&bottoms).map(|(t, b)| b - t).collect();
        let mut out_segments = [QuadCoeffs::default(); 6];
        let mut out_bounds = [0.0f32; 7];
        let n_segs = fit_equal_area_quad_gapped_with_weights::<16>(
            &tops,
            &bottoms,
            &means,
            0.1,
            &widths,
            &mut out_segments,
            &mut out_bounds,
        )
        .unwrap();
        let segs = &out_segments[..n_segs];
        let bnds = &out_bounds[..=n_segs];
        let (mut observed, mut expected) = (0.0f64, 0.0f64);
        for i in 0..tops.len() {
            let got = interval_mean(segs, bnds, f64::from(tops[i]), f64::from(bottoms[i])).unwrap();
            let w = f64::from(widths[i]);
            observed += w * got;
            expected += w * f64::from(means[i]);
        }
        assert!(
            (observed - expected).abs() <= 1e-4 * expected.abs(),
            "mass: {observed} vs {expected}"
        );
    }

    #[test]
    fn fitted_gapped_horizons_and_bridge_preserve_mass() {
        let tops = [0.0f32, 20.0];
        let bottoms = [10.0f32, 30.0];
        let means = [5.0f32, 15.0];
        let mut out_segments = [QuadCoeffs::default(); 6];
        let mut out_bounds = [0.0f32; 7];
        let n_segs = fit_equal_area_quad_gapped::<16>(
            &tops,
            &bottoms,
            &means,
            0.0,
            SplineFidelity::Unweighted,
            &mut out_segments,
            &mut out_bounds,
        )
        .unwrap();
        assert_eq!(n_segs, 3);
        let segs = &out_segments[..n_segs];
        let bnds = &out_bounds[..=n_segs];
        for i in 0..tops.len() {
            let got = interval_mean(segs, bnds, f64::from(tops[i]), f64::from(bottoms[i])).unwrap();
            assert!(
                (got - f64::from(means[i])).abs() < 1e-4,
                "horizon {i}: {got} vs {}",
                means[i]
            );
        }
        // Whole-extent mean equals the weighted sum of horizon areas plus the
        // analytically integrated bridge segment.
        let whole = interval_mean(segs, bnds, 0.0, 30.0).unwrap();
        let bridge_seg = segs[1];
        let h = 10.0f64;
        let bridge_area = h * (f64::from(bridge_seg.c0) + f64::from(bridge_seg.c1) * h / 2.0);
        let expected = (5.0 * 10.0 + bridge_area + 15.0 * 10.0) / 30.0;
        assert!((whole - expected).abs() < 1e-5, "{whole} vs {expected}");
    }

    proptest! {
        #[test]
        fn mass_weighted_conservation(
            horizons in prop::collection::vec(
                (0.01_f32..100.0, 0.01_f32..100.0, 0.01_f32..100.0, 0.01_f32..30.0),
                1..=16,
            ),
            lambda in 0.0_f64..=10.0,
        ) {
            for gapped in [false, true] {
                let mut tops = Vec::new();
                let mut bottoms = Vec::new();
                let mut means = Vec::new();
                let mut weights = Vec::new();
                let mut top = 0.0;
                for &(width, mean, weight, gap) in &horizons {
                    tops.push(top);
                    bottoms.push(top + width);
                    means.push(mean);
                    weights.push(weight);
                    top += width;
                    if gapped {
                        top += gap;
                    }
                }
                for lambda in [0.0, lambda, 10.0] {
                    for weighting in [Weights::Widths, Weights::Explicit(&weights)] {
                        let fit = fit_sampled::<16>(&tops, &bottoms, &means, lambda, weighting)
                            .expect("valid f64 fit");
                        let mut observed = 0.0;
                        let mut smoothed = 0.0;
                        let mut integrated = 0.0;
                        for (i, horizon) in fit[..tops.len()].iter().enumerate() {
                            let width = f64::from(bottoms[i]) - f64::from(tops[i]);
                            let weight = match weighting {
                                Weights::Widths => width,
                                _ => f64::from(weights[i]),
                            };
                            let [c0, c1, c2] = horizon.coefficients;
                            let integral = width * (c0 + width * (c1 / 2.0 + width * c2 / 3.0));
                            observed += weight * f64::from(means[i]);
                            smoothed += weight * horizon.mean;
                            integrated += weight * integral / width;
                        }
                        for fitted in [smoothed, integrated] {
                            prop_assert!(
                                (fitted - observed).abs() <= 1e-12 * observed.abs(),
                                "lambda {lambda}: {fitted} vs {observed}"
                            );
                        }
                    }
                }
            }
        }
    }
}
