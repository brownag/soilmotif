# Rust FFI Debugging (savvy)

The workflow is in `../implementation-guides/ffi-binding-process.md`. This page lists failure modes and what to check.

## Symptom to cause

| Symptom | Likely cause | Check or fix |
| --- | --- | --- |
| `object 'savvy_<fn>__impl' not found` | `R/000-wrappers.R` or `src/init.c` stale, or package not reinstalled | `make wrappers`, then `make install` or `devtools::load_all()` |
| Function missing or old behavior after a Rust change | Package not reinstalled | `make install` or `devtools::load_all()` |
| R wrapper calls itself or gets wrong arguments | A local R function masks the generated wrapper of the same name | Call `.Call(savvy_<fn>__impl, ...)` directly |
| `Unexpected type` / conversion error | R passed integer, logical or `NULL` where Rust expects real | Coerce in the R wrapper (`as.numeric`, `as.integer`); accept optional args as `Sexp` and test for `NULL` |
| Missing value comes back as `NaN` | Rust has no NA; `None` was mapped to `f64::NAN` | Keep it documented as `NaN`, or convert to `NA_real_` in the R wrapper |
| Rust error surfaces as an R error | Expected: `savvy::Error` becomes an R condition | Make the message name the argument and profile |
| Build tries the network or fails offline | `src/rust/vendor.tar.xz` absent (needed only for release tarballs) | `make check` vendors and checks offline; `make vendor` builds the archive alone |
| Install too slow or too parallel | Cargo jobs not capped | `src/Makevars.in` uses `--locked -j 2`; rayon code respects `RAYON_NUM_THREADS` |

## Debugging steps

1. Reproduce in plain Rust: `make test-rust` (`cargo test --locked` in `src/rust`, without the `ffi` feature). If it fails there, the bug is not in the FFI.
2. Build the wrappers: `cargo build --locked --features ffi` in `src/rust`.
3. Run `make wrappers`, then `make install` or `devtools::load_all()`, and call the `.Call` directly with minimal arguments.
4. Compare argument types with `str()` against the `#[savvy]` signature in `src/rust/src/ffi.rs`.

## Testing FFI boundaries

Test each R wrapper with `NULL` optional arguments, integer inputs where reals are expected, length-zero vectors, and non-finite values. Assert on the error message, not just that an error occurs.
