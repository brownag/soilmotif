//! CSR spline and stock logic over `soilmotif-core`.
//!
//! Profiles are stored as compressed rows: flat `top`, `bottom`, `value`
//! (and optional `bd`, `rf`) columns plus `group_offsets` of length
//! `n_profiles + 1`. R doubles are cast to f32 at the core boundary.

use soilmotif_core::integrate::stock_fixed_depth_from_mass;
use soilmotif_core::mapping::horizon_mass;
use soilmotif_core::spline::{
    evaluate, fit_equal_area_quad_gapped, fit_equal_area_quad_gapped_with_weights,
};
use soilmotif_core::{ClampPolicy, QuadCoeffs, SplineFidelity};
use std::fmt;

const MAX_H: usize = 64;

/// Error naming the offending profile (0-based) where one applies.
#[derive(Debug, Clone, PartialEq)]
pub struct MpsplineError(pub String);

impl fmt::Display for MpsplineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for MpsplineError {}

fn err<T>(msg: String) -> Result<T, MpsplineError> {
    Err(MpsplineError(msg))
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

    fn range(&self, i: usize) -> std::ops::Range<usize> {
        self.group_offsets[i]..self.group_offsets[i + 1]
    }

    /// Check offsets, column lengths, horizon counts and finiteness.
    pub fn validate(&self) -> Result<(), MpsplineError> {
        let n = self.group_offsets.len();
        if n < 2 {
            return err("group_offsets must have length n_profiles + 1 (>= 2)".into());
        }
        let len = self.value.len();
        if self.top.len() != len || self.bottom.len() != len {
            return err("top, bottom and value must have equal length".into());
        }
        for (name, col) in [("bd", self.bd), ("rf", self.rf)] {
            if col.is_some_and(|c| c.len() != len) {
                return err(format!("{name} must have the same length as value"));
            }
        }
        if self.group_offsets[0] != 0 {
            return err("profile 0: group_offsets must start at 0".into());
        }
        if self.group_offsets[n - 1] != len {
            return err(format!(
                "group_offsets must end at {len}, got {}",
                self.group_offsets[n - 1]
            ));
        }
        for i in 0..n - 1 {
            let (a, b) = (self.group_offsets[i], self.group_offsets[i + 1]);
            if b < a {
                return err(format!("profile {i}: group_offsets decrease"));
            }
            if b == a {
                return err(format!("profile {i}: no horizons"));
            }
            if b - a > MAX_H {
                return err(format!("profile {i}: {} horizons exceeds {MAX_H}", b - a));
            }
            let finite = |c: &[f64]| c[a..b].iter().all(|x| x.is_finite());
            if !(finite(self.top)
                && finite(self.bottom)
                && finite(self.value)
                && self.bd.map_or(true, finite)
                && self.rf.map_or(true, finite))
            {
                return err(format!("profile {i}: non-finite input"));
            }
        }
        Ok(())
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

    fn profile(&self, i: usize) -> (&[QuadCoeffs], &[f32]) {
        let (a, b) = (self.seg_offsets[i], self.seg_offsets[i + 1]);
        (&self.segments[a..b], &self.bounds[a + i..=b + i])
    }

    /// Check that offsets and bounds are consistent (for fits rebuilt from R).
    pub fn validate(&self) -> Result<(), MpsplineError> {
        let n = self.n_profiles();
        let ok = n > 0
            && self.seg_offsets[0] == 0
            && self.seg_offsets.windows(2).all(|w| w[0] < w[1])
            && self.seg_offsets[n] == self.segments.len()
            && self.bounds.len() == self.segments.len() + n;
        if ok {
            Ok(())
        } else {
            err("inconsistent fit: segment offsets, coefficients and bounds disagree".into())
        }
    }
}

fn lambda_for(lambda: &[f64], i: usize, n: usize) -> Result<f32, MpsplineError> {
    match lambda.len() {
        1 => Ok(lambda[0] as f32),
        l if l == n => Ok(lambda[i] as f32),
        l => err(format!("lambda has length {l}, expected 1 or {n}")),
    }
}

/// Fit every profile. `lambda` has length 1 (recycled) or `n_profiles`.
/// MassWeighted needs `bd` and `rf` and weights horizons by fine-earth mass.
pub fn fit_csr(
    csr: &Csr<'_>,
    lambda: &[f64],
    fidelity: SplineFidelity,
) -> Result<Fit, MpsplineError> {
    csr.validate()?;
    let n = csr.n_profiles();
    let mut fit = Fit {
        seg_offsets: vec![0],
        ..Fit::default()
    };
    let f32s = |c: &[f64]| c.iter().map(|&x| x as f32).collect::<Vec<_>>();
    for i in 0..n {
        let r = csr.range(i);
        let lam = lambda_for(lambda, i, n)?;
        let (top, bottom, val) = (
            f32s(&csr.top[r.clone()]),
            f32s(&csr.bottom[r.clone()]),
            f32s(&csr.value[r.clone()]),
        );
        let cap = 2 * r.len();
        let mut seg = vec![QuadCoeffs::default(); cap];
        let mut bnd = vec![0.0f32; cap + 1];
        let res = match fidelity {
            SplineFidelity::Unweighted => fit_equal_area_quad_gapped::<MAX_H>(
                &top, &bottom, &val, lam, fidelity, &mut seg, &mut bnd,
            ),
            SplineFidelity::MassWeighted => {
                let (Some(bd), Some(rf)) = (csr.bd, csr.rf) else {
                    return err(format!("profile {i}: mass_weighted needs bd and rf"));
                };
                let w = r
                    .clone()
                    .map(|k| horizon_mass(csr.top[k], csr.bottom[k], bd[k], rf[k]))
                    .map(|m| m.map(|m| m as f32))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| MpsplineError(format!("profile {i}: {e:?}")))?;
                fit_equal_area_quad_gapped_with_weights::<MAX_H>(
                    &top, &bottom, &val, lam, &w, &mut seg, &mut bnd,
                )
            }
        };
        let count = res.map_err(|e| MpsplineError(format!("profile {i}: {e:?}")))?;
        fit.segments.extend_from_slice(&seg[..count]);
        fit.bounds.extend_from_slice(&bnd[..=count]);
        fit.seg_offsets.push(fit.segments.len());
    }
    Ok(fit)
}

