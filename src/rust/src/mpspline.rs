//! CSR spline and stock logic over `soilmotif-core`.
//!
//! Profiles are stored as compressed rows: flat `top`, `bottom`, `value`
//! (and optional `bd`, `rf`) columns plus `group_offsets` of length
//! `n_profiles + 1`. R doubles are cast to f32 at the core boundary.

use soilmotif_core::csr::{self as core_csr, CsrError, CsrErrorKind, CsrRef, FitRef, MAX_H};
use soilmotif_core::{QuadCoeffs, SplineFidelity};
use std::fmt;

/// Error naming the offending profile (0-based) where one applies.
#[derive(Debug, Clone, PartialEq)]
pub struct MpsplineError(pub String);

impl fmt::Display for MpsplineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for MpsplineError {}

fn map_csr_err(
    err: CsrError,
    csr: Option<&Csr<'_>>,
    lambda: Option<&[f64]>,
    is_stock: bool,
) -> MpsplineError {
    let msg = match err.kind {
        CsrErrorKind::InvalidGroupOffsetsLength => {
            "group_offsets must have length n_profiles + 1 (>= 2)".into()
        }
        CsrErrorKind::ColumnLengthMismatch => "top, bottom and value must have equal length".into(),
        CsrErrorKind::BdLengthMismatch => "bd must have the same length as value".into(),
        CsrErrorKind::RfLengthMismatch => "rf must have the same length as value".into(),
        CsrErrorKind::OffsetsStartNonZero => "profile 0: group_offsets must start at 0".into(),
        CsrErrorKind::OffsetsEndMismatch => {
            let csr = csr.expect("csr context for OffsetsEndMismatch");
            format!(
                "group_offsets must end at {}, got {}",
                csr.value.len(),
                csr.group_offsets[csr.group_offsets.len() - 1]
            )
        }
        CsrErrorKind::DecreasingOffsets => {
            format!("profile {}: group_offsets decrease", err.profile)
        }
        CsrErrorKind::EmptyProfile => format!("profile {}: no horizons", err.profile),
        CsrErrorKind::HorizonCapacityExceeded => {
            let csr = csr.expect("csr context for HorizonCapacityExceeded");
            let count = csr.group_offsets[err.profile + 1] - csr.group_offsets[err.profile];
            format!(
                "profile {}: {} horizons exceeds {MAX_H}",
                err.profile, count
            )
        }
        CsrErrorKind::NonFiniteInput => format!("profile {}: non-finite input", err.profile),
        CsrErrorKind::InvalidLambdaLength => {
            let l = lambda.map_or(0, |v| v.len());
            let n = csr.map_or(0, |c| c.n_profiles());
            format!("lambda has length {l}, expected 1 or {n}")
        }
        CsrErrorKind::MissingMassColumns => {
            if is_stock {
                "stock needs bd and rf".into()
            } else {
                format!("profile {}: mass_weighted needs bd and rf", err.profile)
            }
        }
        CsrErrorKind::InconsistentFit => {
            "inconsistent fit: segment offsets, coefficients and bounds disagree".into()
        }
        CsrErrorKind::NonContiguousStockProfile => {
            format!(
                "profile {}: horizons must be contiguous and start at depth 0 for stock",
                err.profile
            )
        }
        CsrErrorKind::ZeroHorizonMass => {
            format!("profile {}: horizon has zero fine-earth mass", err.profile)
        }
        CsrErrorKind::OutputCapacityExceeded => "output buffer capacity exceeded".into(),
        CsrErrorKind::Spline(e) => format!("profile {}: {e:?}", err.profile),
        CsrErrorKind::Mapping(e) => format!("profile {}: {e:?}", err.profile),
        CsrErrorKind::Integration(e) => format!("profile {}: {e:?}", err.profile),
    };
    MpsplineError(msg)
}

/// CSR view of horizons grouped by profile.
#[derive(Debug, Clone, Copy)]
pub struct Csr<'a> {
    pub top: &'a [f64],
    pub bottom: &'a [f64],
    pub value: &'a [f64],
    pub group_offsets: &'a [usize],
    pub bd: Option<&'a [f64]>,
    pub rf: Option<&'a [f64]>,
}

