# AGENTS.md - soilmotif

## Project Overview
R package for fitting and analyzing soil depth functions. User-facing R API (`sm_*()`) with a Rust backend for optimization, batch fitting and horizon analysis.

## Core Commands
* **Install deps**: `R -e 'remotes::install_deps(dependencies = TRUE)'`
* **Install**: `R CMD INSTALL --no-multiarch --with-keep.source .` (compiles Rust)
* **Test All**: `R -e 'devtools::test()'`
* **Test Target**: `R -e "testthat::test_file('tests/testthat/test-fit.R')"`
* **Docs**: `R -e 'devtools::document()'` (regenerates `man/` and `NAMESPACE`; never hand-edit them)
* **Check**: `R CMD check --as-cran .` (or `make check`; see `Makefile` for other targets)
* **ASCII check** (run before every commit; must print nothing):
```bash
! LC_ALL=C grep -rnP '[^\x00-\x7F]' R tests man DESCRIPTION NAMESPACE AGENTS.md CLAUDE.md NEWS.md src/*.c src/Makevars* configure* 2>/dev/null
```

## Project Architecture & Entry Points
* **Layout**: single R package with an embedded Rust staticlib.
* `R/` user-facing API and validation (`sm_optim()`, `sm_motif()`, `sm_shape_*()`, `sm_prepare()`, batch, broom, plotting). Run `ls R/`.
* `src/*.rs` Rust computation (optimizer, objective, shape functions, batch via rayon, uncertainty, horizons). FFI exports live in `src/lib.rs`.
* **FFI today**: extendr. Generated wrappers in `R/extendr-wrappers.R`; some R code calls `.Call("wrap__<fn>", ..., PACKAGE = "soilmotif")` (`R/fit-rust-wrappers.R`, `R/horizons.R`).
* **Migration in progress**: the Rust is moving to the `soilmotif-r` crate in the soilmotif-rs workspace (savvy bindings). It will be synced into a generated `src/rust/`; never hand-edit `src/rust/`. Rust changes then flow only from soilmotif-rs.
* `tests/testthat/` testthat edition 3; `vignettes/`; `README.Rmd` is the source of `README.md`.

## Code Style & Patterns
* User functions `sm_*()`; internal R helpers `.helper_name()`; Rust wrappers `*_rust()`. See `.github/docs/implementation-guides/naming-conventions.md`.
* Roxygen2 comments in `R/` are the source of truth for docs; examples must run and be ASCII.
* Default depth axis is 1-200 cm; call `sm_prepare()` before optimization. Changing depth defaults needs test, example and vignette updates (`grep -r "c(1, 200)" tests/`).

## Non-Obvious System Behaviors
* `devtools::load_all()`, `devtools::test()` and `R CMD INSTALL` compile the Rust code; do not run two R runs in one checkout at once.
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
* Hand-edit generated files (`man/*.Rd`, `NAMESPACE`, `R/extendr-wrappers.R`, `src/rust/`).

## Secondary Documentation Index
* `.github/docs/` technical reference: `build-and-deployment/`, `feature-guides/`, `implementation-guides/`, `quick-references/`, `troubleshooting/` (start with `ffi-debugging.md`).
* `.github/prompts/0.1.0/00-index.md` implementation roadmap.
* `.github/README.md` directory guide; `.github/archived/` history.