fn eval_one(
    segs: &[QuadCoeffs],
    bounds: &[f32],
    depth: f64,
    clamp: ClampPolicy,
) -> Result<f64, MpsplineError> {
    if !(f64::from(bounds[0])..=f64::from(bounds[segs.len()])).contains(&depth) {
        return Ok(f64::NAN);
    }
    evaluate(segs, bounds, depth, clamp).map_err(|e| MpsplineError(format!("{e:?}")))
}

fn clamp_policy(vlow: f64, vhigh: f64) -> ClampPolicy {
    ClampPolicy::ClampEval {
        vlow: vlow as f32,
        vhigh: vhigh as f32,
    }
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
    fit.validate()?;
    let clamp = clamp_policy(vlow, vhigh);
    let mut out = Vec::with_capacity(fit.n_profiles() * depths.len());
    for i in 0..fit.n_profiles() {
        let (s, b) = fit.profile(i);
        for &d in depths {
            out.push(
                eval_one(s, b, d, clamp).map_err(|e| MpsplineError(format!("profile {i}: {e}")))?,
            );
        }
    }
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
    fit.validate()?;
    let clamp = clamp_policy(vlow, vhigh);
    let mut out = Vec::new();
    for i in 0..fit.n_profiles() {
        let (s, b) = fit.profile(i);
        let (lo, hi) = (f64::from(b[0]), f64::from(b[s.len()]));
        for w in breaks.windows(2) {
            if !(w[0] >= lo && w[1] <= hi && w[0] < w[1]) {
                out.push(f64::NAN);
                continue;
            }
            let (mut sum, mut n) = (0.0, 0usize);
            let mut m = w[0].ceil() + 0.5;
            while m < w[1] {
                sum += eval_one(s, b, m, clamp)
                    .map_err(|e| MpsplineError(format!("profile {i}: {e}")))?;
                n += 1;
                m += 1.0;
            }
            out.push(if n == 0 { f64::NAN } else { sum / n as f64 });
        }
    }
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
    csr.validate()?;
    let n = csr.n_profiles();
    let (Some(bd), Some(rf)) = (csr.bd, csr.rf) else {
        return err("stock needs bd and rf".into());
    };
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let r = csr.range(i);
        let lam = lambda_for(lambda, i, n)?;
        let fail = |m: String| MpsplineError(format!("profile {i}: {m}"));
        let mut prev = 0.0;
        let mut bounds_z = Vec::with_capacity(r.len());
        let mut dm = Vec::with_capacity(r.len());
        for k in r.clone() {
            if csr.top[k] != prev {
                return Err(fail(
                    "horizons must be contiguous and start at depth 0 for stock".into(),
                ));
            }
            let m = horizon_mass(csr.top[k], csr.bottom[k], bd[k], rf[k])
                .map_err(|e| fail(format!("{e:?}")))?;
            if m <= 0.0 {
                return Err(fail("horizon has zero fine-earth mass".into()));
            }
            bounds_z.push((csr.top[k], csr.bottom[k]));
            dm.push(m);
            prev = csr.bottom[k];
        }
        let mut edges = vec![0.0f32];
        let mut cum = 0.0;
        for m in &dm {
            cum += m;
            edges.push(cum as f32);
        }
        let val: Vec<f32> = csr.value[r].iter().map(|&x| x as f32).collect();
        let w: Vec<f32> = dm.iter().map(|&m| m as f32).collect();
        let mut seg = vec![QuadCoeffs::default(); dm.len()];
        let mut bnd = vec![0.0f32; dm.len() + 1];
        let count = fit_equal_area_quad_gapped_with_weights::<MAX_H>(
            &edges[..dm.len()],
            &edges[1..],
            &val,
            lam,
            &w,
            &mut seg,
            &mut bnd,
        )
        .map_err(|e| fail(format!("{e:?}")))?;
        let s = stock_fixed_depth_from_mass(
            &seg[..count],
            &bnd[..=count],
            &bounds_z,
            &dm,
            z_top,
            z_bottom,
        )
        .map_err(|e| fail(format!("{e:?}")))?;
        out.push(s);
    }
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
