# One Sieve, Six Backends

**Status:** Experiment notes for Poly 2.0.0-preview.24

This document records what happened when the same program — a sieve of
Eratosthenes that prints the first N primes — was pushed through every backend
the compiler ships: `rust`, `c`, `js`, `goose`, `asm`, and `subleq`. It is a
field report on backend parity, not a specification. Only the Rust target
accepted the program unchanged; the other five needed a per-target variant, and
what each one rejected says more about the backend than the sieve does.

## The test program

`Sieve.poly` reads one integer from stdin and prints that many primes. It needs
four things that orchestration code rarely needs together:

1. integer input from stdin (`get --as i32`),
2. a growable boolean buffer (`Vec<bool>` with `.push`),
3. index reads and writes on that buffer,
4. early `return` from `main` on invalid input.

Each backend lacks a different one of those, so the first error a target reports
identifies where its surface ends.

~~~bash
poly --target <target> --check Sieve.poly
~~~

## Result at a glance

| Target | First rejection of `Sieve.poly` | Variant runnable? |
| --- | --- | --- |
| `rust` | none | yes, unmodified |
| `c` | `this expression is not supported by the C backend` (the `Vec`) | yes, with a `#c` buffer |
| `js` | `JS backend does not support method calls (`.push`)` | yes, with a fixed-size literal |
| `goose` | `Goose backend does not support `get` input` | yes, with a `#goose` reader |
| `asm` | `Assembly backend only supports assignment to variables` | yes, scalar trial division |
| `subleq` | `the SUBLEQ backend does not support 'get' flags` | yes, scalar trial division |

## `rust` — the reference

The unmodified program compiles and runs. Verified: `n = 1` prints `2`, `n = 10`
ends at `29`, `n = 25` ends at `97`, and `n = 1000` ends at `7919`.

~~~bash
poly --target rust --check Sieve.poly
# OK: 2 statements parsed, rust code compiles
~~~

## `c` — no vectors, and `get` is broken for integers

The first error is reported from `sieve`, before `main` is reached:

~~~bash
poly --target c --check Sieve.poly
# Transpile error: this expression is not supported by the C backend; use a #c helper
~~~

The C target supports scalars, structs, enums, tuples, closures, and plain
functions, but no vectors, so the crossing-off buffer and the integer read move
into a `#c` block. `Sieve-c.poly` keeps only the control flow in Poly and passes
the buffer around as a `u64` handle — a pointer in disguise — because there is no
pointer-friendly Poly surface.

Three behaviours worth recording:

- **Flagged input is rejected outright.**
  `C backend `get` supports no flags; use a #c helper for flagged input`.
- **Plain `get` into an integer does not compile.** The docs list plain `get` as
  supported, but the emitted helper returns `char *`:

  ~~~c
  int32_t n = __poly_get_line("");
  ~~~

  which gcc rejects with `-Wint-conversion` and `-Werror=format=`
  (`format '%s' expects argument of type 'char *', but argument 2 has type
  'int32_t'`). `var s string := get` does compile, so only the integer form is
  broken. `Sieve-c.poly` parses with `strtol` in its `#c` block instead.
- **`return` in `main` emits `return;` inside `int main(void)`**, so gcc stops
  with `error: 'return' with no value, in function returning non-void
  [-Wreturn-mismatch]`. The variant avoids a bare `return` and uses `if`/`else`.

`put` and `.to_string()` both behave normally on this target.

~~~bash
poly --target c Sieve-c.poly        # builds ./Sieve-c, does not run it
echo 10 | ./Sieve-c
# How many primes? First primes:
# 2 3 5 7 11 13 17 19 23 29
~~~

`n = 0` and non-numeric input both print
`expected a positive number of primes`; `n = 25` ends at `97`.

## `js` — arrays fine, `.push` and `get` not

The JS target has no method calls, so `Vec::push` fails:

~~~bash
poly --target js --check Sieve.poly
# Transpile error: JS backend does not support method calls (`.push`); use a #js helper
~~~

`get` is refused as browser-hostile:

~~~bash
# Transpile error: JS backend does not support `get` (browser-hostile); use a #js helper for input
~~~

What does work is a fixed-size `Vec<bool>` literal with index assignment and
`not` tests. `Sieve-js.poly` puts a 129-element literal in the source, sieves to
128, and prints the first 25 primes through `97` under `node` — so the JS target
runs a real sieve as long as the bound and the buffer are both literals rather
than something grown at runtime.

## `goose` — no stdin, but a usable foreign block

~~~bash
poly --target goose --check Sieve.poly
# Transpile error: Goose backend does not support `get` input; read the value as a constant or use a #goose block
~~~

`Sieve-goose.poly` declares `extern goose fn read_prime_count(): i32` and reads a
line in a `#goose` block. Two details cost time:

