# One Sieve, Six Backends

**Status:** Experiment notes for Poly 2.0.0-preview.24, updated 2026-12-23 for the development tree

This document records what happened when the same program — a sieve of
Eratosthenes that prints the first N primes — was pushed through every backend
the compiler ships: `rust`, `c`, `js`, `goose`, `asm`, and `subleq`. It is a
field report on backend parity, not a specification. Only the Rust target
accepted the program unchanged; the other five needed a per-target variant, and
what each one rejected says more about the backend than the sieve does.

The Rattle target (`--target rattle`) reuses the Rust surface with `#rattle`
blocks and was not separately benchmarked as a seventh column; see
[POLY_RATTLE_BLOCKS.md](POLY_RATTLE_BLOCKS.md).

## The test program

`Sieve.poly` reads one integer from stdin and prints that many primes. It needs
four things that orchestration code rarely needs together:

1. integer input from stdin (`get --as i32`),
2. a growable boolean buffer (`Vec<bool>` with `.push`; heap-backed — fixed-size arrays are now the default),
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
| `asm` | `Assembly backend only supports assignment to variables` | yes, the same sieve with packed odd-only flags |
| `subleq` | `the SUBLEQ backend does not support 'get' flags` | yes, the same sieve with one flag per odd number |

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
- **Plain `get` into an integer is rejected, not mis-emitted.** `var s string
  := get` compiles, but assigning that line to an `i32` stops the transpile
  with `C backend `get` reads one line of text, so `n` cannot hold it as
  `int32_t`; declare it as a string and parse it in a #c helper (e.g. strtol)`.
  `Sieve-c.poly` parses with `strtol` in its `#c` block instead.
- **`return` in `main` used to emit `return;` inside `int main(void)`** and fail
  gcc with `-Wreturn-mismatch`; that is fixed, and the variant still uses
  `if`/`else` because it computes its answer rather than returning early.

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

What does work is a fixed-size `[bool; 129]` array literal with index assignment and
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

## `asm` — scalars and fixed arrays, but no input

~~~bash
poly --target asm --check Sieve.poly
# Transpile error: Assembly backend only supports assignment to variables
~~~

The backend still has no input (fixed-size arrays and growable vectors over a
static bump arena do work now — see `POLY_V2_SUPPORT_MATRIX.md`), so the count is
a module-level `const PRIME_COUNT := 10` that you edit and re-run. Beyond that the
variant is not a simplification: it is the same sieve as every other target,
odd numbers only (slot `i` covers `2 * i + 1`), flags packed 64 to a `u64` word,
crossed off in cache-sized blocks. `PRIME_COUNT` doubles as the regression test
for module-level `const` resolution, which used to fail with ``Undefined variable
`PRIME_COUNT` `` inside `main`. Output is plain `put`; this target has no
buffered output helper.

The emitted file defines its own `_start`, so plain `cc` fails on a duplicate entry
point; it must be linked freestanding:

~~~bash
poly --target asm --emit-asm Sieve-asm.poly > sieve.S
cc -nostdlib -static sieve.S -o sieve
./sieve
# First primes:
# 2 3 5 7 11 13 17 19 23 29
~~~

`run-sieve-asm.sh` does exactly this in a temporary directory.

## `subleq` — scalars and fixed arrays, and it runs its own output

~~~bash
poly --target subleq --check Sieve.poly
# Transpile error: the SUBLEQ backend does not support 'get' flags
~~~

