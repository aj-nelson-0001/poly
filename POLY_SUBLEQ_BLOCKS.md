# Poly SUBLEQ Backend

**Status:** Current for the development tree (after 2.0.0-preview.24)

This document describes the implemented SUBLEQ target. It is a small, self-contained backend: Poly is lowered to SUBLEQ
assembly, assembled to a 64-bit cell image, and run by a VM embedded in the compiler. No external toolchain is required.

The frozen cross-target contract lives in [POLY_V2_SUPPORT_MATRIX.md](POLY_V2_SUPPORT_MATRIX.md).

## The Machine

SUBLEQ is a one-instruction computer. Each instruction has three operands:

~~~text
subleq a, b, c
~~~

It computes `mem[b] = mem[b] - mem[a]` and then branches to `c` when the new value is less than or equal to zero.
Otherwise execution falls through to the next instruction. Two conventions make a useful machine out of that:

- Branching to a negative address halts the program.
- Operand `-1` names the I/O port: `subleq -1, b, c` reads one byte into `mem[b]`, and `subleq a, -1, c` writes the
  low byte of `mem[a]` and falls through.

The generated image uses 64-bit signed cells and starts at address 0. Arithmetic is built from subtraction, comparison,
and branching. The code generator tracks compile-time constants, folds constant expressions, updates `x := x + e` and
similar forms in place, and specializes multiplication and division by a constant. General multiplication and division
still use repeated-addition and restoring-division loops, so they are correct for all 64-bit values but proportional in
cost to the operands.

## Target Model

A selected `#subleq ... #endsubleq` block is appended verbatim after the generated program. Because the generated program
ends in a halt before the data and foreign sections, appended instructions are inert: they are placeholders for
hand-written code, not a way to change the Poly program. Poly treats the block as opaque text and does not validate it.

~~~poly fragment
#subleq
.word 123
#endsubleq

fn main()
    put 6 * 7
end fn
~~~

Select the backend explicitly:

~~~bash
poly --target subleq --check program.poly
poly --target subleq --emit-subleq program.poly
poly --target subleq program.poly
poly --target subleq --project build-dir program.poly
~~~

`--target subleq program.poly` writes `program.subleq` next to the source, assembles it, and runs it in the embedded VM.
`--emit-subleq` prints the assembly without running it. `--check` transpiles and assembles without executing. `--project`
writes `main.poly`, `main.subleq`, and a README describing how to rebuild and run the program.

A SUBLEQ program is unbounded, so the CLI run is capped at 100,000,000 instructions; exceeding the cap is reported as a
non-halting program instead of hanging the terminal. Standard input is read before execution and forwarded to `get`.
Standard output is buffered while the program runs and written when it halts or fails, which makes tight output loops
faster; use `#subleq` or the benchmark's `NO_PRINT` constant when output is not part of the measurement.

## Supported Poly Surface

- scalar variables, `let`, and `const` of integer or `bool` type
- integer literals (decimal and hex) and `true`/`false`
- unary `-` and `not`; `+`, `-`, `*`, `/`, `mod`; `=`, `!=`, `<`, `>`, `<=`, `>=`; `and`, `or`
- assignments through `:=`, including compound mutation such as `x := x + 1`
- `if`/`else` chains and `while` loops
- numeric `loop` ranges, including descending ranges and a literal `step`
- infinite `loop`, `break`, and `continue`
- non-recursive Poly functions, called and inlined at each call site
- `return` inside a function, including early returns
- `requires` contracts are rejected here; they are supported only by the Rust target
- `put` of integer and boolean expressions, and string literals
- `get` of an integer, with an optional prompt
- fixed-size integer arrays: `var a := [1, 2, 3]` or `var a [i32; 3] := [1, 2, 3]`, indexed loads in expressions, and `a[i] := v` stores

Array indexes are not bounds-checked: `a[i]` addresses `base + i` cells, so an index outside the declaration silently reads or
writes neighbouring cells. A whole array cannot be assigned, compared, or `put`; only element access is supported. Because
SUBLEQ has no indirect addressing, a load or store patches the operand word of its own instruction, so an array element access
costs a few instructions more than a scalar one. Compound stores such as `a[i] := a[i] + v` are supported. Comparisons use
cheaper branch predicates, and functions still inline at each call site.

Functions are inlined rather than called, so recursion is rejected. Because every call site expands the body, deeply
nested or repeatedly called functions produce larger images; keep helper functions small on this target.

## Type Mapping

| Poly | SUBLEQ |
|---|---|
| `bool` | one 64-bit cell holding 0 or 1 |
| any integer annotation (`i32`, `u8`, `usize`, ...) | one 64-bit signed cell |
| string literals | emitted as `.string` data for `put` |

All integer widths collapse to the same 64-bit cell. The backend does not emulate overflow at the declared width, so a
program that depends on 8- or 32-bit wraparound behaves like the 64-bit arithmetic it is compiled to.

## Unsupported Features

These constructs are rejected with a diagnostic instead of being miscompiled:

- explicit `Vec<T>` vectors, tuples, structs, enums, traits, impl blocks, modules, and type aliases (fixed-size arrays
  are supported; whole-array assignment, comparison, and `put` are rejected; only element access is supported)
- `match`, closures, `for` loops, and iterating over collections
- string variables and string-typed parameters — print literals directly or keep text in a `#subleq` block
- floating-point types and literals
- bitwise `bitand`/`bitor`/`xor`, shifts, `^` power, `!` bitwise not, and pointer dereferences
- type casts, `?` try expressions, `unsafe` blocks, and `if`/`loop` used in value position
- method calls, field access, and tuple indexing
- output redirection (`put ... to ...`), `get` sources and flags, and `get ... with ...`
- `extern` declarations, structs, enums, and other item forms
- recursion, async functions, and generic functions
- `return` outside a function, and `break`/`continue` outside a loop
- `for` loops and loop ranges with more than one part

Anything that needs an unsupported construct has to move out of the Poly program. A `#subleq` block is appended after the
generated halt and is inert, so it is a place to keep hand-written code for reference, not a helper Poly can call.

## Diagnostics and Validation

`poly --target subleq` performs three stages and reports which one failed:

1. Poly parsing and semantic checking.
2. Lowering to SUBLEQ assembly, where unsupported constructs are named.
3. Assembly, where an undefined label or malformed operand is reported with the source line.

Assembly errors carry the line number in the emitted `.subleq` file, which is also what `--emit-subleq` prints, so a
lowering bug can be inspected without rerunning the compiler.

The source of truth is the implementation in `compiler/crates/poly-subleq-codegen/src/`,
with end-to-end coverage in `compiler/crates/poly-subleq-codegen/tests/run.rs`,
`compiler/crates/poly-cli/tests/subleq_target_tests.rs`, and the runnable example
[`examples/subleq_demo.poly`](examples/subleq_demo.poly).
