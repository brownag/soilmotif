//! Linear fPCA definite integrals from tabulated basis antiderivatives.
//!
//! A [`BasisTableRef`] holds a strictly increasing depth grid of `G >= 2`
//! points and the antiderivatives `Phi_k` of `K` basis functions, stored
//! row-major as `K x G` (row `k` is `antideriv[k * G..(k + 1) * G]`).
//! Antiderivatives are linearly interpolated between grid points. A mean curve
//! is represented as an extra row paired with score 1. The integral is signed:
//! `sum_k c_k [Phi_k(z1) - Phi_k(z0)]`, so a reversed interval is negated and a
//! zero-length one is 0. All values are f64.

/// Borrowed basis antiderivative table.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BasisTableRef<'a> {
    /// Strictly increasing grid, `G >= 2` entries.
    pub z_grid: &'a [f64],
    /// `K x G` row-major antiderivative values, one row per basis function.
    pub antideriv: &'a [f64],
}

/// Invalid table or integration query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FpcaError {
    /// The grid has fewer than two points or is not strictly increasing.
    InvalidGrid,
    /// `antideriv.len()` is not `scores.len() * z_grid.len()`.
    InvalidDimensions,
    /// A grid, table, score, or endpoint value is NaN or infinite.
    NonFiniteInput,
    /// An endpoint lies outside `[z_grid[0], z_grid[G - 1]]`.
    EndpointOutOfRange,
}

/// Interval index and interpolation weight of `z` on the grid.
fn locate(grid: &[f64], z: f64) -> (usize, f64) {
    let i = grid.partition_point(|&g| g <= z).clamp(1, grid.len() - 1) - 1;
    (i, (z - grid[i]) / (grid[i + 1] - grid[i]))
}

/// Signed integral `sum_k scores[k] * (Phi_k(z1) - Phi_k(z0))`.
///
/// `K = scores.len()`; empty scores give 0 after validation.
///
/// Errors: `InvalidGrid`, `InvalidDimensions`, `NonFiniteInput`, and
/// `EndpointOutOfRange` as documented on [`FpcaError`]; nothing is computed
/// until all checks pass.
pub fn integral(
    table: BasisTableRef<'_>,
    scores: &[f64],
    z0: f64,
    z1: f64,
) -> Result<f64, FpcaError> {
    let grid = table.z_grid;
    let g = grid.len();
    if !grid.iter().all(|v| v.is_finite()) {
        return Err(FpcaError::NonFiniteInput);
    }
    if g < 2 || !grid.windows(2).all(|w| w[0] < w[1]) {
        return Err(FpcaError::InvalidGrid);
    }
    if scores.len().checked_mul(g) != Some(table.antideriv.len()) {
        return Err(FpcaError::InvalidDimensions);
    }
    if !(scores
        .iter()
        .chain(table.antideriv)
        .chain(&[z0, z1])
        .all(|v| v.is_finite()))
    {
        return Err(FpcaError::NonFiniteInput);
    }
    let (lo, hi) = (grid[0], grid[g - 1]);
    if z0 < lo || z0 > hi || z1 < lo || z1 > hi {
        return Err(FpcaError::EndpointOutOfRange);
    }
    if scores.is_empty() {
        return Ok(0.0);
    }

    let (i0, w0) = locate(grid, z0);
    let (i1, w1) = locate(grid, z1);
    let mut total = 0.0;
    for (&c, row) in scores.iter().zip(table.antideriv.chunks_exact(g)) {
        let p0 = row[i0] + (row[i0 + 1] - row[i0]) * w0;
        let p1 = row[i1] + (row[i1 + 1] - row[i1]) * w1;
        total += c * (p1 - p0);
    }
    Ok(total)
}
