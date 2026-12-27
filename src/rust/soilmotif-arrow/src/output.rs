//! Core CSR fitting/evaluation/stock execution and Arrow `RecordBatch` export.

use std::sync::Arc;

use arrow_array::{ArrayRef, Float64Array, RecordBatch};
use arrow_schema::{DataType, Field, Schema};
use soilmotif_core::csr::{self as core_csr, FitRef};
use soilmotif_core::{QuadCoeffs, SplineFidelity};

use crate::input::{CsrBatch, IdColumn};
use crate::ArrowAdapterError;

#[cfg(feature = "simd")]
mod simd {
    use soilmotif_core::csr::{self, CsrError, CsrRef, FitRef, MAX_H};
    use soilmotif_core::integrate::IntegrationError;
    use soilmotif_core::QuadCoeffs;
    use soilmotif_simd::spline::{self, SplineSoa};

    const CHUNK: usize = 32;

    #[derive(Default)]
    struct PackedSplines {
        nseg: Vec<u32>,
        bounds: Vec<f32>,
        c0: Vec<f32>,
        c1: Vec<f32>,
        c2: Vec<f32>,
    }

    impl PackedSplines {
        fn resize(&mut self, n: usize, h: usize) {
            self.nseg.resize(n, 0);
            self.bounds.resize((h + 1) * n, 0.0);
            self.c0.resize(h * n, 0.0);
            self.c1.resize(h * n, 0.0);
            self.c2.resize(h * n, 0.0);
        }

        fn set_profile(&mut self, lane: usize, segments: &[QuadCoeffs], bounds: &[f32]) {
            let n = self.nseg.len();
            self.nseg[lane] = segments.len() as u32;
            let last = bounds[segments.len()];
            for (j, edge) in bounds
                .iter()
                .copied()
                .chain(std::iter::repeat(last))
                .take(self.bounds.len() / n)
                .enumerate()
            {
                self.bounds[j * n + lane] = edge;
            }
            for (j, coeffs) in segments.iter().enumerate() {
                let k = j * n + lane;
                self.c0[k] = coeffs.c0;
                self.c1[k] = coeffs.c1;
                self.c2[k] = coeffs.c2;
            }
        }

