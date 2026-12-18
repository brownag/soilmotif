//! Batch quadratic-spline evaluation and mass-space stock kernels over SoA arrays.
//!
//! Layout (h-major): segment `j` of profile `p` is at `[j * n + p]`; `bounds` has
//! `h + 1` rows. Segments `>= nseg[p]` are padding and are ignored (their
//! coefficients may be anything, including NaN). f32 bounds and coefficients are
//! widened exactly to f64; all arithmetic is f64 (ADR 0002).
//!
//! * [`eval_batch`] matches core `spline::evaluate` with `ClampPolicy::None`
//!   for in-domain `x`. Out-of-domain `x` is not an error: it uses the first
//!   (below) or last (above) segment's polynomial; NaN `x` gives NaN. With
//!   `h = 0`, it writes `0.0` to every output.
//! * [`stock_batch`] matches core `integrate::stock_mass_space` (Mg C/ha); the
//!   query is clipped to the spline extent. Inputs are assumed validated.
//!   With `h = 0`, it writes `0.0` to every output.

use crate::{level, Level, SimdError, MAX_H};

const STOCK_SCALE: f64 = 0.1;

/// Spline coefficients for `n` profiles with up to `h` segments each.
#[derive(Clone, Copy, Debug)]
pub struct SplineSoa<'a> {
    /// Profiles.
    pub n: usize,
    /// Maximum segments per profile.
    pub h: usize,
    /// Segments used per profile (`<= h`), length `n`.
    pub nseg: &'a [u32],
    /// Segment edges, length `(h + 1) * n`; padding repeats the last edge.
    pub bounds: &'a [f32],
    /// Constant terms, length `h * n`.
    pub c0: &'a [f32],
    /// Linear terms, length `h * n`.
    pub c1: &'a [f32],
    /// Quadratic terms, length `h * n`.
    pub c2: &'a [f32],
}

impl SplineSoa<'_> {
    fn validate(&self) -> Result<(), SimdError> {
        if self.h > MAX_H {
            return Err(SimdError::TooManyHorizons);
        }
        let hn = self.h * self.n;
        if self.nseg.len() != self.n
            || self.bounds.len() != hn + self.n
            || self.c0.len() != hn
            || self.c1.len() != hn
            || self.c2.len() != hn
        {
            return Err(SimdError::LengthMismatch);
        }
        Ok(())
    }
}

/// `out[p] = spline_p(x[p])` using the best available level; with `h = 0`,
/// writes `0.0` to every output.
pub fn eval_batch(s: &SplineSoa, x: &[f64], out: &mut [f64]) -> Result<(), SimdError> {
    eval_batch_with(level(), s, x, out)
}

/// As [`eval_batch`] with an explicit level.
pub fn eval_batch_with(
    level: Level,
    s: &SplineSoa,
    x: &[f64],
    out: &mut [f64],
) -> Result<(), SimdError> {
    eval_batch_impl(level, s, x, out, true)
}

/// Evaluate with separate multiplies and adds to match core scalar rounding.
///
/// Coordinate selection and out-of-domain behavior are the same as
/// [`eval_batch`].
pub fn eval_batch_unfused(s: &SplineSoa, x: &[f64], out: &mut [f64]) -> Result<(), SimdError> {
    eval_batch_impl(level(), s, x, out, false)
}

fn eval_batch_impl(
    level: Level,
    s: &SplineSoa,
    x: &[f64],
    out: &mut [f64],
    fused: bool,
) -> Result<(), SimdError> {
    s.validate()?;
    if x.len() != s.n || out.len() != s.n {
        return Err(SimdError::LengthMismatch);
    }
    if s.h == 0 {
        out.fill(0.0);
        return Ok(());
    }
    #[cfg(feature = "simd")]
    fearless_simd::dispatch!(level, simd => simd_impl::eval_simd(simd, s, x, out, fused));
    #[cfg(not(feature = "simd"))]
    {
        let _ = (level, fused);
        for p in 0..s.n {
            out[p] = eval_scalar(s, p, x[p]);
        }
    }
    Ok(())
}

/// `out[p]` = stock (Mg C/ha) of profile `p` between mass `m_a[p]` and `m_b[p]`.
/// With `h = 0`, writes `0.0` to every output.
pub fn stock_batch(
    s: &SplineSoa,
    m_a: &[f64],
    m_b: &[f64],
    out: &mut [f64],
) -> Result<(), SimdError> {
    stock_batch_with(level(), s, m_a, m_b, out)
}

