# FFI Binding Process (savvy)

How a Rust function becomes callable from R in {soilmotif}.

## Where the code lives

| Layer | Location | Edited by hand? |
| --- | --- | --- |
| Binding logic | `src/rust/src/*.rs` | yes |
| `#[savvy]` wrappers | `src/rust/src/ffi.rs` (feature `ffi`) | yes |
| Core logic | `soilmotif-core` from crates.io | no, change it in soilmotif-rs |
| Generated R/C glue | `R/000-wrappers.R`, `src/init.c`, `src/rust/api.h` | no, written by `make wrappers` |
| Defensive R wrappers | `R/fit-rust-wrappers.R`, `R/mpspline.R` | yes |
| User-facing `sm_*` API | other `R/*.R` | yes |

Core changes start in soilmotif-rs. Never edit `R/000-wrappers.R`, `src/init.c` or `src/rust/api.h`.

## Adding a function

1. Write the logic as plain Rust in `src/rust/src/`.
2. Add a thin `#[savvy]` function in `src/rust/src/ffi.rs` that converts inputs, calls the logic, and builds the result. Optional R arguments arrive as `Sexp` and are checked for `NULL` explicitly.
3. Run `make wrappers`. This regenerates `R/000-wrappers.R`, `src/init.c` and `src/rust/api.h`.
4. Run `make test-rust`. It runs `cargo test --locked` in `src/rust` without the `ffi` feature.
5. Write the R wrapper. If a local R function has the same name as a generated wrapper, it masks it, so call `.Call(savvy_<fn>__impl, ...)` directly, as in `R/fit-rust-wrappers.R`. Validate and coerce arguments (`as.numeric`, `as.integer`) before the call.
6. Export through roxygen, run `make document`.
7. Install the package, then run `make test`.
8. Before a release tarball, run `make check`. It vendors the crates, builds, and checks offline. `make vendor` alone is needed only for a release tarball.

## Trying an unreleased core

Use this only to test a local change to `soilmotif-core`. Never commit it.

1. In `src/rust/Cargo.toml`, add:

   ```toml
   [patch.crates-io]
   soilmotif-core = { path = "/path/to/soilmotif-rs/crates/soilmotif-core" }
   ```

2. In `src/rust`, run `cargo update -p soilmotif-core`.
3. Build and test as usual.
4. Before committing, revert both `src/rust/Cargo.toml` and `src/rust/Cargo.lock`.

Notes:

- `[patch.crates-io]` only works if the local core's version still matches `0.1`.
- `tools/vendor-rust.sh` refuses to run while `Cargo.toml` has a `[patch` section. Remove the patch before `make vendor` or `make check`.
- `src/rust/.cargo/` does not work for this, because every build deletes it.
- If you also change `soilmotif-arrow` or `soilmotif-simd`, patch those the same way.

## Rust versions

- `soilmotif-core`: Rust 1.81.
- Default binding build: Rust 1.85.
- Arrow build (`SAVVY_FEATURES=arrow`): Rust 1.89.

## Troubleshooting

See `../troubleshooting/ffi-debugging.md`. Most failures are a stale build (run `make wrappers`, then reinstall) or a masked wrapper name.
