//! Orthonormal three-part Helmert isometric log-ratio (ILR) transform.
//!
//! Compositions are `[x0, x1, x2]` (for example sand, silt, clay) of finite,
//! strictly positive parts; the forward transform is scale-invariant, so the
//! parts need not sum to 1. Coordinates are `[z1, z2]` with
//! `z1 = (ln x0 - ln x1) / sqrt(2)` and
//! `z2 = (ln x0 + ln x1 - 2 ln x2) / sqrt(6)`; both are signed. The inverse
//! applies the transposed Helmert projection and a max-shifted softmax, so its
//! parts are positive and sum to 1 without renormalization. All values are f64.

use libm::{exp, log};

const FRAC_1_SQRT_2: f64 = 0.707_106_781_186_547_5;
const FRAC_1_SQRT_6: f64 = 0.408_248_290_463_863;

/// Invalid ILR input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IlrError {
    /// An input value is NaN or infinite.
    NonFiniteInput,
    /// A composition part is zero or negative.
    NonPositivePart,
}

impl core::fmt::Display for IlrError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::NonFiniteInput => "ILR inputs must be finite",
            Self::NonPositivePart => "composition parts must be strictly positive",
        })
    }
}

/// Map a positive composition `[x0, x1, x2]` to ILR coordinates `[z1, z2]`.
///
/// Errors: `NonFiniteInput` for NaN or infinite parts, `NonPositivePart` for
/// parts `<= 0`.
pub fn ilr_forward(x: [f64; 3]) -> Result<[f64; 2], IlrError> {
    if !x.iter().all(|v| v.is_finite()) {
        return Err(IlrError::NonFiniteInput);
    }
    if !x.iter().all(|&v| v > 0.0) {
        return Err(IlrError::NonPositivePart);
    }
    let (l0, l1, l2) = (log(x[0]), log(x[1]), log(x[2]));
    Ok([
        (l0 - l1) * FRAC_1_SQRT_2,
        (l0 + l1 - 2.0 * l2) * FRAC_1_SQRT_6,
    ])
}

/// Map ILR coordinates `[z1, z2]` to a closed composition `[x0, x1, x2]`.
///
/// Parts are positive and sum to 1. Large coordinates may underflow small
/// parts to 0 but never produce NaN or infinity.
///
/// Errors: `NonFiniteInput` for NaN or infinite coordinates.
pub fn ilr_inverse(z: [f64; 2]) -> Result<[f64; 3], IlrError> {
    if !z.iter().all(|v| v.is_finite()) {
        return Err(IlrError::NonFiniteInput);
    }
    let a = z[0] * FRAC_1_SQRT_2;
    let b = z[1] * FRAC_1_SQRT_6;
    let u = [a + b, b - a, -2.0 * b];
    let max = u[0].max(u[1]).max(u[2]);
    let e = [exp(u[0] - max), exp(u[1] - max), exp(u[2] - max)];
    let sum = e[0] + e[1] + e[2];
    Ok([e[0] / sum, e[1] / sum, e[2] / sum])
}