/// As [`stock_batch`] with an explicit level.
pub fn stock_batch_with(
    level: Level,
    s: &SplineSoa,
    m_a: &[f64],
    m_b: &[f64],
    out: &mut [f64],
) -> Result<(), SimdError> {
    s.validate()?;
    if m_a.len() != s.n || m_b.len() != s.n || out.len() != s.n {
        return Err(SimdError::LengthMismatch);
    }
    if s.h == 0 {
        out.fill(0.0);
        return Ok(());
    }
    #[cfg(feature = "simd")]
    fearless_simd::dispatch!(level, simd => simd_impl::stock_simd(simd, s, m_a, m_b, out));
    #[cfg(not(feature = "simd"))]
    {
        let _ = level;
        for p in 0..s.n {
            out[p] = stock_scalar(s, p, m_a[p], m_b[p]);
        }
    }
    Ok(())
}

#[cfg(not(feature = "simd"))]
fn eval_scalar(s: &SplineSoa, p: usize, x: f64) -> f64 {
    let nseg = s.nseg[p] as usize;
    let at = |j: usize| f64::from(s.bounds[j * s.n + p]);
    let mut i = 0;
    for j in 1..nseg.min(s.h) {
        i += usize::from(at(j) <= x);
    }
    let k = i * s.n + p;
    let (c0, c1, c2) = (f64::from(s.c0[k]), f64::from(s.c1[k]), f64::from(s.c2[k]));
    c0 + (x - at(i)) * (c1 + (x - at(i)) * c2)
}

#[cfg(not(feature = "simd"))]
fn stock_scalar(s: &SplineSoa, p: usize, m_a: f64, m_b: f64) -> f64 {
    let mut total = 0.0;
    for j in 0..(s.nseg[p] as usize).min(s.h) {
        let top = f64::from(s.bounds[j * s.n + p]);
        let bot = f64::from(s.bounds[(j + 1) * s.n + p]);
        let start = if m_a > top { m_a } else { top };
        let end = if m_b < bot { m_b } else { bot };
        if end > start {
            let k = j * s.n + p;
            let (c0, c1, c2) = (f64::from(s.c0[k]), f64::from(s.c1[k]), f64::from(s.c2[k]));
            let (lower, width) = (start - top, end - start);
            let at_lower = (c2 * lower + c1) * lower + c0;
            let slope = c1 + 2.0 * c2 * lower;
            total += width * (at_lower + width * (slope / 2.0 + width * c2 / 3.0));
        }
    }
    STOCK_SCALE * total
}

#[cfg(feature = "simd")]
mod simd_impl {
    use super::{SplineSoa, STOCK_SCALE};
    use crate::{SimdError, MAX_H};
    use fearless_simd::prelude::*;
    use fearless_simd::Simd;

    #[inline(always)]
    fn f32_at<S: Simd>(simd: S, a: &[f32], base: usize, p0: usize, n: usize) -> S::f64s {
        // Lanes past n repeat the last profile (any finite value; stores are truncated).
        S::f64s::from_fn(simd, |i| f64::from(a[base + (p0 + i).min(n - 1)]))
    }

    #[inline(always)]
    fn f64_at<S: Simd>(simd: S, a: &[f64], p0: usize, n: usize) -> S::f64s {
        S::f64s::from_fn(simd, |i| a[(p0 + i).min(n - 1)])
    }

    #[inline(always)]
    fn nseg_at<S: Simd>(simd: S, s: &SplineSoa, p0: usize) -> S::f64s {
        S::f64s::from_fn(simd, |i| f64::from(s.nseg[(p0 + i).min(s.n - 1)]))
    }

    #[inline(always)]
    fn store<S: Simd>(v: S::f64s, out: &mut [f64], p0: usize) {
        let n = out.len();
        let take = <S::f64s as SimdBase<S>>::LEN.min(n - p0);
        out[p0..p0 + take].copy_from_slice(&v.as_slice()[..take]);
    }

    macro_rules! dispatch_h {
        ($simd:ident, $body:ident, $s:expr, $($a:expr),*) => {
            match $s.h {
                0 => Ok(()),
                1 => $body::<S, 1>($simd, $s, $($a),*),
                2 => $body::<S, 2>($simd, $s, $($a),*),
                3 => $body::<S, 3>($simd, $s, $($a),*),
                4 => $body::<S, 4>($simd, $s, $($a),*),
                5 => $body::<S, 5>($simd, $s, $($a),*),
                6 => $body::<S, 6>($simd, $s, $($a),*),
                7 => $body::<S, 7>($simd, $s, $($a),*),
                8 => $body::<S, 8>($simd, $s, $($a),*),
                9..=MAX_H => $body::<S, 0>($simd, $s, $($a),*),
                _ => Err(SimdError::TooManyHorizons),
            }
        };
    }

