# AGENTS.md - soilmotif

## Project Overview
R package for fitting and analyzing soil depth functions. User-facing R API (`sm_*()`) with a Rust backend (savvy) for optimization, batch fitting, horizon analysis and equal-area splines (`sm_mpspline()`, `sm_mpspline_csr()`, `sm_stock()` in `R/mpspline.R`).

## Core Commands
* **Install deps**: `R -e 'remotes::install_deps(dependencies = TRUE)'`
* **Install**: `R CMD INSTALL --no-multiarch --with-keep.source .` (compiles Rust; needs rustc >= 1.85, or >= 1.89 with `SAVVY_FEATURES=arrow`)
* **Test All**: `R -e 'devtools::test()'`
* **Test Target**: `R -e "testthat::test_file('tests/testthat/test-fit.R')"`
* **Docs**: `R -e 'devtools::document()'` (regenerates `man/` and `NAMESPACE`; never hand-edit them)
* **Check**: `R CMD check --as-cran .` (or `make check`; see `Makefile` for other targets)
* **Rust tests**: `make test-rust` (runs `cargo test --locked` in `src/rust`)
* **Vendor for CRAN**: `make vendor` (runs `tools/vendor-rust.sh`; creates `src/rust/vendor.tar.xz` for offline CRAN builds; needed only for a release tarball)
* **ASCII check** (run before every commit; must print nothing):
```bash
! LC_ALL=C grep -rnP '[^\x00-\x7F]' R tests man DESCRIPTION NAMESPACE AGENTS.md CLAUDE.md NEWS.md src/*.c src/Makevars* configure* 2>/dev/null
```

## Project Architecture & Entry Points
* **Layout**: single R package; the Rust binding crate lives in `src/rust/`.
* `R/` user-facing API and validation (`sm_optim()`, `sm_motif()`, `sm_shape_*()`, `sm_depth_*()`, `sm_prepare()`, `sm_mpspline()`, batch, broom, plotting). Run `ls R/`.
* **Rust source**: the binding crate in `src/rust/src` is edited here. The core, `soilmotif-core`, comes from crates.io; core changes start in soilmotif-rs.
* **FFI**: savvy, built with `--features ffi`. Generated `R/000-wrappers.R` and `src/init.c`. `R/fit-rust-wrappers.R` calls `.Call(savvy_<fn>__impl, ...)` because same-named local R wrappers mask the generated ones.
* `tests/testthat/` testthat edition 3; `vignettes/`; `README.Rmd` is the source of `README.md`.

## Code Style & Patterns
* User functions `sm_*()`; internal R helpers `.helper_name()`; Rust wrappers `*_rust()`. See `.github/docs/implementation-guides/naming-conventions.md`.
* Roxygen2 comments in `R/` are the source of truth for docs; examples must run and be ASCII.
* Default depth axis is 1-200 cm; call `sm_prepare()` before optimization. Changing depth defaults needs test, example and vignette updates (`grep -r "c(1, 200)" tests/`).

## Non-Obvious System Behaviors
* `devtools::load_all()`, `devtools::test()` and `R CMD INSTALL` compile the Rust code; do not run two R runs in one checkout at once.
* Order for Rust changes: edit `src/rust/src`, `make wrappers`, `make test-rust`, `make document`, install. `make vendor` is needed only for a release tarball.
* Never name an R function like a generated wrapper (`savvy_*`, or a Rust export name).
* Existing exports in `NAMESPACE` must keep working; update tests and roxygen when changing argument names.

## System Boundaries & Operational Rules
### Always
* Use ASCII only in all files (`R^2`, straight quotes, `->`); run the ASCII check.
* Make focused local commits using Conventional Commits.
* Put scratch files in `.github/working/` (gitignored).
### Ask First
* Any remote action (push, pull request, issue or comment). Do none without explicit user approval.
* Ambiguous requests: ask, and offer options with tradeoffs.
### Never
* Hand-edit generated files (`man/*.Rd`, `NAMESPACE`, `R/000-wrappers.R`, `src/init.c`, `src/rust/api.h`, `src/rust/vendor.tar.xz`).
* Hand-edit `src/rust/Cargo.lock`. Change it only through cargo.

## Secondary Documentation Index
* `.github/docs/` technical reference: `build-and-deployment/`, `feature-guides/`, `implementation-guides/`, `quick-references/`, `troubleshooting/` (start with `ffi-debugging.md`).
* `.github/prompts/0.1.0/00-index.md` implementation roadmap.
* `.github/README.md` directory guide; `.github/archived/` history.
