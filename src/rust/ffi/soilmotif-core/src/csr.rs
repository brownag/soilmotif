//! Allocation-free CSR batch spline fitting, evaluation, and stock integration.
//!
//! Profiles are stored as compressed rows: flat `top`, `bottom`, `value`
//! (and optional `bd`, `rf`) columns plus `group_offsets` of length
//! `n_profiles + 1`. Double-precision inputs are narrowed to `f32` at the core
//! spline boundary (ADR 0002), and all outputs are written into caller-owned
//! slices (ADR 0003).

use crate::integrate::{stock_mass_space, IntegrationError};
use crate::mapping::{depth_to_mass, horizon_mass, MappingError};
use crate::spline::{
    evaluate, fit_equal_area_quad_gapped, fit_equal_area_quad_gapped_with_weights, interval_mean,
    SoilMotifError,
};
use crate::{ClampPolicy, QuadCoeffs, SplineFidelity};

/// Maximum number of horizons supported per profile.
pub const MAX_H: usize = 64;

/// Error kind returned by CSR batch operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CsrErrorKind {
    InvalidGroupOffsetsLength,
    ColumnLengthMismatch,
    BdLengthMismatch,
    RfLengthMismatch,
    OffsetsStartNonZero,
    OffsetsEndMismatch,
    DecreasingOffsets,
    EmptyProfile,
    HorizonCapacityExceeded,
    NonFiniteInput,
    InvalidLambdaLength,
    MissingMassColumns,
    InconsistentFit,
    NonContiguousStockProfile,
    ZeroHorizonMass,
    OutputCapacityExceeded,
    Spline(SoilMotifError),
    Mapping(MappingError),
    Integration(IntegrationError),
}

/// Error from a CSR batch operation, naming the 0-based profile where applicable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CsrError {
    pub kind: CsrErrorKind,
    pub profile: usize,
}

fn err(kind: CsrErrorKind, profile: usize) -> CsrError {
    CsrError { kind, profile }
}

/// Borrowed CSR view of horizons grouped by profile.
#[derive(Debug, Clone, Copy)]
pub struct CsrRef<'a> {
    pub top: &'a [f64],
    pub bottom: &'a [f64],
    pub value: &'a [f64],
    pub group_offsets: &'a [usize],
    pub bd: Option<&'a [f64]>,
    pub rf: Option<&'a [f64]>,
}

impl CsrRef<'_> {
    /// Number of profiles represented by `group_offsets`.
    pub fn n_profiles(&self) -> usize {
        self.group_offsets.len().saturating_sub(1)
    }

    fn range(&self, i: usize) -> core::ops::Range<usize> {
        self.group_offsets[i]..self.group_offsets[i + 1]
    }

    /// Check offsets, column lengths, horizon counts, and finiteness.
    pub fn validate(&self) -> Result<(), CsrError> {
        let n = self.group_offsets.len();
        if n < 2 {
            return Err(err(CsrErrorKind::InvalidGroupOffsetsLength, 0));
        }
        let len = self.value.len();
        if self.top.len() != len || self.bottom.len() != len {
            return Err(err(CsrErrorKind::ColumnLengthMismatch, 0));
        }
        if self.bd.is_some_and(|c| c.len() != len) {
            return Err(err(CsrErrorKind::BdLengthMismatch, 0));
        }
        if self.rf.is_some_and(|c| c.len() != len) {
            return Err(err(CsrErrorKind::RfLengthMismatch, 0));
        }
        if self.group_offsets[0] != 0 {
            return Err(err(CsrErrorKind::OffsetsStartNonZero, 0));
        }
        if self.group_offsets[n - 1] != len {
            return Err(err(CsrErrorKind::OffsetsEndMismatch, 0));
        }
        for i in 0..n - 1 {
            let (a, b) = (self.group_offsets[i], self.group_offsets[i + 1]);
            if b < a {
                return Err(err(CsrErrorKind::DecreasingOffsets, i));
            }
            if b == a {
                return Err(err(CsrErrorKind::EmptyProfile, i));
            }
            if b - a > MAX_H {
                return Err(err(CsrErrorKind::HorizonCapacityExceeded, i));
            }
            let finite = |c: &[f64]| c[a..b].iter().all(|x| x.is_finite());
            if !(finite(self.top)
                && finite(self.bottom)
                && finite(self.value)
                && self.bd.map_or(true, finite)
                && self.rf.map_or(true, finite))
            {
                return Err(err(CsrErrorKind::NonFiniteInput, i));
            }
        }
        Ok(())
    }
}

