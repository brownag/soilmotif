//! Scalar mapping between soil depth and fine-earth mass coordinates.
//!
//! Profiles use contiguous `(top, bottom)` intervals in cm, starting at zero,
//! with one nonnegative fine-earth mass thickness (`dm`, g/cm²) per horizon.
//! Positive-thickness zero-mass intervals represent rock; zero-thickness
//! padding must have zero mass. Empty profiles map to zero.

/// Invalid profile geometry, values, or mass-to-depth threshold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MappingError {
    LengthMismatch,
    NonFiniteInput,
    InvalidGeometry,
    InvalidMass,
    InvalidEpsilon,
    AggregateMassOverflow,
}

impl core::fmt::Display for MappingError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::LengthMismatch => {
                "depth intervals and mass thicknesses must have the same length"
            }
            Self::NonFiniteInput => "depth and mass mapping inputs must be finite",
            Self::InvalidGeometry => {
                "invalid horizon geometry, bulk density, or rock-fragment fraction"
            }
            Self::InvalidMass => {
                "mass thickness must be nonnegative and zero for zero-thickness horizons"
            }
            Self::InvalidEpsilon => "mass-to-depth epsilon must be finite and nonnegative",
            Self::AggregateMassOverflow => "cumulative fine-earth mass exceeds the finite range",
        })
    }
}

fn validate_profile(bounds_z: &[(f64, f64)], dm: &[f64]) -> Result<f64, MappingError> {
    if bounds_z.len() != dm.len() {
        return Err(MappingError::LengthMismatch);
    }
    let mut total = 0.0;
    let mut previous_bottom = 0.0;
    for (&(top, bottom), &mass) in bounds_z.iter().zip(dm) {
        if !top.is_finite() || !bottom.is_finite() || !mass.is_finite() {
            return Err(MappingError::NonFiniteInput);
        }
        if top != previous_bottom || bottom < top {
            return Err(MappingError::InvalidGeometry);
        }
        if mass < 0.0 || (bottom == top && mass != 0.0) {
            return Err(MappingError::InvalidMass);
        }
        total += mass;
        if !total.is_finite() {
            return Err(MappingError::AggregateMassOverflow);
        }
        previous_bottom = bottom;
    }
    Ok(total)
}

/// Compute fine-earth mass thickness in g/cm².
///
/// Depths are in cm, bulk density in g/cm³, and rock-fragment fraction is
/// unitless in `[0, 1]`. No unit conversion is performed.
pub fn horizon_mass(top: f64, bottom: f64, bd: f64, rf: f64) -> Result<f64, MappingError> {
    if !top.is_finite() || !bottom.is_finite() || !bd.is_finite() || !rf.is_finite() {
        return Err(MappingError::NonFiniteInput);
    }
    if bottom < top || bd < 0.0 || !(0.0..=1.0).contains(&rf) {
        return Err(MappingError::InvalidGeometry);
    }
    let mass = (bottom - top) * bd * (1.0 - rf);
    if !mass.is_finite() {
        return Err(MappingError::AggregateMassOverflow);
    }
    Ok(mass)
}

/// Map a scalar depth (cm) to cumulative fine-earth mass (g/cm²).
///
/// The query is clamped to the profile extent. Zero-thickness horizons use a
/// safe denominator of one and contribute zero.
pub fn depth_to_mass(z: f64, bounds_z: &[(f64, f64)], dm: &[f64]) -> Result<f64, MappingError> {
    let _ = validate_profile(bounds_z, dm)?;
    if !z.is_finite() {
        return Err(MappingError::NonFiniteInput);
    }
    let depth_max = bounds_z.last().map_or(0.0, |bounds| bounds.1);
    let query = z.max(0.0).min(depth_max);
    let mut mass = 0.0;
    for (&(top, bottom), &horizon_mass) in bounds_z.iter().zip(dm) {
        let thickness = bottom - top;
        let positive = (thickness > 0.0) as u8 as f64;
        let safe_thickness = thickness * positive + (1.0 - positive);
        let fraction = ((query - top) / safe_thickness).max(0.0).min(1.0);
        let fraction = fraction * positive;
        mass += fraction * horizon_mass;
    }
    Ok(mass)
}

/// Map cumulative fine-earth mass (g/cm²) to depth (cm).
///
/// `eps` is a finite, nonnegative threshold: horizons with `dm <= eps` are
/// treated as zero-mass. Such a horizon is crossed only when the clamped query
/// is strictly greater than its cumulative top mass.
pub fn mass_to_depth(
    m: f64,
    bounds_z: &[(f64, f64)],
    dm: &[f64],
    eps: f64,
) -> Result<f64, MappingError> {
    let total_mass = validate_profile(bounds_z, dm)?;
    if !m.is_finite() {
        return Err(MappingError::NonFiniteInput);
    }
    if !eps.is_finite() || eps < 0.0 {
        return Err(MappingError::InvalidEpsilon);
    }
    let query = m.max(0.0).min(total_mass);
    let mut mass_top = 0.0;
    let mut depth = 0.0;
    for (&(top, bottom), &horizon_mass) in bounds_z.iter().zip(dm) {
        let thickness = bottom - top;
        let positive = (horizon_mass > eps) as u8 as f64;
        let safe_mass = horizon_mass * positive + (1.0 - positive);
        let fraction = ((query - mass_top) / safe_mass).max(0.0).min(1.0);
        let crossed_zero_mass = (query > mass_top) as u8 as f64;
        let fraction = fraction * positive + crossed_zero_mass * (1.0 - positive);
        depth += thickness * fraction;
        mass_top += horizon_mass;
    }
    Ok(depth)
}
