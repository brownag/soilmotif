//! `fast_exp_simd`: f32 `exp` within 1e-6 relative of `libm::expf`.
//!
//! Range: inputs are clamped to `[-87.3, 88.3]`; NaN propagates. Below the
//! clamp the result is the (normal) value `exp(-87.3)`, not a denormal.

use crate::{level, Level, SimdError};

/// Scalar reference (`libm::expf`), used when `simd` is off.
pub fn fast_exp_f32(x: f32) -> f32 {
    libm::expf(x)
}

/// `out[i] = exp(x[i])` using the best available level.
pub fn fast_exp_simd(x: &[f32], out: &mut [f32]) -> Result<(), SimdError> {
    fast_exp_simd_with(level(), x, out)
}

/// As [`fast_exp_simd`] with an explicit level.
pub fn fast_exp_simd_with(level: Level, x: &[f32], out: &mut [f32]) -> Result<(), SimdError> {
    if x.len() != out.len() {
        return Err(SimdError::LengthMismatch);
    }
    #[cfg(feature = "simd")]
    fearless_simd::dispatch!(level, simd => exp_kernel(simd, x, out));
    #[cfg(not(feature = "simd"))]
    {
        let _ = level;
        for (o, &v) in out.iter_mut().zip(x) {
            *o = fast_exp_f32(v);
        }
    }
    Ok(())
}

#[cfg(feature = "simd")]
#[inline(always)]
fn exp_kernel<S: fearless_simd::Simd>(simd: S, x: &[f32], out: &mut [f32]) {
    use fearless_simd::prelude::*;
    let n = <S::f32s as SimdBase<S>>::LEN;
    let mut xs = x.chunks_exact(n);
    let mut os = out.chunks_exact_mut(n);
    for (xi, oi) in xs.by_ref().zip(os.by_ref()) {
        exp_vec(simd, S::f32s::from_slice(simd, xi)).store_slice(oi);
    }
    let rx = xs.remainder();
    let ro = os.into_remainder();
    if !rx.is_empty() {
        let v = S::f32s::from_fn(simd, |i| rx.get(i).copied().unwrap_or(0.0));
        ro.copy_from_slice(&exp_vec(simd, v).as_slice()[..rx.len()]);
    }
}

#[cfg(feature = "simd")]
#[inline(always)]
fn exp_vec<S: fearless_simd::Simd>(simd: S, x: S::f32s) -> S::f32s {
    use fearless_simd::prelude::*;
    let splat = |v: f32| S::f32s::splat(simd, v);
    let xc = x.max(splat(-87.3)).min(splat(88.3));
    // n = round(x / ln2); r = x - n ln2 (Cody-Waite), |r| <= ln2/2.
    let n = xc
        .mul_add(splat(core::f32::consts::LOG2_E), splat(0.5))
        .floor();
    let r = (-n).mul_add(splat(0.693_359_4), xc);
    let r = (-n).mul_add(splat(-2.121_944_4e-4), r);
    // Degree-7 Taylor: truncation <= 5e-9 on |r| <= 0.3466.
    let mut p = splat(1.0 / 5040.0);
    p = p.mul_add(r, splat(1.0 / 720.0));
    p = p.mul_add(r, splat(1.0 / 120.0));
    p = p.mul_add(r, splat(1.0 / 24.0));
    p = p.mul_add(r, splat(1.0 / 6.0));
    p = p.mul_add(r, splat(0.5));
    p = p.mul_add(r, splat(1.0));
    p = p.mul_add(r, splat(1.0));
    // 2^n from exponent bits: n + 127 + 1.5*2^23 has (n + 127) in its low mantissa bits.
    let magic = splat(12_582_912.0 + 127.0);
    let bits = (n + magic).to_bits() - S::u32s::splat(simd, 0x4B40_0000);
    let scale = S::f32s::from_bits(bits << 23u32);
    let y = p * scale;
    // NaN propagation (min/max above do not guarantee it).
    x.simd_eq(x).select(y, x)
}