/// Upper bound on total fitted segments for sizing `out_segments`.
///
/// Callers should size `out_segments` to at least `fit_capacity(csr)`,
/// `out_bounds` to at least `fit_capacity(csr) + csr.n_profiles()`, and
/// `out_seg_offsets` to at least `csr.n_profiles() + 1`.
pub fn fit_capacity(csr: &CsrRef<'_>) -> usize {
    csr.value.len().saturating_mul(2)
}

/// Borrowed fitted segments for many profiles.
///
/// Profile `i` owns segments `seg_offsets[i]..seg_offsets[i + 1]` and bounds
/// `seg_offsets[i] + i..=seg_offsets[i + 1] + i`.
#[derive(Debug, Clone, Copy)]
pub struct FitRef<'a> {
    pub segments: &'a [QuadCoeffs],
    pub bounds: &'a [f32],
    pub seg_offsets: &'a [usize],
}

impl FitRef<'_> {
    /// Number of profiles in the fit.
    pub fn n_profiles(&self) -> usize {
        self.seg_offsets.len().saturating_sub(1)
    }

    fn profile(&self, i: usize) -> (&[QuadCoeffs], &[f32]) {
        let (a, b) = (self.seg_offsets[i], self.seg_offsets[i + 1]);
        (&self.segments[a..b], &self.bounds[a + i..=b + i])
    }

    /// Check that offsets, coefficients, and bounds agree.
    pub fn validate(&self) -> Result<(), CsrError> {
        let n = self.n_profiles();
        let ok = n > 0
            && self.seg_offsets[0] == 0
            && self.seg_offsets.windows(2).all(|w| w[0] < w[1])
            && self.seg_offsets[n] == self.segments.len()
            && self.bounds.len() == self.segments.len() + n;
        if ok {
            Ok(())
        } else {
            Err(err(CsrErrorKind::InconsistentFit, 0))
        }
    }
}

fn lambda_for(lambda: &[f64], i: usize, n: usize) -> Result<f32, CsrError> {
    match lambda.len() {
        1 => Ok(lambda[0] as f32),
        l if l == n => Ok(lambda[i] as f32),
        _ => Err(err(CsrErrorKind::InvalidLambdaLength, i)),
    }
}

fn precheck_fit(
    csr: &CsrRef<'_>,
    lambda: &[f64],
    fidelity: SplineFidelity,
) -> Result<usize, CsrError> {
    let n = csr.n_profiles();
    let _ = lambda_for(lambda, 0, n)?;
    if fidelity == SplineFidelity::MassWeighted && (csr.bd.is_none() || csr.rf.is_none()) {
        return Err(err(CsrErrorKind::MissingMassColumns, 0));
    }

    let mut total_segs = 0usize;
    for i in 0..n {
        let r = csr.range(i);
        let lam = lambda_for(lambda, i, n)?;
        if let SplineFidelity::MassWeighted = fidelity {
            let (Some(bd), Some(rf)) = (csr.bd, csr.rf) else {
                return Err(err(CsrErrorKind::MissingMassColumns, i));
            };
            for k in r.clone() {
                let m = horizon_mass(csr.top[k], csr.bottom[k], bd[k], rf[k])
                    .map_err(|e| err(CsrErrorKind::Mapping(e), i))?;
                let w = m as f32;
                if !w.is_finite() || w <= 0.0 {
                    return Err(err(CsrErrorKind::Spline(SoilMotifError::InvalidWeights), i));
                }
            }
        }
        let mut prev_bottom: Option<f32> = None;
        let mut count = r.len();
        for k in r {
            let t = csr.top[k] as f32;
            let b = csr.bottom[k] as f32;
            let v = csr.value[k] as f32;
            if !t.is_finite() || !b.is_finite() || !v.is_finite() {
                return Err(err(CsrErrorKind::Spline(SoilMotifError::NonFiniteInput), i));
            }
            if !lam.is_finite() || lam < 0.0 {
                return Err(err(CsrErrorKind::Spline(SoilMotifError::InvalidLambda), i));
            }
            if t >= b {
                return Err(err(
                    CsrErrorKind::Spline(SoilMotifError::InvalidGeometry),
                    i,
                ));
            }
            if let Some(prev) = prev_bottom {
                if prev > t {
                    return Err(err(
                        CsrErrorKind::Spline(SoilMotifError::InvalidGeometry),
                        i,
                    ));
                }
                if prev < t {
                    count += 1;
                }
            }
            prev_bottom = Some(b);
        }
        total_segs += count;
    }
    Ok(total_segs)
}