- `import os;` is required in addition to `import std;` for `read_line`,
  `write_stdout`, and `flush_stdout`.
- Casts are `n as i32`; C-style `(i32)n` is a syntax error.

`Warn` is unavailable, so the variant reports bad input with `put`. Verified after
rebuilding the full Goose toolchain: `n = 1`, `10`, `25`, `1000`, `0`, and
non-numeric input all behave correctly.

## `asm` — scalars only, and module `const` is unresolved

~~~bash
poly --target asm --check Sieve.poly
# Transpile error: Assembly backend only supports assignment to variables
~~~

The backend has no arrays and no input, so the variant trial-divides each
candidate instead of sieving and sets the count inside `main`. A module-level
`const COUNT := 10` does **not** work here even though it is valid Poly:

~~~bash
# Error: Undefined variable `COUNT`
~~~

`const` is not inlined by this backend, so the count is a local `var`. The
emitted file defines its own `_start`, so plain `cc` fails on a duplicate entry
point; it must be linked freestanding:

~~~bash
poly --target asm --emit-asm Sieve-asm.poly > sieve.S
cc -nostdlib -static sieve.S -o sieve
./sieve
# First primes:
# 2 3 5 7 11 13 17 19 23 29
~~~

`run-sieve-asm.sh` does exactly this in a temporary directory.

## `subleq` — one cell per value, no arrays, no early return

~~~bash
poly --target subleq --check Sieve.poly
# Transpile error: the SUBLEQ backend does not support 'get' flags
~~~

The deeper limit is stated plainly when a vector is used:

~~~bash
# Transpile error: the SUBLEQ backend only supports scalar int and bool types
~~~

Plain `get` *is* accepted here, so this is the only non-Rust target that reads
its own input. Functions are inlined at each call site, which surfaces as
`'return' outside a function is not supported` for an early `return` in `main`;
the variant uses a `prime` flag in `is_prime` and `if`/`else` in `main` instead.

~~~bash
echo 10 | poly --target subleq Sieve-subleq.poly
# How many primes?
# First primes:
# 2 3 5 7 11 13 17 19 23 29
~~~

`n = 0` prints `expected a positive number of primes`.

## Pitfalls that apply to every target

- **`--check` needs an explicit target.** A bare `poly --check Sieve-asm.poly`
  is rejected — it used to report `rust code compiles` and hide asm-only
  errors — so always pass the target:
  `poly --target asm --check Sieve-asm.poly`.
- **Only `rust` runs the program.** `--target c` builds a binary next to the
  source, `--target js` writes `.js`, and `--target subleq` writes `.subleq`.
  The assembly target emits text; nothing is executed for you.
- **Emit flags print to stdout**, so redirect them (`--emit-asm > file.S`) rather
  than expecting a file beside the source.

## Where the variants live

`tests/sieve/` in the repository holds these files, so CI can run them; the same
copies are kept in `~/Coding/Poly/Primes/`:

- `Sieve.poly` — the Rust-target deliverable, unchanged.
- `Sieve-c.poly` — `#c` buffer and `strtol` reader.
- `Sieve-js.poly` — 129-element flag literal, count baked in at 25.
- `Sieve-goose.poly` — `#goose` line reader.
- `Sieve-asm.poly` and `run-sieve-asm.sh` — scalar trial division, freestanding
  link, one command to build and run.
- `Sieve-subleq.poly` — scalar trial division with plain `get`.
- `run-sieve-tests.sh` — builds every variant in a temporary directory and
  asserts the primes it prints, so a backend regression shows up as a failure
  rather than as silently different output.

## What is left

The three defects this experiment filed are fixed, with the repros, the
emitting code that changed, and the new regression tests recorded in
[POLY_BACKEND_DEFECTS.md](POLY_BACKEND_DEFECTS.md): the C backend now rejects
plain `get` into a non-string destination with guidance instead of assigning a
`char *` to an `int32_t`, lowers a bare `return` in `main` to `return 0;`, and
the assembly backend resolves module-level `const`. `Sieve-c.poly` and
`Sieve-asm.poly` use the fixed constructs, so
`tests/sieve/run-sieve-tests.sh` fails if any of them regress; CI runs that
script on Linux.

Those fixes do not make `Sieve.poly` portable — array support is the real gap.
`asm` and `subleq` now accept fixed-size array declarations and indexed
loads/stores, but `c` still has none, and `Sieve.poly` itself is left untouched
as the Rust deliverable. Bare `poly --check` is now rejected, so it can no
longer report success for the wrong backend. With the target named, `--check`
runs the same emitter as `--emit-*` and reports the same errors — an assembly
program that redirects `put` to a file fails under both — so `--target asm
--check Sieve-asm.poly` is a real gate for that backend.
