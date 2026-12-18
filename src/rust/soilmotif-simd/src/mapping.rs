//! Batch `depth_to_mass` / `mass_to_depth` kernels (f64 lanes, one lane per profile).
//!
//! Mirror `soilmotif_core::mapping` (branchless: compare + select, safe
//! denominator 1, no NaN on 100%-rock or zero-thickness horizons). Callers
//! must validate profiles first, as core's `mapping` validation does (finite,
//! contiguous, nonnegative thickness and mass; finite nonnegative `eps`).
//! Invalid profiles give unspecified but non-panicking output. A NaN `z` or
//! `m` yields a NaN output. Zero-thickness, zero-mass padding is allowed.

use crate::{level, Level, SimdError, MAX_H};

/// Profiles in h-major SoA layout: element `(horizon j, profile p)` is `[j * n + p]`.
pub struct ProfileSoa<'a> {
    /// Number of profiles.
    pub n: usize,
    /// Horizons per profile (pad with zero-thickness, zero-mass horizons).
    pub h: usize,
    /// Horizon tops (cm), length `h * n`.
    pub top: &'a [f64],
    /// Horizon bottoms (cm), length `h * n`.
    pub bottom: &'a [f64],
    /// Horizon fine-earth mass (g/cm²), length `h * n`.
    pub dm: &'a [f64],
}

fn check(p: &ProfileSoa, q: &[f64], out: &[f64]) -> Result<(), SimdError> {
    if p.h > MAX_H {
        return Err(SimdError::TooManyHorizons);
    }
    let len = p.h.checked_mul(p.n).ok_or(SimdError::LengthMismatch)?;
    if q.len() != p.n
        || out.len() != p.n
        || p.top.len() != len
        || p.bottom.len() != len
        || p.dm.len() != len
    {
        return Err(SimdError::LengthMismatch);
    }
    Ok(())
}

/// `out[p]` = cumulative mass at depth `z[p]`, best available level.
pub fn depth_to_mass_batch(p: &ProfileSoa, z: &[f64], out: &mut [f64]) -> Result<(), SimdError> {
    depth_to_mass_batch_with(level(), p, z, out)
}

/// `out[p]` = depth at cumulative mass `m[p]`, best available level.
pub fn mass_to_depth_batch(
    p: &ProfileSoa,
    m: &[f64],
    eps: f64,
    out: &mut [f64],
) -> Result<(), SimdError> {
    mass_to_depth_batch_with(level(), p, m, eps, out)
}

/// As [`depth_to_mass_batch`] with an explicit level.
pub fn depth_to_mass_batch_with(
    level: Level,
    p: &ProfileSoa,
    z: &[f64],
    out: &mut [f64],
) -> Result<(), SimdError> {
    check(p, z, out)?;
    if p.h == 0 {
        out.fill(0.0);
        return Ok(());
    }
    #[cfg(feature = "simd")]
    fearless_simd::dispatch!(level, simd => d2m_simd(simd, p, z, out));
    #[cfg(not(feature = "simd"))]
    {
        let _ = level;
        for i in 0..p.n {
            let depth_max = p.bottom[(p.h - 1) * p.n + i];
            let q = z[i].max(0.0).min(depth_max);
            let mut mass = 0.0;
            for j in 0..p.h {
                let k = j * p.n + i;
                let t = p.bottom[k] - p.top[k];
                let positive = t > 0.0;
                let safe = if positive { t } else { 1.0 };
                let f = ((q - p.top[k]) / safe).max(0.0).min(1.0);
                mass += if positive { f } else { 0.0 } * p.dm[k];
            }
            out[i] = if z[i].is_nan() { z[i] } else { mass };
        }
    }
    Ok(())
}

/// As [`mass_to_depth_batch`] with an explicit level.
pub fn mass_to_depth_batch_with(
    level: Level,
    p: &ProfileSoa,
    m: &[f64],
    eps: f64,
    out: &mut [f64],
) -> Result<(), SimdError> {
    check(p, m, out)?;
    if p.h == 0 {
        out.fill(0.0);
        return Ok(());
    }
    #[cfg(feature = "simd")]
    fearless_simd::dispatch!(level, simd => m2d_simd(simd, p, m, eps, out));
    #[cfg(not(feature = "simd"))]
    {
        let _ = level;
        for i in 0..p.n {
            let total: f64 = (0..p.h).map(|j| p.dm[j * p.n + i]).sum();
            let q = m[i].max(0.0).min(total);
            let (mut top_mass, mut depth) = (0.0, 0.0);
            for j in 0..p.h {
                let k = j * p.n + i;
                let positive = p.dm[k] > eps;
                let safe = if positive { p.dm[k] } else { 1.0 };
                let f = ((q - top_mass) / safe).max(0.0).min(1.0);
                let f = if positive {
                    f
                } else if q > top_mass {
                    1.0
                } else {
                    0.0
                };
                depth += (p.bottom[k] - p.top[k]) * f;
                top_mass += p.dm[k];
            }
            out[i] = if m[i].is_nan() { m[i] } else { depth };
        }
    }
    Ok(())
}

#[cfg(feature = "simd")]
use fearless_simd::{prelude::*, Simd};

/// Load lane vector at `start`; lanes past the end of the profile range read 0.
#[cfg(feature = "simd")]
#[inline(always)]
fn load<S: Simd>(simd: S, a: &[f64], start: usize, end: usize) -> S::f64s {
    let len = <S::f64s as SimdBase<S>>::LEN;
    if start + len <= end {
        S::f64s::from_slice(simd, &a[start..start + len])
    } else {
        S::f64s::from_fn(simd, |i| if start + i < end { a[start + i] } else { 0.0 })
    }
}