/// Fit every profile in `csr`, writing fitted segments, bounds, and offsets
/// into caller-owned slices. Returns the total segment count written.
///
/// `lambda` has length 1 (recycled) or `n_profiles`. `MassWeighted` requires
/// `bd` and `rf` and weights horizons by fine-earth mass. On any validation or
/// capacity error, all output slices are left untouched.
pub fn fit_csr(
    csr: &CsrRef<'_>,
    lambda: &[f64],
    fidelity: SplineFidelity,
    out_segments: &mut [QuadCoeffs],
    out_bounds: &mut [f32],
    out_seg_offsets: &mut [usize],
) -> Result<usize, CsrError> {
    csr.validate()?;
    let n = csr.n_profiles();
    let total_segs = precheck_fit(csr, lambda, fidelity)?;
    if out_seg_offsets.len() < n + 1
        || out_segments.len() < total_segs
        || out_bounds.len() < total_segs + n
    {
        return Err(err(CsrErrorKind::OutputCapacityExceeded, 0));
    }

    out_seg_offsets[0] = 0;
    let mut seg_cursor = 0usize;
    let mut bnd_cursor = 0usize;
    let mut top = [0.0f32; MAX_H];
    let mut bottom = [0.0f32; MAX_H];
    let mut val = [0.0f32; MAX_H];
    let mut w = [0.0f32; MAX_H];
    let mut seg = [QuadCoeffs::default(); 2 * MAX_H];
    let mut bnd = [0.0f32; 2 * MAX_H + 1];

    for i in 0..n {
        let r = csr.range(i);
        let h = r.len();
        let lam = lambda_for(lambda, i, n)?;
        for (idx, k) in r.clone().enumerate() {
            top[idx] = csr.top[k] as f32;
            bottom[idx] = csr.bottom[k] as f32;
            val[idx] = csr.value[k] as f32;
        }
        let cap = 2 * h;
        let res = match fidelity {
            SplineFidelity::Unweighted => fit_equal_area_quad_gapped::<MAX_H>(
                &top[..h],
                &bottom[..h],
                &val[..h],
                lam,
                fidelity,
                &mut seg[..cap],
                &mut bnd[..=cap],
            ),
            SplineFidelity::MassWeighted => {
                let (Some(bd), Some(rf)) = (csr.bd, csr.rf) else {
                    return Err(err(CsrErrorKind::MissingMassColumns, i));
                };
                for (idx, k) in r.enumerate() {
                    let m = horizon_mass(csr.top[k], csr.bottom[k], bd[k], rf[k])
                        .map_err(|e| err(CsrErrorKind::Mapping(e), i))?;
                    w[idx] = m as f32;
                }
                fit_equal_area_quad_gapped_with_weights::<MAX_H>(
                    &top[..h],
                    &bottom[..h],
                    &val[..h],
                    lam,
                    &w[..h],
                    &mut seg[..cap],
                    &mut bnd[..=cap],
                )
            }
        };
        let count = res.map_err(|e| err(CsrErrorKind::Spline(e), i))?;
        out_segments[seg_cursor..seg_cursor + count].copy_from_slice(&seg[..count]);
        out_bounds[bnd_cursor..=bnd_cursor + count].copy_from_slice(&bnd[..=count]);
        seg_cursor += count;
        bnd_cursor += count + 1;
        out_seg_offsets[i + 1] = seg_cursor;
    }

    Ok(seg_cursor)
}

fn eval_one(
    segs: &[QuadCoeffs],
    bounds: &[f32],
    depth: f64,
    clamp: ClampPolicy,
) -> Result<f64, SoilMotifError> {
    if !(f64::from(bounds[0])..=f64::from(bounds[segs.len()])).contains(&depth) {
        return Ok(f64::NAN);
    }
    evaluate(segs, bounds, depth, clamp)
}

