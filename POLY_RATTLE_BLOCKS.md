# Poly Rattle Backend

**Status:** Current for the development tree (through 2.0.0-preview.24)

This document describes the implemented Rattle target. Rattle is a Rust dialect:
ordinary Rust syntax, no contracts, `.rs`/`.rt` output, and a `#![dialect(Rust)]`
marker at the top.

The frozen cross-target contract lives in
[POLY_V2_SUPPORT_MATRIX.md](POLY_V2_SUPPORT_MATRIX.md).

## Target Model

Poly lowers Rattle source through the same intermediate representation and Rust
code generator as the `rust` target. Every generated file starts with the
Rattle dialect marker:

~~~text
#![dialect(Rust)]
~~~

A selected `#rattle ... #endrattle` block is copied into the generated Rust
source at file scope. `extern rattle fn ...` declarations are rewritten to Rust
declarations for checking and generation, so Poly still checks arity and
Poly-visible types. `requires { ... }` contracts are rejected on Rattle because
Rattle does not have contracts; use the `rust` target when contracts are needed.

~~~poly fragment
extern rattle fn double_value(n: i32): i32

#rattle
fn double_value(n: i32) -> i32 {
    return n * 2;
}
#endrattle

fn main()
    var answer i32 := double_value(21)
    put answer
end fn
~~~

Select the target explicitly when a file contains multiple foreign blocks:

~~~bash
poly --target rattle --check program.poly
poly --target rattle --emit-rattle program.poly
poly --target rattle program.poly
poly --target rattle --project build-dir program.poly
~~~

Only `#rattle` blocks are kept for the Rattle target. `#rust` blocks are ignored
by Rattle code generation. `extern rattle fn ...` declarations are checker-only
interface contracts and are not emitted. `#cpp` is rejected explicitly because
no C++ backend exists. `dep` declarations are ignored, as on the other non-Rust
targets.

## Supported Poly Surface

Rattle reuses the Rust backend surface. This includes scalar orchestration,
fixed-size arrays, `Vec<T>`, structs, enums, traits, modules, generics, closures,
tuples, `match`, `Option`/`Result`, async, and other constructs supported by the
Rust target. The only intentional surface difference is that `requires`
contracts are rejected. Foreign blocks are opaque; Poly does not type-check
their contents.

## Output and Toolchain

The generated file uses the `.rt` extension and starts with
`#![dialect(Rust)]`. `--emit-rattle` prints that source without compiling.

`poly --target rattle --check file.poly` transpiles the file and runs
`rattle check check.rt` in a private temporary directory. The `rattle` compiler
must be on `PATH`; set `POLY_RATTLE` when it is named differently or lives at a
custom path. Without the toolchain the check fails with a `rattle compilation
error` naming the missing binary.

`poly --target rattle file.poly` still emits the `.rt` artifact when the
toolchain is missing. It warns (`Warning: Rattle typecheck unavailable`, then a
warning when `rattle run` cannot start) instead of failing, so emission stays
usable on machines without the compiler. When the toolchain is present, the
generated artifact is executed with `rattle run`.

`poly --target rattle --project build-dir file.poly` generates a standalone
layout: `main.rt`, the original `main.poly`, and a README. `rattle run main.rt`
runs the project.

The Rattle backend is a preview subset. Its source of truth is the
implementation in `compiler/crates/poly-rattle-codegen/src/lib.rs`, the frozen
[v2 support matrix](POLY_V2_SUPPORT_MATRIX.md), the snapshots in
`compiler/crates/poly-transpiler/tests/snapshots/` (including
`fixture_rattle_target_tests.snap`), and the integration coverage in
`compiler/crates/poly-cli/tests/rattle_target_tests.rs`.
