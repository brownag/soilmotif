# FFI Binding Process (savvy)

How a Rust function becomes callable from R in {soilmotif}.

## Where the code lives

| Layer | Location | Edited by hand? |
| --- | --- | --- |
| Rust logic | `crates/soilmotif-r/src/*.rs` in soilmotif-rs | yes |
| `#[savvy]` wrappers | `crates/soilmotif-r/src/ffi.rs` (feature `ffi`) | yes |
| Copied crates | `src/rust/` | no, written by `make sync` |
| Generated R/C glue | `R/000-wrappers.R`, `src/init.c` | no, written by `make wrappers` |
| Defensive R wrappers | `R/fit-rust-wrappers.R`, `R/mpspline.R` | yes |
| User-facing `sm_*` API | other `R/*.R` | yes |

Rust changes start in soilmotif-rs. Never edit `src/rust/`, `R/000-wrappers.R` or `src/init.c`.

## Adding a function

1. In soilmotif-rs, write the logic as plain Rust in `crates/soilmotif-r/src/` and test it with `cargo test -p soilmotif-r` (no `ffi` feature).
2. Add a thin `#[savvy]` function in `ffi.rs` that converts inputs, calls the logic, and builds the result. Optional R arguments arrive as `Sexp` and are checked for `NULL` explicitly.
3. Run the gates from soilmotif-rs `AGENTS.md`, plus `cargo build -p soilmotif-r --features ffi`, then commit.
4. In {soilmotif}, run `make sync`. This copies the crates and regenerates `R/000-wrappers.R` and `src/init.c`.
5. Write the R wrapper. If a local R function has the same name as a generated wrapper, it masks it, so call `.Call(savvy_<fn>__impl, ...)` directly, as in `R/fit-rust-wrappers.R`. Validate and coerce arguments (`as.numeric`, `as.integer`) before the call.
6. Export through roxygen, run `make document`, then `make test`.
7. Before a release tarball, run `make check`. It vendors the crates, builds, and checks offline.

## Troubleshooting

See `../troubleshooting/ffi-debugging.md`. Most failures are a missed `make sync` (stale `src/rust/`) or a masked wrapper name.