fn clamp_policy(vlow: f64, vhigh: f64) -> ClampPolicy {
    ClampPolicy::ClampEval {
        vlow: vlow as f32,
        vhigh: vhigh as f32,
    }
}

/// Evaluate every profile at `depths` (cm), clamped to `[vlow, vhigh]`.
///
/// Depths outside a profile's fitted extent yield `f64::NAN`. Output is
/// profile-major: `out[i * depths.len() + j]`. Caller must supply
/// `out.len() >= fit.n_profiles() * depths.len()`.
pub fn eval_csr(
    fit: &FitRef<'_>,
    depths: &[f64],
    vlow: f64,
    vhigh: f64,
    out: &mut [f64],
) -> Result<(), CsrError> {
    fit.validate()?;
    let n = fit.n_profiles();
    let required = n
        .checked_mul(depths.len())
        .ok_or_else(|| err(CsrErrorKind::OutputCapacityExceeded, 0))?;
    if out.len() < required {
        return Err(err(CsrErrorKind::OutputCapacityExceeded, 0));
    }

    let clamp = clamp_policy(vlow, vhigh);
    for i in 0..n {
        let (s, b) = fit.profile(i);
        let row = i * depths.len();
        for (j, &d) in depths.iter().enumerate() {
            out[row + j] = eval_one(s, b, d, clamp).map_err(|e| err(CsrErrorKind::Spline(e), i))?;
        }
    }
    Ok(())
}

/// Mean of the clamped 1 cm estimates (midpoints 0.5, 1.5, ...) inside each
/// `[breaks[k], breaks[k+1])`. `f64::NAN` where an interval is not fully covered.
///
/// Output is profile-major with `breaks.len().saturating_sub(1)` values per
/// profile. Caller must supply `out.len() >= fit.n_profiles() * breaks.len().saturating_sub(1)`.
pub fn interval_means_csr(
    fit: &FitRef<'_>,
    breaks: &[f64],
    vlow: f64,
    vhigh: f64,
    out: &mut [f64],
) -> Result<(), CsrError> {
    fit.validate()?;
    let n_profiles = fit.n_profiles();
    let n_intervals = breaks.len().saturating_sub(1);
    let required = n_profiles
        .checked_mul(n_intervals)
        .ok_or_else(|| err(CsrErrorKind::OutputCapacityExceeded, 0))?;
    if out.len() < required {
        return Err(err(CsrErrorKind::OutputCapacityExceeded, 0));
    }

    let clamp = clamp_policy(vlow, vhigh);
    for i in 0..n_profiles {
        let (s, b) = fit.profile(i);
        let (lo, hi) = (f64::from(b[0]), f64::from(b[s.len()]));
        let row = i * n_intervals;
        for (k, w) in breaks.windows(2).enumerate() {
            if !(w[0] >= lo && w[1] <= hi && w[0] < w[1]) {
                out[row + k] = f64::NAN;
                continue;
            }
            let (mut sum, mut count) = (0.0, 0usize);
            let mut m = libm::ceil(w[0]) + 0.5;
            while m < w[1] {
                sum += eval_one(s, b, m, clamp).map_err(|e| err(CsrErrorKind::Spline(e), i))?;
                count += 1;
                m += 1.0;
            }
            out[row + k] = if count == 0 {
                f64::NAN
            } else {
                sum / count as f64
            };
        }
    }
    Ok(())
}

/// Analytical mean of the fitted spline over each `(z_top, z_bottom)` interval.
///
/// Output is profile-major: `out[i * intervals.len() + j]` is profile `i`'s
/// mean over interval `j`. Intervals that are invalid or extend outside a
/// profile's fitted extent yield `f64::NAN`. Caller must supply
/// `out.len() >= fit.n_profiles() * intervals.len()`.
pub fn interval_mean_csr(
    fit: &FitRef<'_>,
    intervals: &[(f64, f64)],
    out: &mut [f64],
) -> Result<(), CsrError> {
    fit.validate()?;
    let n_profiles = fit.n_profiles();
    let required = n_profiles
        .checked_mul(intervals.len())
        .ok_or_else(|| err(CsrErrorKind::OutputCapacityExceeded, 0))?;
    if out.len() < required {
        return Err(err(CsrErrorKind::OutputCapacityExceeded, 0));
    }

    for i in 0..n_profiles {
        let (s, b) = fit.profile(i);
        let row = i * intervals.len();
        for (j, &(z_top, z_bottom)) in intervals.iter().enumerate() {
            out[row + j] = interval_mean(s, b, z_top, z_bottom)
                .map_err(|e| err(CsrErrorKind::Spline(e), i))?;
        }
    }
    Ok(())
}