    #[inline(always)]
    pub fn eval_simd<S: Simd>(simd: S, s: &SplineSoa, x: &[f64], out: &mut [f64], fused: bool) {
        // Validated by the caller, so the error arm is unreachable.
        let _ = dispatch_h!(simd, eval_kernel, s, x, out, fused);
    }

    #[inline(always)]
    pub fn stock_simd<S: Simd>(simd: S, s: &SplineSoa, a: &[f64], b: &[f64], out: &mut [f64]) {
        let _ = dispatch_h!(simd, stock_kernel, s, a, b, out);
    }

    /// `H == 0` means "use the runtime `s.h`"; otherwise `H` is a compile-time constant.
    #[inline(always)]
    fn eval_kernel<S: Simd, const H: usize>(
        simd: S,
        s: &SplineSoa,
        x: &[f64],
        out: &mut [f64],
        fused: bool,
    ) -> Result<(), SimdError> {
        let h = if H == 0 { s.h } else { H };
        let n = s.n;
        let lanes = <S::f64s as SimdBase<S>>::LEN;
        let inf = S::f64s::splat(simd, f64::INFINITY);
        let mut p0 = 0;
        while p0 < n {
            let xv = f64_at(simd, x, p0, n);
            let nseg = nseg_at(simd, s, p0);
            let mut top = f32_at(simd, s.bounds, 0, p0, n);
            let mut c0 = f32_at(simd, s.c0, 0, p0, n);
            let mut c1 = f32_at(simd, s.c1, 0, p0, n);
            let mut c2 = f32_at(simd, s.c2, 0, p0, n);
            for j in 1..h {
                let bj = f32_at(simd, s.bounds, j * n, p0, n);
                let used = S::f64s::splat(simd, j as f64).simd_lt(nseg);
                let hit = used.select(bj, inf).simd_le(xv);
                top = hit.select(bj, top);
                c0 = hit.select(f32_at(simd, s.c0, j * n, p0, n), c0);
                c1 = hit.select(f32_at(simd, s.c1, j * n, p0, n), c1);
                c2 = hit.select(f32_at(simd, s.c2, j * n, p0, n), c2);
            }
            let o = xv - top;
            let value = if fused {
                o.mul_add(o.mul_add(c2, c1), c0)
            } else {
                c0 + o * (c1 + o * c2)
            };
            store::<S>(value, out, p0);
            p0 += lanes;
        }
        Ok(())
    }

    #[inline(always)]
    fn stock_kernel<S: Simd, const H: usize>(
        simd: S,
        s: &SplineSoa,
        m_a: &[f64],
        m_b: &[f64],
        out: &mut [f64],
    ) -> Result<(), SimdError> {
        let h = if H == 0 { s.h } else { H };
        let n = s.n;
        let lanes = <S::f64s as SimdBase<S>>::LEN;
        let zero = S::f64s::splat(simd, 0.0);
        let neg_inf = S::f64s::splat(simd, f64::NEG_INFINITY);
        let mut p0 = 0;
        while p0 < n {
            let a = f64_at(simd, m_a, p0, n);
            let b = f64_at(simd, m_b, p0, n);
            let nseg = nseg_at(simd, s, p0);
            let mut total = zero;
            for j in 0..h {
                let top = f32_at(simd, s.bounds, j * n, p0, n);
                let bot = f32_at(simd, s.bounds, (j + 1) * n, p0, n);
                let used = S::f64s::splat(simd, j as f64).simd_lt(nseg);
                let bot = used.select(bot, neg_inf);
                let start = a.simd_gt(top).select(a, top);
                let end = b.simd_lt(bot).select(b, bot);
                let live = end.simd_gt(start);
                let c0 = f32_at(simd, s.c0, j * n, p0, n);
                let c1 = f32_at(simd, s.c1, j * n, p0, n);
                let c2 = f32_at(simd, s.c2, j * n, p0, n);
                let lower = start - top;
                let width = end - start;
                let at_lower = (c2 * lower + c1) * lower + c0;
                let slope = c1 + S::f64s::splat(simd, 2.0) * c2 * lower;
                let inner =
                    slope / S::f64s::splat(simd, 2.0) + width * c2 / S::f64s::splat(simd, 3.0);
                let term = width * (at_lower + width * inner);
                total = total + live.select(term, zero);
            }
            store::<S>(total * S::f64s::splat(simd, STOCK_SCALE), out, p0);
            p0 += lanes;
        }
        Ok(())
    }
}