Fixed-size arrays of `int` and `bool` do work now (`var a := [true, false]` or
`var a [bool; 2] := [true, false]` checks clean), but they are fixed caps in the
data area rather than growable storage, and `.push` is rejected. So the variant
sieve the same way as the others — odd numbers only, with one flag per odd
number instead of a packed bit, because SUBLEQ has no bitwise operators. The
current variant is segmented. One fixed 8192-slot array (`TOTAL_SLOTS := 8192`)
holds the `CHUNK = 6144` block flags, up to `BASE_SLOTS = 1024` base primes, and
the next multiple for each base prime in the block stream. It sieves the base
primes once, then advances their next multiples per block instead of retesting
by trial division. `MAX_LIMIT = 50000000` covers the 1,000,000-prime run (last
prime 15485863). A compile-time `NO_PRINT := 0` const acts as the quiet switch,
matching the `NO_PRINT` timing mode on the native targets.

~~~bash
# Transpile error: the SUBLEQ backend does not support method calls
~~~

Strings are still out (`the SUBLEQ backend does not support string variables
(type 'string')`), so input has to be numeric.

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

`n = 0` prints `expected a positive number of primes`. This target does both
things at once: it writes `Sieve-subleq.subleq` *and* runs the program in the
built-in SUBLEQ interpreter, so the output above lands in your terminal.

## Pitfalls that apply to every target

- **`--check` needs an explicit target.** A bare `poly --check Sieve-asm.poly`
  is rejected — it used to report `rust code compiles` and hide asm-only
  errors — so always pass the target:
  `poly --target asm --check Sieve-asm.poly`.
- **Only `rust` and `subleq` run the program.** `--target c` builds a binary
  next to the source, `--target js` writes `.js`, and `--target asm` emits text;
  `--target subleq` writes `.subleq` *and* executes it, which is why the tests
  drive the assembly variant through `run-sieve-asm.sh` but run the SUBLEQ one
  directly.
- **Emit flags print to stdout**, so redirect them (`--emit-asm > file.S`) rather
  than expecting a file beside the source.

## Where the variants live

`tests/sieve/` in the repository holds these files, so CI can run them. The
copies under `~/Coding/Poly/Primes/` are scratch space from the original
experiment and can lag behind; treat the repository as the source of truth.

- `Sieve.poly` — the Rust-target deliverable, unchanged.
- `Sieve-c.poly` — `#c` buffer and `strtol` reader.
- `Sieve-js.poly` — 129-element flag literal, count baked in at 25.
- `Sieve-goose.poly` — `#goose` line reader.
- `Sieve-asm.poly` and `run-sieve-asm.sh` — packed odd-only sieve over a static
  arena, count from `const PRIME_COUNT`, freestanding link, one command to build
  and run.
- `Sieve-subleq.poly` — the segmented odd-only sieve over one 8192-slot array
  (6144 block flags, 1024 base-prime slots, 1024 next-multiple slots), count
  read with a plain `get`, compile-time `NO_PRINT` switch.
- `run-sieve-tests.sh` — builds every variant in a temporary directory and
  asserts the primes it prints, so a backend regression shows up as a failure
  rather than as silently different output.

## Benchmarking the six variants

`benches/sieve100/run-benchmark.sh` generates each program from `tests/sieve/`,
builds it natively at a comparable optimization level, verifies the output, and
times it with `hyperfine`:

| Target | Emit | Build |
| --- | --- | --- |
| `rust` | `--target rust --project` | `cargo build` (generated dev profile, `opt-level = 3`) |
| `c` | `--target c --emit-c` | `cc -O2` |
| `goose` | `--target goose --emit-goose` | `goose build` (default `-O2`) |
| `asm` | `--target asm --emit-asm` | `cc -nostdlib -static` |
| `subleq` | `--target subleq --emit-subleq` | interpreted by the sibling `subleq` VM |

~~~bash
cd benches/sieve100
./run-benchmark.sh                   # 100 primes, print mode
./run-benchmark.sh 1000000 8 both    # 1M primes, 8 timed runs, print + quiet
~~~

