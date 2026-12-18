//! Scalar soil-carbon stock integration.

use crate::mapping::{depth_to_mass, MappingError};
use crate::motif::{self, Motif, MotifError};
use crate::QuadCoeffs;

const STOCK_SCALE: f64 = 0.1;

/// Invalid input to a scalar stock kernel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntegrationError {
    InvalidDimensions,
    InvalidGeometry,
    NonFiniteInput,
    Mapping(MappingError),
    Motif(MotifError),
}

/// Integrate SOC (g C/kg) over cumulative fine-earth mass (g/cm²).
///
/// Supply one coefficient row per pair of finite, nondecreasing edges.
/// Each polynomial uses the offset from its segment top. The finite query
/// is clipped to the spline extent. Empty/reversed intervals and repeated
/// edges contribute zero; only overlapping rows must have finite coefficients.
/// A single finite edge with no rows represents an empty spline.
/// The result is in Mg C/ha.
pub fn stock_mass_space(
    segments_m: &[QuadCoeffs],
    bounds_m: &[f32],
    m_a: f64,
    m_b: f64,
) -> Result<f64, IntegrationError> {
    validate_bounds(bounds_m, segments_m.len(), m_a, m_b)?;
    let mut total = 0.0;
    for (edges, coefficients) in bounds_m.windows(2).zip(segments_m) {
        let Some((lower, width)) = local_overlap(edges, m_a, m_b) else {
            continue;
        };
        let coefficients = finite_coefficients(coefficients)?;
        let [_, c1, c2] = coefficients;
        // Integrate in offsets from the overlap start to avoid subtracting
        // two nearly equal primitive values.
        let at_lower = polynomial(coefficients, lower);
        let slope = c1 + 2.0 * c2 * lower;
        total += width * (at_lower + width * (slope / 2.0 + width * c2 / 3.0));
    }
    Ok(STOCK_SCALE * total)
}

/// Integrate a mass-space SOC spline between two depths in cm, in Mg C/ha.
///
/// Map both query depths through [`depth_to_mass`] before calling
/// [`stock_mass_space`]. Mapping horizons use contiguous zero-origin depth
/// bounds, with one fine-earth mass thickness in g/cm² per horizon. They
/// need not align with the mass spline knots.
pub fn stock_fixed_depth_from_mass(
    segments_m: &[QuadCoeffs],
    bounds_m: &[f32],
    bounds_z: &[(f64, f64)],
    dm: &[f64],
    z_a: f64,
    z_b: f64,
) -> Result<f64, IntegrationError> {
    let m_a = depth_to_mass(z_a, bounds_z, dm).map_err(IntegrationError::Mapping)?;
    let m_b = depth_to_mass(z_b, bounds_z, dm).map_err(IntegrationError::Mapping)?;
    stock_mass_space(segments_m, bounds_m, m_a, m_b)
}

/// Integrate SOC (g C/kg) × bulk density (g/cm³) × fine-earth fraction by GL4.
///
/// The three splines share depth edges in cm and use the same edge, query,
/// and active-row rules as [`stock_mass_space`]. Rock fragments are supplied
/// as a fraction; `1 - RF` is clipped to `[0, 1]` at each quadrature node.
/// GL4 is exact through degree seven for polynomial integrands; clipping can
/// make the product nonpolynomial. The result is in Mg C/ha.
pub fn integral_gl4_z(
    soc_segments_z: &[QuadCoeffs],
    bd_segments_z: &[QuadCoeffs],
    rf_segments_z: &[QuadCoeffs],
    bounds_z: &[f32],
    z_a: f64,
    z_b: f64,
) -> Result<f64, IntegrationError> {
    let count = soc_segments_z.len();
    if bd_segments_z.len() != count || rf_segments_z.len() != count {
        return Err(IntegrationError::InvalidDimensions);
    }
    validate_bounds(bounds_z, count, z_a, z_b)?;
    let mut total = 0.0;
    for (index, edges) in bounds_z.windows(2).enumerate() {
        let Some((lower, width)) = local_overlap(edges, z_a, z_b) else {
            continue;
        };
        let soc = finite_coefficients(&soc_segments_z[index])?;
        let bd = finite_coefficients(&bd_segments_z[index])?;
        let rf = finite_coefficients(&rf_segments_z[index])?;
        total += gl4(lower, width, |offset| {
            let fine_earth = (1.0 - polynomial(rf, offset)).clamp(0.0, 1.0);
            polynomial(soc, offset) * polynomial(bd, offset) * fine_earth
        });
    }
    Ok(STOCK_SCALE * total)
}

/// Integrate SOC × bulk density × fine-earth fraction over the supplied depth
/// interval using GL3 on each piece split by the motifs' combined boundaries.
///
/// Motif boundaries are quadrature cuts, not support limits: the full caller
/// interval is integrated without clipping. Reversed limits negate the result
/// and equal limits return zero. The result is in Mg C/ha.
pub fn stock_smooth_split(
    soc: &Motif<'_>,
    bd: &Motif<'_>,
    rf: &Motif<'_>,
    z_a: f64,
    z_b: f64,
) -> Result<f64, IntegrationError> {
    for profile in [soc, bd, rf] {
        profile.validate().map_err(IntegrationError::Motif)?;
    }
    if !z_a.is_finite() || !z_b.is_finite() {
        return Err(IntegrationError::NonFiniteInput);
    }
    if z_a == z_b {
        return Ok(0.0);
    }

    let (lower, upper, direction) = if z_a < z_b {
        (z_a, z_b, 1.0)
    } else {
        (z_b, z_a, -1.0)
    };
    let boundaries = [soc.bounds, bd.bounds, rf.bounds];
    let mut positions = [0; 3];
    let mut left = lower;
    let mut total = 0.0;
    while let Some(right) = next_boundary(boundaries, &mut positions, lower, upper) {
        total += gl3_stock_piece(left, right, soc, bd, rf);
        left = right;
    }
    total += gl3_stock_piece(left, upper, soc, bd, rf);

    Ok(STOCK_SCALE * direction * total)
}