        fn as_soa(&self) -> SplineSoa<'_> {
            let n = self.nseg.len();
            SplineSoa {
                n,
                h: self.c0.len() / n,
                nseg: &self.nseg,
                bounds: &self.bounds,
                c0: &self.c0,
                c1: &self.c1,
                c2: &self.c2,
            }
        }
    }

    fn profile<'a>(fit: &FitRef<'a>, i: usize) -> (&'a [QuadCoeffs], &'a [f32]) {
        let (a, b) = (fit.seg_offsets[i], fit.seg_offsets[i + 1]);
        (&fit.segments[a..b], &fit.bounds[a + i..=b + i])
    }

    pub(super) fn eval(
        fit: &FitRef<'_>,
        depths: &[f64],
        vlow: f64,
        vhigh: f64,
        out: &mut [f64],
    ) -> Result<(), CsrError> {
        fit.validate()?;
        let n = fit.n_profiles();
        let (lo, hi) = (f64::from(vlow as f32), f64::from(vhigh as f32));
        // Unchecked or oversized public FitBatch inputs go through core so
        // errors retain their original profile/depth order.
        if n < 2
            || !lo.is_finite()
            || !hi.is_finite()
            || lo > hi
            || (0..n).any(|i| {
                let (segments, bounds) = profile(fit, i);
                segments.len() > MAX_H
                    || bounds.iter().any(|b| !b.is_finite())
                    || bounds.windows(2).any(|w| w[0] >= w[1])
                    || segments
                        .iter()
                        .any(|c| !c.c0.is_finite() || !c.c1.is_finite() || !c.c2.is_finite())
            })
        {
            return csr::eval_csr(fit, depths, vlow, vhigh, out);
        }

        let mut packed = PackedSplines::default();
        for start in (0..n).step_by(CHUNK) {
            let end = start.saturating_add(CHUNK).min(n);
            let count = end - start;
            let h = fit.seg_offsets[start..=end]
                .windows(2)
                .map(|w| w[1] - w[0])
                .max()
                .unwrap();
            packed.resize(count, h);
            let mut extents = [(0.0, 0.0); CHUNK];
            for (lane, i) in (start..end).enumerate() {
                let (segments, bounds) = profile(fit, i);
                packed.set_profile(lane, segments, bounds);
                extents[lane] = (f64::from(bounds[0]), f64::from(bounds[segments.len()]));
            }
            let soa = packed.as_soa();
            let mut coordinates = [0.0; CHUNK];
            let mut values = [0.0; CHUNK];
            let mut in_domain = [false; CHUNK];
            for (j, &depth) in depths.iter().enumerate() {
                for (lane, &(top, bottom)) in extents[..count].iter().enumerate() {
                    in_domain[lane] = (top..=bottom).contains(&depth);
                    coordinates[lane] = if in_domain[lane] { depth } else { top };
                }
                if spline::eval_batch_unfused(&soa, &coordinates[..count], &mut values[..count])
                    .is_err()
                {
                    return csr::eval_csr(fit, depths, vlow, vhigh, out);
                }
                for lane in 0..count {
                    out[(start + lane) * depths.len() + j] = if in_domain[lane] {
                        values[lane].clamp(lo, hi)
                    } else {
                        f64::NAN
                    };
                }
            }
        }
        Ok(())
    }

    pub(super) fn stock(
        csr: &CsrRef<'_>,
        lambda: &[f64],
        z_top: f64,
        z_bottom: f64,
        out: &mut [f64],
    ) -> Result<(), CsrError> {
        if out.len() < 2 {
            return csr::stock_csr(csr, lambda, z_top, z_bottom, out);
        }
        let mut packed = PackedSplines::default();
        let mut mass_top = [0.0; CHUNK];
        let mut mass_bottom = [0.0; CHUNK];
        let mut kernel_failed = false;
        let n = out.len();
        csr::visit_stock_profiles(csr, lambda, z_top, z_bottom, |i, segments, bounds, a, b| {
            // The core fitter guarantees finite coefficients and increasing
            // bounds; the scalar integrator also rejects non-finite queries.
            if !a.is_finite() || !b.is_finite() {
                return Err(IntegrationError::NonFiniteInput);
            }
            let lane = i % CHUNK;
            let start = i - lane;
            let end = start.saturating_add(CHUNK).min(n);
            let count = end - start;
            if lane == 0 {
                let h = csr.group_offsets[start..=end]
                    .windows(2)
                    .map(|w| w[1] - w[0])
                    .max()
                    .unwrap();
                packed.resize(count, h);
            }
            packed.set_profile(lane, segments, bounds);
            mass_top[lane] = a;
            mass_bottom[lane] = b;
            if i + 1 == end {
                kernel_failed |= spline::stock_batch(
                    &packed.as_soa(),
                    &mass_top[..count],
                    &mass_bottom[..count],
                    &mut out[start..end],
                )
                .is_err();
            }
            Ok(())
        })?;
        if kernel_failed {
            return csr::stock_csr(csr, lambda, z_top, z_bottom, out);
        }
        Ok(())
    }
}

/// Fitted spline segments and bounds paired with the input profile IDs.
#[derive(Debug, Clone)]
pub struct FitBatch<'a> {
    pub ids: IdColumn<'a>,
    pub profile_rows: Vec<usize>,
    pub segments: Vec<QuadCoeffs>,
    pub bounds: Vec<f32>,
    pub seg_offsets: Vec<usize>,
}

impl FitBatch<'_> {
    /// Number of fitted profiles.
    pub fn n_profiles(&self) -> usize {
        self.seg_offsets.len().saturating_sub(1)
    }

    /// Borrow as a `soilmotif_core::csr::FitRef`.
    pub fn as_fit_ref(&self) -> FitRef<'_> {
        FitRef {
            segments: &self.segments,
            bounds: &self.bounds,
            seg_offsets: &self.seg_offsets,
        }
    }
}