fn precheck_stock(
    csr: &CsrRef<'_>,
    lambda: &[f64],
    bd: &[f64],
    rf: &[f64],
) -> Result<(), CsrError> {
    let n = csr.n_profiles();
    let _ = lambda_for(lambda, 0, n)?;
    for i in 0..n {
        let r = csr.range(i);
        let lam = lambda_for(lambda, i, n)?;
        let mut prev = 0.0;
        let mut cum = 0.0;
        for k in r {
            if csr.top[k] != prev {
                return Err(err(CsrErrorKind::NonContiguousStockProfile, i));
            }
            let m = horizon_mass(csr.top[k], csr.bottom[k], bd[k], rf[k])
                .map_err(|e| err(CsrErrorKind::Mapping(e), i))?;
            if m <= 0.0 {
                return Err(err(CsrErrorKind::ZeroHorizonMass, i));
            }
            prev = csr.bottom[k];
            cum += m;
            if !(cum as f32).is_finite() || !(csr.value[k] as f32).is_finite() {
                return Err(err(CsrErrorKind::Spline(SoilMotifError::NonFiniteInput), i));
            }
            if !lam.is_finite() || lam < 0.0 {
                return Err(err(CsrErrorKind::Spline(SoilMotifError::InvalidLambda), i));
            }
            if !(m as f32).is_finite() || (m as f32) <= 0.0 {
                return Err(err(CsrErrorKind::Spline(SoilMotifError::InvalidWeights), i));
            }
        }
    }
    Ok(())
}

/// Carbon stock (Mg C/ha) per profile over `[z_top, z_bottom]` cm.
///
/// Each profile is fitted in cumulative fine-earth mass space with a
/// mass-weighted spline (weights = horizon mass), so the whole-profile stock
/// is conserved to `f32` precision. Requires `bd` and `rf`. Profiles with depth
/// gaps or a first top other than 0 return `NonContiguousStockProfile`.
/// Caller must supply `out.len() >= csr.n_profiles()`.
pub fn stock_csr(
    csr: &CsrRef<'_>,
    lambda: &[f64],
    z_top: f64,
    z_bottom: f64,
    out: &mut [f64],
) -> Result<(), CsrError> {
    stock_profiles(csr, lambda, z_top, z_bottom, out.len(), |i, s, b, a, z| {
        out[i] = stock_mass_space(s, b, a, z)?;
        Ok(())
    })
}

/// Visit scalar-fitted stock profiles and their mapped mass intervals in CSR order.
///
/// Batch adapters can pack the borrowed coefficients and intervals for a
/// different integration kernel without reimplementing stock's validation,
/// weighted fitting, or depth mapping. The usual CSR-wide prechecks run before
/// visiting any profile. A visitor error stops processing at that profile and
/// is reported as a CSR integration error.
pub fn visit_stock_profiles(
    csr: &CsrRef<'_>,
    lambda: &[f64],
    z_top: f64,
    z_bottom: f64,
    visit: impl FnMut(usize, &[QuadCoeffs], &[f32], f64, f64) -> Result<(), IntegrationError>,
) -> Result<(), CsrError> {
    stock_profiles(csr, lambda, z_top, z_bottom, csr.n_profiles(), visit)
}