impl Csr<'_> {
    pub fn n_profiles(&self) -> usize {
        self.group_offsets.len().saturating_sub(1)
    }

    fn as_ref(&self) -> CsrRef<'_> {
        CsrRef {
            top: self.top,
            bottom: self.bottom,
            value: self.value,
            group_offsets: self.group_offsets,
            bd: self.bd,
            rf: self.rf,
        }
    }

    /// Check offsets, column lengths, horizon counts and finiteness.
    pub fn validate(&self) -> Result<(), MpsplineError> {
        self.as_ref()
            .validate()
            .map_err(|e| map_csr_err(e, Some(self), None, false))
    }
}

/// Fitted segments for many profiles. Profile `i` owns segments
/// `seg_offsets[i]..seg_offsets[i+1]` and bounds
/// `seg_offsets[i]+i ..= seg_offsets[i+1]+i`.
#[derive(Debug, Clone, Default)]
pub struct Fit {
    pub segments: Vec<QuadCoeffs>,
    pub bounds: Vec<f32>,
    pub seg_offsets: Vec<usize>,
}

impl Fit {
    pub fn n_profiles(&self) -> usize {
        self.seg_offsets.len().saturating_sub(1)
    }

    fn as_ref(&self) -> FitRef<'_> {
        FitRef {
            segments: &self.segments,
            bounds: &self.bounds,
            seg_offsets: &self.seg_offsets,
        }
    }

    /// Check that offsets and bounds are consistent (for fits rebuilt from R).
    pub fn validate(&self) -> Result<(), MpsplineError> {
        self.as_ref()
            .validate()
            .map_err(|e| map_csr_err(e, None, None, false))
    }
}

/// Fit every profile. `lambda` has length 1 (recycled) or `n_profiles`.
/// MassWeighted needs `bd` and `rf` and weights horizons by fine-earth mass.
pub fn fit_csr(
    csr: &Csr<'_>,
    lambda: &[f64],
    fidelity: SplineFidelity,
) -> Result<Fit, MpsplineError> {
    let csr_ref = csr.as_ref();
    let n = csr.n_profiles();
    let cap = core_csr::fit_capacity(&csr_ref);
    let mut segments = vec![QuadCoeffs::default(); cap];
    let mut bounds = vec![0.0f32; cap + n];
    let mut seg_offsets = vec![0usize; n + 1];
    let total_segs = core_csr::fit_csr(
        &csr_ref,
        lambda,
        fidelity,
        &mut segments,
        &mut bounds,
        &mut seg_offsets,
    )
    .map_err(|e| map_csr_err(e, Some(csr), Some(lambda), false))?;
    segments.truncate(total_segs);
    bounds.truncate(total_segs + n);
    Ok(Fit {
        segments,
        bounds,
        seg_offsets,
    })
}

/// Evaluate every profile at `depths` (cm), clamped to `[vlow, vhigh]`.
/// Depths outside a profile's fitted extent give NaN. Output is
/// profile-major: `out[i * depths.len() + j]`.
pub fn eval_csr(
    fit: &Fit,
    depths: &[f64],
    vlow: f64,
    vhigh: f64,
) -> Result<Vec<f64>, MpsplineError> {
    let mut out = vec![0.0; fit.n_profiles() * depths.len()];
    core_csr::eval_csr(&fit.as_ref(), depths, vlow, vhigh, &mut out)
        .map_err(|e| map_csr_err(e, None, None, false))?;
    Ok(out)
}

/// Mean of the clamped 1 cm estimates (midpoints 0.5, 1.5, ...) inside each
/// `[breaks[k], breaks[k+1])`. NaN where an interval is not fully covered.
/// Output is profile-major with `breaks.len() - 1` values per profile.
pub fn interval_means_csr(
    fit: &Fit,
    breaks: &[f64],
    vlow: f64,
    vhigh: f64,
) -> Result<Vec<f64>, MpsplineError> {
    let n_intervals = breaks.len().saturating_sub(1);
    let mut out = vec![0.0; fit.n_profiles() * n_intervals];
    core_csr::interval_means_csr(&fit.as_ref(), breaks, vlow, vhigh, &mut out)
        .map_err(|e| map_csr_err(e, None, None, false))?;
    Ok(out)
}