fn f64_col(values: Vec<f64>) -> ArrayRef {
    Arc::new(Float64Array::from(values))
}

fn f64_field(name: &str) -> Field {
    Field::new(name, DataType::Float64, false)
}

/// Fit every profile in `csr` via `soilmotif_core::csr::fit_csr`.
pub fn fit_batch<'a>(
    csr: &CsrBatch<'a>,
    lambda: &[f64],
    fidelity: SplineFidelity,
) -> Result<FitBatch<'a>, ArrowAdapterError> {
    let csr_ref = csr.as_csr_ref();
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
    .map_err(|e| ArrowAdapterError::from_csr(e, Some(&csr_ref), Some(lambda)))?;

    segments.truncate(total_segs);
    bounds.truncate(total_segs + n);
    Ok(FitBatch {
        ids: csr.ids,
        profile_rows: csr.group_offsets[..n].to_vec(),
        segments,
        bounds,
        seg_offsets,
    })
}

/// Export fitted segments as a `RecordBatch` with schema
/// `(id, seg_top, seg_bottom, c0, c1, c2)`, one row per segment.
pub fn fit_to_record_batch(fit: &FitBatch<'_>) -> Result<RecordBatch, ArrowAdapterError> {
    fit.as_fit_ref()
        .validate()
        .map_err(|e| ArrowAdapterError::from_csr(e, None, None))?;

    let n = fit.n_profiles();
    let total_segs = fit.segments.len();

    let id_col = fit.ids.repeat_for_profiles(
        &fit.profile_rows,
        fit.seg_offsets.windows(2).map(|w| w[1] - w[0]),
    );

    let mut seg_top = Vec::with_capacity(total_segs);
    let mut seg_bottom = Vec::with_capacity(total_segs);
    let mut c0 = Vec::with_capacity(total_segs);
    let mut c1 = Vec::with_capacity(total_segs);
    let mut c2 = Vec::with_capacity(total_segs);

    for i in 0..n {
        let (a, b) = (fit.seg_offsets[i], fit.seg_offsets[i + 1]);
        for k in 0..(b - a) {
            let seg = fit.segments[a + k];
            seg_top.push(f64::from(fit.bounds[a + i + k]));
            seg_bottom.push(f64::from(fit.bounds[a + i + k + 1]));
            c0.push(f64::from(seg.c0));
            c1.push(f64::from(seg.c1));
            c2.push(f64::from(seg.c2));
        }
    }

    let schema = Schema::new(vec![
        Field::new("id", fit.ids.data_type(), false),
        f64_field("seg_top"),
        f64_field("seg_bottom"),
        f64_field("c0"),
        f64_field("c1"),
        f64_field("c2"),
    ]);

    Ok(RecordBatch::try_new(
        Arc::new(schema),
        vec![
            id_col,
            f64_col(seg_top),
            f64_col(seg_bottom),
            f64_col(c0),
            f64_col(c1),
            f64_col(c2),
        ],
    )?)
}

/// Evaluate `fit` at `depths` (cm) clamped to `[vlow, vhigh]` and export as a
/// `RecordBatch` with schema `(id, depth, value)`.
///
/// Depths outside a profile's fitted extent produce non-null `f64::NAN`.
pub fn eval_to_record_batch(
    fit: &FitBatch<'_>,
    depths: &[f64],
    vlow: f64,
    vhigh: f64,
) -> Result<RecordBatch, ArrowAdapterError> {
    let n = fit.n_profiles();
    let m = depths.len();
    let total = n.checked_mul(m).ok_or_else(|| {
        ArrowAdapterError::from_csr(
            soilmotif_core::csr::CsrError {
                kind: soilmotif_core::csr::CsrErrorKind::OutputCapacityExceeded,
                profile: 0,
            },
            None,
            None,
        )
    })?;

    let mut values = vec![0.0f64; total];
    #[cfg(feature = "simd")]
    let eval = simd::eval;
    #[cfg(not(feature = "simd"))]
    let eval = core_csr::eval_csr;
    eval(&fit.as_fit_ref(), depths, vlow, vhigh, &mut values)
        .map_err(|e| ArrowAdapterError::from_csr(e, None, None))?;

    let id_col = fit
        .ids
        .repeat_for_profiles(&fit.profile_rows, std::iter::repeat_n(m, n));
    let mut depth_col = Vec::with_capacity(total);
    for _ in 0..n {
        depth_col.extend_from_slice(depths);
    }

    let schema = Schema::new(vec![
        Field::new("id", fit.ids.data_type(), false),
        f64_field("depth"),
        f64_field("value"),
    ]);

    Ok(RecordBatch::try_new(
        Arc::new(schema),
        vec![id_col, f64_col(depth_col), f64_col(values)],
    )?)
}