/// Return the next distinct interior boundary from three sorted slices.
///
/// This streamed merge uses constant scratch space regardless of the number
/// of transitions.
fn next_boundary(
    boundaries: [&[f64]; 3],
    positions: &mut [usize; 3],
    lower: f64,
    upper: f64,
) -> Option<f64> {
    loop {
        let mut next = f64::INFINITY;
        for index in 0..boundaries.len() {
            if let Some(&boundary) = boundaries[index].get(positions[index]) {
                next = next.min(boundary);
            }
        }
        if next >= upper {
            return None;
        }

        for index in 0..boundaries.len() {
            while boundaries[index].get(positions[index]) == Some(&next) {
                positions[index] += 1;
            }
        }
        let cut = next.max(lower).min(upper);
        if cut > lower {
            return Some(cut);
        }
    }
}

fn gl3_stock_piece(left: f64, right: f64, soc: &Motif<'_>, bd: &Motif<'_>, rf: &Motif<'_>) -> f64 {
    gl3(left, right, |z| {
        let fine_earth = (1.0 - motif::value(z, *rf)).clamp(0.0, 1.0);
        motif::value(z, *soc) * motif::value(z, *bd) * fine_earth
    })
}

fn validate_bounds(
    bounds: &[f32],
    segment_count: usize,
    a: f64,
    b: f64,
) -> Result<(), IntegrationError> {
    if bounds.len().checked_sub(1) != Some(segment_count) {
        return Err(IntegrationError::InvalidDimensions);
    }
    if !a.is_finite() || !b.is_finite() || !bounds.iter().all(|edge| edge.is_finite()) {
        return Err(IntegrationError::NonFiniteInput);
    }
    if bounds.windows(2).any(|edges| edges[0] > edges[1]) {
        return Err(IntegrationError::InvalidGeometry);
    }
    Ok(())
}

fn local_overlap(edges: &[f32], a: f64, b: f64) -> Option<(f64, f64)> {
    let top = f64::from(edges[0]);
    let start = a.max(top);
    let end = b.min(f64::from(edges[1]));
    (end > start).then(|| (start - top, end - start))
}

fn finite_coefficients(coefficients: &QuadCoeffs) -> Result<[f64; 3], IntegrationError> {
    let QuadCoeffs { c0, c1, c2 } = *coefficients;
    let coefficients = [c0, c1, c2];
    if !coefficients
        .iter()
        .all(|coefficient| coefficient.is_finite())
    {
        return Err(IntegrationError::NonFiniteInput);
    }
    Ok(coefficients.map(f64::from))
}

fn polynomial([c0, c1, c2]: [f64; 3], offset: f64) -> f64 {
    (c2 * offset + c1) * offset + c0
}

fn gl4(lower: f64, width: f64, integrand: impl Fn(f64) -> f64) -> f64 {
    const RULE: [(f64, f64); 4] = [
        (-0.861_136_311_594_052_6, 0.347_854_845_137_453_85),
        (-0.339_981_043_584_856_26, 0.652_145_154_862_546_1),
        (0.339_981_043_584_856_26, 0.652_145_154_862_546_1),
        (0.861_136_311_594_052_6, 0.347_854_845_137_453_85),
    ];
    let half_width = width / 2.0;
    let mut sum = 0.0;
    for (node, weight) in RULE {
        sum += weight * integrand(lower + half_width * (1.0 + node));
    }
    width * (sum / 2.0)
}

const GL3_NODES: [f64; 3] = [-0.774_596_669_241_483_4, 0.0, 0.774_596_669_241_483_4];
const GL3_WEIGHTS: [f64; 3] = [5.0 / 9.0, 8.0 / 9.0, 5.0 / 9.0];

fn gl3(left: f64, right: f64, integrand: impl Fn(f64) -> f64) -> f64 {
    let half_width = 0.5 * right - 0.5 * left;
    let midpoint = 0.5 * right + 0.5 * left;
    let mut sum = 0.0;
    for (node, weight) in GL3_NODES.into_iter().zip(GL3_WEIGHTS) {
        sum += weight * integrand(midpoint + half_width * node);
    }
    half_width * sum
}

#[cfg(test)]
mod tests {
    use super::gl4;

    #[test]
    fn gl4_integrates_monomials_through_degree_seven() {
        let lower = 0.25_f64;
        let upper = 1.75_f64;
        for degree in 0..=7 {
            let expected =
                (upper.powi(degree + 1) - lower.powi(degree + 1)) / f64::from(degree + 1);
            let actual = gl4(lower, upper - lower, |x| x.powi(degree));
            assert!(
                (actual - expected).abs() <= 1e-14 * expected,
                "degree {degree}: {actual} vs {expected}"
            );
        }
    }
}
