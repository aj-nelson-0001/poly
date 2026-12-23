# Poly

**A minimal, assembly-inspired meta-language for any systems language.**

[![CI](https://github.com/aj-nelson-0001/poly/actions/workflows/ci.yml/badge.svg?branch=v2.0-dev)]
(https://github.com/aj-nelson-0001/poly/actions/workflows/ci.yml?query=branch%3Av2.0-dev)
[![Release](https://github.com/aj-nelson-0001/poly/actions/workflows/release.yml/badge.svg)]
(https://github.com/aj-nelson-0001/poly/actions/workflows/release.yml)
![Version](https://img.shields.io/badge/version-2.0--preview-green)
![Status](https://img.shields.io/badge/status-Active%20Development-blue)
![Backend](https://img.shields.io/badge/backends-Rust%20%7C%20C%20%7C%20Asm%20%7C%20JS%20%7C%20Goose%20%7C%20Rattle%20%7C%20SUBLEQ-black)

## Overview

Poly is a **thin syntax layer over any systems language.** It handles the simple, boilerplate-heavy parts of programming with
an
assembly-inspired syntax. For target-specific or advanced work, users provide definitions in foreign language blocks (`#rust`,
`#c`, `#asm`, `#js`, `#goose`, `#rattle`, or `#subleq`). The parser models additional Rust-oriented constructs, but the supported
backend and target
determine what is runnable.

**Key principle:** Foreign blocks provide target-language definitions. Poly provides the orchestration. Foreign blocks must be
top-level; the native compiler validates their contents.

**One Poly source file → one complete source file in the selected target language → compiled by the target compiler.**

### Core Principles

1. **Poly does the simple stuff. Target languages do the complex stuff.** — No feature creep
2. **Assembly-Inspired Syntax** — Familiar to systems programmers
3. **No Heap by Default** — Fixed-size values are the default; heap-backed forms are explicit and are being replaced
4. **Explicit is Better than Implicit** — All operations are clear and predictable
5. **Passthrough Architecture** — Selected foreign blocks are emitted verbatim

---

## Foreign Language Blocks

Poly's key innovation is the `#rust` block. Provide definitions in Rust, and orchestrate them in Poly:

~~~poly fragment
#rust
use std::collections::HashMap;

fn process_data(input: &str) -> HashMap<String, Vec<i32>> {
    // Declaration only — Poly calls this
    todo!()
}
#endrust

# Poly: orchestrate the calls
var name ustring := unicode "Alice"
put "Hello, " + name + "!"
# The target compiler validates the foreign function signature.
var result := process_data(name)
put result
~~~

Foreign blocks provide target-language definitions at file scope. Poly does not parse their bodies; the selected native compiler validates them. Poly owns the generated entry point (`fn main()` for Rust or `int main(void)` for C).

This model currently supports `#rust` for Rust, `#c` for C, `#asm` for
Linux x86-64 assembly, `#js` for JavaScript, `#goose` for Goose, `#rattle` for Rattle, and `#subleq` for SUBLEQ assembly. Optional
`extern rust fn ...`, `extern c fn ...`, `extern asm fn ...`,
`extern js fn ...`, `extern goose fn ...`, and `extern rattle fn ...` declarations add Poly-side
interface checks for foreign calls. `#cpp` syntax is reserved and rejected
until a C++ backend is designed. The SUBLEQ target accepts `#subleq` blocks
as inert appended assembly and rejects `extern` declarations.

See [POLY_SPEC_v2.md](POLY_SPEC_v2.md) for the full specification, [POLY_V2_SUPPORT_MATRIX.md](POLY_V2_SUPPORT_MATRIX.md) for the frozen target contract, and [POLY_ROADMAP_v2.md](POLY_ROADMAP_v2.md) for the implementation plan.

> ⚠️ **`poly` compiles and runs code.** `poly file.poly`, `poly --project`,
> and `poly --check` all hand the generated code to `rustc`, `cargo`, `cc`,
> `as`, `node`, `goose`, or `rattle`, and `--check` still executes the build scripts of any `dep`
> crate. Combined with the verbatim foreign blocks above, running `poly` on a
> file you did not write is arbitrary code execution. **Never run `poly` on an
> untrusted `.poly` file**, and in CI treat every `.poly` file in a pull
> request as executable code. See [POLY_SECURITY_GUIDE.md](docs/archive/POLY_SECURITY_GUIDE.md#0-running-the-compiler-on-untrusted-files).

---

## What's New in v2.0 Preview

Poly 2.0 adds target selection with `--target rust`, `--target c`,
`--target asm`, `--target js`, `--target goose`, `--target rattle`, and `--target subleq`. Foreign
blocks are selected by the target, emitted at file scope, and kept
opaque to Poly's type checker; the native target compiler validates them.

Older preview notes below are historical. Current syntax uses fixed-size arrays
by default; explicit heap-backed forms are being replaced slice by slice.

~~~poly fragment
#c
int double_value(int x) { return x * 2; }
#endc

var answer i32 := double_value(21)
put answer
~~~

Use `poly --target c --check program.poly` to validate generated C, or
`poly --target c program.poly` to emit and compile the C executable.

Add `--strict` to reject calls to foreign functions that lack an explicit
`extern <target> fn ...` declaration — opaque calls are allowed by default
(the native compiler validates them), but strict mode makes Poly surface
them, which is useful in CI.

### Development tree (after 2.0.0-preview.24)

- **The Rattle target (`--target rattle`).** A Rust-dialect target with `.rt`
  output and a `#![dialect(Rust)]` marker. `#rattle` blocks and
  `extern rattle fn ...` declarations follow the same rules as Rust, while
  `requires` contracts are rejected. `--check` runs `rattle check`, with
  `POLY_RATTLE` as the override; emission warns and continues when the
  toolchain is missing. See [POLY_RATTLE_BLOCKS.md](POLY_RATTLE_BLOCKS.md).
- **`requires { ... }` contracts on Rust functions and methods.** Each clause is
  emitted as an entry `assert!`; provable clauses and eligible loops let array
  indexing skip bounds checks. Other targets reject the clause and name the Rust
  target.
- **Faster SUBLEQ output and a 1M-prime sieve.** The SUBLEQ generator tracks
  constants, folds constant expressions, updates `x := x +/- e` in place, and
  specializes constant multiply/divide; the embedded VM preloads stdin and
  buffers stdout. `Sieve-subleq.poly` is now a segmented odd-only sieve that
  runs 1,000,000 primes with a `NO_PRINT` switch.
- **Generated Cargo projects optimize the dev profile.** `--project` sets
  `opt-level = 3` and disables overflow checks, so `cargo run` is fast without
  `--release`.

### What's New in 2.0.0-preview.24

**Fixed-size arrays reach the assembly and SUBLEQ backends, and `--check` must
name its target.** `var a := [1, 2, 3]` (or `var a [i32; 3] := [1, 2, 3]`) with
`a[i]` and `a[i] := v` now compiles for `--target asm` and `--target subleq`, so
a small table no longer needs a foreign block; indexes are not bounds-checked,
and only elements can be read or written, not whole arrays. A bare `poly --check file.poly` used
to validate the Rust backend and is now rejected — pass
`poly --check --target rust file.poly` for the same check.

Download the Linux, macOS, Windows, and playground WASM builds from the
[2.0.0-preview.24 release](https://github.com/aj-nelson-0001/poly/releases/tag/2.0.0-preview.24).

### What's New in 2.0.0-preview.23

**The release notes' wasm size is generated, and each wait has its own limit.**
`scripts/prepare_release.py` now rewrites the `poly.wasm: <n> bytes` evidence
line from the module it just rebuilt, keeping the file's separator style, and
the driver still re-checks that number before tagging. The single wait cap is
split into `--ci-timeout` (15 minutes) and `--release-timeout` (5 minutes),
about 2.5x the slower measurement of each stage, so a stuck CI wait no longer
consumes the release wait's budget. The release scripts also gained unit tests
that the lint job runs on every pull request.

Download the Linux, macOS, Windows, and playground WASM builds from the
[2.0.0-preview.23 release](https://github.com/aj-nelson-0001/poly/releases/tag/2.0.0-preview.23).

### What's New in 2.0.0-preview.22

**The release driver checks the numbers it publishes, and any run can be
resumed.** Before tagging, `scripts/release.py` compares the wasm size quoted
in the preview notes with the module it just built and stops on a mismatch
(preview.21's notes were off by 714 bytes until corrected by hand). The run now
ends with stage timings, so the wait limit is set from measurement rather than
guesswork — 20 minutes per stage instead of the old 45 — and `--resume` also
works after the tag exists, which is where an interrupted release wait leaves
you. `master` was synced to preview.21 by pull request, so the mirror no longer
lags.

Download the Linux, macOS, Windows, and playground WASM builds from the
[2.0.0-preview.22 release](https://github.com/aj-nelson-0001/poly/releases/tag/2.0.0-preview.22).

### What's New in 2.0.0-preview.21

**A release can no longer tag a commit CI has not passed.** `scripts/release.py`
prepares the release, commits only release metadata, pushes the branch, waits
for CI on that exact commit, and only then creates and pushes the tag — the
ordering preview.20's first tag got wrong, which is why it had to be deleted
and re-cut. A red CI run now stops the driver before any tag exists. Its
summary also states the published playground module against the wasm budget
(preview.20: 548,899 bytes of 660,000, leaving 111,101 bytes of headroom), and
the new `protect-v2.0-dev` / `protect-master` rulesets block force pushes and
deletions, with `master` now taking a pull request instead of a raw
fast-forward.

Download the Linux, macOS, Windows, and playground WASM builds from the
[2.0.0-preview.21 release](https://github.com/aj-nelson-0001/poly/releases/tag/2.0.0-preview.21).

### What's New in 2.0.0-preview.20

**A smaller browser module, and a guard that keeps it that way.** The
playground `poly.wasm` no longer compiles the x86-64 assembly backend —
548 KB, down from 635 KB — because a browser cannot execute that target and
the page never offered it. The CLI still ships `--target asm`, and asking
the playground for it reports that the target is not part of that build. The
660,000-byte budget is unchanged, leaving 111 KB of headroom, and the wasm
job now compares its rebuild with the committed module byte for byte, so the
published bytes are the bytes CI measured.

Download the Linux, macOS, Windows, and playground WASM builds from the
[2.0.0-preview.20 release](https://github.com/aj-nelson-0001/poly/releases/tag/2.0.0-preview.20).

### What's New in 2.0.0-preview.19

**A smaller playground and releases that check themselves.** `poly.wasm` is
back to the optimized build — 635 KB, down from the 748 KB that
preview.18 published — because CI and the release workflow now share one
wasm build that pins `wasm-opt` and gates its size, so the module users
download is the one CI measured. Releases now target `v2.0-dev` instead of
the stale `master`, and a post-publish `verify-release` job re-downloads
every asset to check the checksum manifest, asset naming, the reported
compiler version, the WASM header and budget, and the macOS/Windows binary
formats before the run can go green.

Download the Linux, macOS, Windows, and playground WASM builds from the
[2.0.0-preview.19 release](https://github.com/aj-nelson-0001/poly/releases/tag/2.0.0-preview.19).

### What's New in 2.0.0-preview.18

**A fifth target, simpler mutation, and a harder security floor.**
`--target goose` lowers orchestration to Goose source that passes
`goose check`; `#goose` blocks, `extern goose fn ...` declarations, and
`POLY_GOOSE` follow the same rules as the other targets, and anything
outside the documented subset is rejected with a diagnostic rather than
miscompiled. `add x, n` / `sub x, n` and `inc x` / `dec x` return as
mutation commands over plain variables, `put ... to "file" -prepend`
writes in front of a file's contents, and `^` is now exponentiation on
every target. On the security side, `dep` version strings are validated
against an allowlist (closing a TOML-injection path to arbitrary code
execution), generated C/asm/JS escape NUL and all control characters, and
scratch files plus temporary Cargo projects live in private, unpredictable
directories. Documentation is consolidated: historical guides and reports
moved to `docs/archive/`, with `POLY_QUICK_REFERENCE.md` and the new
`POLY_RELEASE_GUIDE.md` as the canonical references.

Download the Linux, macOS, Windows, and playground WASM builds from the
[2.0.0-preview.18 release](https://github.com/aj-nelson-0001/poly/releases/tag/2.0.0-preview.18).

### What's New in 2.0.0-preview.17

**Hostile input can't exhaust the parser.** Two new caps bound parser
stack use for any input: statement nesting stops at 128 levels and
expression/type nesting at 32, each failing with a named parse error
instead of a crash, while chained `if`s keep their own 32-limit and
report it preferentially when both budgets run out together. The limits
are sized from measured stack cost so a full-depth debug parse fits a
default test thread; a new `tests/diff_deep_nesting` fixture drives
every cap's neighborhood through all four backends, the fuzz generator
wraps expressions in grouping parens so seeds parse near the cap, and
CI's stack-floor guard recentred to the newly measured floor.

### What's New in 2.0.0-preview.16

**Error handling without panics.** `unwrap()` and `expect()` are banned
workspace-wide — denied by clippy gates that fail CI on any regression —
and reachable compiler panics now return diagnostics or errors: the
codegen precondition arms, the checker's higher-order-method fallback,
and the IR generator's nested-`extern` path all propagate `Result`
instead of panicking, and generated code reports runtime failures with
context. Program-scope enforcement was closed for match-arm bodies and
pinned by a guard matrix covering every nested context, and
CONTRIBUTING.md documents the policy.

### What's New in 2.0.0-preview.15

**Documentation that teaches, claims that hold:** POLY_TUTORIAL.md is now
current documentation — every complete example verified end-to-end against
the compiler, with inline comments throughout the tutorial, quick
reference, and cheatsheet explaining declarations, I/O flags, loops,
foreign blocks, and CLI usage. The tutorial grew structs/methods, match
expressions/enum payloads, and async parts. One real compiler fix landed:
named-field enum payloads (`TooShort(min: i32)`) failed every match with
rustc E0164; struct-variant patterns now emit correctly on rust and asm.
New `doc_claim_guards` cases pin comment styles across all four backends,
the async surface (rust-only, with per-target rejection wording), and the
payload fix.

### What's New in 2.0.0-preview.14

**Releases you can verify, on every platform:** the release workflow now
builds Linux, macOS, and Windows binaries, names each asset after its
platform and version, and publishes them with a `sha256sums.txt` so any
download can be checksummed. Releases carry the maintained release-notes
document as their body, and the workflow refuses to publish a tag whose
version is missing from the changelog or mismatches the built binary.

### What's New in 2.0.0-preview.13

**Documentation truth release:** every per-backend claim in the maintained
docs was verified empirically against the compiler and corrected — the C
target supports plain stdin `get` (with optional prompt), the JS target
supports structs and tuples, string interpolation works on all four
targets, and a literal zero loop `step` is a compile-time error. A
prompt-less `get` on the C target generated C that failed to compile; that
codegen bug is fixed. New `doc_claim_guards` tests pin the corrected
claims across rust/c/asm/js so docs and backends cannot drift apart
silently again.

### What's New in 2.0.0-preview.10

**Backend robustness:** a differential sweep of one program through all four
targets (rust/c/js/asm) found and fixed five backend defects — C and JS
match expressions in value position, asm negative-integer printing, asm
shared expression temporaries, asm struct-call arguments, and C struct
type inference from call results. The differential suite now runs in CI on
every push and nightly (`scripts/check_backends.py`).

### What's New in 2.0.0-preview.9

**Documentation release:** the spec now defines the `.poly-generated`
marker (record format, relative-path portability, refresh-safety rule) and
documents match expressions as variable initializers.

### What's New in 2.0.0-preview.8

**Generated projects are now portable and CI-guarded:** the `.poly-generated`
marker records the source relative to the generated project instead of the
generating machine's absolute path, and the tetris CI job diffs the
regenerated project against the committed one, failing on drift. Tetris now
builds warning-free with the non-deprecated `set_target_fps`.

### What's New in 2.0.0-preview.7

**Program-scope structs and enums now work on the asm target end to end:**
definitions resolve inside functions, struct parameters pass by reference,
struct-returning functions copy through caller-allocated space, and inferred
declarations get struct-sized storage. `dep` declarations on non-Rust
targets now warn explicitly instead of being silently ignored.

### What's New in 2.0.0-preview.6

**`dep name = "version"` declarations** let a Poly program name the external
Cargo crates its foreign blocks use: `poly --project` emits them into the
generated `Cargo.toml`, and `--check` resolves them through Cargo so the
program validates standalone. The Tetris example now declares its own
dependencies in source.

### What's New in 2.0.0-preview.5

Re-cut of `2.0.0-preview.4` from a fully green CI run (no source changes).
The original `preview.4` tag predated the tetris CI job and two CI fixes, so
its own CI run was red while the release build succeeded. Adds the README CI
badge.

### What's New in 2.0.0-preview.4

Correctness release: **nested `while` loops generate a real loop** in every
position (previously they ran exactly once inside `if` bodies, `match` arms,
and loop bodies), **range loops accept expression start bounds**
(`loop i BUF..TOTAL - 1`) and the var-less `loop 0..10` is a real counted
loop, and **function-local `const`** declarations no longer panic the IR
generator (they lower to immutable locals on every backend). CI now runs on
`v2.0-dev`, audits every documentation example, and builds/self-tests the
Tetris example on Linux.

### What's New in 2.0.0-preview.3

Audit hardening release: **CLI flags are accepted in any position** (file-first
invocations no longer silently fall through to a default build), the
**JavaScript target runs generated programs with Node** on a default build,
**retired-syntax diagnostics are restored** (`set x to y`, `add`/`sub`/`inc`/
`dec`, and `x += v` / `x -= v` now produce named errors with migration
suggestions), and **macros expand in value position** (`var y := double(21)`
works for single-expression macro bodies). Also adds the project `LICENSE`.

### What's New in 2.0.0-preview.2

Preview 2 adds an **assembly target** (`--target asm`, Linux x86-64) with
`extern asm fn` declarations, static and growable descriptor-backed vectors,
pointer dereference, and `for x in <string>` iteration; **widens the C
backend** (tuples, `match` statements, struct literals, enums in `match`,
plain stdin `get`, non-capturing closures); and adds language-wide `pop()`,
span-precise source maps, and UTF-16 LSP symbol ranges. Preview 2 also adds a
**JavaScript target** (`--target js`, ES2020, no runtime dependencies) with
`extern js fn` declarations and `#js` blocks. See
[CHANGELOG.md](CHANGELOG.md) for the full list.

## Historical Release Notes

The v1.x notes below describe prior releases and are retained for migration context. They are not the v2 preview contract.

## What's New in v1.8.0

✂️ **Syntax simplification.** `loop i 0..10` (colon removed), `x := x + 5`
replaces `add x`/`inc x`, `x := y` replaces `set x to y`, file I/O uses
`put expr to "file"` / `put expr to "file" -append` and `get from "file"`,
and compound mutation operators (`+=`, `-=`, …) are removed. Symbol operator
spellings (`&`, `|`, `!`, `%`, `==`) are retired too — bitwise exclusive
or is spelled `xor`. (`^` was retired with them, then repurposed: it is now
the **exponentiation operator**, `x ^ 2` is `x` squared.) The compiler
suggests the new syntax when old forms are detected.

## What's New in v1.7.6

🧩 **Tuple index access.** Read tuple elements by position: `pair.0`, and
chained `nested.1.0` — the lexer handles `.N` after a dot exactly like Rust.

## What's New in v1.7.5

🛠️ **The remaining input stubs are real.** `get --until unicode ","` reads up to the delimiter (returns everything before it)
and `get --mask unicode "*"` suppresses terminal echo while typing (best-effort on Unix, plain-read fallback elsewhere). A mini
test framework (`assert(cond)`, `pass(msg)`, `fail(msg)`), checked indexing (`xs.get(i)` → `Option<T>`, `"text".get(i)` →
`Option<char>`), `Result` accessors (`is_ok()`/`is_error()`/`unwrap()`/`unwrap_or(v)`), and string interpolation (`put "Name:
{name}, Age: {age}"`) all work now. CI gained a `cargo audit` dependency job.

🌐 **Historical v1.7.5 note.** Network builtins and async task support described here belong to the v1 implementation history.
In
v2, consult the target-specific compiler behavior and use `#rust` or `#c` helpers when a backend does not support the
operation.

See [POLY_DOCUMENTATION_INDEX.md](POLY_DOCUMENTATION_INDEX.md) for the maintained v2 documents. Older release notes remain
historical and are not normative for v2.

---

## Quick Start

### Hello, World!

~~~poly
fn main()
    put "Hello, World!"
end fn
~~~

### Poly + Foreign Definitions

~~~poly fragment
#rust
use std::collections::HashMap;

fn complex_algorithm(data: &[i32]) -> Vec<i32> {
    data.iter().filter(|&&x| x > 0).map(|&x| x * 2).collect()
}
#endrust

# Poly orchestrates the calls
var count i32 := 0
loop i 0..5
    count := count + 1
end loop
put "Count: " + count

var data := [1, -2, 3, 4, -5]
var result := complex_algorithm(data)
put "Rust result: " + result
~~~

### Variables & Output

~~~poly
fn main()
    var name ustring := unicode "Poly"
    var version i32 := 1
    put "Language: " + name + ", Version: " + version
end fn
~~~

### Typed Input

~~~poly
fn main()
    put "Enter your age: "
    var age i32 := get --as i32
    put "You are " + age + " years old."
end fn
~~~

### Error Handling

~~~poly fragment
enum FileError
    NotFound
    PermissionDenied
end enum

fn read_config(path: ustring): Result<ustring, FileError>
    var content := try read_file(path)  // `read_file` returns a Result
    return Ok(content)
end fn

fn main()
    match read_config(unicode "config.txt")
        Ok(content), put "Config loaded: " + content
        Error(NotFound), error "Config file not found"
        Error(PermissionDenied), error "Permission denied"
    end match
end fn
~~~

### Loop Ranges (SuperBASIC-inspired)

Loop ranges include both endpoints, so `1..3` iterates `1, 2, 3`. The loop variable is named explicitly for named loops
(`loop <var_name> <ranges>`); a var-less form (`loop <range>`) discards the counter and is useful for counting iterations.

Collection iteration uses `loop <var_name> in <collection>`.

~~~poly
fn main()
    # Simple range
    loop i 0..10
        put i
    end loop
    # Multiple ranges and specific values
    loop value 1..3, 7, 19..20
        put value  # Iterates: 1, 2, 3, 7, 19, 20
    end loop
    # With step
    loop i 0..10 step 2
        put i  # Iterates: 0, 2, 4, 6, 8, 10
    end loop
    # Var-less form (counter discarded)
    loop 0..4
        put "x"  # Prints 5 lines
    end loop
end fn
~~~

---

## Features

### Foreign Language Blocks

| Feature | Syntax | Description |
|---------|--------|-------------|
| Rust block | `#rust ... #endrust` | Rust definitions emitted at module scope |
| C block | `#c ... #endc` | C declarations emitted at file scope |
| Asm block | `#asm ... #endasm` | Assembly definitions emitted at file scope (Linux x86-64) |
| JS block | `#js ... #endjs` | JavaScript definitions emitted at module scope |
| Goose block | `#goose ... #endgoose` | Goose definitions emitted at file scope |
| Rattle block | `#rattle ... #endrattle` | Rust-dialect definitions emitted at file scope |
| C++ block | `#cpp ... #endcpp` | Reserved; rejected until a backend exists |

**Rule:** Foreign blocks are top-level target-language definitions and are opaque to Poly. Poly programs declare their own `fn
main() ... end fn`, which the backends emit as `fn main()` (Rust), `int main(void)` (C), `main:` (asm), `function main()`
(JS), `fn main()` (Goose), or `fn main()` with a `#![dialect(Rust)]` marker (Rattle). The native compiler validates foreign contents.

### I/O System

| Feature | Syntax | Description |
|---------|--------|-------------|
| Basic output | `put expr` | Print with newline (arrays and vectors print with `{:?}` debug formatting) |
| File write | `put expr to "file"` | Write/overwrite file |
| File append | `put expr to "file" -append` | Append to file |
| File prepend | `put expr to "file" -prepend` | Prepend to file (new content in front of existing contents) |
| Error output | `error expr` | Print to stderr with `[ERROR]` |
| Warning output | `warn expr` | Print to stderr with `[WARN]` |
| Debug output | `info expr` | Print to stderr with `[INFO]` |
| Basic input | `var x := get` | Read from stdin |
| Input with prompt | `var x ustring := get unicode "Prompt:"` | Display a Unicode prompt, then read (heap-backed string) |
| Default value | `get --default unicode "value"` | Fallback on empty input |
| Masked input | `get --mask unicode "*"` | Hide password input |
| Timeout | `get --timeout 3000` | Timeout in milliseconds |
| Type conversion | `get --as i32` | Parse input as a target type |
| Delimited input | `get --until unicode ","` | Read through a delimiter |
| File input | `var x := get from "file"` | Read from file |
| Binary input | `var x bytes := get from "file"` | Read as bytes (heap-backed bytes) |

### External Dependencies (Rust target)

A program can declare the Cargo crates its `#rust` foreign blocks use with a
top-level `dep` statement. Only the Rust target has a dependency mechanism:
`--project` emits the declarations into the generated `Cargo.toml`, and
`--check` resolves them through Cargo so the program validates standalone. The
C, asm, JS, Goose, Rattle, and SUBLEQ targets reject `dep` declarations with an explanatory warning.

The version must be a plain Cargo version requirement (`"1"`, `"0.9"`,
`"1.0.0"`, `"^1.2"`, `">=1, <2"`). Quotes, braces, brackets, backslashes and
control characters are rejected: the value is written into a generated
`Cargo.toml`, and a `dep` line that could inject extra manifest tables (for
example `[build-dependencies]`, whose build scripts run during `--check`) is
not accepted.

~~~poly
dep rand = "0.8"
dep libc = "0.2"

fn main()
    put "using declared crates in #rust blocks"
end fn
~~~

### Types

| Poly Type | Size | Rust Mapping |
|-----------|------|--------------|
| `bool` | 1 byte | `bool` |
| `i8` / `u8` | 1 byte | `i8` / `u8` |
| `i16` / `u16` | 2 bytes | `i16` / `u16` |
| `i32` / `u32` | 4 bytes | `i32` / `u32` |
| `i64` / `u64` | 8 bytes | `i64` / `u64` |
| `i128` / `u128` | 16 bytes | `i128` / `u128` |
| `f32` | 4 bytes | `f32` |
| `f64` | 8 bytes | `f64` |
| `char` / `uchar` | 4 bytes | `char` |
| `string` | byte-oriented | `String` (heap-backed; fixed-size slice pending) |
| `ustring` | 1-4 bytes/char | `String` / `&str` (heap-backed; fixed-size slice pending) |
| `byte` | 1 byte | `u8` |
| `bytes` | Variable | `Vec<u8>` (heap-backed; fixed-size slice pending) |
| `[T; N]` | N × element size | `[T; N]` (fixed-size array, default) |
| `ptr T` | Pointer size | `*const T` |

**No-heap direction:** array literals default to fixed-size arrays (`[T; N]`),
and `push`/`pop`/`clear`/`reserve` are rejected on them. Explicit `Vec<T>`,
`Map<K, V>`, `Set<T>`, `bytes`, `string`, and `ustring` still lower to
heap-backed Rust types and are being replaced by fixed-size forms. `map` and
`filter` on a fixed array still collect into a `Vec` in the current Rust
backend.

String operations across targets: `+` concat (value and `put` position) and
`.len()` are supported on Rust, C (emitted `poly_concat`/`strlen` helpers),
asm (`_str_arena` bump allocator), and JS. The Rust string lowering is still
heap-backed (`String`, `push_str`, `format!`) pending the fixed-size slice. `.to_string()` on integers is
supported on every target and on floats on every target except asm (which
has no float support); string interpolation lowers to concatenation on every
target. See `POLY_V2_SUPPORT_MATRIX.md` for the full per-target contract.

### Language Constructs

- **Variables**: `var name Type := value` (mutable; type optional), `let name: Type := value` (immutable)
- **Constants**: `const NAME := value`
- **Operators**: `=` compares values; `:=` initializes and assigns; `==` is rejected legacy syntax
- **Functions**: `fn name(params): ReturnType ... end fn`; generic syntax is modeled for Rust-oriented programs
- **Structs**: `struct Name ... end struct`, with generic parameters: `struct Wrapper<T>`
- **Enums**: `enum Name ... end enum`
- **Traits**: `trait Name ... end trait`
- **Impls**: `impl Trait for Type ... end impl`
- **Modules**: `module name ... end module`
- **Macros**: `macro name(params) ... end macro` (compile-time text expansion with substitution)
- **Closures**: `|params| expr` or `|params| ... end`
- **Function types**: `fn apply(f: |x: i32| i32, v: i32): i32` — closures as
  typed parameters; `fn make_adder(n: i32): |x: i32| i32` returns a closure
  that captures locals (closures in return position automatically capture with `move` semantics)
- **Visibility**: `pub` is accepted before any declaration but currently has no effect — all declarations are visible within the file
- **Rust-oriented higher-order methods**: vector iterator chains are supported by the Rust backend; use `#c` helpers for C-specific collection algorithms. On a fixed array, `map` and `filter` still collect into a `Vec` (heap-backed)
- **If/Else**: `if cond ... else ... end if`
- **While**: `while cond ... end while`
- **Loop**: `loop ... end loop` (infinite), `loop variable range ... end loop` (range), `loop variable in collection ... end loop`
- **Match**: `match expr ... pattern, expr ... end match`
- **Error handling**: `Result<T, E>` with `Ok(val)` / `Error(err)`, `try` for propagation
- **Math functions**: `abs`, `sqrt`, `pow`, `min`, `max`
- **Fixed-size arrays**: `[T; N]` and inferred `var a := [1, 2, 3]` are the default array form; `push`/`pop`/`clear`/`reserve` are rejected
- **Generic containers**: `Vec<T>`, `Map<K, V>`, `Set<T>`, `Box<T>`, `Rc<T>`, `Arc<T>` (all heap-backed; explicit `Vec`/`Map`/`Set` are being replaced by fixed-size forms)
- **Unsafe**: `unsafe ... end unsafe`
- **Mutation**: `count := count + 1`, `total := total - amount`
- **Strings**: concatenation with `+` in value and `put` position on every
  target; `n.to_string()` for integers on every target and floats on every
  target except asm; `s.len()` for byte length; string interpolation
  `"n is {n}"` lowers to concatenation on every target

---

## Project Structure

~~~
Poly/
├── README.md                          # This file
├── POLY_SPEC_v2.md                    # Current v2 language contract
├── POLY_GRAMMAR.md                    # Compact v2 grammar accepted by the parser
├── POLY_QUICK_REFERENCE.md            # Syntax, I/O, strings, foreign blocks, CLI
├── POLY_TUTORIAL.md                   # Beginner tutorial
├── POLY_API_REFERENCE.md              # API documentation
├── POLY_TROUBLESHOOTING_GUIDE.md      # Common issues
├── POLY_DOCUMENTATION_STYLE_GUIDE.md  # Documentation and example conventions
├── POLY_V2_SUPPORT_MATRIX.md          # Frozen per-target feature contract
├── POLY_RELEASE_GUIDE.md              # Release readiness, version map, procedure
├── POLY_V2_PREVIEW_RELEASE_NOTES.md   # Release notes for preview series
├── POLY_MIGRATION_GUIDE_v2.md         # Migration from v1.8 to v2
├── POLY_ROADMAP_v2.md                 # Planned v2 work
├── POLY_DOCUMENTATION_INDEX.md        # Canonical documentation map
├── CHANGELOG.md                       # Versioned history
├── PROGRESS.md                        # Dated implementation log
├── docs/archive/                      # Non-normative historical documents
├── examples/
│   ├── prime_numbers.poly             # Loop ranges, basic functions
│   ├── interactive_menu.poly          # Menus, match, get flags
│   ├── file_processing.poly           # File I/O, CSV, binary
│   ├── error_handling.poly            # Custom errors, try propagation
│   └── loop_ranges.poly               # SuperBASIC-style iteration
├── tests/
│   ├── output_tests.poly              # put command tests
│   ├── input_tests.poly               # get command tests
│   ├── comprehensive_io_tests.poly    # Combined I/O tests
│   ├── c_target_tests.poly            # C backend tests
│   ├── asm_target_tests.poly          # Assembly backend tests
│   ├── js_target_tests.poly           # JavaScript backend tests
│   ├── diff_*.poly                    # Differential cross-target tests
│   └── stress_*.poly                  # Stress/edge-case tests
├── benches/                           # Performance benchmarks
├── scripts/                           # Build/CI helper scripts
├── vscode/                            # VS Code extension (grammar + LSP client)
├── playground/                        # Browser-based transpiler (WASM)
├── tetris/                            # Tetris example project
└── compiler/                          # Rust transpiler workspace
    ├── Cargo.toml                     # Workspace root
    └── crates/
        ├── poly-lexer/                # Tokenizer
        ├── poly-parser/               # AST builder with source spans
        ├── poly-types/                # Reusable type system core
        ├── poly-intermediate-representation/  # IR + optimizer + Rust codegen
        ├── poly-transpiler/           # Semantic checker + target dispatch
        ├── poly-c-codegen/            # C11 backend (--target c)
        ├── poly-asm-codegen/          # x86-64 assembly backend (--target asm)
        ├── poly-js-codegen/           # JavaScript backend (--target js)
        ├── poly-goose-codegen/        # Goose backend (--target goose)
        ├── poly-rattle-codegen/       # Rattle backend (--target rattle)
        ├── poly-subleq-codegen/       # SUBLEQ backend (--target subleq)
        ├── poly-wasm/                 # WebAssembly bindings for the playground
        ├── poly-lsp/                  # Dependency-free JSON-RPC language server
        └── poly-cli/                  # Command-line interface
~~~

---

## Documentation

| Guide | Description |
|-------|-------------|
| [Language Specification](POLY_SPEC_v2.md) | Complete v2 language reference |
| [Tutorial](POLY_TUTORIAL.md) | Getting started guide |
| [Quick Reference](POLY_QUICK_REFERENCE.md) | Syntax at a glance |
| [Cheat Sheet](POLY_QUICK_REFERENCE.md) | Compact syntax reference |
| [API Reference](POLY_API_REFERENCE.md) | Standard library APIs |
| [Best Practices](docs/archive/POLY_BEST_PRACTICES.md) | Idiomatic Poly patterns |
| [Testing Guide](docs/archive/POLY_TESTING_GUIDE.md) | How to test Poly programs |
| [Performance Guide](docs/archive/POLY_PERFORMANCE_GUIDE.md) | Optimization techniques |
| [Benchmarks](benches/README.md) | Backend timings, SUBleq cases, and `history.tsv` columns |
| [Security Guide](docs/archive/POLY_SECURITY_GUIDE.md) | **Running `poly` on untrusted files**, and security considerations |
| [Security Audit Report](docs/archive/SECURITY_AUDIT_REPORT.md) | Compiler security audit: findings, fixes, and residual risk |
| [Documentation Style Guide](POLY_DOCUMENTATION_STYLE_GUIDE.md) | Documentation and example conventions |
| [Grammar](POLY_GRAMMAR.md) | Compact v2 grammar accepted by the parser |
| [Support Matrix](POLY_V2_SUPPORT_MATRIX.md) | Frozen per-target feature contract |
| [Goose Backend](POLY_GOOSE_BLOCKS.md) | Goose target scope and `#goose` block behavior |
| [Rattle Backend](POLY_RATTLE_BLOCKS.md) | Rattle target scope and `#rattle` block behavior |
| [SUBLEQ Backend](POLY_SUBLEQ_BLOCKS.md) | SUBLEQ target scope and `#subleq` block behavior |
| [Documentation Index](POLY_DOCUMENTATION_INDEX.md) | Maintained vs. historical documents |

---

## Transpilation

Poly currently targets Rust by default and supports documented C11, assembly, JavaScript, Goose orchestration, Rattle, and SUBLEQ subsets with `--target c`, `--target asm`, `--target js`, `--target goose`, `--target rattle`, and `--target subleq`. Every supported Poly construct has a
direct equivalent in the
selected target:

| Poly | Rust |
|------|------|
| `var x i32 := 0` | `let mut x: i32 = 0;` |
| `const MAX := 100` | `const MAX: i32 = 100;` |
| `x := value` | `x = value;` |
| `x := x + 1` | `x += 1;` |
| `put "hello"` | `println!("{}", "hello");` |
| `get` | Standard input reading |
| `if x > 0` | `if x > 0 {` |
| `loop i 0..10` | `for i in 0..=10 {` |
| `fn add(a: i32, b: i32): i32` | `fn add(a: i32, b: i32) -> i32` |
| `struct Point` | `struct Point` |
| `enum Shape` | `enum Shape` |
| `match x` … `end match` | `match x { ... }` |
| `try expr` | `expr?` |

---

## Examples

### Prime Numbers

~~~poly fragment
fn is_prime(n: i32): bool
    if n <= 1,
        return false
    end if
    var i i32 := 2
    while i * i <= n
        if n mod i = 0
            return false
        end if
        i := i + 1
    end while
    return true
end fn

fn main()
    put unicode "First 20 prime numbers:"
    var count i32 := 0
    loop num 2..200
        if is_prime(num)
            put num
            count := count + 1
            if count >= 20
                break
            end if
        end if
    end loop
end fn
~~~

### Interactive Menu

~~~poly fragment
fn main()
    var running bool := true
    while running
        put "Menu:"
        put "1. Greet user"
        put "2. Exit"
        put "Choose: "
        var choice i32 := get
        match choice
            1, greet_user()
            2, running := false
            _, warn "Invalid choice"
        end match
    end while
end fn
~~~

### Higher-Order Functions

Functions are values: a function can accept a closure through a function-typed
parameter, return a closure that captures locals, and vectors expose `map`,
`filter`, and `reduce`:

~~~poly
fn apply(f: |x: i32| i32, v: i32): i32
    return f(v)
end fn

fn make_adder(n: i32): |x: i32| i32
    return |x| x + n
end fn

fn main()
    put apply(|x| x * 2, 21)          # 42
    var add5 := make_adder(5)
    put add5(10)                      # 15
    var xs := [1, 2, 3, 4, 5]         # fixed-size array
    put xs.map(|x| x * 2)             # [2, 4, 6, 8, 10] (map still returns a Vec; heap-backed)
    put xs.filter(|x| x mod 2 = 0)     # [2, 4]
    put xs.reduce(0, |acc, x| acc + x)  # 15
    put xs.sort_by(|a, b| a > b)      # [5, 4, 3, 2, 1]
    put "hello".map(|c| c)            # ['h', 'e', 'l', 'l', 'o']
end fn
~~~

---

## Building the Transpiler

The transpiler is implemented in Rust as a Cargo workspace:

~~~bash
cd compiler
cargo build
cargo test
./target/debug/poly ../examples/prime_numbers.poly
~~~

The default command creates and builds an isolated Cargo project at `rust_output/<program>/`, containing `Cargo.toml`, `src/main.rs`, and its own `target/` directory. It does not run the program. Use `cargo run --manifest-path rust_output/prime_numbers/Cargo.toml` to run it.

To choose another Cargo project directory, use `--project`:

~~~bash
./target/debug/poly --project ./prime_numbers ../examples/prime_numbers.poly
cd prime_numbers
cargo run
~~~

Use `poly --emit-rust file.poly` when you want the generated Rust on stdout. Flags may appear in any order: `poly file.poly
--emit-rust` is accepted too. Async Poly programs automatically receive the Tokio dependency in their generated Cargo project.

### CLI Options

| Option | Description |
|--------|-------------|
| `poly <file.poly>` | Generate and build `rust_output/<program>/` with Cargo |
| `poly --tokens <file>` | Print tokens and exit |
| `poly --ast <file>` | Print AST and exit |
| `poly --check --target <lang> <file>` | Validate code and verify the selected backend (the target must be named; a bare `--check` is rejected) |
| `poly --strict <file>` | Also reject foreign calls without an explicit `extern <target> fn` declaration |
| `poly --emit-rust <file>` | Print generated Rust to stdout |
| `poly --intermediate-representation <file>` | Print the intermediate representation pipeline output (optimized Rust); `--ir` is an alias |
| `poly --source-map <file>` | Print the generated Poly→Rust source map |
| `poly --format <file>` | Format output with rustfmt |
| `poly --diff <file>` | Show diff between unformatted and formatted |
| `poly --watch <file>` | Watch file and re-transpile on changes |
| `poly --project <dir> <file>` | Generate a target project: a Rust Cargo project, or a C, asm, JS, Goose, Rattle, or SUBLEQ project with the matching `--target` |
| `poly --repl` | Start interactive REPL |
| `poly --help` | Show help message |
| `poly --version` | Show version information |
| `poly --target rust --check file.poly` | Validate the Rust backend |
| `poly --target c --emit-c file.poly` | Emit C source to stdout |
| `poly --target c --check file.poly` | Validate the C backend |
| `poly --target c file.poly` | Generate and build a C program |
| `poly --target asm --emit-asm file.poly` | Print generated x86-64 assembly to stdout |
| `poly --target asm file.poly` | Generate and build an assembly program (Linux x86-64) |
| `poly --target js --emit-js file.poly` | Emit JavaScript to stdout (run with Node) |
| `poly --target js file.poly` | Emit JavaScript and run it with Node |
| `poly --target goose --emit-goose file.poly` | Emit Goose source to stdout |
| `poly --target goose file.poly` | Emit Goose source and run it with `goose run` |
| `poly --target goose --check file.poly` | Validate the Goose backend (requires the `goose` toolchain on `PATH`) |
| `poly --target rattle --emit-rattle file.poly` | Emit Rattle source to stdout |
| `poly --target rattle file.poly` | Emit Rattle source and run it with `rattle run` |
| `poly --target rattle --check file.poly` | Validate the Rattle backend (requires the `rattle` toolchain on `PATH`) |
| `poly --target subleq --emit-subleq file.poly` | Print generated SUBLEQ assembly to stdout |
| `poly --target subleq file.poly` | Emit assembly, assemble it, and run it in the embedded VM |
| `poly --target subleq --check file.poly` | Validate the SUBLEQ backend without running the program |

---

## Contributing

### Getting Started

1. Fork the repository
2. Clone your fork: `git clone https://github.com/aj-nelson-0001/poly.git && cd poly`
3. Create a feature branch: `git checkout -b feature/amazing-feature`
4. Build and test: `cd compiler && cargo test`
5. Commit your changes
6. Push to the branch: `git push origin feature/amazing-feature`
7. Open a Pull Request

### Development Conventions

- **Testing:** Every new language construct or backend change should include tests. Parser tests go in
`poly-parser/src/parser.rs` (unit tests at bottom of file). Cross-target correctness is verified by differential tests in
`tests/diff_*.poly` — if a change affects code generation, add or update a differential test that runs through the differential
targets (rust/c/asm/js; Goose, Rattle, and SUBLEQ are exercised by their own target tests instead).
- **Backends:** The Rust target (`--target rust`) is the reference implementation. When adding a feature, implement it for Rust
first, then C/asm/JS. Each backend lives in its own crate (`poly-c-codegen`, `poly-asm-codegen`, `poly-js-codegen`,
`poly-goose-codegen`, `poly-rattle-codegen`, `poly-subleq-codegen`).
- **Checker:** The semantic checker in `poly-transpiler/src/checker/` (module split across `mod.rs`, `type_checker.rs`, and
`helpers.rs`) validates types, scoping, and foreign-call contracts. New builtins or method calls need checker support before
codegen.
- **Documentation:** Documentation examples in `*.md` files are audited by CI (`scripts/check_poly_examples.py`). If you change
syntax or semantics, update the relevant guides and ensure the fenced Poly blocks still parse and type-check.
- **Style:** Follow existing code patterns. The codebase uses `thiserror` for error types and avoids external dependencies
beyond the workspace crates.

---

## License

This project is open source under the MIT License; see [LICENSE](LICENSE) for the full text.

---

## Acknowledgments

- Inspired by assembly language syntax
- Loop ranges inspired by Sinclair QL SuperBASIC
- Error handling patterns inspired by Rust
- I/O syntax inspired by shell scripting