/// Carbon stock (Mg C/ha) per profile over `[z_top, z_bottom]` cm.
///
/// Each profile is fitted in cumulative fine-earth mass space with a
/// mass-weighted spline (weights = horizon mass), so the whole-profile stock
/// is conserved to f32 precision. Requires `bd` and `rf`. Profiles with depth
/// gaps or a first top other than 0 are a hard error naming the profile,
/// because depth-to-mass mapping needs contiguous zero-origin horizons.
pub fn stock_csr(
    csr: &Csr<'_>,
    lambda: &[f64],
    z_top: f64,
    z_bottom: f64,
) -> Result<Vec<f64>, MpsplineError> {
    let mut out = vec![0.0; csr.n_profiles()];
    core_csr::stock_csr(&csr.as_ref(), lambda, z_top, z_bottom, &mut out)
        .map_err(|e| map_csr_err(e, Some(csr), Some(lambda), true))?;
    Ok(out)
}

#[cfg(feature = "ffi")]
mod ffi {
    use super::*;
    use savvy::{savvy, NumericSexp, OwnedIntegerSexp, OwnedListSexp, OwnedRealSexp, Sexp};

    fn reals(v: &[f64]) -> savvy::Result<Sexp> {
        Ok(OwnedRealSexp::try_from_slice(v)?.into())
    }

    fn named_list(items: Vec<(&str, Sexp)>) -> savvy::Result<Sexp> {
        let mut out = OwnedListSexp::new(items.len(), true)?;
        for (i, (name, value)) in items.into_iter().enumerate() {
            out.set_name_and_value(i, name, value)?;
        }
        Ok(out.into())
    }

    fn e(err: MpsplineError) -> savvy::Error {
        savvy::Error::new(err.to_string())
    }

    fn offsets(v: &NumericSexp, what: &str) -> savvy::Result<Vec<usize>> {
        v.as_slice_f64()
            .iter()
            .map(|&x| {
                if x.is_finite() && x >= 0.0 && x.fract() == 0.0 {
                    Ok(x as usize)
                } else {
                    Err(savvy::Error::new(format!(
                        "{what} must be non-negative whole numbers"
                    )))
                }
            })
            .collect()
    }

    /// Optional numeric column: NULL -> None.
    fn opt(v: Sexp) -> savvy::Result<Option<Vec<f64>>> {
        if v.is_null() {
            Ok(None)
        } else {
            Ok(Some(NumericSexp::try_from(v)?.as_slice_f64().to_vec()))
        }
    }

    fn fidelity(s: &str) -> savvy::Result<SplineFidelity> {
        match s {
            "unweighted" => Ok(SplineFidelity::Unweighted),
            "mass_weighted" => Ok(SplineFidelity::MassWeighted),
            _ => Err(savvy::Error::new(
                "fidelity must be \"unweighted\" or \"mass_weighted\"",
            )),
        }
    }