The three positional arguments are `count` (default 100), `runs` (default 100)
and `mode`: `print` times the whole program, `quiet` times the sieve alone with
`NO_PRINT=1`, and `both` prints both tables. Environment overrides: `POLY`,
`GOOSE`, `CC`, `SUBLEQ_BIN`, `SUBLEQ_LIMIT` (default `8000000000`), `WARMUP`
(default 5), `ASM_RUNS` (3), `SUBLEQ_RUNS` (3), `HISTORY` (default
`./history.tsv`) and `BENCH_HOST` (default `uname -n`).

Two properties are worth knowing before trusting a number:

- **Output is verified before anything is timed**, in print mode, whichever mode
  you asked for: the three native binaries must agree byte for byte and the last
  prime must match, and in quiet mode the programs must print nothing. A quiet
  row can never come from a program that silently stopped printing.
- **`asm` and `subleq` are not comparable to the rest.** The asm variant has no
  input, so its count is the `const PRIME_COUNT` in the source; `run-benchmark.sh`
  rewrites that line with `sed` before emitting. The SUBLEQ variant reads its
  count with a plain `get` and runs at 1,000,000 primes; its time is interpreted
  time, not machine time. `run-benchmark.sh` emits it with `--emit-subleq` and
  runs the sibling `subleq` VM with `--limit 8000000000` (the CLI's built-in run
  limit is 100,000,000, which is enough for small runs only).

Every timed row is appended to `history.tsv`, so a slow patch shows up as a diff
after the console output is gone. The columns are
`date commit count mode backend mean_ms sigma_ms min_ms runs note`, one row per
backend per table, with `NA` where `hyperfine` did not report a value (the
earlier rounds recorded means only) and a free-text `note` naming the pass.

### Measured run: 1,000,000 primes (2026-12-21)

Command: `cd benches/sieve100 && ./run-benchmark.sh 1000000 8 both`, on host
`big-lappy`, commit `148db07`, against the release build of the sibling SUBLEQ
VM. All three print modes printed 1,000,000 primes with last prime `15485863`;
the quiet runs printed nothing. Native targets used 8 timed runs; `asm` and
`subleq` used 3.

| Target | Print mean ms | Print sigma | Print min | Quiet mean ms | Quiet sigma | Quiet min |
| --- | --- | --- | --- | --- | --- | --- |
| `rust` | 126.026 | 13.872 | 108.063 | 46.478 | 3.833 | 40.654 |
| `c` | 98.626 | 15.884 | 82.319 | 34.638 | 5.518 | 30.445 |
| `goose` | 114.902 | 2.923 | 109.624 | 43.719 | 5.943 | 37.296 |
| `asm` | 1512.729 | 75.676 | 1451.085 | 650.063 | 35.953 | 615.599 |
| `subleq` | 5528.114 | 209.750 | 5307.071 | 2801.730 | 160.425 | 2624.484 |

All of this is one host, four cores, no `perf`: treat differences under ~5% as
noise, and only compare rows from the same session and load.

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

The SUBLEQ variant has also moved past the original trial-division version. It
now runs the segmented sieve to 1,000,000 primes and supports a compile-time
quiet mode (`NO_PRINT`). The compiler's SUBLEQ generator tracks constants,
folds constant expressions, specializes constant multiply/divide, uses cheaper
predicates, and the embedded VM preloads stdin and buffers stdout; the 10k
benchmark loop now executes 70,277 steps (down from 70,378). See
[POLY_SUBLEQ_BLOCKS.md](POLY_SUBLEQ_BLOCKS.md) and
[benches/README.md](benches/README.md).

Those fixes do not make `Sieve.poly` portable — array support is the real gap.
`asm` and `subleq` now accept fixed-size array declarations and indexed
loads/stores, but `c` still has none, and `Sieve.poly` itself is left untouched
as the Rust deliverable. Bare `poly --check` is now rejected, so it can no
longer report success for the wrong backend. With the target named, `--check`
runs the same emitter as `--emit-*` and reports the same errors — an assembly
program that redirects `put` to a file fails under both — so `--target asm
--check Sieve-asm.poly` is a real gate for that backend.