/// Analytical spline mean over each `(z_top, z_bottom)` interval for every
/// profile in `fit`, exported as a `RecordBatch` with schema
/// `(id, z_top, z_bottom, value)`.
///
/// Rows are profile-major then interval order. Intervals that are invalid or
/// extend outside a profile's fitted extent produce non-null `f64::NAN`.
pub fn interval_mean_to_record_batch(
    fit: &FitBatch<'_>,
    intervals: &[(f64, f64)],
) -> Result<RecordBatch, ArrowAdapterError> {
    let n = fit.n_profiles();
    let m = intervals.len();
    let total = n.checked_mul(m).ok_or_else(|| {
        ArrowAdapterError::from_csr(
            soilmotif_core::csr::CsrError {
                kind: soilmotif_core::csr::CsrErrorKind::OutputCapacityExceeded,
                profile: 0,
            },
            None,
            None,
        )
    })?;

    let mut values = vec![0.0f64; total];
    core_csr::interval_mean_csr(&fit.as_fit_ref(), intervals, &mut values)
        .map_err(|e| ArrowAdapterError::from_csr(e, None, None))?;

    let id_col = fit
        .ids
        .repeat_for_profiles(&fit.profile_rows, std::iter::repeat_n(m, n));
    let mut z_top = Vec::with_capacity(total);
    let mut z_bottom = Vec::with_capacity(total);
    for _ in 0..n {
        for &(top, bottom) in intervals {
            z_top.push(top);
            z_bottom.push(bottom);
        }
    }

    let schema = Schema::new(vec![
        Field::new("id", fit.ids.data_type(), false),
        f64_field("z_top"),
        f64_field("z_bottom"),
        f64_field("value"),
    ]);

    Ok(RecordBatch::try_new(
        Arc::new(schema),
        vec![id_col, f64_col(z_top), f64_col(z_bottom), f64_col(values)],
    )?)
}

/// Integrate carbon stock (Mg C/ha) over `[z_top, z_bottom]` cm for every
/// profile in `csr` and export as a `RecordBatch` with schema
/// `(id, z_top, z_bottom, stock)`.
pub fn stock_to_record_batch(
    csr: &CsrBatch<'_>,
    lambda: &[f64],
    z_top: f64,
    z_bottom: f64,
) -> Result<RecordBatch, ArrowAdapterError> {
    let csr_ref = csr.as_csr_ref();
    let n = csr.n_profiles();
    let mut stocks = vec![0.0f64; n];

    #[cfg(feature = "simd")]
    let stock = simd::stock;
    #[cfg(not(feature = "simd"))]
    let stock = core_csr::stock_csr;
    stock(&csr_ref, lambda, z_top, z_bottom, &mut stocks)
        .map_err(|e| ArrowAdapterError::from_csr(e, Some(&csr_ref), Some(lambda)))?;

    let id_col = csr
        .ids
        .repeat_for_profiles(&csr.group_offsets[..n], std::iter::repeat_n(1usize, n));

    let schema = Schema::new(vec![
        Field::new("id", csr.ids.data_type(), false),
        f64_field("z_top"),
        f64_field("z_bottom"),
        f64_field("stock"),
    ]);

    Ok(RecordBatch::try_new(
        Arc::new(schema),
        vec![
            id_col,
            f64_col(vec![z_top; n]),
            f64_col(vec![z_bottom; n]),
            f64_col(stocks),
        ],
    )?)
}