    /// Fit CSR profiles.
    ///
    /// `lambda` is a scalar or one value per profile; `fidelity` is
    /// "unweighted" or "mass_weighted"; `bd`/`rf` may be NULL.
    /// Returns c0, c1, c2, bounds and seg_offsets (n_profiles + 1, 0-based).
    ///
    /// @keywords internal
    #[savvy]
    #[allow(clippy::too_many_arguments)]
    fn mpspline_fit_csr_rust(
        top: NumericSexp,
        bottom: NumericSexp,
        value: NumericSexp,
        group_offsets: NumericSexp,
        lambda: NumericSexp,
        fidelity_name: &str,
        bd: Sexp,
        rf: Sexp,
    ) -> savvy::Result<Sexp> {
        let go = offsets(&group_offsets, "group_offsets")?;
        let (bd, rf) = (opt(bd)?, opt(rf)?);
        let csr = Csr {
            top: top.as_slice_f64(),
            bottom: bottom.as_slice_f64(),
            value: value.as_slice_f64(),
            group_offsets: &go,
            bd: bd.as_deref(),
            rf: rf.as_deref(),
        };
        let fit = fit_csr(&csr, lambda.as_slice_f64(), fidelity(fidelity_name)?).map_err(e)?;
        let col = |f: fn(&QuadCoeffs) -> f32| -> Vec<f64> {
            fit.segments.iter().map(|s| f64::from(f(s))).collect()
        };
        let bounds: Vec<f64> = fit.bounds.iter().map(|&b| f64::from(b)).collect();
        let mut so = OwnedIntegerSexp::new(fit.seg_offsets.len())?;
        for (i, &o) in fit.seg_offsets.iter().enumerate() {
            so.set_elt(i, o as i32)?;
        }
        named_list(vec![
            ("c0", reals(&col(|s| s.c0))?),
            ("c1", reals(&col(|s| s.c1))?),
            ("c2", reals(&col(|s| s.c2))?),
            ("bounds", reals(&bounds)?),
            ("seg_offsets", so.into()),
        ])
    }

    /// Evaluate a fit from `mpspline_fit_csr_rust` at `depths` and `breaks`.
    ///
    /// Returns `estimates` (profile-major, n_profiles x length(depths)) and
    /// `interval` (profile-major, n_profiles x (length(breaks) - 1)); NaN
    /// outside a profile's extent.
    ///
    /// @keywords internal
    #[savvy]
    #[allow(clippy::too_many_arguments)]
    fn mpspline_eval_csr_rust(
        c0: NumericSexp,
        c1: NumericSexp,
        c2: NumericSexp,
        bounds: NumericSexp,
        seg_offsets: NumericSexp,
        depths: NumericSexp,
        breaks: NumericSexp,
        vlow: f64,
        vhigh: f64,
    ) -> savvy::Result<Sexp> {
        let (c0, c1, c2) = (c0.as_slice_f64(), c1.as_slice_f64(), c2.as_slice_f64());
        if c1.len() != c0.len() || c2.len() != c0.len() {
            return Err(savvy::Error::new("c0, c1 and c2 must have equal length"));
        }
        let fit = Fit {
            segments: (0..c0.len())
                .map(|k| QuadCoeffs {
                    c0: c0[k] as f32,
                    c1: c1[k] as f32,
                    c2: c2[k] as f32,
                })
                .collect(),
            bounds: bounds.as_slice_f64().iter().map(|&b| b as f32).collect(),
            seg_offsets: offsets(&seg_offsets, "seg_offsets")?,
        };
        let est = eval_csr(&fit, depths.as_slice_f64(), vlow, vhigh).map_err(e)?;
        let iv = interval_means_csr(&fit, breaks.as_slice_f64(), vlow, vhigh).map_err(e)?;
        named_list(vec![("estimates", reals(&est)?), ("interval", reals(&iv)?)])
    }

    /// Stock (Mg C/ha) per profile over `[z_top, z_bottom]` cm.
    ///
    /// @keywords internal
    #[savvy]
    #[allow(clippy::too_many_arguments)]
    fn stock_csr_rust(
        top: NumericSexp,
        bottom: NumericSexp,
        value: NumericSexp,
        group_offsets: NumericSexp,
        bd: NumericSexp,
        rf: NumericSexp,
        lambda: NumericSexp,
        z_top: f64,
        z_bottom: f64,
    ) -> savvy::Result<Sexp> {
        let go = offsets(&group_offsets, "group_offsets")?;
        let csr = Csr {
            top: top.as_slice_f64(),
            bottom: bottom.as_slice_f64(),
            value: value.as_slice_f64(),
            group_offsets: &go,
            bd: Some(bd.as_slice_f64()),
            rf: Some(rf.as_slice_f64()),
        };
        let stock = stock_csr(&csr, lambda.as_slice_f64(), z_top, z_bottom).map_err(e)?;
        named_list(vec![("stock", reals(&stock)?)])
    }
}
