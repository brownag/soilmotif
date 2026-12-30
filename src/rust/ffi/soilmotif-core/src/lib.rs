#![cfg_attr(not(test), no_std)]

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct QuadCoeffs {
    pub c0: f32,
    pub c1: f32,
    pub c2: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplineFidelity {
    /// Standard Bishop (1999) / Malone (2009) unweighted horizon means (mpspline2 parity).
    Unweighted,
    /// Mass/thickness-weighted fidelity: exact global conservation for all lambda >= 0.
    MassWeighted,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ClampPolicy {
    None,
    ClampEval { vlow: f32, vhigh: f32 },
}

/// Scalar spline fitting and evaluation.
pub mod spline;

/// Allocation-free CSR batch spline fitting, evaluation, and stock integration.
pub mod csr;

/// Scalar depth-to-mass and mass-to-depth coordinate mapping.
pub mod mapping;

/// Scalar soil-carbon stock integration.
pub mod integrate;

/// Scalar sigmoid-staircase motif evaluation and integration.
pub mod motif;

/// Allocation-free fitting of sigmoid-staircase motifs.
pub mod motif_fit;

/// Shared scalar depth-shape API, parameter layouts, validation contract, and typed dispatcher.
pub mod shape;

/// Allocation-free value evaluators for parametric shape families.
pub mod shape_curves;

/// Allocation-free monotone and restricted cubic spline evaluation and depth derivatives.
pub mod shape_splines;

/// Orthonormal three-part Helmert isometric log-ratio transform and its softmax inverse.
pub mod ilr;

/// Physical depth functions (constant, linear, exponential, Gaussian): point values, interval means and integrals.
pub mod depth_function;

/// Linear fPCA definite integrals from tabulated basis antiderivatives.
pub mod fpca;

#[cfg(test)]
mod tests {
    use super::{ClampPolicy, QuadCoeffs, SplineFidelity};

    #[test]
    fn constructs_public_types() {
        let coeffs = QuadCoeffs {
            c0: 1.0,
            c1: 2.0,
            c2: 3.0,
        };
        let fidelity = SplineFidelity::Unweighted;
        let clamp = ClampPolicy::ClampEval {
            vlow: 0.0,
            vhigh: 1.0,
        };

        assert_eq!(coeffs.c2, 3.0);
        assert_eq!(fidelity, SplineFidelity::Unweighted);
        assert_eq!(
            clamp,
            ClampPolicy::ClampEval {
                vlow: 0.0,
                vhigh: 1.0
            }
        );
    }
}