/// Store the first `out.len()` lanes of `v`.
#[cfg(feature = "simd")]
#[inline(always)]
fn store<S: Simd>(v: S::f64s, out: &mut [f64]) {
    let l = out.len();
    out.copy_from_slice(&v.as_slice()[..l]);
}

/// `x` clamped to `[lo, hi]` by compare + select (NaN stays NaN).
#[cfg(feature = "simd")]
#[inline(always)]
fn clamp<S: Simd>(x: S::f64s, lo: S::f64s, hi: S::f64s) -> S::f64s {
    let x = x.simd_lt(lo).select(lo, x);
    x.simd_gt(hi).select(hi, x)
}

#[cfg(feature = "simd")]
#[inline(always)]
fn d2m_simd<S: Simd>(simd: S, p: &ProfileSoa, z: &[f64], out: &mut [f64]) {
    match p.h {
        1 => d2m_kernel::<S, 1>(simd, p, z, out),
        2 => d2m_kernel::<S, 2>(simd, p, z, out),
        3 => d2m_kernel::<S, 3>(simd, p, z, out),
        4 => d2m_kernel::<S, 4>(simd, p, z, out),
        5 => d2m_kernel::<S, 5>(simd, p, z, out),
        6 => d2m_kernel::<S, 6>(simd, p, z, out),
        7 => d2m_kernel::<S, 7>(simd, p, z, out),
        8 => d2m_kernel::<S, 8>(simd, p, z, out),
        _ => d2m_body(simd, p, p.h, z, out),
    }
}

#[cfg(feature = "simd")]
#[inline(always)]
fn d2m_kernel<S: Simd, const H: usize>(simd: S, p: &ProfileSoa, z: &[f64], out: &mut [f64]) {
    d2m_body(simd, p, H, z, out)
}

#[cfg(feature = "simd")]
#[inline(always)]
fn d2m_body<S: Simd>(simd: S, p: &ProfileSoa, h: usize, z: &[f64], out: &mut [f64]) {
    let n = p.n;
    let len = <S::f64s as SimdBase<S>>::LEN;
    let (zero, one) = (S::f64s::splat(simd, 0.0), S::f64s::splat(simd, 1.0));
    let mut s = 0;
    while s < n {
        let end = (s + len).min(n);
        let zv = load(simd, z, s, n);
        let depth_max = load(simd, p.bottom, (h - 1) * n + s, h * n);
        let q = clamp::<S>(zv, zero, depth_max);
        let mut mass = zero;
        for j in 0..h {
            let k = j * n + s;
            let top = load(simd, p.top, k, (j + 1) * n);
            let t = load(simd, p.bottom, k, (j + 1) * n) - top;
            let positive = t.simd_gt(zero);
            let safe = positive.select(t, one);
            let f = clamp::<S>((q - top) / safe, zero, one);
            mass += positive.select(f, zero) * load(simd, p.dm, k, (j + 1) * n);
        }
        store::<S>(zv.simd_eq(zv).select(mass, zv), &mut out[s..end]);
        s = end;
    }
}

#[cfg(feature = "simd")]
#[inline(always)]
fn m2d_simd<S: Simd>(simd: S, p: &ProfileSoa, m: &[f64], eps: f64, out: &mut [f64]) {
    match p.h {
        1 => m2d_kernel::<S, 1>(simd, p, m, eps, out),
        2 => m2d_kernel::<S, 2>(simd, p, m, eps, out),
        3 => m2d_kernel::<S, 3>(simd, p, m, eps, out),
        4 => m2d_kernel::<S, 4>(simd, p, m, eps, out),
        5 => m2d_kernel::<S, 5>(simd, p, m, eps, out),
        6 => m2d_kernel::<S, 6>(simd, p, m, eps, out),
        7 => m2d_kernel::<S, 7>(simd, p, m, eps, out),
        8 => m2d_kernel::<S, 8>(simd, p, m, eps, out),
        _ => m2d_body(simd, p, p.h, m, eps, out),
    }
}

#[cfg(feature = "simd")]
#[inline(always)]
fn m2d_kernel<S: Simd, const H: usize>(
    simd: S,
    p: &ProfileSoa,
    m: &[f64],
    eps: f64,
    out: &mut [f64],
) {
    m2d_body(simd, p, H, m, eps, out)
}

#[cfg(feature = "simd")]
#[inline(always)]
fn m2d_body<S: Simd>(simd: S, p: &ProfileSoa, h: usize, m: &[f64], eps: f64, out: &mut [f64]) {
    let n = p.n;
    let len = <S::f64s as SimdBase<S>>::LEN;
    let (zero, one) = (S::f64s::splat(simd, 0.0), S::f64s::splat(simd, 1.0));
    let eps = S::f64s::splat(simd, eps);
    let mut s = 0;
    while s < n {
        let end = (s + len).min(n);
        let mv = load(simd, m, s, n);
        let mut total = zero;
        for j in 0..h {
            total += load(simd, p.dm, j * n + s, (j + 1) * n);
        }
        let q = clamp::<S>(mv, zero, total);
        let (mut mass_top, mut depth) = (zero, zero);
        for j in 0..h {
            let k = j * n + s;
            let dm = load(simd, p.dm, k, (j + 1) * n);
            let positive = dm.simd_gt(eps);
            let safe = positive.select(dm, one);
            let f = clamp::<S>((q - mass_top) / safe, zero, one);
            let crossed = q.simd_gt(mass_top).select(one, zero);
            let f = positive.select(f, crossed);
            let t = load(simd, p.bottom, k, (j + 1) * n) - load(simd, p.top, k, (j + 1) * n);
            depth += t * f;
            mass_top += dm;
        }
        store::<S>(mv.simd_eq(mv).select(depth, mv), &mut out[s..end]);
        s = end;
    }
}
