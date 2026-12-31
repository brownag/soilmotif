# soilmotif 0.1.0 (Current Development)

## Changes to existing functions

* `sm_optim()` returns a `"soilmotif_optimization"` list. Use `$fitted` and `$params` instead of the vector and `attr(, "par")`. `$fitted` now uses the requested `FUN`.
* Default fits change. `sm_optim()` now also fits the lower and upper level of the curve, returned as `$levels`. Before, the shape was stretched to the observed range (without adding the minimum back), so noise moved the fitted depths. `sm_motif(levels = fit$levels)` redraws a fit. `scale_method = "anchored"` keeps the observed limits.
* If the data run against `ascending`, the fit is flat, with a warning and `$converged = FALSE`.
* `sm_optim()` searches from starts over the whole profile, not only from `params`.
* Renamed arguments: `x`, `X` to `observed`, `params` in `sm_motif()` and `sm_optim()`; `x`, `xlim` to `depth`, `params` in `sm_shape_sigmoid()`; `x`, `y` to `observed`, `predicted` in `sm_optim_rmse()` and `sm_optim_ssq()`. Positional calls still work.
* `sm_motif()` evaluates the shape at `depths` when they are given, and `sm_optim()` fits at them.

## Changes since earlier development versions

* `sm_optim(use_rust = TRUE)` fits the requested `FUN` and `ascending`, and fits a custom `FUN` or `OPTFUN` in R with a warning. It stops on an unknown `algorithm` or `uncertainty_method`.
* Standard errors (`"hessian"`, `"fisher"`, `"jackknife"`) include the uncertainty of the levels. The `"fisher"` ones match `nls()`. A parameter at a limit of the search gets `NaN`, and so does the surface value of `sm_shape_exponential()`, which is fixed at 1 because the levels take its place.
* `sm_optim_bootstrap()` has `ascending = TRUE` as default, like the shape functions. Refits that do not converge count as failed. The result has `level_samples` and `original_fit`.
* `glance()` counts the two levels in `npar` and AIC, and so does `sm_fit_motif_auto()`.
* `sm_batch_optimize_profiles()` returns `levels`, reports RMSE and MAE in the units of the data, and `converged` can be `FALSE`. `sm_fit_batch_profiles()` fits at the `depth` column, and stops if the profiles have different depths.
* `augment(newdata = )` and `plot(depths = )` interpolate the fitted curve, and hold its end values outside the fitted depths.
* `sm_prepare()` returns `NA` where no horizon has a value (it was 0 for `"step"`), closes horizons without a bottom depth at the next horizon or the end of `depth_range`, and uses `sm_mpspline()` for `"spline"`, without the limit of 1000.
* `sm_mpspline()$est_dcm` rows stay with their profile and interval.
* `sm_weathering()` reads input as ppm when a major element is above 100. Mn, P and TiO2 use the right factors.
* `sm_horizon_boundaries_mahalanobis()` is exported.

## Rust core from crates.io

* Building from source now needs Rust 1.85 (1.89 with `SAVVY_FEATURES=arrow`). The Rust core comes from crates.io, so the package no longer carries copies of it. This replaces the rustc 1.81 note below. For developers: the old copy step is gone, and the binding crate lives in `src/rust/`.

## Physical depth functions
* Added `sm_depth_value()`, `sm_depth_mean()` and `sm_depth_integral()` for the `"constant"`, `"linear"`, `"decay"` and `"bell"` families, evaluated by the Rust backend. Parameters are named (`surface`, `slope`, `baseline`, `amplitude`, `length`, `center`, `width`, `value`). Rows with missing inputs return `NA` silently; invalid rows return `NA` with one warning per call.

## Scaling methods and Rust backend cleanup
* Added `scale_method = c("proportional", "anchored")` to `sm_motif()` and `sm_optim()` (preserving `"proportional"` as the default and mapping `"anchored"` to min/max shape normalization) and removed the duplicate `sm_optim()` definition in `R/fit.R`.
* Trimmed the Rust backend (`soilmotif-r` synced from `soilmotif-rs`): moved CSR spline/stock kernels into `soilmotif-core`, routed legacy shape/objective evaluations through `soilmotif-core`, removed unreachable legacy code, and dropped `nalgebra`, `serde`, and `argmin` default features from vendored dependencies.

## Rust backend and equal-area splines
* The Rust backend moved from extendr to savvy. The Rust code now comes from the `soilmotif-r` crate in soilmotif-rs, copied into `src/rust/` and vendored for offline CRAN builds (rustc >= 1.81). tokio and OpenBLAS are no longer required.
* Added `sm_mpspline()`, `sm_mpspline_csr()` and `sm_stock()` for equal-area spline fitting (unweighted or mass-weighted) and stock integration; unweighted 1 cm estimates match mpspline2 within 1e-4 relative.
* Fixed `sm_shape_spline(strict = TRUE, ascending = FALSE)`, which rejected valid descending values.
* Restored the residuals calculation in model-selection fit statistics.
* Removed the internal `test_multi_param_rust` export.

## Phase 3 Features (Advanced Analysis)
* **Uncertainty Quantification (Phase 3e)**:
  - Added block bootstrap for autocorrelated residuals (preserves depth-ordered structure)
  - Added parametric bootstrap for independent residuals
  - Added sieve bootstrap for AR(1) autocorrelated data
  - Full integration with Rust optimization backend
  - Bootstrap methods for all 7 shape families

* **Ecosystem Integration (Phase 3f)**:
  - Full broom methods (tidy, glance, augment) for R ecosystem compatibility
  - Enhanced ggplot2 integration with data preparation helpers
  - Bayesian workflow support with prior generation for Stan and brms
  - Complete visualization system for bootstrap results

* **Weathering Indices Analysis**:
  - Comprehensive element ratio calculations
  - Depth-integrated weathering metrics
  - Element mobility and depletion quantification
  - Weathering stage classification

* **Visualization Improvements**:
  - Base R plotting with bootstrap uncertainty bands
  - Domain-specific weathering visualization functions
  - Dual-mode visualization (base R and ggplot2)

## Previous Release Highlights (0.1.0 Initial)

* Major release with automated model selection and data preprocessing
* Added `sm_fit_motif_auto()` for automatic fitting and ranking of all 7 motif types
* Added `sm_prepare()` for converting horizon data to continuous profiles (step/linear/spline methods)
* Added comprehensive integration tests for end-to-end workflows
* Enhanced documentation with pedogenic interpretations for shape functions
* Added vignette "Fitting Multiple Motif Types"
* Improved parameter initialization with `.suggest_initial_params()`
* Added support for SoilProfileCollection objects via aqp package
* Enhanced error handling and validation throughout

# soilmotif 0.0.4

* Added minimax shape function
* Improved parameter clamping in shape functions
* Added comprehensive test suite

# soilmotif 0.0.3

* Added peak shape function with skewness parameter
* Enhanced optimization with better initial parameter suggestions

# soilmotif 0.0.2

* Added abrupt and exponential shape functions
* Improved documentation and examples

# soilmotif 0.0.1

* Initial package structure, added NEWS.md