fn stock_profiles(
    csr: &CsrRef<'_>,
    lambda: &[f64],
    z_top: f64,
    z_bottom: f64,
    capacity: usize,
    mut visit: impl FnMut(usize, &[QuadCoeffs], &[f32], f64, f64) -> Result<(), IntegrationError>,
) -> Result<(), CsrError> {
    csr.validate()?;
    let n = csr.n_profiles();
    let (Some(bd), Some(rf)) = (csr.bd, csr.rf) else {
        return Err(err(CsrErrorKind::MissingMassColumns, 0));
    };
    if capacity < n {
        return Err(err(CsrErrorKind::OutputCapacityExceeded, 0));
    }
    precheck_stock(csr, lambda, bd, rf)?;

    let mut bounds_z = [(0.0f64, 0.0f64); MAX_H];
    let mut dm = [0.0f64; MAX_H];
    let mut edges = [0.0f32; MAX_H + 1];
    let mut val = [0.0f32; MAX_H];
    let mut w = [0.0f32; MAX_H];
    let mut seg = [QuadCoeffs::default(); MAX_H];
    let mut bnd = [0.0f32; MAX_H + 1];

    for i in 0..n {
        let r = csr.range(i);
        let h = r.len();
        let lam = lambda_for(lambda, i, n)?;
        edges[0] = 0.0;
        let mut cum = 0.0;
        for (idx, k) in r.enumerate() {
            let m = horizon_mass(csr.top[k], csr.bottom[k], bd[k], rf[k])
                .map_err(|e| err(CsrErrorKind::Mapping(e), i))?;
            bounds_z[idx] = (csr.top[k], csr.bottom[k]);
            dm[idx] = m;
            cum += m;
            edges[idx + 1] = cum as f32;
            val[idx] = csr.value[k] as f32;
            w[idx] = m as f32;
        }
        let count = fit_equal_area_quad_gapped_with_weights::<MAX_H>(
            &edges[..h],
            &edges[1..=h],
            &val[..h],
            lam,
            &w[..h],
            &mut seg[..h],
            &mut bnd[..=h],
        )
        .map_err(|e| err(CsrErrorKind::Spline(e), i))?;
        let mass_at = |depth| {
            depth_to_mass(depth, &bounds_z[..h], &dm[..h])
                .map_err(|e| err(CsrErrorKind::Integration(IntegrationError::Mapping(e)), i))
        };
        let a = mass_at(z_top)?;
        let b = mass_at(z_bottom)?;
        visit(i, &seg[..count], &bnd[..=count], a, b)
            .map_err(|e| err(CsrErrorKind::Integration(e), i))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_profile_fit() -> (Vec<QuadCoeffs>, Vec<f32>, Vec<usize>) {
        let segments = vec![
            QuadCoeffs {
                c0: 2.0,
                c1: 0.0,
                c2: 0.0,
            },
            QuadCoeffs {
                c0: 4.0,
                c1: 0.0,
                c2: 0.0,
            },
        ];
        let bounds = vec![0.0, 10.0, 0.0, 10.0];
        let seg_offsets = vec![0, 1, 2];
        (segments, bounds, seg_offsets)
    }

    #[test]
    fn interval_mean_csr_is_profile_major_and_masks_out_of_extent() {
        let (segments, bounds, seg_offsets) = two_profile_fit();
        let fit = FitRef {
            segments: &segments,
            bounds: &bounds,
            seg_offsets: &seg_offsets,
        };
        let intervals = [(2.0, 4.0), (-1.0, 5.0), (10.0, 12.0)];
        let mut out = vec![0.0; 6];
        interval_mean_csr(&fit, &intervals, &mut out).unwrap();
        assert_eq!(out[0], 2.0);
        assert!(out[1].is_nan());
        assert!(out[2].is_nan());
        assert_eq!(out[3], 4.0);
        assert!(out[4].is_nan());
        assert!(out[5].is_nan());
    }

    #[test]
    fn interval_mean_csr_validates_capacity_and_handles_empty_intervals() {
        let (segments, bounds, seg_offsets) = two_profile_fit();
        let fit = FitRef {
            segments: &segments,
            bounds: &bounds,
            seg_offsets: &seg_offsets,
        };
        let mut tiny = vec![0.0; 1];
        assert_eq!(
            interval_mean_csr(&fit, &[(0.0, 5.0), (5.0, 10.0)], &mut tiny),
            Err(CsrError {
                kind: CsrErrorKind::OutputCapacityExceeded,
                profile: 0
            })
        );
        let mut empty_out: [f64; 0] = [];
        interval_mean_csr(&fit, &[], &mut empty_out).unwrap();
    }
}
