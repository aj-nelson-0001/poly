# Poly — Session Progress

Working log of improvements made to the Poly compiler, playground, and tooling.
Last updated: 2026-12-23.

Older entries may show `Vec<T>` annotations for fixed-size arrays; current syntax
uses `var a := [1, 2, 3]` or `var a [T; N] := ...`.

## Rattle target docs and SUBLEQ VM hot loop (2026-12-23)

- **Rattle target docs**: completed the v2 documentation pass for the preview
  Rattle target (`--target rattle`, `#rattle` blocks, `extern rattle fn`, `.rt`
  output with `#![dialect(Rust)]`, `--emit-rattle`, `--check` via `rattle check`
  with `POLY_RATTLE`, warning-and-continue fallback in the default build, and
  `--project` layout). Updated `POLY_RATTLE_BLOCKS.md` (new), `README.md`,
  `POLY_API_REFERENCE.md`, `POLY_ROADMAP_v2.md`, `POLY_TUTORIAL.md`,
  `POLY_SPEC_v2.md`, `POLY_QUICK_REFERENCE.md`, `POLY_DOCUMENTATION_INDEX.md`,
  `POLY_BACKEND_DEFECTS.md`, `POLY_TARGET_EXPERIMENT_SIEVE.md`,
  `benches/README.md`, `TODO.md`, `CHANGELOG.md`, and
  `POLY_V2_PREVIEW_RELEASE_NOTES.md`. Corrected the remaining stale target
  lists for Rattle and SUBLEQ.
- **SUBLEQ VM hot loop** (`compiler/crates/poly-subleq-codegen/src/vm.rs`):
  merged the two operand range checks into one unsigned test and read/write
  validated cells through raw pointers in the hot loop. The cold path keeps
  the original `BadCell`/device error order, and `BadPc` fetch handling is
  unchanged. The 10M release timing was noisy and showed no reliable gain, so
  no speedup is claimed.
- **Checks**: `python3 scripts/check_markdown.py`, `python3
  scripts/check_poly_examples.py --poly-bin compiler/target/release/poly`,
  `python3 scripts/check_backends.py`, `cargo test -p poly-subleq-codegen -q`,
  `cargo test -p poly-cli --test subleq_target_tests -q`, `cargo test -p
  poly-rattle-codegen -q`, and `cargo test -p poly-cli --test
  rattle_target_tests -q`. Nothing was committed.

## `requires` contracts, SUBLEQ optimizations, and the 1M sieve benchmark (2026-12-21)

- **Rust `requires` contracts**: functions and methods accept one or more
  `requires { <bool expr> }` clauses before the body. The Rust target emits an
  entry `assert!` for each clause and uses `get_unchecked`/`get_unchecked_mut`
  when the clauses or a provable loop range remove the bounds check. Non-Rust
  targets reject the clause with a diagnostic naming the Rust target. Documented
  in `POLY_SPEC_v2.md`, `POLY_QUICK_REFERENCE.md`, `POLY_V2_SUPPORT_MATRIX.md`,
  and `CHANGELOG.md`.
- **SUBLEQ codegen and VM**: the generator now tracks compile-time constants,
  folds constant expressions, updates `x := x + e` and `x := x - e` in place,
  specializes constant multiply and divide, and uses cheaper comparison
  predicates. The embedded VM preloads stdin and buffers stdout until halt or
  error, and scans words on a fast path. `POLY_SUBLEQ_BLOCKS.md` describes the
  current behaviour and limits, including the 100,000,000-step CLI run cap.
- **Sieve and benchmark update**: `Sieve-subleq.poly` is a segmented odd-only
  sieve over one fixed 8192-slot array (`CHUNK = 6144`, `BASE_SLOTS = 1024`,
  `MAX_LIMIT = 50000000`) that stores base primes and their next multiples
  instead of retesting by trial division. It and `Sieve-asm.poly` have a
  compile-time `NO_PRINT` switch. `benches/sieve100/run-benchmark.sh` builds
  Rust through `--project`/Cargo, supports arbitrary counts and
  `print`/`quiet`/`both` modes, finds the sibling SUBLEQ VM, and appends rows to
  `history.tsv`.
- **Measured**: full benchmark `./run-benchmark.sh 1000000 8 both` on host
  `big-lappy`, commit `148db07`; all three print modes printed 1,000,000 primes
  with last prime 15485863. Mean print times: Rust 126.026 ms, C 98.626 ms,
  Goose 114.902 ms, asm 1512.729 ms, SUBLEQ 5528.114 ms. Quiet means: Rust
  46.478 ms, C 34.638 ms, Goose 43.719 ms, asm 650.063 ms, SUBLEQ 2801.730 ms.
  Exact counts through the release CLI: 10k benchmark 70,277 steps (limit
  70,277), sieve 1000 print 594,698 steps and quiet 233,252 steps.
- **Checks**: `cargo fmt --all -- --check` and `cargo test --workspace
  --all-targets` passed before the benchmark; `POLY=... benches/ci-steps.sh`
  passed with 70,277 steps; `python3 scripts/check_markdown.py` run after the
  documentation edits.

## Arrays on asm and SUBLEQ, and `--check` needs a target (2026-12-04)

- **asm fixed-size arrays**: `var a := [1, 2, 3]` reserves static
  storage and `a[i]` / `a[i] := v` lower to indexed loads and stores with a
  constant or register index. Zero-initialized literals are interned into one
  shared zero block through `intern_zero_vector` instead of being repeated per
  declaration, and a whole-array value is rejected with guidance rather than
  emitted as a scalar. Covered by `supports_fixed_size_array_declarations`;
  `cargo test -p poly-asm-codegen` is 34 tests.
- **SUBLEQ fixed-size arrays**: the same declaration form works over 64-bit
  cells. `Val::Array` and `Binding.len` carry the extent, and `array_load` /
  `array_store` patch the operand word of the load or store instruction through
  a label on the A field, because SUBLEQ has no indirect addressing. Indexes are
  unchecked and whole-array assignment, comparison, and `put` are rejected. Five
  new cases in `tests/run.rs` (22 tests in that suite).
- **`--check` requires an explicit target**: `ParsedArgs.target_explicit`
  records whether the user named a backend, and the `Command::Check` path exits
  non-zero when they did not. It used to validate the Rust backend, so checking
  an asm or SUBLEQ program could report success without touching the emitter the
  caller meant. Covered by `check_without_an_explicit_target_refuses` (both flag
  orders, plus the accepted `--check --target rust` form).
- **Docs and preview.24 prep**: every doc that described the old default was
  corrected (`README.md`, `POLY_QUICK_REFERENCE.md`, `POLY_SPEC_v2.md`,
  `POLY_TARGET_EXPERIMENT_SIEVE.md`, `POLY_BACKEND_DEFECTS.md`,
  `POLY_ROADMAP_v2.md`, the tetris and dclock READMEs), the array surface was
  added to `POLY_V2_SUPPORT_MATRIX.md` and `POLY_SUBLEQ_BLOCKS.md`, and the
  version moved to `2.0.0-preview.24` locally. The wasm rebuild, `Cargo.lock`
  refresh, and tetris regeneration that `scripts/prepare_release.py` also does
  were not run (no `wasm-opt`/network on this host), and nothing was committed,
  tagged, or pushed.

## Backend defect fixes, regression tests, and CI coverage for the sieve (2026-12-04)

- **DEF-1 fixed (`c`, high)**: plain `get` into a non-string destination is now
  rejected at transpile time instead of emitting `int32_t n = __poly_get_line("");`
  for gcc to refuse. `reject_get_as_non_string` covers `var`, `let`, and plain
  assignment, and points the user at a string plus a `#c` parser (`strtol`) —
  the same restriction the backend already applied to file sources and flags.
  Covered by `rejects_get_into_a_non_string_destination`.
- **DEF-2 fixed (`c`, medium)**: the emitter tracks the C return type of the body
  it is rendering, so a bare `return` lowers to `return 0;` everywhere except a
  `void` function. `main` can now exit early, which is what the sieve needs on
  invalid input. Covered by `bare_return_emits_the_zero_value`.
- **DEF-3 fixed (`asm`, medium)**: pass 0 folds module-level `const` integer and
  boolean literals (optionally negated) into a `module_const_ints` table that
  identifier lookup consults, so a const declared before `main` resolves inside
  every function instead of failing with `Undefined variable`. Covered by
  `module_level_const_resolves_inside_functions`.
- **CLI guard for the check path**: `compiler/crates/poly-cli/tests/asm_check_tests.rs`
  asserts that `--target asm --check` reports an assembly-only limitation (a
  file redirect) instead of claiming the program compiles, and that it accepts
  a module-level `const`. `--check` runs the selected backend rather than
  short-circuiting it — the trap that hid DEF-3 is that plain `--check` defaults
  to Rust — so the new test fails if a future refactor decouples the two.
- **Variants moved into the repo**: `tests/sieve/` now holds `Sieve.poly`, the five
  per-target variants, `run-sieve-tests.sh`, and `run-sieve-asm.sh`, and a new
  Linux-only CI step runs the runner against the release binary. The two
  variants that used a workaround now exercise the fixes — `Sieve-c.poly` uses a
  bare `return`, `Sieve-asm.poly` uses module-level `const PRIME_COUNT := 10` —
  so the end-to-end suite regresses if either fix is undone.
- **Runner bug found while wiring the step up**: the asm check passed
  `POLY=$poly` as a prefix on `check_primes` while invoking the sibling script in
  a `$(...)` argument. Bash expands the substitution before applying that
  assignment, so `run-sieve-asm.sh` inherited the caller's relative
  `POLY=./compiler/target/debug/poly` and failed once the runner had changed
  directory. `POLY` is now exported before the call, and the runner resolves it
  to an absolute path first and skips `rust`/`js`/`goose` when `cargo`, `node`,
  or the goose toolchain is missing.
- **Verified**: `cargo test -p poly-c-codegen -p poly-asm-codegen` (23 + 33),
  the transpiler suite including `doc_claim_guards`, the two new
  `poly-cli` tests, `cargo fmt --check`, clippy with `-D warnings`, and 10/10
  checks from `tests/sieve/run-sieve-tests.sh` against a freshly built release
  binary. The CI workflow itself was not
  executed here; the step is Linux-only and runs the same command locally.

## Six-target sieve, three filed defects, and a variant test runner (2026-12-04)

- **One program, six backends**: a first-N-primes sieve (`Sieve.poly`) was
  compiled for `rust`, `c`, `js`, `goose`, `asm`, and `subleq`. Only Rust
  accepted it unchanged. Each other target was characterized by its first
  rejection and then given a working variant in `~/Coding/Poly/Primes/`: a `#c`
  buffer plus `strtol` reader for C, a 129-element flag literal for JS, a
  `#goose` line reader, and scalar trial division for asm and subleq (no arrays
  on any of the three). Findings, exact error strings, and verified output are
  in `POLY_TARGET_EXPERIMENT_SIEVE.md`.
- **Three defects filed** in `POLY_BACKEND_DEFECTS.md`, each with a minimal
  repro, the emitting code, and the workaround in use: plain `get` into an
  integer emits `char *` assigned to `int32_t` in the C backend (DEF-1, high);
  a bare `return` in `main` emits `return;` inside `int main(void)` (DEF-2,
  medium); module-level `const` is unresolved by the assembly backend (DEF-3,
  medium). DEF-3 also exposes a tooling gap: `--check` accepts the program and
  only `--emit-asm` fails.
- **`run-sieve-tests.sh`** builds every variant in a temporary directory and
  asserts the primes it prints — 10 checks covering `n = 10` for all five
  runnable targets, the invalid-input message on `rust`/`c`/`goose`/`subleq`,
  and the 25-prime JS case. All 10 pass.

## Preview 18 preparation, CI guard hardening, and documentation consolidation (2026-11-24)

- **Tetris CI guard**: the job now stashes the committed
  `tetris/rust_output/tetris/src/main.rs` before `rm -rf` and diffs it
  against the regenerated file, so a stale checked-in project fails CI;
  previously it only validated the freshly generated file against
  `--emit-rust`, which let both sides drift together. Verified locally: the
  pre-regeneration committed file fails the diff, and the current tree
  passes.
- **Documentation consolidated**: 34 point-in-time documents (v1 manuals,
  audit reports, blog/social drafts, old release material, superseded design
  records) moved to `docs/archive/`, described by a new
  `docs/archive/README.md`. `POLY_QUICK_REFERENCE.md` absorbed the cheatsheet
  and quick-reference card (gaining strings, `dep`, movement rules,
  `enumerate`, and the CLI table); `POLY_RELEASE_GUIDE.md` absorbed the
  preview checklist and version-bearing file map. Relative links were
  rewritten mechanically — 45 link targets — and a link scan over every
  Markdown file reports no broken relative links.
- **`2.0.0-preview.18` prepared**: CHANGELOG dated, README and release-notes
  highlights added, documentation index baseline updated, then
  `prepare_release.py 2.0.0-preview.18` bumped the workspace and playground
  footer, regenerated the tetris project, and re-ran tests, fmt, clippy,
  Markdown conventions (61 files) and the documentation audit (668 blocks,
  142 passed, 526 fragments, 0 failures). `poly --version` and the
  generated-path check agree with the new version. No tag or push.

## Documentation reconciliation and a full local CI pass (2026-11-24)

- **CHANGELOG.md**: work landed after the `2.0.0-preview.17` tag (2026-09-22)
  moved under `[Unreleased]`, and the preview.17 section restored to exactly
  the tagged content (three bullets). Goose, `^`, `add`/`sub`, `inc`/`dec`,
  `-prepend` and the post-tag fixes are recorded as unreleased.
- **Preview documentation**: POLY_V2_PREVIEW_RELEASE_NOTES.md no longer claims
  Goose shipped in preview.17; POLY_GOOSE_BLOCKS.md and
  POLY_DOCUMENTATION_INDEX.md now state that preview.17 is the latest
  *released* baseline and the Goose docs describe the unreleased development
  tree.
- **Tetris generated source**: regenerated
  `tetris/rust_output/tetris/src/main.rs`; the committed copy still spelled
  its colour constants in hex, which the post-tag radix normalisation rewrites
  as decimal, so it no longer matched its generator.
- **Full CI run locally (Linux)**: release build, `cargo check --workspace
  --all-targets`, workspace tests (281), the 1952 KiB stack guard, all 28 Rust
  examples, the C/asm/JS fixtures with exact output, mixed target selection,
  `cargo fmt --check`, clippy with `-D warnings`, Markdown conventions (63
  files), 681 documentation blocks, generated-path check, tetris regeneration
  and self-test, the differential backend suite, `cargo audit` (83
  dependencies, no advisories), and the wasm rebuild/smoke test/size budget
  (636,157 B). The macOS and Windows matrix jobs were not run; there is no
  host for them here.

## Goose backend, arithmetic mutators, exponentiation and a wasm size gate (2026-10-29)

All of this landed after the `2.0.0-preview.17` tag (2026-09-22), so
CHANGELOG.md now records it under `[Unreleased]`.

- **Goose target (`--target goose`)**: the new `poly-goose-codegen` lowers
  Poly orchestration to Goose source. `#goose ... #endgoose` blocks are
  copied verbatim, `extern goose fn` declarations are checked but not
  emitted, and unsupported constructs fail with a diagnostic naming the
  `#goose` escape hatch. `--check` runs `goose check` from a private temp
  directory and reports a `goose compilation error` when the toolchain is
  absent; plain emission warns instead. `POLY_GOOSE` overrides the binary
  name, and `--project` emits a standalone layout. Documented in
  POLY_GOOSE_BLOCKS.md, pinned by doc-claim guards and
  `tests/goose_target_tests.poly`.
- **`add x, n` / `sub x, n`** lower to `x := x ± n`; the comma is required
  and the target must be a plain variable. **`inc x` / `dec x`** are live
  again as operand-free `x := x ± 1` commands with the same target rule.
- **`^` exponentiation**: right-associative and tighter than `*`/`/`, on all
  four backends. Integer powers wrap and a negative runtime exponent yields
  `0`; floats use `powf`/`pow`/`**`; constant powers fold when the exponent
  is `0..=63`; the C target now links `-lm`.
- **`put ... -prepend`** writes in front of existing file contents; C, asm
  and JS reject it exactly as they reject `-append`.
- **Playground wasm** rebuilt from a clean tree with `wasm-opt -Oz` when
  available; compiling the Goose backend out of the module brings the shipped
  artifact to 636,157 B. CI enforces a 660,000-byte budget and the
  bulk-memory validation flags.

## Integer literals unified across every stage, plus REPL history, rustfmt race and LSP ranges (2026-10-10)

The lexer keeps an integer literal as its exact source text (`42`, `010`,
`0xFF`, `0b1010`, `0o755`, `-0x10`), but every stage that needed a number
used Rust's `str::parse` — decimal only. That single divergence produced a
cluster of bugs, each reproduced before fixing:

- **C re-emitted the text verbatim, so `010` became octal 8** in the
  generated C (Poly defines leading zeros as decimal). **JS emitted it
  verbatim too, a strict-mode `SyntaxError` in every module. asm rejected
  `0xFF` outright.** `0x0` slipped past the type checker's "step must not
  be zero" guard, and width classification fell through to the i64 path
  for every radix literal.
- **Fix: one shared radix-aware parser** (`poly_parser::int_literal`,
  re-exported as `parse_int_literal` / `int_literal_text`) now backs
  constant folding, i32/i64 width classification, the zero-step check,
  array lengths, bool folds and all four backends. C and JS emit plain
  decimal, asm parses every prefix, `-0x10` keeps its sign. Regression
  tests cover each backend plus the checker guard.
- **rustfmt success could silently produce empty output** (`--format`,
  `--emit-rust`, `--diff`): the drain threads' empty sentinel message
  raced the reader's own send, and a losing race returned an empty buffer.
  Threads are now joined before the buffer is read.
- **REPL `:history` was always one session behind**: the session loaded a
  frozen snapshot, so current-session lines never appeared, ↑ recall
  started empty every launch, and each save rewrote the file as
  "startup history + the line just typed", dropping the rest. Lines are
  now recorded to the session list, the line editor and the file together;
  `:clear-history` clears all three.
- **LSP diagnostics underlined the keyword, not the name**: a statement's
  span starts at `var`/`fn`/`struct`, so `span.start` converted directly
  underlined the keyword (and the text-scan fallback could match a
  different occurrence). Ranges are now located inside the statement span
  with word-boundary checks.
- **Docs**: CHANGELOG entries for all four; the spec's Literals section
  now states that leading zeros are decimal (`010` is ten, octal needs
  `0o`); `-prepend` added to the spec's File Output and the guide's
  Writing Files.

## Rust-parity sorting verified end-to-end: `sort_by` builtin and adaptive radix via `#rust` (2026-10-10)

Answered "can Poly match or beat Rust sorting" with measured evidence instead of
claims. A benchmark harness (`/tmp/qsgap`, separate Rust crate) compared three
approaches on identical workloads — Poly's introsort with a function-pointer
comparator, the `sort_by` builtin, and an adaptive LSD radix sort in a `#rust`
block — against native Rust baselines:

- **`sort_by` builtin reaches ~1.6-1.7x of native Rust** on random/structured
  integer keys. The generated code confirms the root cause of the gap: the
  comparator lowers to a `fn(T, T) -> bool` function pointer
  (`rust_output/quicksort/src/main.rs`), so introsort's comparisons all go
  through an uninlined indirect call, while Rust's `sort_by` inlines the
  closure. Lowering site confirmed at `codegen.rs:1850`.
- **Adaptive radix sort in a `#rust` block hits exact parity with Rust's own
  radix** (it *is* Rust — foreign blocks are copied verbatim) and beats
  comparison sorts: ~4.35x faster on a small-span counter workload, 1.6-1.7x
  on random i32 keys, 0.83-0.89x of the comparison-sort baseline. It is
  **1.15x slower on nearly-sorted input** — the answer states this openly;
  the radix path is chosen per workload, not unconditionally.
- **Correctness verified by execution, not reasoning**: the exact `#rust`
  snippet from the answer was wrapped in an `extern rust fn` declaration,
  compiled with the real toolchain (`poly --project` → `cargo build --release`)
  and run — all three tests pass (mixed negatives + duplicates via
  `wrapping_sub(min)` bias, an 8-bit-span adaptive 1-pass case, single
  element). The harness itself asserts every output is sorted in-process.
- **Three Poly-syntax fixes were needed in the *test wrapper* only** (the
  `#rust` block was accepted verbatim, since `#rust` regions are raw Rust):
  `=` for equality (not `==`), `.len()` as a method (not `len()`), and caching
  `c.len()` before a call because Poly moves Vec arguments by value. Worth
  remembering when writing Poly-side harnesses for foreign code.
- **Known-open / follow-up offered, not done**: specializing higher-order
  functions at codegen (turning the `sort_by` function-pointer comparator
  into a monomorphized/inlined one) was root-caused in the generated code but
  not implemented — it would close much of the 1.6x gap without any user-side
  `#rust` block.

## Deep security audit: `dep` TOML injection fixed (confirmed RCE), escape and temp-dir hardening, CI locked down (2026-10-03)

Full security review of the compiler, LSP, WASM/playground, CI and scripts. Unlike
the earlier correctness audits, this round looked for exploitable defects, and every
finding was reproduced against the release binary rather than reasoned about from the
source. One **critical arbitrary-code-execution** bug was found and closed; three more
findings were fixed, one was documented as a design property, and one portability bug
was recorded. Written up in full in the new `SECURITY_AUDIT_REPORT.md`.

- **`dep` version strings could inject arbitrary TOML into the generated
  `Cargo.toml`, giving arbitrary code execution (CRITICAL, confirmed
  end-to-end).** `cargo_manifest` built each dependency line with
  `format!("{name} = \"{version}\"\n")` from the raw `dep` version, and the
  lexer decodes both `\"` and `\n`, so a one-line `.poly` file could close
  its own TOML string and open a `[build-dependencies]` table pointing at a
  crate with a `build.rs`. `--check` writes that manifest to a scratch Cargo
  project and runs `cargo check` on it, so the injected build script executed
  — with `--check --strict` printing `OK: 2 statements parsed, rust code
  compiles` while it ran. Two details make the exploit reliable and are worth
  remembering for re-testing: the injected key must match the target crate's
  `[package] name`, and a plain `[dependencies]` path entry is the reliable
  vector (`cargo check` will not build `[build-dependencies]` for a root
  package with no `build.rs` of its own).
  Fixed in two layers: `poly-parser` now exposes
  `is_valid_dependency_name`/`is_valid_dependency_version` and
  `parse_dependency_declaration` rejects anything outside those allowlists with
  a spanned diagnostic; `cargo_manifest` re-checks as defence in depth so the
  manifest writer is never the only guard. The version allowlist covers exactly
  what a Cargo version requirement needs (alphanumerics plus `. * + - _ ,`,
  space, `^ ~ > < =`), so `"`, `\`, brackets, braces, `#`, control characters
  and non-ASCII are all rejected and nothing legitimate is lost. Rejecting
  rather than sanitizing is deliberate — a silently rewritten dependency is
  worse than a clear diagnostic.
- **NUL and the remaining control characters were not escaped in generated
  C, asm and JS.** `c_escape`, `asm_escape` and `js_escape` each handled only
  `\\ " \n \r \t` and did it with a chain of `str::replace` calls, so
  `put "a\0b"` wrote a raw NUL byte into the emitted source. `cc -std=c11` only
  warns (`null character(s) preserved in literal`) and exits 0, so the build
  looks clean while the binary silently prints `a`. All three are now a single
  character-wise pass emitting fixed-width octal (C, asm) or `\xNN` (JS), so
  the following character can never be absorbed as extra digits; bytes above
  `0x7f` pass through as UTF-8. The JS target's behaviour genuinely improved —
  it now round-trips the NUL (`node` receives `61 00 62`).
- **asm used the escaped length as the `write` syscall byte count** (found
  while fixing the above, pre-existing): `asm_escape(value).len()` counted
  escape *source* characters (`\n` as two, `\000` as four), so any literal with
  an escape — or any non-ASCII text — over-read the interned label. Now
  `interned_string_len`, the original byte length, which is exact because every
  escape stands for one byte.
- **Predictable temp directories (`CWE-377`).** Every scratch path handed to
  `rustc`/`cargo`/`cc`/`as`/`node` was `<pid>-<nanos>` written straight into
  the shared temp dir, and the temporary Cargo project used `create_dir_all`,
  which succeeds on a pre-existing directory — so a local attacker could
  pre-create it and have `cargo` resolve and run build scripts and proc macros
  from a manifest of their choosing. Demonstrated with a watcher loop that won
  the race and swapped the project's `src/` for a symlink.
  `create_private_temp_dir` derives the name from a `RandomState` hash (OS
  seeded per process), uses `create_dir` so an existing path is never adopted,
  creates the directory `0700` on Unix, and cleans up with `remove_dir_all`.
  All eight CLI call sites routed through it; **no new dependency**, matching
  the workspace's minimal-dependency posture. The test harness had the same
  pattern *and* leaked `/tmp/poly_*` directories on every run, so it got the
  same treatment via an RAII `ScratchDir`; a full test run now leaves nothing
  behind.
- **CI ran untrusted input with a token, and every action was pinned to a
  floating tag.** `poly` compiles and runs `.poly` files, so a pull request
  adding a fixture executes code on the runner — while reporting green.
  `ci.yml` and `differential.yml` now declare `permissions: {}`; in
  `release.yml` only `create-release` gets `contents: write` (artifact
  upload/download uses the Actions runtime token, not `GITHUB_TOKEN`, so it is
  unaffected). All **28** action references across the three workflows are full
  commit SHAs with the version in a trailing comment — the SHAs are the commits
  the floating tags currently resolve to, so behaviour is unchanged while the
  tag mutability is gone.
- **`poly file.poly` is code execution, and nothing said so (documented).**
  Foreign blocks are copied verbatim into the generated target source (a
  `#rust` block calling `std::process::Command` reached `src/main.rs` and ran),
  foreign calls resolve against the target compiler unless `--strict` is used,
  and `dep` runs a crate's build scripts. Expected for a systems language, but
  previously undocumented — and the Security Guide was entirely about writing
  secure *Poly programs*, not about running the *compiler* on hostile input.
  New section `0. Running the compiler on untrusted files` at the top of
  `POLY_SECURITY_GUIDE.md` gives a per-command table of what each mode does,
  the three execution paths, the rules, and the compiler-side guarantees the
  project does provide; README carries a callout and a pointer.
- **Checked and confirmed clean**, each by execution rather than reading:
  identifier-based injection into the generated targets (impossible — the lexer
  restricts identifiers to `[A-Za-z_][A-Za-z0-9_]*`); expression nesting DoS
  (capped at 32; 200k nested parens give a clean diagnostic); statement nesting
  DoS (capped at 128; 100k nested loops give a clean error — the CI comments
  calling `parse_block` unbounded are stale relative to that guard); playground
  XSS (no `innerHTML`/`eval`/`new Function`/`document.write`, all output via
  `textContent`, WASM instantiated from fetched bytes with zero imports);
  `poly-lsp` (hand-rolled JSON is bounds-checked and escapes all `<0x20`, and the
  server does no file I/O at all); the Python scripts (argument-list subprocesses
  only, no `shell=True`, no `eval`); subprocess use in the compiler (no shell
  anywhere; `POLY_CC`/`POLY_NODE` take a bare executable name and are
  environment-controlled); and `--project` output-path safety.
- **Left open on purpose, with the reasoning recorded:**
  `put` of a string containing NUL still truncates on the C target, because
  `put` lowers to a single `printf` call and a C string literal is
  NUL-terminated. `%.*s` was tried and reverted — precision is a *maximum*, not
  a byte count — so the real fix is an ordered `fwrite`-per-piece `put` path
  across all four backends, which would churn the codegen snapshots. Documented
  as residual risk 7 instead of shipped half-working. Also recorded: the REPL's
  hand-rolled `struct termios` is correct for glibc but wrong on musl
  (`c_cc[19]`, no `c_line`) — a portability bug, not a security one, so left
  alone.
- **New `SECURITY_AUDIT_REPORT.md`** in the house style of the existing audits:
  findings ranked by severity with reproductions, the fixes, a verified-clean
  table, and the residual risks. Wired into README (structure tree and
  documentation table) and CHANGELOG `[Unreleased]`, which also records each
  fix individually.
- **Verification**: 539 workspace tests pass, 0 failed (single-threaded, CI's
  mode), with 9 new regression tests pinning each fix; clippy
  `-D warnings` clean; fmt clean; markdown check 56 files / 1,388 tilde fence
  markers; doc audit 589 blocks / 0 unmarked failures; generated-path check
  clean; all 6 differential suites byte-identical across the four targets;
  `cargo audit` 0 vulnerabilities across 82 crates. Both attack
  reproductions were re-run against the fixed binary: the injection is
  rejected at parse time and the JS target round-trips NUL.

## Tutorial promoted to v2; comment coverage across the docs; comment-style and async claims verified (2026-09-21)

Documentation round that closed out the tutorial's stale v1 banner and spread
inline comment coverage to the maintained references, with every new doc claim
backed by a compiler check or a pinned test:

- **POLY_TUTORIAL.md is now current documentation.** Every complete example
  was extracted and run through `poly --check` (18 probe programs covering
  nested fn/Result, Poly-side error enums with payload matching, all `get`
  flags, file redirects, comment styles, `pad_left`/`repeat`, and typed
  input); all parse, type-check, and compile. The historical-tutorial banner
  was replaced with a current-for-preview.17 note, the doc index moved the
  tutorial out of the historical list, and the typed-input example was
  aligned to the canonical `get --as i32` form used by the other references.
- **Inline comments added throughout the tutorial, quick reference, and
  cheatsheet**: declaration forms (var/let/const, colon rules, i32-inference
  for untyped consts), output severity prefixes and truncate/append
  semantics, each `get` flag's effect, inclusive loop endpoints and steps,
  foreign-block opacity, and CLI flag purposes. The tutorial gained a
  "Using Comments" section and the quick reference a Comments section,
  both documenting `#`, `//`, and `/* ... */` plus the `#rust`/`#c`/`#asm`/
  `#js` foreign-block exception.
- **Comment-style claims pinned by tests**: three new rows in
  `doc_claim_guards.rs` prove `#`, `//`, and `/* */` comments (leading,
  trailing, standalone, inline, multi-line) are accepted by all four
  backends with surrounding code intact — matching the lexer's
  strip-before-parse behavior.
- **Tutorial extended with structs and async parts**: Part 6 covers struct
  literals, dot access, and the take-and-return `self` method pattern with
  the reassignment gotcha; Part 7 covers `async fn`, `.await`, `delay(ms)`,
  and fire-and-forget `spawn`, with the Rust-target-only caveat (C/asm/js
  reject async with foreign-block guidance — verified per target). Both
  probe-compiled before landing in the doc.
- **Verification**: all 29 `examples/*.poly` pass `--check`; tutorial doc
  audit 28 blocks / 0 unmarked failures; fmt clean; full workspace suite
  green (single-threaded, CI's mode).

## Doc-and-code audit round: C 64-bit printf fix, JS i128 rejection, checker module split (2026-09-21)

Full review of the maintained docs plus a working-tree dead-code cleanup and
the `checker.rs` → `checker/` module split. Three real defects found and
fixed, plus a batch of documentation corrections:

- **C backend: every 64-bit `put` failed `--check` on LP64 platforms**
  (Linux/macOS). `printf_parts` emitted a hardcoded `%lld`/`%llu` for
  `i64`/`u64` values, but on LP64 `int64_t`/`uint64_t` are `long int`/`unsigned
  long`, so `-Werror=format` rejected the generated C (e.g. the nightly
  `stress_loops.poly` pattern: `put acc` on an i64 accumulator).
  Generated C now includes `<inttypes.h>` and emits `%" PRId64`/`%" PRIu64`,
  big integer literals render as `(int64_t)(…LL)`, and 64-bit arithmetic plus
  the I64_MIN div/mod guard cast through `(int64_t)` instead of `long long` so
  the operand type always matches the spelled format macro. 7 C snapshots
  regenerated (one added include line each).
- **JS backend: `i128`/`u128` silently miscompiled.** A declared 128-bit
  variable emitted a plain JS number (silent precision loss past 2^53), and a
  128-bit function parameter compiled with no complaint — violating the
  "reject rather than miscompile" contract the asm backend follows. Variables,
  `let`, and fn parameters with 128-bit types are now rejected with guidance
  (`Use i64/u64 … or a #js helper`).
- **`as_bool` optimizer tightening** (working-tree change verified): integer
  literals other than 0/1 no longer coerce to booleans during constant
  folding; `not 1` and `true and 1` remain checker errors, `2 = 2` still folds
  to `true`.
- **Documentation corrections**: CHANGELOG had two `## [Unreleased]` sections
  (a mid-file orphan duplicating released preview.13 entries — merged into the
  canonical top section); POLY_C_BLOCKS type table said `u32` → `int32_t` but
  the backend maps `uint32_t`; README's foreign-block paragraph omitted
  `#js`/`extern js fn` and Contributing pointed at the deleted `checker.rs`;
  SPEC's philosophy section still advertised `#cpp` as a target and its
  foreign-block rules omitted `extern asm/js fn` and `dep`; stale
  `preview.12` status stamps refreshed to preview.17 across the four
  maintained references and four historical banners.
- **Verification**: 528 workspace tests green (single-threaded, CI's mode),
  clippy `-D warnings` clean, fmt clean, markdown check 55 files, doc audit 52
  blocks / 0 unmarked failures, all 6 differential suites byte-identical
  across rust/c/asm/js, nightly stress suite (i64-heavy `stress_loops.poly`)
  agrees on all four targets, C project generation runs and prints correct
  64-bit values.
- Note for future audits: `TokenKind::Error`'s Display is intentionally
  `<error>` (not the source spelling) so diagnostics like
  "Unexpected token: <error>" don't read as the English word or a foreign
  type name; the exception is now documented at the Display impl.

## Release pipeline automated; preview.17 cut through it end-to-end (2026-09-22)

- **Multi-platform releases**: `release.yml` now builds Linux (amd64),
  macOS (arm64), and Windows (amd64) binaries in a matrix, renames each
  at build time (same-named `poly` outputs would clobber each other when
  artifacts merge), and ships them as versioned assets under one
  `sha256sums.txt`. The release body is the committed
  POLY_V2_PREVIEW_RELEASE_NOTES.md; a CHANGELOG guard refuses to publish
  a tag whose version has no section (guard logic verified for accept
  and reject paths; action inputs checked against
  softprops/action-gh-release v2).
- **2.0.0-preview.17 is the latest release published by the
  pipeline** (run `35532172254`, all 4 jobs green): 3 versioned binaries
  + checksums, all verified by downloading and `sha256sum -c`, Linux
  binary runs and reports the right version.
- **Post-rewrite sanity on preview.16**: after squashing post-release
  commits, the release page, tag target, checksums, and binary were
  re-verified (the squash deliberately avoided the tag target commit).
- `prepare_release.py --skip-tests` idempotent against a released tree
  (zero diff) before preview.17 was cut with it.

## Documentation audit: backend claims verified; preview.13 released (2026-09-20)

Full audit of the documentation set against the implementation; every
stale claim was verified empirically (probes compiled through
rust/c/asm/js) and corrected:

- **Claims fixed across 13 maintained docs**: the C backend supports
  plain stdin `get` with an optional prompt (QUICK_REFERENCE,
  API_REFERENCE, CHEATSHEET, TROUBLESHOOTING); the JS backend supports
  structs and tuples (JS_BLOCKS, SUPPORT_MATRIX); string interpolation
  works on all four targets (README, CHEATSHEET); a literal zero loop
  `step` is a compile-time error while a runtime zero step terminates
  (SPEC, SUPPORT_MATRIX, agreeing with GRAMMAR); `..=` inclusive range
  loops added to the grammar's range production; retired `+=`/`-=`
  removed from the SPEC operator table; stale preview.2/.7/.12 status
  stamps refreshed.
- **Real codegen bug found by the audit**: a prompt-less `get` on the C
  target emitted `__poly_get_line()` — zero args to a one-arg helper —
  so the generated C failed to compile. Fixed to pass an explicit empty
  string literal; regression test added.
- **`doc_claim_guards.rs`** pins every corrected per-target claim
  end-to-end across all four backends (input, structs, tuples, enums,
  closures, vectors, file I/O, loops). It and `capability_parity.rs`
  now share one expectation matrix (`tests/common/mod.rs`), so the two
  suites cannot disagree about what "supported on target X" means.
- **Index completeness**: POLY_TROUBLESHOOTING_GUIDE added to the
  maintained table; the Target Contract gained `--target js`, `#js`
  blocks, `extern js fn`, and the redirect-rejection scope; historical
  banners updated from preview.1 to preview.12; the stale v1.5
  `compiler/grammar/poly.bnf` draft marked historical pointing at
  POLY_GRAMMAR.md.
- **Release**: cut `2.0.0-preview.13` via `prepare_release.py` after the
  manual edits (CHANGELOG section, README What's New, doc baselines);
  verified 0 test failures, clippy `-D warnings` clean, tetris
  regeneration byte-identical. Tag pushed; CI run `35526701552` fully
  green (all jobs, 7m43s). GitHub release published as a prerelease with
  notes mirroring POLY_V2_PREVIEW_RELEASE_NOTES.md and a Linux binary
  asset attached (matching the older v-prefixed releases).
- **Release workflow widened and test-verified**: `release.yml` now
  triggers on both tag spellings (`v*` and unprefixed `2.*`) — the tag
  history uses both, and the version guard's `${GITHUB_REF_NAME#v}` strip
  is a no-op for unprefixed tags. Proven end-to-end with a throwaway
  `2.0.0-test-publish` tag: the workflow fired, the build succeeded, and
  the version guard correctly rejected the mismatch
  ("binary reports 'poly 2.0.0-preview.13'") without creating a release.
  Test tag and run deleted afterwards.
- **Tag naming standardized**: unprefixed version tags are the convention,
  documented in POLY_VERSION_FILES_MAP.md alongside the full publish
  flow (manual doc edits → prepare_release.py → tag → push → replace
  generated notes, add sha256sums.txt).
- The preview.13 release now ships a `sha256sums.txt` asset covering the
  binary, round-trip verified with `sha256sum -c` on a downloaded copy.
- **Release publishing fully automated**: `release.yml` now renames the
  binary to `poly-linux-amd64-<version>`, generates `sha256sums.txt`,
  and uses the committed POLY_V2_PREVIEW_RELEASE_NOTES.md as the release
  body (action inputs checked against softprops/action-gh-release v2 —
  no such input as `generate_release_notes_if_empty`). Verified
  end-to-end by re-running the workflow on a re-pushed preview.13 tag:
  run `35530633420` green, assets and checksum correct, notes body from
  the repo doc. The release-notes doc's stale preview.4-era evidence
  numbers (573 blocks / 52 files / 22 examples) were refreshed.
- **tetris.hs is runtime state, not junk**: the file (a saved high score)
  is written by `tetris.poly` at runtime; added to `.gitignore` instead
  of committing or deleting it.

## CI-green closure: wasm artifact, u64 lowering, tetris parity (2026-09-20)

Follow-up round verifying every prior suggested followup was carried out;
three shipped regressions were caught by CI and fixed:

- **Playground wasm**: the committed artifact predated the wrap-semantics
  codegen and the smoke test pinned raw operator tokens (`%`, `<<`, `>>`)
  that now lower to `wrapping_rem`/`wrapping_shl`/`wrapping_shr`. Rebuilt
  the artifact and updated the assertions (`ci.yml` wasm job green).
- **u64 lowering** (found by the CI Tetris job): big integer literals
  always suffixed `_i64` even in `u64` context (`return 15623448110` in a
  `u64`-returning fn → E0308); assignments to `u64` bindings flowed
  through the signed i64-coercion path; and the generator-wide 64-bit set
  leaked across scopes (a local `var g i32` inherited 64-bit-ness from a
  global `var g u64`, corrupting `render_frame`). Big literals now take
  `_u64` inside u64 contexts, u64 arithmetic lowers to wrapping ops with
  logical shifts (`is_u64_expr` / `gen_u64_operand`), and the scoped
  declaration wins over the width sets. Verified against an independent
  Python xorshift model — values match exactly.
- Tetris regenerates, builds, and passes its self-test; regenerated
  `rust_output` committed.
- Final state: 505/505 tests, differential + stress + fuzz (60 fresh
  seeds) all byte-identical, fmt/clippy/docs lints clean, **CI fully
  green across all 8 jobs** (run `35487380379`).
- Known-open: fuzzer generation covers only integer/call-DAG programs —
  string/vector/struct value generation is future work.

## Overflow semantics defined on all four targets; fuzzer catches a C mod bug (2026-09-20)

- **Language decision implemented**: default-width (`i32`) arithmetic is
  two's-complement wrap on every target (`100000 * 100000` → `1410065408`
  on rust/c/js/asm), division/modulo by `-1` is guarded in both widths
  (`INT_MIN / -1` = `INT_MIN`, mod = `0`; asm previously SIGFPE'd), and
  declared-`i64` arithmetic stays exact on rust/C/asm (JS exact to 2^53).
  Rust wraps via `wrapping_*` only when both operands are provably int in
  the emitted Rust — inference-agnostic sites (loop variables, pattern
  bindings, untyped closures) keep plain operators, fixing four example
  programs that stopped compiling when wrapping was applied blindly.
- **The extended fuzzer immediately paid off again**: seeds reaching
  guarded `mod` with negative dividends exposed that the C backend's
  INT_MIN guard hardcoded `/` in its non-trap branch — every guarded mod
  executed a division (`(0-7) mod 2` printed `-3`). Operator now
  interpolated; 40 fresh seeds × 4 targets all agree.
- **Three more parity bugs fixed en route** (found by differential/stress
  suites after the semantics change): asm 32-bit shifts used the 64-bit
  register name (`sall %cl, %rax` — would not assemble), the JS masking
  initially wrapped comparisons so booleans printed as 0/1, and asm never
  recorded declared-`i64` variables so `tests/stress_loops.poly` truncated
  to 32 bits.
- The fuzzer now runs **nightly in CI** (`differential.yml` fuzz job,
  day-derived rotating seed, divergence artifacts uploaded on failure).
- 505 workspace tests pass; differential + stress suites byte-identical;
  snapshots regenerated and reviewed; changelog ordering repaired
  (stranded `[2.0.0-preview.3]` block restored to its chronological slot).

## Round-2 audit: fuzz-driven differential testing; 3 more backend bugs fixed (2026-09-19)

- **`scripts/fuzz_backends.py` added** — generates random Poly programs
  (arithmetic fn DAGs with nested calls, same-fn calls in one expression,
  if/else mutation statements over a fixed input lattice) and requires all
  four targets to agree. Deliberately bounds `*`/`/`/`mod`/`shift left`
  operands so overflow (target-defined semantics, see finding 14) does not
  pollute the parity signal.
- **The fuzzer earned its keep immediately** (plus manual probes):
  - Rust target rejected `x := x + 1` on a value parameter (E0384) while
    C/JS/asm rebind locals unconditionally — the IR→Rust codegen now marks
    assigned parameters `mut` (finding 11).
  - asm stored every call result in one name-keyed slot per callee, so
    `f(1) + f(2)` evaluated as `f(2) + f(2)` and `fib(20)` printed 0 —
    call results now take a fresh temp slot (finding 12).
  - asm emitted `movq $2147483648` for `0 - 2147483648`, which GNU `as`
    rejects; large constants now take `movabsq`/push-pop paths (finding 13).
- **Known-open, documented in `AUDIT_ROUND2_REPORT.md`**: integer overflow
  semantics are target-defined (rust debug denies, c wraps, js uses
  doubles, asm is 64-bit) — needs a language decision; the fuzzer bounds
  operands meanwhile. Also noted: a check-to-emit gap where the optimizer
  constant-folds an expression the checker accepted (seed 88).
- 504 tests pass; 100 fuzz seeds × 4 targets agree; all curated
  differential suites still byte-identical.

## Cross-target audit: 12 findings fixed; WhileLoop IR node; runtime-step support (2026-09-19)

- **Deep audit of the whole pipeline** (lexer → parser → checker → IR → all
  four backends) found 12 real defects, every one confirmed by running
  generated code, not just reading it. Full detail with repros in
  `AUDIT_REPORT.md`. The criticals: asm descending literal steps were an
  **infinite loop** (the `if let Some(IntLiteral)` step match never matches a
  negation, so induction fell back to +1 while the comparison flipped), js
  descending steps did **zero iterations** (comparison never flipped, update
  double-negated), and the c backend printed **garbage for f64 variables**
  (`printf("%d\n", f)` — the float classifier only knew float *literals*).
- **Checker hardening**: value-`return` in a function without a declared
  return type now errors at the Poly level (the repo's own
  `asm_target_tests.poly` triggered it, surfacing as a raw rustc E0308);
  mixed integer/float arithmetic is rejected with cast guidance — previously
  rust rejected at rustc, c printed garbage, js silently truncated. Snapshots
  regenerated.
- **Parser**: `extract_range` unwraps the `Sub(x, Neg(Range(..)))` shell so
  negative-literal range starts (`loop i TOTAL - -4..TOTAL - 1`) parse as
  range loops instead of infinite loops with a misleading `unknown variable`
  error.
- **Runtime-sign dispatch for variable steps**: `loop i a..b step s` with a
  non-literal step now picks its comparison direction from the step's runtime
  sign on every backend — c/js via a ternary condition over a step slot, rust
  via `once().flat_map()` re-entering the matching direction's sequence, asm
  via a fresh step slot with per-sign check labels (name-keyed slots would
  have collided in nested loops). Literal steps keep their compile-time fast
  paths; a zero step yields zero iterations everywhere. Verified across 5
  scenarios × 4 targets, including `-(s)` (a negated *variable* is not a
  literal — its sign is runtime) and nested loops stepping the same variable
  by different expressions.
- **While-as-if encoding retired**: `while` used to parse as an
  `IfExpression` with `else_block: None` and every backend decoded a loop
  from that shape — the checker bumped `loop_depth` on if-without-else so
  `break`/`continue` worked, making the invariant "fragile but consistent".
  `while` now has a dedicated AST and IR node end to end; an if-without-else
  generates a plain if on the IR pipeline and `break` inside one is a proper
  checker error. Both optimizer passes recurse into the new node; snapshots
  unchanged after the statement-position indentation fix.
- **Verification**: 503 tests pass (up from 425 at audit start, +78 across
  three rounds of regression tests); all five pre-existing differential
  suites byte-identical across rust/c/js/asm before and after the IR
  refactor; the new `diff_whiles.poly` suite covers while/break/continue,
  nested whiles, `while true` under constant folding, and runtime steps.
- **Process note**: the first two pushes failed CI on `cargo fmt --check`
  only — every test job passed. Hand-written multi-line format! strings
  don't survive rustfmt; run `cargo fmt --all` before committing.

## Bool rendering normalized; asm concat bugs; arena-exhaustion contract (2026-09-18)

- **Bool output normalized to true/false on all four targets** (was
  rust/js "true" vs c/asm "1"): C gained `poly_bool_str` + bool-variable
  and bool-return-function tracking for put/to_string/concat positions;
  asm gained `_print_bool`/`_bool_str`/`_bool_to_string` with the same
  classification. Byte-identical outputs verified across rust/c/js/asm,
  including negatives and chains. Snapshots regenerated per the
  documented workflow (bools_c/asm, strings_asm, asm fixture).
- **Three latent asm bugs found by probing while wiring bools**:
  (1) `put "v=" + 42` failed to *link* — `_print_int_nobuf` was
  referenced but never emitted (and its length counter kept `_print_int`'s
  newline byte, printing a trailing NUL once emitted); (2) put-streaming
  chains printed to_string results and bools as raw integers/addresses
  (`x=4210736`) because leaves were not classified — now dispatched by
  kind; (3) `_bool_to_string` stored the loop index instead of a NUL
  terminator. Also moved the arena exhaustion diagnostics to stderr
  (matching C's fputs(stderr)) and fixed the string arena's 36-byte
  over-read + exit-1 (now derived length, exit 42 like the vector arena).
- **`tests/stress_arena_exhaust.poly`** pins the exhaustion contract:
  success on rust/c/js, and on asm a stderr diagnostic + exit 42 via the
  new `# EXPECTED-FAIL asm: exit=…, stderr=…` directives in
  `check_backends.py` (per-target expected failures; EXPECTED still
  applies to the rest). Nightly workflow already runs `--stress`.
- **`diff_string_edges.poly` grew to 15 lines**: value-position
  `var text := n.to_string()` (the earlier is_string_valued fix), mixed
  put-streaming chains, and the bool matrix (variable, comparison, `not`,
  chain operand, to_string).

## Audit of prior followups; nightly stress suite; capability-parity test (2026-09-18)

- **Followup audit** found one genuine gap the earlier sessions had missed:
  the asm backend's `is_string_valued` rejected *every* method call, so
  `var s := n.to_string()` — value position in an inferred declaration —
  misclassified `s` as an integer (differential coverage only exercised
  `to_string` inside `put` and concat chains, so tests stayed green). Fixed;
  verified end-to-end on asm (compiles, runs, prints `1`).
- **Nightly stress suite**: `check_backends.py --stress` discovers
  `tests/stress_*.poly`; two programs. `stress_strings.poly` calibrates the
  asm arena (~700 KB of bump allocations across two 600-iteration builds,
  comfortably inside 1 MiB but well past the every-push suite);
  `stress_loops.poly` drives i64 accumulation past the i32 boundary.
  Writing them caught my own header-arithmetic errors (Σ1..100000 is
  5,000,050,000, not 50,000,050,000) — the backends agreed with each other
  and with the corrected math. Wired into the nightly differential workflow.
- **Capability-parity test**
  (`poly-transpiler/tests/capability_parity.rs`): pins the per-backend
  method-call acceptance matrix derived by probing all four targets —
  including the discoveries that `.to_string()` works on int literals in
  `put` position on asm, that JS supports vector `.len()` but not `.push()`,
  and that `true.to_string()` renders `true` on rust/js but `1` on c/asm
  (documented divergence; value-level pinning left to a follow-up since the
  differential harness is compile-level).

## String concat across all four targets; asm bump allocator; local CI sweep (2026-09-18)

- **asm target gained value-position string concatenation**: a 1 MiB
  `_str_arena` bump allocator (`_str_alloc`, 16-byte aligned, aborts with a
  diagnostic on exhaustion), `_strlen`, and `_poly_concat` runtime helpers.
  Chains materialize left-associatively; inferred string variables are
  recorded at declaration time so `put u` takes the strlen-writer path (a
  pointer printed through `_print_int` was the failure mode before).
  Two bugs caught by my own tests before commit: a `movb` with a register
  as displacement (invalid for as), and `%rax` (len_b) clobbered by the
  `_str_alloc` return before the copy loop — saved in `%r15` instead.
- **C target gained `.len()` on strings** (`((int32_t)strlen(...))`), and
  the asm target too (its `_strlen` helper already existed for concat).
  Found via the new diff test: `printf_parts` classified compound leaves
  (`.len()`, parenthesized concat) as `%s` by default — an int passed to
  `%s` segfaults printf. The default is now `%d`; `%s` requires
  `is_string_valued` (which now also unwraps parens).
- **`tests/diff_strings.poly`**: fourth differential program; all four
  targets agree on value-position + put-position concat chains (the asm
  backend's silent-0 regression from the last session would now be caught
  by CI instead of a manual probe). The suite's common subset grew: strings
  work everywhere.
- **asm method-call error message** updated (vector push/pop/len + string
  len are the supported set).
- **Local CI-equivalent sweep, all green**: cargo fmt --check, clippy
  `-D warnings` (fixed 6 new warnings), workspace tests single-threaded
  (CI's mode), markdown/generated-path/doc-example audits, backend
  differential suite, tetris `--emit-rust` parity + regenerated tracked
  `Cargo.toml` (picks up `[profile.release]`; Cargo.lock refreshed via
  generate-lockfile, only transitive `cc` drift), tetris release build +
  self-test, playground wasm rebuild + smoke test (11 cases).

## C backend strings; asm concat safety; wasm audit (2026-09-18)

- **C backend gained value-position string support** (`poly-c-codegen`):
  - String concatenation (`var t := s + "cd"`) now lowers to an emitted
    `poly_concat` runtime helper (exact-size `malloc` + `memcpy`); it used
    to be a hard error telling users to write a `#c` helper by hand. `put`
    still flattens to printf pieces — no allocation on the print path.
  - `n.to_string()` / `f.to_string()` lower to typed `poly_int_to_string`
    / `poly_float_to_string` helpers. First design took a `void*` and
    printed the pointer; the shipped helpers take scalars by copy.
  - Type inference extended: concat chains containing `to_string()` and
    their result variables classify as `const char *` / string-valued, so
    `var chain := "a" + n.to_string() + "b"` declares a pointer and `put
    chain` prints `%s` (both used to print pointer bytes via `%d`).
  - Helper definitions are inserted once, after the include block, so
    they double as prototypes; request flags use `Cell` because
    `expr(&self)` runs deep inside rendering.
- **asm backend: value-position concat is now a compile-time error**
  instead of silently storing 0 (which segfaulted when the variable was
  later printed as a string pointer). Put-position streaming concat is
  unchanged and still allocation-free. The guard uses the literals-only
  `is_string_expr` on purpose — `is_string_typed_expr` recurses through
  the same arm and would not terminate.
- **wasm/playground audit**: the playground pipeline never runs the IR
  optimizer (it goes parse → check → unoptimized IR codegen), so the
  optimizer fixes can't regress it; the codegen it does share is covered
  by the workspace tests and tetris `--emit-rust` parity (re-verified).
  `cargo check -p poly-wasm` clean.
- **Differential suite stays scalar-only** (asm has no Vec/string
  variables); C-only string coverage lives in the new c-codegen tests.
- Verification: full workspace suite green, all four audit scripts pass,
  tetris parity OK, examples run.

## Correctness audit: optimizer, checker, generator, codegen speed (2026-09-18)

- **Optimizer bug fixes** (`poly-intermediate-representation/src/optimizer.rs`):
  - Shift folding no longer panics on over-wide shifts (`1 << 64`, shift
    counts outside the operand width now leave the expression for the
    target, which raises a proper diagnostic).
  - Division/modulo by a nonzero-foldable-zero constant is no longer
    folded to `0`; it stays symbolic so the backend's runtime check fires.
  - `as i64` folding no longer assumes `bool` operands are i64-shaped.
  - The function inliner's `substitute` now rewrites parameter references
    recursively through *all* expression kinds (previously only top-level
    arithmetic — an inlined `return xs[0]` left the parameter unresolved,
    emitting invalid Rust), and refuses to inline when a free identifier
    that is neither a parameter nor a global would remain.
  - Identity folds (`x*1`, `x+0`, `x-x`, `x|0`, ...) are guarded by type
    checks so they can no longer misfold on unexpected operand types.
  - Regression tests added for the shift-overflow and inliner cases.
- **Checker fix** (`poly-transpiler/src/checker.rs`): module declarations
  were collected twice — once through the flattened module and once in the
  main statement list — producing bogus `duplicate function declaration`
  errors for any program using `module`. Deduped by AST node identity.
- **Generator hardening** (`generator.rs`): `fn`/`struct`/`enum`/`extern`
  declarations nested inside a function body (which the parser accepts)
  no longer hit `unreachable!()`; they lower to no-ops with a comment
  instead of crashing the compiler.
- **Generated-code speed**:
  - The C backend now compiles with `-O2` (was the compiler default `-O0`).
  - String concatenation: nested `a + b + c` string chains flatten into a
    single `format!` call, and the string-builder pattern `s := s + x`
    (typical in append loops) lowers to in-place `push_str` instead of
    allocating a fresh `String` per iteration. Measured ~430× on a
    100k-iteration append loop vs the old per-iteration `format!`.
  - Two codegen tests updated to assert the new `push_str` lowering.
- **Docs**: `char`/`string` type-mapping contradictions resolved across the
  spec and README (actual mappings: `char`→`char` 4-byte, `string`→`String`);
  grammar's `break [expression]` corrected to value-less `break` (the
  parser discards any value); `--project`/`--ir` CLI rows completed;
  `xor`-on-bool claim fixed (integer-only, matching the checker).
- **Examples/tests**: 27/27 example programs compile and run. Heavily
  under-commented examples rewritten with purpose-and-technique headers
  (closures, match_demo, pattern_matching, structs_enums, interactive_menu,
  prime_numbers, higher_order_functions, file_processing, if_else_chains,
  sorting_algorithms, state_machine, async_await, testing_and_interpolation,
  benches/asm_benchmark, tests/c_target_tests). Two latent example bugs
  fixed along the way: a corrupted string literal in `state_machine.poly`
  (`"Menunicode "` → `"Menu"`) and a duplicated `find_min_index` definition
  in `sorting_algorithms.poly`.
- Verification: 472 compiler tests pass (up from 466), doc audit 577
  blocks / 0 unmarked failures, markdown check 53 files, backend
  differential sweep green, generated-path check green.

## `dep` declarations; preview.6 released (2026-09-17)

- **`dep name = "version"` shipped** (`823b5db`): program-scope declarations
  for external crates. Flow: lexer keyword → `DependencyDeclaration` AST →
  checker passthrough → IR `dependencies` → `--project` emits them into
  `Cargo.toml`; `--check`/default Rust build verify through a temporary
  Cargo project so external crates resolve standalone. C/asm/JS ignore them.
  Tetris declares `minifb`/`alsa` in source — `tetris.poly --check` passes
  for the first time, and the manual dep-restoration hacks in CI,
  `prepare_release.py`, and the README are gone.
- **Release `v2.0.0-preview.6`** cut via the documented procedure
  (`prepare_release.py` did the bump/regen/verify; docs hand-edited first).
  Release run green with the version guard passing and `prerelease: true`
  applied automatically; CI green at run 35177038925.
- Two CI-caught fixes during the release: (1) the release guard needed
  `chmod +x` on the downloaded binary (`download-artifact` drops the
  executable bit); (2) the dep e2e test's temp Cargo project needed a truly
  unique name (pid+nanos) — a label-derived name collided with a lingering
  prior run and `create_dir_all` failed on Windows; also the test now uses
  pure-Rust crates (`rand`/`libc`) since `alsa-sys` needs system headers
  plain runners lack. Each was reproduced locally after CI flagged it.
- Verification: 456 tests (4 new), fmt/clippy clean, doc audit 575 blocks /
  0 unmarked failures, release run 35176293795 green.

## Release ownership fixed; clean-checkout review done (2026-09-17)

- **`ci.yml` no longer publishes releases.** Its `release` job duplicated
  `release.yml`'s `create-release` on tag pushes — two jobs uploading assets
  to the same release raced, making the published result order-dependent.
  `release.yml` now solely owns publishing; a comment marks the boundary.
- **Tag↔version guard in `release.yml`:** before creating a release, the
  freshly built binary's `--version` output must equal the tag name minus
  `v`, otherwise the job fails. Guards against tags cut from unbumped
  trees. Validated: YAML parses, `act -l` sees only the intended jobs, and
  the grep matched `poly 2.0.0-preview.5` locally.
- **Clean-checkout review of `v2.0.0-preview.5`** (tag commit `739d79c`,
  fresh clone in /tmp, since deleted): release build from scratch reports
  `poly 2.0.0-preview.5`; workspace tests 452/0; markdown 52 files; doc
  audit 573 blocks / 0 unmarked failures; tetris `src/main.rs` reproduces
  byte-for-byte from `--emit-rust`; tetris release build + `--test`
  self-test passed. Checklist's clean-checkout item now ticked with this
  evidence. (Known pre-existing gap, unchanged: `poly --check` cannot
  validate tetris.poly standalone because external `minifb`/`alsa` crates
  are only resolvable inside the generated Cargo project.)

## Auto-prerelease verified with a real tag; release flow documented (2026-09-17)

- **Caught my own mistake:** the previous session added the `prerelease:`
  expression to `ci.yml`'s release job, but the workflow that actually
  publishes tags is `release.yml`'s `create-release` job — which had no
  prerelease input at all (the true reason preview.5 published as a full
  release). Fixed in `release.yml` (`71cd23a`); both workflows now carry the
  expression. Note: on tag pushes both `release.yml` and `ci.yml`'s `release`
  job run and touch the same release (pre-existing duplication).
- **Verified end to end with a throwaway tag** `v2.0.0-preview.6-test`:
  release.yml published the `poly` asset with `prerelease: true`
  automatically; tag and release then deleted (releases list back to
  preview.4/.5, both prereleases).
- **Release procedure documented** in `POLY_PREVIEW_RELEASE_CHECKLIST.md`
  (Release Procedure section): hand-edit the version-describing docs, run
  `scripts/prepare_release.py`, commit/tag/push, confirm the release.
- **`prepare_release.py` extended:** tetris dependency pins are checked
  against the pins the tetris README documents (`TETRIS_README_DEPS` in the
  script is the single place to update), and a version-consistency check
  hard-fails when `POLY_DOCUMENTATION_INDEX.md` / the release-notes intro
  still state the old version (those must be hand-edited first). Verified:
  passes at the current version (idempotent, zero tree changes), fails with
  actionable output on a stale version.

## Release automation; preview.4 deprecation notice (2026-09-17)

- **`release.yml` now auto-marks preview tags as prereleases**:
  `prerelease: ${{ contains(github.ref_name, 'preview') }}`. Stable tags
  (no "preview" segment) publish as full releases. Preview.5 had to be
  flipped to prerelease manually after the auto-created release defaulted
  to full — this prevents that recurring.
- **preview.4 release page deprecated**: marked prerelease and prepended a
  supersession notice pointing at preview.5 (no source delta between them).
- **`scripts/prepare_release.py`** encodes the manual release-prep flow:
  workspace version bump + `cargo update -w --offline`, tetris project
  regeneration with dep restore, **online** lockfile refresh (offline
  resolution downgrades transitive deps — see 2026-09-17 preview.5 entry),
  `--emit-rust` drift guard, then the full verification battery
  (tests/fmt/clippy/markdown/doc-audit; `--skip-tests` available). It never
  commits, tags, or pushes. Verified idempotent: a run at the current
  version produces zero repo changes.

## Hygiene, badge, and v2.0.0-preview.5 re-cut (2026-09-17)

- **Repo hygiene:** removed the stray root `rust_output/` probe directories
  left by earlier debugging sessions (untracked, already gitignored).
- **README CI badge** added, tracking the `v2.0-dev` branch workflow.
- **Tagged `v2.0.0-preview.5`** (`739d79c`): a re-cut of preview.4 with no
  source changes, made from a commit whose own CI run is fully green (run
  35169863066 — the entire point of the re-cut, since the preview.4 tag
  predated the tetris CI job and the CI fixes). Release workflow succeeded
  and the `poly` asset is published; release marked prerelease to match
  preview.3/preview.4.
- Tetris generated project: version bump + `Cargo.lock` regenerated **with
  network** (`cargo generate-lockfile --offline` downgraded transitive deps
  vs. the original resolution — regenerate online when refreshing it).
  `src/main.rs` remains byte-identical to `--emit-rust` output.
- Release verification: 452 tests green, fmt/clippy clean, markdown 52
  files, doc audit 573 blocks / 0 failures.

## CI green on v2.0-dev; act dry-run; checklist evidence recorded (2026-09-17)

- **Every v2.0-dev CI run had been failing** since CI started triggering on
  the branch: first lint's `cargo fmt --check` (the range-loop parser fix
  landed unformatted), then the tetris job's regenerate step — `--project`
  refuses to touch an existing directory, and a fresh checkout contains the
  tracked generated files, so `rm -f src/main.rs` was never enough.
  Fix (`b7658f0`): `rm -rf rust_output/tetris` and restore the minifb/alsa
  deps with `sed` inside CI.
- **First green v2.0-dev run: 35168429374** — Test matrix (ubuntu/macos/
  windows), lint (full doc audit), dependency audit, **Tetris build +
  self-test (1m8s)**, and WASM artifact all pass. Evidence recorded in
  `POLY_PREVIEW_RELEASE_CHECKLIST.md`; the cross-platform matrix item is now
  ticked. The tagged `v2.0.0-preview.4` release build itself succeeded
  (run 35166914152) before/without these CI fixes.
- **`act` installed** (`go install github.com/nektos/act@latest`) and the
  workflow validated via `act -l` + full `act -n push` dry-run with
  `-P ubuntu-latest=catthehacker/ubuntu:act-latest`: every job expands, the
  tetris job succeeds, no real errors (log matches on "error" are the step
  named "Work around spurious network errors in curl 8.0"). Dry-run is
  expansion-only for run/shell steps; hosted CI remains the authority.

## v2.0.0-preview.7 released (2026-09-17)

- Cut via the documented procedure: hand-edited CHANGELOG, doc index,
  release notes, and README first, then `prepare_release.py 2.0.0-preview.7`
  did the workspace bump, tetris regeneration (deps now come from source;
  dep-pin check passed), `--emit-rust` drift guard, and the full
  verification battery.
- Release workflow succeeded; **prerelease=true automatically** and the
  version guard passed (the chmod fix from preview.6 holds). Tagged CI run
  `35206454738` fully green: 3 OS test jobs, lint, audit, tetris, wasm.
- Two CI iterations were needed first: the new asm e2e test needed Linux
  gating (`as`/`ld` cannot consume Linux ELF output on Windows), and the
  README dep example needed pure-Rust crates (audit runs `--check`; alsa-sys
  needs system headers CI lacks).
- Commits: `f8ffd25` (asm fix) → `3833d0f`, `662cb56`, `f4e4fc2` (test/docs
  CI fixes) → `fcd16ab` (release prep); tag `v2.0.0-preview.7`.

## Backend audit; asm struct/enum ABI fix (2026-09-17)

- **Audit outcome:** C/asm/JS correctly *reject* most unsupported constructs
  (`trait`/`impl`/`module`/`use`/`type` aliases, file redirects, function-local
  declarations) with explicit errors. The only silent ignore beyond `dep` was
  already fixed. But the audit exposed a real bug: **program-scope structs and
  enums were unusable on the asm target**.
- **Root cause:** `self.structs`/`self.enums` registered in `emit_statement`,
  reached only during `_start` emission — after every function is emitted.
  Top-level executable statements are banned, so registration could never
  precede use. `tests/asm_target_tests.poly` exercises exactly this; its
  snapshot had recorded the *error* output as expected behavior.
- **Fix (pass-0 pre-registration):** layouts, enum tags, and struct-returning
  signatures are collected from program scope before any codegen.
- **Struct ABI made coherent:** struct args pass the struct's lowest-slot
  address; callees mark byref params and field access dereferences with the
  `total-8-offset` delta (bridging descending slot layout to ascending
  address offsets); struct-returning functions copy every field through
  caller-allocated space addressed by %rdi; inferred declarations from struct
  literals or call results get struct-sized slots and field-by-field copies.
  Before: params/returns silently passed one garbage qword.
- **Evidence:** `asm_backend_resolves_program_scope_structs_and_enums` e2e
  test builds and runs a struct/enum program through `as`/`ld` (expected
  output asserted); `asm_target_tests.poly` now emits working assembly and
  the snapshot was regenerated; support matrix asm columns updated to
  "Yes/Limited" with verified caveats; README gained an External
  Dependencies section (audited doc count 576 blocks).
- Verification: 458 tests green, fmt/clippy clean, doc audit 576 blocks /
  0 failures. Commit `f8ffd25`.

## Differential backend sweep; five backend bugs; preview.10 (2026-09-17)

- **Method: run the same program through all four targets and diff the
  outputs.** The sweep program covered arithmetic (precedence, negatives),
  bools, while/range loops, strings, else-if chains, match expressions, and
  a struct program (literals, field access, params, returns, nested calls).
  Five real defects surfaced, all fixed:
  1. C and JS **rejected match expressions in value position** (Rust/asm
     accepted them) — the construct tetris's `gravity_ms` uses. C lowers to a
     ternary chain (abort fallback mirrors rustc's E0004 panic), JS to an
     IIFE `switch` (throws on unmatched). Pattern support mirrors each
     backend's statement form; guards/block arms rejected with guidance
     (`9e855b1`).
  2. asm **printed every negative integer as `-1`**: `_print_int` negated
     the *syscall return value* instead of the number after the minus-sign
     write. Absolute value is now taken before the syscall and stashed in
     the reserved local slot across it (`9e855b1`).
  3. asm **nested arithmetic corrupted** (`2 + 3 * 4 - 6 / 3` → `0`): every
     expression kind stored results in one shared named slot (`__binop`,
     `__unary`, …), so nested trees clobbered each other. New
     `StackFrame::allocate_temp()` gives each temporary a fresh slot
     (`9e855b1`).
  4. asm **segfaulted on `sum(make(10, 5))`**: struct-argument detection
     missed struct-returning calls, passing the first field's VALUE where
     the callee expects the struct's ADDRESS. Call results now join the
     by-reference convention (`039a128`).
  5. C **declared struct-returning call results as `int32_t`**
     (`var q := make(3, 4)` failed to compile). `inferred_type` now
     consults a pre-collected fn-return-type table (incl. struct/impl
     methods) (`039a128`).
- **The suite is now a permanent guard:** `tests/diff_*.poly` carry
  `EXPECTED:` headers; `scripts/check_backends.py` runs each program
  through rust/c/js/asm (asm Linux-gated) and fails on divergence. It runs
  in every push/PR CI (step of the Linux tetris job) and nightly via
  `.github/workflows/differential.yml` (scheduled workflows register only
  from the default branch, so the nightly activates on merge to master;
  workflow_dispatch works now). Verified live in CI: 8/8 program×target
  combos `ok`.
- **Docs:** support matrix gained a "match expressions (value position)"
  row; spec documents cross-target match-expression semantics; asm
  snapshots regenerated; e2e tests added for each fix (match-expr C/JS,
  asm negatives, asm struct-call args, C struct inference).
- **Tetris parity audit vs `~/Projects/tetris/js/tetris.js`:** gravity
  table (all 30 NES frame values), NES scoring (40/100/300/800 × level+1,
  +2/cell hard drop), 7-bag randomizer, hold, wall kicks, soft-drop floor
  (`max(20, base/12)`), DAS 170/35ms, and all key bindings verified equal.
  No changes needed — the port is faithful.
- **v2.0.0-preview.10 released** via the documented procedure; tag CI and
  Release runs fully green, prerelease flag set, `poly` asset attached.
- Verification: 466 workspace tests, fmt/clippy clean, doc audit 577/0,
  generated-path lint green. Commits `9e855b1` → `039a128` → `4597f3c` →
  `5508fd5` (release), tag `v2.0.0-preview.10`.

## Followups: dep-awareness, doc sync, checklist closure (2026-09-17)

- **Non-Rust targets now warn on `dep` declarations** instead of silently
  dropping them. `select_target` retains `dep` statements for every target
  and all four backends emit nothing for them, so `poly --check --target
  js/c/asm` (and the default build / `--project` generators for those
  targets) prints: `Warning: ignoring N `dep` declaration(s): the <lang>
  target has no dependency support; `dep` only applies to the Rust target`.
  Implemented via a `warn_dependencies_ignored` helper in the CLI (the
  checker is target-agnostic; the CLI owns target knowledge) reusing
  `source_dependencies`. E2E test `dep_declarations_warn_on_non_rust_targets`
  covers all three targets plus the rust-target no-warning assertion.
- **`POLY_V2_SUPPORT_MATRIX.md` gained an External dependencies row**
  (Rust: `dep name = "version"` with Cargo-backed checking; C/asm/JS:
  rejected with a warning). `POLY_BEST_PRACTICES.md` left alone: it is an
  explicitly-marked historical v1 guide.
- **Checklist commit-separation item closed** with evidence: the series is
  type-prefixed and release metadata is isolated in `chore(release):`
  commits; further splitting would require rewriting pushed history.
- Verification: 457 workspace tests green (one new), fmt/clippy clean,
  markdown 52 files, doc audit 575 blocks / 0 unmarked failures.

## CI tetris job; v2.0.0-preview.4 tagged (2026-09-17)

- **New CI `tetris` job (Linux):** installs `libasound2-dev`, builds the
  release compiler, regenerates `rust_output/tetris` from `tetris.poly`,
  guards the tracked `src/main.rs` against regeneration drift with an
  `--emit-rust` diff (`--emit-rust` output has one trailing newline more
  than the `--project` file; the CI diff drops the last line), then builds
  and runs the headless `--test` self-test. Depends on the `test` job.
- **`act` not installed locally** (docker is); the lint-job steps (fmt,
  clippy, markdown, full doc audit) were verified locally instead. Note:
  `cargo fmt` caught the committed range-loop fix landing unformatted —
  reflowed in `c0286ad`.
- **Tagged `v2.0.0-preview.4`** (commit `6d17aa1`): workspace version bump
  (`compiler/Cargo.toml`, lockfile, regenerated tetris project), CHANGELOG
  section dated, release notes gained a preview.4 highlights section, README
  got a "What's New" entry, documentation index baseline bumped. Release
  workflow triggers on the tag and publishes the release binary.
- Release verification: 452 workspace tests green, fmt/clippy clean,
  markdown check 52 files, doc audit 573 blocks / 0 unmarked failures,
  tetris regenerated + self-tested with the release binary.

## Followups: tetris re-verified, cross-backend const test, CI coverage (2026-09-17)

- **Tetris rebuilt with the current compiler** (range-loop parser fixes +
  fn-local const lowering). `poly --project rust_output/tetris tetris.poly`,
  deps restored (`minifb = "0.27"`, `alsa = "0.9"`), release build green,
  `--test` self-test passes, GUI smoke-run OK. Note: the stale `release`
  binary (pre-parser-fix) rejected the regenerated source — always rebuild
  both profiles before verifying.
- **New CLI e2e test** `function_local_consts_work_across_backends`
  (`poly-cli/tests/cli_flag_order_tests.rs`): runs a fn-local-const program
  through JS (Node execution asserts `25`), asserts the Rust lowering
  (`let mut base = 10;`) and the C lowering (`const int32_t base = 10;`),
  then `--check`.
- **`scripts/check_poly_examples.py` gains `--poly-bin` / `$POLY_BIN`** so the
  audit can run against a prebuilt binary (CI builds release once; the script
  no longer silently rebuilds debug there). Missing-binary is now a clear
  error instead of a cargo rebuild.
- **CI `.github/workflows/ci.yml`**: `v2.0-dev` added to push/PR triggers (it
  was silently not running CI); lint job now builds the release CLI and audits
  **all** 52 markdown files (573 blocks, 0 unmarked failures) instead of 10
  curated files.
- Verification: full workspace suite green (452 tests incl. the new one),
  markdown check 52 files, full-repo doc audit 573 blocks / 0 failures.

## Doc-example audit complete; nested-const codegen panic fixed (2026-09-16)

`scripts/check_poly_examples.py` reported 162 unmarked failures. Triaged and
cleared all of them (573 blocks, 0 unmarked failures, 90 runnable examples
pass `--check`).

### Compiler fix: function-local `const` panicked the IR generator

- **Symptom.** `fn f() ... const scale := 3 ... end fn` died with
  `unreachable: constants are collected first` at
  `poly-intermediate-representation/src/generator.rs:241`. Surfaced by the
  first migrated doc example containing a function-local const.
- **Root cause.** `generate` lifts only program-scope `ConstDeclaration`s
  into `IR.constants`; `gen_statement` (used for function bodies, which the
  IR mirrors structurally) treated any remaining const as unreachable.
- **Fix.** `gen_statement` lowers function-local consts to `Statement::VarDecl`
  — a local immutable binding. Verified across all four backends (Rust, C,
  JS, asm). Regression test:
  `function_local_constants_lower_to_local_declarations`.

### Documentation migration (fn main entry point, b881a93 follow-up)

Current v2 documents — executable examples wrapped in `fn main() ... end fn`
and verified with `poly --check`: POLY_API_REFERENCE.md, POLY_CHEATSHEET.md,
POLY_QUICK_REFERENCE.md, POLY_QUICK_REFERENCE_CARD.md,
POLY_TROUBLESHOOTING_GUIDE.md, HOW_TO_USE.md (some snippets marked fragment),
POLY_BEST_PRACTICES.md (anti-pattern examples marked fragment).
POLY_TUTORIAL.md (historical) also migrated, plus its Result/match example.
Historical material (marked per POLY_DOCUMENTATION_INDEX.md policy, which
allows fragments for version-specific examples): THE_POLY_PROGRAMMING_LANGUAGE.md,
POLY_LANGUAGE_SPECIFICATION_EXPANDED.md, POLY_COMPREHENSIVE_GUIDE.md,
POLY_COMPATIBILITY_GUIDE.md, POLY_PERFORMANCE_GUIDE.md, POLY_SECURITY_GUIDE.md,
POLY_TESTING_GUIDE.md, POLY_MIGRATION_GUIDE(_v1.8).md, BLOG_POST_v1.5.0.md,
PROJECT_AUDIT_REPORT.md (historical audit note).

Verification: `check_poly_examples.py` 573 blocks / 0 unmarked failures;
`check_markdown.py` 52 files pass; compiler workspace 451 tests green.

## Range-loop parser fix: expression start bounds (2026-09-16)

Followup to the session below, which had documented the range-loop limitation
as a language constraint; it was really a parser detection limitation and is
now fixed.

- **`loop i BUF..TOTAL - 1` now parses.** The range-loop detector only peeked
  one token after the loop variable; a non-literal start (const, index, call)
  fell into infinite-loop statement parsing and died on `..`. The detector now
  probes with a backtracking expression parse: an expression that consumes a
  range (`..`/`..=`) or stops before one/comma marks a range loop, while a
  body statement starting with the same identifier (`acc := acc + 1`,
  `tick()`) keeps the loop infinite.
- **`loop 0..10` is a real var-less counted loop now.** The old parser
  silently parsed it as an *infinite loop* whose body began with a bare range
  expression — a latent footgun the pre-existing test passed vacuously (it
  only asserted `is_ok`). The counter is now discarded by binding `_`
  (`for 0 in ...` is not valid Rust, so the literal cannot double as the
  variable). Detector requires a literal *followed by* `..`/`..=`, so a body
  starting with a literal stays infinite.
- Tests: 4 added/expanded in `poly-parser`
  (`test_parse_loop_range_requires_explicit_variable` now asserts the
  `LoopRange`/`_` shape, plus `test_parse_loop_range_identifier_start`,
  `test_parse_infinite_loop_body_starting_with_identifier`, and
  `test_parse_loop_range_expression_start`); full workspace suite green.
  Docs (spec/grammar/cheatsheet/quick-reference) rewritten from "use a while
  workaround" to the now-correct grammar. Tetris's nine `while` rewrites are
  restored to natural range loops (`loop r BUF..TOTAL - 1`) and the game
  re-verified (self-test + GUI smoke test).
- **Deeper root cause found later: greedy range consumption in
  `parse_primary`.** The IntLiteral branch attaches `..` to the literal on its
  left, so in `TOTAL - 4..TOTAL - 1` the `4..TOTAL - 1` became the *right
  operand of the subtraction* — `Sub(TOTAL, Range(4..TOTAL-1))` instead of
  `Range(TOTAL-4 .. TOTAL-1)`. This is also why the original detection only
  worked for literal starts. Fixed by re-associating: `parse_loop_range_part`
  and the detection probe use `extract_range`, which lifts a
  literal-started range out of an arithmetic right operand back into a top
  level range. Restricted to literal range starts so ordinary arithmetic is
  never reshaped.

## Nested-while codegen fix; Tetris example; loop/move-semantics docs (2026-09-16)

Session driven by building a full Tetris game (`tetris/`) in Poly targeting
Rust; the game's scale surfaced one real compiler bug and two undocumented
language constraints.

### Compiler bug: nested `while` emitted as a one-shot `if`

- **Symptom.** In the Tetris line-clear routine, a `while` loop nested inside
  an `if` executed exactly once: each surviving row kept only its first cell,
  so clearing one line wiped the whole stack. Reproduced with a minimal probe
  (`while` inside `if` printing 3 instead of 12) and inside a `match` arm.
- **Root cause.** The parser encodes `while` as an if-expression without an
  else block. The top-level statement path in `poly-intermediate-representation`'s
  codegen handled that, but `gen_expr`'s `Expr::If` arm (renders all nested
  contexts: match arms, if/loop bodies) and `gen_statement_str`'s
  `Statement::If` arm always emitted `if`. The C/asm/JS backends' statement
  paths were already correct (they check `else_block.is_none()`).
- **Fix.** Both nested paths now emit `while` when the else block is absent
  (`gen_statement_str` also honors the unused `is_while` IR flag). Two
  regression tests added (`while_nested_inside_if_emits_real_loop`,
  `while_nested_inside_match_arm_emits_real_loop`). Tetris's `clear_lines`
  restored to the natural `while` shape (it had carried a workaround comment
  explaining the miscompilation).
- Verified: full workspace test suite green (hundreds of tests incl. all
  codegen snapshots); game rebuilt, self-test `ALL TESTS PASSED`, GUI
  smoke-tested.

### Language constraints found and documented

- **Range-loop detection needed a literal start** (fixed later this session —
  see the newer entry above). `loop i BUF..TOTAL - 1` (identifier start)
  failed to parse; nine affected loops in Tetris were rewritten as `while`.
- **`spawn` and `step` are reserved words** (process-spawn keyword; loop step
  clause). Renamed Tetris methods to `spawn_piece`/`stepms`; documented.
- **Move semantics corollaries** (used throughout Tetris but not written
  down): `self.method(self.field, ...)` moves `self` before arguments
  evaluate — copy fields to locals first; a read-only query method cannot be
  called repeatedly for its value — stash results in a Copy field (Tetris uses
  `q_hit`/`q_ghost_row`/`q_queue`). Documented in the spec's struct section
  and the cheatsheet.
- Equality comparisons are strictly typed (mixing `i32` literals with `u64`/
  `i64` values errors); ordering comparisons are lenient. Worth documenting
  later if it bites again.
- Vec parameters arrive non-`mut` in generated Rust: copy the param into a
  local `var` and mutate that, then return it.

### Tetris example (tetris/)

- Full game in `tetris/tetris.poly` (~1800 lines): original tetris.js
  rotation set/kicks, 7-bag + one-bag lookahead + 5-piece preview, hold,
  ghost, DAS, NES scoring/gravity, high-score file, ALSA-synthesized
  WebAudio sounds, and the page's neon-CRT visuals (beveled cell sprites
  with the original's exact 45%/5% bevel math, radial plum gradient, grid,
  side panels, controls list, blended CRT scanlines, cell-capture clear
  flash). Platform layer is a hand-written `#rust` block (minifb, alsa).
- Generated via `poly --project` to `tetris/rust_output/tetris/` (Cargo.toml
  needs `minifb = "0.27"` + `alsa = "0.9"` added by hand — the generator does
  not emit dependencies).
- Verified: headless self-test (`--test`) covers collisions, bag integrity,
  line-clear stack preservation, ghost row, hold, and scoring; GUI verified
  via xdotool-driven key input and screenshot analysis (piece movement, hold,
  hard drop, queue rendering, sprite colors all confirmed; scanlines fixed
  from opaque bars to a 10% multiply blend so they stop striping pieces).
- Committed as `94dd855` (compiler fix) and `d77299c` (tetris project);
  `.gitignore` gained `/tetris/rust_output/tetris/target/`.

## Explicit `fn main()` entry point becomes mandatory (2026-09-14)

- **Language change.** Poly now requires an explicit `fn main() ... end fn`
  entry point (or `async fn main()`). Top-level executable statements —
  `var`, `put`, loops, assignments, expressions — are rejected at check time
  with ``program has no `fn main() ... end fn` entry point: top-level
  executable statements are not allowed``. Declaration statements (functions,
  structs, enums, traits, impls, modules, consts, aliases, `use`, foreign
  blocks, `extern <target> fn` declarations) remain top-level.
- **Enforcement lives in the parser crate** (`poly-parser/src/entry_point.rs`,
  `require_explicit_main()` with 6 unit tests) and is wired into every
  transpile path: `check_program*` (checker), `Transpiler::transpile` (the
  unchecked path), and `poly_intermediate_representation::transpile` /
  `transpile_optimized`. A new negative-case CLI test
  (`test_missing_main_entry_point_is_rejected`) covers the error end-to-end.
- **The transpiler no longer auto-wraps.** Previously the IR generator
  synthesized `fn main()` from leftover top-level statements; generated Rust,
  C, asm, and JS outputs are unchanged for programs that already declared
  `fn main` (the backends spliced the declared body into the entry point
  before this change).
- **REPL adaptation.** Interactive sessions without an explicit `fn main`
  are wrapped in a synthetic one at transpile time, so line-by-line use is
  unchanged; `:tokens`/`:ast` still operate on the raw session source.
- **Repository sources migrated.** The 11 `.poly` files that relied on
  implicit top-level execution were wrapped in explicit `fn main() ... end fn`
  (`tests/{asm,c,js,target_flag,comprehensive_io,input,output}_*.poly`,
  `examples/{prime_numbers,poly_rust_hybrid,c_target_demo}.poly`,
  `benches/asm_benchmark.poly`); foreign blocks and extern declarations stay
  top-level. `examples/comprehensive_demo.poly` was reorganized so its
  declarations are hoisted and all executable statements live in one `fn
  main()` (its stale "Poly generates fn main() automatically" header comment
  was removed). `dclock_poly/dclock.poly` was wrapped the same way and its
  checked-in `src/main.rs` regenerated byte-identically with
  `poly --project build`.
- **Fixtures, snapshots, benches, playground.** Inline test sources in
  `poly-cli`, `poly-transpiler` (incl. the fuzz baseline), `poly-wasm`, and
  `poly-lsp` updated; 19 codegen snapshots regenerated (C emits
  `int main(void)`, JS `function main()`, asm `main:`, Rust `fn main()` as
  before); bench sources that measured the now-error path were fixed; the
  playground placeholder text now shows `fn main()`.
- **Documentation audit fixes (post-change fallout).** Doc examples that
  showed top-level statements were wrapped in `fn main()` or marked
  `poly fragment` (`README.md`, `POLY_SPEC_v2.md`, `POLY_ROADMAP_v2.md`,
  `POLY_MIGRATION_GUIDE_v2.md`), and the stale "Poly always generates
  `fn main()`" claims in `README.md`, `POLY_SPEC_v2.md`, and
  `POLY_ROADMAP_v2.md` now describe the explicit entry point.
  `dclock_poly/README.md` was converted to tilde fences per the markdown
  convention, and `/dclock_poly/target/` was added to `.gitignore`.
- **Project audit.** A full feature audit was performed: feature-complete
  (4 backends, checker/strict mode, CLI, REPL, LSP, playground, CI matrix,
  docs governance), partial (grammar doc lacks `js` target, CHANGELOG
  structure, C/asm/JS subset depth, Linux-only release artifacts), and
  not-implemented (`#cpp` backend, Phase 2 boundary stripping, multi-platform
  packaging, file I/O and typed input flags on non-Rust targets).
- Verification: 445/445 workspace tests, clippy `-D warnings` clean,
  `cargo fmt` clean, markdown convention check green (51 files), Poly doc
  audit green (46 blocks, 0 unmarked failures); positive case
  (`dclock.poly`, `hello_world.poly`) and negative case (top-level `put`
  rejected with exit code 1) verified with the release binary; REPL session
  wrap verified.

## Audit fixes: CLI flag order, JS auto-run, retired-syntax diagnostics, value-position macros (2026-09-11)

- **CLI flags in any position.** Argument dispatch keyed only on `args[1]`, so
  `poly file.poly --emit-rust` silently ignored the flag and ran a default
  build. Arguments are now pre-parsed into flags plus positionals; documented
  invocations work in any order and unknown flags are rejected in every
  position. Covered by new `parse_args` unit tests.
- **`--target js` runs the generated program with Node** on a default build,
  matching the README's documented behavior (mirrors the Rust target's
  auto-build). Falls back to `node --check` verification when Node is
  unavailable; `POLY_NODE` overrides the interpreter.
- **Retired-syntax diagnostics restored.** The `set x to y` detector matched
  `Identifier("to")`, but `to` lexes as a keyword token, so the migration hint
  never fired (dead since introduction). `set x to y`, `add x n`, `sub x n`,
  `inc x`, `dec x` now produce named errors with `x := ...` suggestions, and
  `x += value` / `x -= value` get the same treatment at the operator sites.
  Assignments to variables named `add` (`add := 5`) and calls like
  `inc(counter)` are still accepted. Historical note: the 2026-09-08 entry
  below claiming `add s, "text"` / `s += "text"` string mutation type-checks
  is stale — string mutation via `add`/`+=` no longer parses; string
  concatenation uses `+`.
- **Value-position macro expansion.** `var y := double(21)` previously failed
  with `unknown function` because expansion only ran at statement position.
  Single-expression / `return expr` macro bodies now lower to their expression
  in value position; multi-statement bodies still expand only at statement
  position; arity errors are reported in both positions. 8 new parser tests.
- Also: added the missing MIT `LICENSE` file (declared by every workspace
  `Cargo.toml`), synced the roadmap's kept-features table (arithmetic row no
  longer lists retired `add`/`sub`/`inc`/`dec`), updated `POLY_JS_DESIGN.md`
  status from "proposal" to "implemented", and recorded all fixes in the
  CHANGELOG's `[Unreleased]` section.
- Verification: 430/430 workspace tests, clippy `-D warnings` clean, `cargo
  fmt` clean, doc-audit scripts green (566 blocks, 0 unmarked failures).

## Hosted CI verification; JS target in the playground (2026-09-10)

### Hosted CI results

- First push runs exposed two issues, both fixed:
  1. The `Verify mixed target selection` step failed on **all three
     platforms** — `tests/target_flag_tests.poly` called `point_distance_sq`
     from a second `#rust` block with no extern declaration. Added the
     declaration and changed the signature from `f32` to `f64` to match how
     the checker types float literals (strict checking then caught the
     mismatch the permissive path never surfaced).
  2. Clippy's doc-lint gate rejected an over-indented doc list item in the
     new `poly-wasm` module docs.
- After the fixes, the full workflow is **green on Linux, macOS, and
  Windows**, including the new JS fixture job and `--strict` everywhere:
  `Test (ubuntu/macos/windows)` ✓, `Lint and documentation` ✓,
  `Dependency Audit` ✓, `WebAssembly Artifact` ✓. The long-standing
  Windows snapshot failure is fixed by CRLF normalization.

### JS target in the wasm playground

- `poly-wasm` gains `transpile_target(ptr, len, tptr, tlen)` alongside the
  existing `transpile` (Rust-only), dispatching through
  `Transpiler::transpile_target` so the browser can transpile to Rust, C, or
  JS with the same checked pipeline as the CLI. Unknown targets error with
  the CLI's message; two new native test target tests cover C/JS output and
  the unknown-target error.
- Playground UI: target selector (Rust / C / JavaScript) in the output panel
  header with per-target icon and title; the wasm call path passes the
  selected target and degrades gracefully to the Rust-only export on older
  wasm builds.
- `playground/poly.wasm` rebuilt from the preview.2 compiler (564K); smoke
  test extended with target-aware cases: `5 good + 6 rejected + 2 target
  cases pass`.

### Roadmap status

- `POLY_ROADMAP_v2.md` timeline adds Phase 2.6 (asm backend) and Phase 2.7
  (JS backend) as shipped; `POLY_V2_PREVIEW_RELEASE_NOTES.md` target table
  gains the JS row with its `node --check` + execution verification.

Commits: `a46b816` (JS backend + strict CI), `9375f38` (strict-declaration
fix + playground JS target), `6d5218e` (doc lint). CI run `34418838258`:
success.

## JS backend implementation; strict mode adopted in CI (2026-09-10)

### JavaScript target (`--target js`)

- New `poly-js-codegen` crate lowers the C-target orchestration subset to
  dependency-free ES2020: scalars, arithmetic (integer `/` via `Math.trunc`),
  `if`/`else`, `while`, inclusive `loop` ranges with optional `step`,
  `for x in` / `loop x in` → `for...of` (the parser models both as `LoopRange`;
  the `Value` part is the collection form), `match` → `switch`,
  `break`/`continue`, `put`/`error`/`warn`/`info`, simple functions, and
  verbatim `#js` blocks inside a generated `function main()` + `main();` call.
- Wired `js` through the lexer foreign-language list, parser extern-target
  validation, transpiler dispatch, CLI `Target`/`--emit-js`/`--project`, and
  workspace members.
- Tests: 7 codegen unit tests, 7 JS snapshot variants (snapshots committed),
  and `tests/js_target_tests.poly` checked/emitted/executed end-to-end
  (output verified: 42, hello world, 15, 1, 0, 1, 2, 10, 20, 5).
- New Linux CI job: `--check --strict`, `--emit-js` → `node --check` → execute
  → compare output.
- Docs: new `POLY_JS_BLOCKS.md`; support matrix gains a JS column with the
  Language Surface table normalized to consistent Rust/C/Asm/JS columns;
  README badge, feature notes, project tree, and CLI table updated; CHANGELOG
  `Unreleased` entry added; audit doc updated.

### Strict mode adopted in CI

- All CI `--check` steps now pass `--strict`; repository examples and fixtures
  declare their foreign calls with explicit `extern <target> fn ...`
  declarations (`tests/c_target_tests.poly`, `tests/target_flag_tests.poly`,
  `examples/c_target_demo.poly`, `examples/comprehensive_demo.poly`,
  `examples/poly_rust_hybrid.poly`).
- Verified every example passes `--target rust --check --strict` (26 files)
  and all fixtures pass strict checks for their targets; C fixture output
  re-verified (`30`/`3`).

### Windows CI fix

- Snapshot tests normalize CRLF→LF before comparison, fixing the pre-existing
  `windows-latest` failure caused by git line-ending conversion of committed
  snapshots (all snapshots now pass on every platform).

## Audit risk 1: `--strict` foreign-call checking; JS design review (2026-09-09)

### `poly --strict`

- The checker gains `strict_foreign` mode: calls to foreign functions without
  an explicit `extern <target> fn ...` declaration are rejected with guidance
  instead of being left permissive (`Unknown` types, native-compiler
  validation only). Implemented at both call-checking sites (`check_arguments`
  and the generic-call path); plain `fn`s, impl methods, and builtins are
  unaffected.
- CLI: `--strict` flag parsed alongside `--target`/`-o`, help text in both
  usage listings, `--check` selects `check_program_strict_foreign_with_warnings`
  when set. Library surface: `TypeChecker::set_strict_foreign`,
  `check_with_warnings_strict_foreign`, `check_program_strict_foreign{,_with_warnings}`.
- Five checker unit tests: opaque call rejected (and permissive by default),
  explicit declaration accepted, extern arity mismatch still surfaced, plain
  Poly programs unaffected, and dropped-target behavior (a call to a
  non-selected target's function is already `unknown function` in permissive
  mode — target filtering runs before checking — so strict mode is a no-op
  there).
- Verified end-to-end: `--target c --check` passes an opaque call permissively
  and fails it under `--strict` (exit 1) with the extern-declaration message;
  a declared extern passes strict; a plain Poly program passes strict.
- Docs: audit risk 1 updated, support-matrix foreign-interface rule notes the
  flag, README documents `--strict`.

### JS design review

- `POLY_JS_DESIGN.md` upgraded from a proposal to an implementation-ready
  review: verified integration-touchpoints table (lexer foreign-language
  list, parser extern validation, `select_target`, `transpile_target`,
  checker, CLI enum/verification/emission, CI), discovered that the checker's
  foreign-name heuristic already registers `function name(...)` declarations
  (so `#js` calls resolve like C calls), specified the first-cut requirement
  for top-level `function` declarations in `#js` blocks, wired the new
  `--strict` mode in (default-on for the JS target since the browser has no
  native compiler), and added acceptance criteria.

## Version sync: 2.0.0-preview.2 (2026-09-08)

Release-metadata pass consolidating the asm/C follow-up passes into a versioned
preview.

- Workspace version bumped 2.0.0-preview.1 → **2.0.0-preview.2**
  (`compiler/Cargo.toml` + `Cargo.lock`, all 10 crates); `poly --version`, the
  REPL banner, and the playground footer now agree.
- CHANGELOG: new `2.0.0-preview.2` section covering the assembly target, the
  C backend expansion, `pop()`, source maps, LSP UTF-16 symbols, the `-o` fix,
  and the CI wasm/asm smoke jobs; the keyword-operator work and the preview.1-era
  entries that had accumulated under `[Unreleased]` were folded into their
  releases; `[Unreleased]` is empty again.
- Maintained docs updated to match the implementation: README (asm badge,
  `#asm`/`extern asm`, asm CLI rows, c/asm codegen crates, prime-numbers example
  moved off retired `mod`/`+=` syntax), POLY_DOCUMENTATION_INDEX (asm in the
  target contract), POLY_V2_SUPPORT_MATRIX (asm column; C tuples/match/struct
  literals/enums/`get`/non-capturing closures rows; vectors row), POLY_SPEC_v2
  (`add`/`sub`/`inc`/`dec`/`+=` moved to a retired-syntax table — verified the
  parser rejects them), POLY_GRAMMAR (`#asm`/`extern asm`/asm targets),
  POLY_C_BLOCKS (expanded support and rejection lists), POLY_V2_AUDIT, and the
  preview release notes/checklist.
- Verified: markdown audit 49 files OK, doc example audit 0 unmarked failures,
  `cargo fmt --check` + `clippy -D warnings` clean, 406 workspace tests pass,
  `--check` green for the Rust example set and the C fixture.

### Full CI matrix (local replication)

- Release build; all 22 `examples/*.poly` pass `--target rust --check`; the
  mixed-target fixture passes for both rust and c.
- C fixture: checked, built, executed — output `30`/`3` matches. Asm fixture:
  checked, built with `-o`, assembled with `cc -nostartfiles`, executed —
  output `42`/`10`/`30`/`60` matches.
- `cargo audit`: 0 vulnerabilities (81 dependencies).
- Playground wasm rebuilt from the preview.2 compiler (408K); the smoke script
  passes (5 good + 6 rejected cases); all 9 embedded playground examples pass
  `poly --check`.
- Full-tree doc audit: 564 blocks (229 passed, 335 marked fragments),
  0 unmarked check failures.
- Release PR evidence refreshed to `RELEASE_PR_v2.0.0-preview.2.md` (the
  preview.1 document was removed; nothing else referenced it).

## C backend: struct literals, enum variants, `get`, closures (2026-09-08)

Fourth follow-up pass: closing the four remaining C-backend gaps from the
audit. All features verified end-to-end and cross-checked against the Rust
target's output.

### Struct literals

- `Point { x: 3, y: 4 }` lowers to a C99 compound literal
  `(Point){ .x = 3, .y = 4 }` against the struct typedef that the backend
  already emits; field access was already supported.
- `var p := Point { ... }` infers the struct name for the declaration type
  (new `StructLiteral` arm in `inferred_type`); tuple-literal inference was
  also factored into `tuple_inferred_type`.

### Enum declarations and variants in match

- Enum declarations now emit `typedef enum` (previously they fell through to
  the "not supported in a C function" error path). Enumerators are qualified
  (`Color_Red`) so Poly's `Color::Red` lowers to a unique C identifier.
- `EnumVariant` expressions emit the qualified enumerator; `Enum` patterns
  in match lower to enumerator comparisons in the existing if/else-if chain.
- Tuple/struct variants (payload-carrying) are rejected with guidance both
  at declaration and use sites: C enums cannot carry payloads.
- Verified: `match c` selects `Color_Green` arm and falls through to `_`.

### `get` (stdin)

- Plain `get` and `get unicode "prompt"` lower to a shared `__poly_get_line`
  helper (malloc/realloc line reader, prompt flushed to stdout, trailing
  newline stripped) emitted once before main when any `get` is present.
- The read result is treated as a C string: `var` declarations infer
  `const char *`, the variable joins the string-variable set so `put "hi " + name`
  prints via `%s` (verified against the Rust target: identical output).
- File sources, flags (`--bytes`, `--timeout`, `--mask`, `--until`), and
  `with` clauses are rejected with guidance.

### Non-capturing closures

- `var twice := |x: i32| x * 2` lowers to `static int32_t __poly_closure_0(int32_t x)
  { return ((x * 2)); }` plus a function-pointer variable
  `int32_t (*twice)(int32_t) = __poly_closure_0;` with the inferred signature.
- Capturing closures are detected (new `closure_captures` walker collects
  body identifiers not bound by parameters) and rejected with guidance.
- Main's body now renders into a scratch buffer before assembly so that
  definitions surfaced during rendering (closure functions, the `get`
  runtime) can be emitted before the entry point; snapshots unchanged.

### Verification

- 6 new unit tests (struct literal, enum match, tuple-variant rejection,
  get runtime + ordering, closure lowering + ordering, capture rejection);
  the integration test that asserted closures were rejected now asserts
  capturing closures are (non-capturing ones work).
- 406 workspace tests pass, clippy `-D warnings` clean, fmt clean, and the
  combined enum+struct+get fixture matches the Rust target's output exactly.

## CLI -o fix, C backend tuples/match, growable asm vectors (2026-09-08)

Third follow-up pass: the small tooling fix, then the remaining C backend
gaps from the audit, building on the growable-vector work.

### CLI: `-o` honored for c/asm targets

- `poly --target c|asm <file> -o <path>` silently ignored `-o` and wrote
  next to the source. `extract_target` now parses `-o` like `--target`, and
  the c/asm handlers use it; the C executable is derived from the actual
  source location so a custom path keeps source and binary together.
- **Pre-existing C backend bug fixed**: `fn main` was emitted as
  `void main()` *and* the wrapper `int main(void)` was emitted, so any
  program using `fn main` on the C target had two main definitions and
  failed to compile. `fn main`'s body is now spliced into the entry point,
  mirroring the Rust target's generated-`fn main` semantics.

### C backend: tuples and match statements

Two of the audit's C-backend gaps are closed:

- **Tuples**: `(A, B, ...)` compiles to an anonymous struct with `_N`
  fields; `.0`/`.1`/... index access lowers to the matching field, nested
  tuples recurse, and `put pair.0` prints via `%d` (TupleIndex joined the
  typed printf-expression list). Verified end-to-end including a nested
  `(i32, (i32, i32))` with chained `nested.1.0 + nested.1.1`.
- **Match statements**: literal, wildcard, range, and identifier-pattern
  arms lower to an if/else-if chain over a match-scoped `const
  __poly_match` copy of the scrutinee; the wildcard arm closes the chain
  with a plain `else`. Structured patterns (enum/struct) are rejected with
  guidance; guards are rejected for now. Verified end-to-end: matching arm
  fires, non-matching scrutinee falls through to the wildcard.
- Still unsupported (per audit scope): closures, stdin (`get`), struct
  literals, enum variants. The integration test that asserted tuples were
  rejected now asserts closures are instead.

### Growable vectors on the asm target

- `Vec<T>` variables mutate in place: `push`/`pop`/`len` method calls
  drive a writable `{data, length, capacity}` descriptor backed by a
  static bump arena (64 KiB, doubling growth, exit 42 on exhaustion).
  The runtime is emitted only when a vector method is called, so programs
  with immutable literal vectors keep the smaller 2-qword descriptor.
- Three linking/correctness traps found and fixed by end-to-end testing:
  the arena must live in `.bss` and the cursor must be initialized at run
  time from `_start` (static `.quad _vec_arena` or an immediate arena-end
  operand need absolute 32-bit relocations that break PIE links); and
  `_vec_push` must stash the element in callee-saved `%r15` across the
  grow call, because `_vec_grow`'s `rep movsq` clobbers `%rsi` (a first
  push after a literal otherwise writes garbage).
- **Language: `pop` added**: `xs.pop()` type-checks as the element type
  (an empty vector yields the element default), lowering to
  `pop().unwrap_or_default()` on the Rust target.
- Verified end-to-end against the Rust target: 20 pushes + 10 pops give
  sum 310 / len 10 on both targets; a literal vector + push gives
  10/40/4/100 on both.

### Verification

- `cargo test --workspace`: all pass (400 tests; +3 C-backend unit tests
  for tuples, match, and closure rejection; the tuple-rejection
  integration test now covers closures).
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo fmt --all -- --check`: clean.
- Markdown/doc audits: 49 files pass; 565 blocks, 0 unmarked failures.

## asm target: extern asm, vector support, frame-size fix (2026-09-08)

Continuation pass completing the asm target's feature gaps and fixing a
serious pre-existing codegen bug the new work surfaced.

### `extern asm` declarations

- The parser accepts `extern asm fn ...` alongside `extern rust`/`extern c`.
  Previously extern declarations were target-filtered before the asm
  pipeline, so pure Poly code on the asm target had no way to source a
  reference — which is what blocked the end-to-end deref check last pass.
- The asm backend accepts `&T` locals as plain 8-byte pointer slots
  (`is_reference_type`); `extern asm` helpers and `#asm` blocks define the
  symbols the declarations name.
- Verified end-to-end: an extern asm helper returning `&i32`, dereferenced
  with `*p`, prints 42. Fixture `tests/extern_asm_deref.poly` + a CI job
  (`Check and run asm target fixture`, Linux) that checks, compiles, runs,
  and verifies the output.

### `_start` now calls `fn main`

- Pre-existing gap found while testing: the asm backend emitted `fn main`
  bodies as a `main:` label but `_start` never called it — any program that
  put its logic in `fn main` silently did nothing (all existing asm fixtures
  used only top-level statements, so it was invisible). `_start` now calls
  `main` when the program declares one, mirroring the Rust target, which
  wraps top-level statements in a generated `fn main`.

### Vector support (static descriptor-backed)

- The asm subset has no heap, so `Vec<T>` is immutable static data: array
  literals intern an element array plus a `{element_ptr, length}` descriptor
  in `.data`; the variable holds the descriptor address.
- Supported: literals of integer/bool/char elements, `xs[i]` indexing
  (`ptr + index * 8` load), and `for x in xs` (index loop against the
  descriptor length). Element typing is tracked per vector
  (`__vecelem_<name>` in the frame's `var_types`): integer elements print
  via `_print_int`, char elements via a 1-byte sys_write through the
  `_itoa_buf` scratch (sys_write needs an address; the element is a code
  point), string element `put` is rejected with guidance.
- Verified end-to-end: `xs[0]`/`xs[2]` print 10/30, for-in sum prints 60,
  char vector prints `h`/`i`.

### Frame-size bug fixed (two-phase function emit)

- The vector work exposed a pre-existing stack corruption: functions sized
  their frame from one pre-reserved slot per *statement*, but expression
  codegen allocates temporaries (`__imm_*`, `__call_*`, concat spills, and
  now `__vecptr`/`__vecelem_result`/`__forin_idx_*`) during emission, so
  any function using many temporaries wrote locals below `%rsp` —
  clobbered by `_print_int`'s call frame. The fixture's `fn main` printed
  garbage for its third statement; plain local count overestimated the
  need only by luck elsewhere.
- Fixed properly: function bodies are emitted into a scratch buffer first,
  and the prologue's `subq` is written from the *final* frame size. The
  per-statement reservation hack is gone. Snapshot diffs show the
  affected functions now pack slots tightly (e.g. `-24/-32` → `-16/-24`).

### Data-section hygiene

- `emit_string_data`/`emit_vector_data` re-establish `.section .data`:
  `#asm` blocks leave the assembler in whatever section they choose, and
  string/vector data emitted afterwards previously landed in read-only
  `.text` (DT_TEXTREL warnings, segfault at runtime).

### Verification

- `cargo test --workspace`: all 25 suites pass (396 tests; +3 asm codegen
  tests for vector literal/indexing, vector for-in, and non-integer element
  rejection).
- Snapshot tests regenerated intentionally (section directive + frame
  packing); `POLY_UPDATE_SNAPSHOTS=1` process per snapshot docs.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo fmt --all -- --check`: clean.
- Markdown/doc audits: 49 files pass; 565 blocks, 229 complete pass
  `--check`, 0 unmarked failures.
- asm fixture: `--check` ok, compiled, run, output verified (42/10/30/60).
- Playground wasm rebuilt and Node smoke test passes.

## LSP positions, source maps, and ASM backend gaps (2026-09-08)

Follow-up pass addressing the 2026-08-15 review's remaining items: LSP
`document_symbols` ranges, precise source-map line mappings, and the two
ASM backend gaps (for-in loops, dereferencing).

### LSP: `document_symbols` now UTF-16-correct

- Hover/completion positions were already UTF-16-based, but
  `document_symbols` built symbol ranges from **byte** offsets
  (`line.find` column and `trimmed.len()` byte length), shifting reported
  ranges on non-ASCII lines. Ranges are now computed in UTF-16 code units,
  matching the rest of the server.
- Regression test added; poly-lsp 18/18 tests pass. The JSON parser's
  surrogate-pair escape handling was verified already covered by tests.

### Source maps: AST-span-precise line mappings

- Previously `--source-map` line mappings were a line-identity heuristic.
  Now the IR carries per-statement source locations in parallel arrays
  (`Program.main_body_locations`, `Function.body_locations`), filled by the
  generator from the precise AST statement spans (with length guards so
  optimizer truncation of the statement vectors cannot desync them).
- IR codegen tracks its output line counter incrementally in
  `writeln`/`writeln_fmt` and records `target line -> source line` for every
  statement that starts a fresh output line.
- `poly-transpiler`'s source-map layer consumes these exact mappings instead
  of guessing. Snapshot output is byte-identical; 2 new tests verify
  statement-level mapping accuracy.

### ASM backend: for-in loops and dereferencing

- **`for x in <string>`**: emits a pointer walk over the NUL-terminated
  string bytes, copying each byte into a stack slot for the loop variable;
  `put c` on a char-typed variable routes through a 1-byte `sys_write` so
  characters print instead of integer codes. Verified end-to-end: the
  generated `.S` assembles and prints the expected characters.
- **Dereferencing (`*p`)**: a pointer load is one `movq (%rax)` into a
  result slot. Covered by unit tests. An end-to-end runtime check is
  currently blocked by the language surface, not the backend: `extern`
  declarations are target-filtered (`extern rust` is stripped before the
  asm pipeline), `#rust` blocks are likewise filtered, and there is no
  address-of expression in the language (`&` is type-position only; the
  operator form is the retired `bitand` spelling). Sourcing a reference
  from pure Poly code for the asm target will need a language decision
  (e.g. `extern asm` or auto-ref on `&mut` arguments).

### Verification

- `cargo test --workspace`: all pass (393 tests, up from 383).
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo fmt --all -- --check`: clean.
- `scripts/check_markdown.py`: passes (49 files, 1,312 tilde fences).
- `scripts/check_poly_examples.py`: passes — 565 blocks, 229 complete
  blocks pass `--check`, 336 marked fragments, 0 unmarked failures.
- Playground wasm rebuilt and Node smoke test passes (5 good + 6 rejected
  cases).

## Playground and VS Code keyword-operator sync (2026-09-07)

Brought the browser playground and the VS Code grammar up to the
keyword-operator dialect.

### Playground (playground/index.html, playground/poly.wasm)

- Rebuilt `playground/poly.wasm` from the current compiler via
  `compiler/scripts/build_playground_wasm.sh` (408K, opt-level=z/LTO) so the
  in-browser engine matches the CLI: keyword operators transpile, retired
  symbols (`%`, `&&`, `^`, `!`, `|`, `==`) get migration diagnostics.
- Demo-transpiler examples rewritten to compiler-verified syntax: the grades
  example uses `while score <= 95` instead of the counter `loop` that mutated
  an immutable binding; the HOF example filters with `x mod 2 = 0`; the tuples
  example assigns `pair.0 := 99` instead of the retired `set ... to` form.
- Demo transpiler (`polyToRust`) now maps keyword operators onto Rust symbols
  (`mod`→`%`, `xor`→`^`, `and`→`&&`, `or`→`||`, `bitand`→`&`, `bitor`→`|`,
  `(bit)not`→`!`, `shift left/right`→`<<`/`>>`) with string literals masked
  out, lowers Poly `=` equality to Rust `==` inside expressions, drops the
  dead `+=` handler, accepts tuple/field assignment paths (`pair.0 := 99`),
  and supports destructured `for` bindings.

### VS Code extension (vscode/syntaxes/poly.tmLanguage.json)

- Added `keyword.operator.word.poly` highlighting for the operator keywords
  and `keyword.operator.bitwise.poly` for the retained `<<`/`>>` forms.
- Removed highlighting of retired symbol operators (`&&`, `||`, `!`, `^`,
  `%`, `&`, `|`, `==`) and compound assignments (`+=`, `%=`, `&&=`, …) so
  rejected syntax no longer renders as valid.

### Verification

- All nine embedded playground examples pass `poly --check` (real compiler).
- Node harness: 20 demo-transpiler operator cases pass; all nine examples
  transpile without throwing.
- WASM smoke test (node): 3 keyword-operator programs produce expected Rust
  (`%`, `^`, `<<`, `&&`, `&`, `|`, `!`, `>>`, `==`); 6 legacy-symbol programs
  are rejected with diagnostics. `cargo test -p poly-wasm` 3/3 pass.

## Operator keyword migration (2026-09-07)

Logical, bitwise, and remainder operators are now keyword-spelled; the old
symbol forms are rejected with migration diagnostics.

### Language change

- New keywords: `and`, `or`, `xor`, `mod`, `bitand`, `bitor`, `bitnot`, and
  `shift left` / `shift right` (two-word form; the direction word stays an
  ordinary identifier so `left`/`right` remain usable as names).
- Retired symbols rejected in operator position with diagnostics pointing to
  the keyword, mirroring the `==` rejection: `&&`→`and`, `||`→`or`, `!`→`not`,
  `^`→`xor`, `%`→`mod`, `&`→`bitand`, `|`→`bitor`, `~`→`bitnot`. The lexer
  gives them dedicated tokens (`Bang` for standalone `!`) so the parser can
  reject precisely; closure pipes `|x|` and `!=` are unaffected.
- `<<` and `>>` remain valid alternative shift syntax.
- AST/IR operator variants are unchanged (`And`, `Or`, `BitXor`, ...) — the
  checker, optimizer, and all three backends needed no semantic changes.

### Dead-code removal surfaced by the migration

- The checker and IR codegen still carried the legacy `put x > "file"` /
  `put x >> "file"` redirect special cases; with redirects now exclusively
  `put ... to "file"`, those paths misfired on ordinary `put` of a `>>`
  shift expression. Removed from checker and both codegen paths.

### Migrations and verification

- Migrated all 20 `examples/*.poly` and `tests/*.poly` fixtures plus two
  embedded Rust-test sources to keyword spellings (script-assisted, with
  string/comment/foreign-block protection; closure pipes preserved).
- New tests: lexer keyword test, parser operator-keyword AST test,
  retired-symbol rejection test, and shift-direction-word test.
- Verified: 384 workspace tests pass, all 22 examples/fixtures pass
  `--check` (C/ASM fixtures with their targets), keyword ops produce correct
  runtime values end-to-end (mod/xor/bitand/bitor/bitnot/shift/not/and/or).

## Codegen optimizations and project audit (2026-09-06)

Session audit of the full project: build status, test coverage, clippy
warnings, missing features, documentation bugs, and codegen performance
optimizations.

### Follow-up resolution (2026-09-07)

- **Clippy strict CI restored**: fixed all 8 warnings — three
  `manual_div_ceil` (`.div_ceil(8)` for slot rounding), two `collapsible_match`
  (collapsed nested `if let` into outer patterns) in `poly-asm-codegen`, and
  three in `snapshot_tests.rs` (two unused imports, one needless borrow).
  `cargo clippy --workspace --all-targets -- -D warnings` now passes.
- **Tutorial `with validate` corrected**: the three tutorial presentations
  (input section, complete example, summary) now use a loop-based validation
  pattern with a note that `with validate` is a parser-only compatibility form
  per the v2 spec. The replacement examples were verified with `--check` and a
  runtime run (valid input, re-prompt on invalid, masked password re-prompt).
- **Doc audit note**: `scripts/check_poly_examples.py` reports 43 pre-existing
  unmarked failures in historical v1 docs (verified identical before and after
  these changes; the tutorial itself has 0 failures). `check_markdown.py`
  failures come from the two untracked report files using triple-backtick
  fences.
- Verified: 383/383 tests pass, snapshot tests byte-identical, strict clippy
  clean.

### Project audit

- **Build**: 0 errors, 383 tests pass, 0 failures.
- **Clippy**: 8 warnings total (5 in poly-asm-codegen, 3 in poly-transpiler
test). Would fail strict CI (`-D warnings`).
- **Missing features**: JS backend (design only), C++ backend (reserved),
C backend gaps (stdin, closures, tuples, pattern matching), ASM backend
gaps (for-in loops, dereferencing).
- **Documentation bug**: `POLY_TUTORIAL.md` documents `with validate` as a
working feature, but it is a parser-only stub — the validation closure is
never executed at runtime. The v2 spec explicitly states this is "not part
of the maintained runnable v2 API."

### Codegen optimizations (poly-intermediate-representation)

All changes internal to `codegen.rs`. Poly language and generated output
are unchanged. 383 tests pass including snapshot tests.

1. **Output buffer pre-allocation**: `String::with_capacity(4096)` instead
of `String::new()` — avoids ~log₂(output_size) reallocations.
2. **Indent writing**: Write indent characters directly via `push_str("
    ")` in a loop instead of `String::repeat(self.indent)` — eliminates
one allocation per output line.
3. **`writeln_fmt` method**: Writes indent + formatted args directly to the
output buffer, avoiding the intermediate `String` from `format!()`. Applied
to all hot paths: VarDecl, LetDecl, Assignment, Mutation, Return, Put,
Error/Warn/Info, If/While/Match, gen_put, gen_function, gen_struct,
gen_enum.
4. **`gen_loop_range` optimization**: Uses `writeln!` directly on the result
string instead of `push_str(&format!(...))`. Pre-allocates
`String::with_capacity(128)` for loop bodies.
5. **Boolean literal optimization**: Returns `&str` constants for `true`/
`false` instead of `value.to_string()`.
6. **Identifier lookup optimization**: Avoids unnecessary `.cloned()` in the
common (non-enum) case.

### Verification

- `cargo test --workspace`: 383 passed, 0 failed.
- `cargo clippy -p poly-intermediate-representation --all-targets`: clean
(no new warnings).
- Snapshot tests: all pass (byte-for-byte output verification).

## v2 audit fixes, snapshot tests, and JS design (2026-08-30)

Session audit of the asm/c codegen, checker, and CLI; documentation
cross-check; snapshot-test hardening; and a JS-target design proposal
(implementation on hold per review decision).

### Bugs found and fixed (asm backend + CLI)

- **String variables printed as addresses.** The asm backend routed string
  variables through the integer print path (`_print_int`); string variables
  hold pointers, so `put name` printed an address. They now use the
  strlen-based sys_write path, with `var_types` tracking for
  struct/enum/string locals. Regression test `supports_string_variable` added.
- **Function frame size computed too early.** Locals were gathered after the
  `subq` stack reservation was emitted, undersizing the frame for functions
  with many variables (stack corruption). Now two-phase: collect all locals,
  then reserve the frame.
- **Missing trailing newline** in asm output (POSIX text-file convention).
- **CLI help inaccuracies** in `poly-cli`: `--emit-asm`/`--target`
  descriptions corrected and rust-only flags (`--ir`, `--source-map`,
  `--format`, `--diff`) labeled "rust target only".

### Documentation cross-check

- `POLY_V2_SUPPORT_MATRIX.md` and CLI docs cross-checked against actual
  behavior; flag descriptions now match the implemented CLI.
- Roadmap, changelog, and C-blocks docs verified current.

### Snapshot-test hardening

- Added `compiler/crates/poly-transpiler/tests/snapshot_tests.rs` with 26
  committed snapshots in `tests/snapshots/`: 18 target×sample (rust/c/asm),
  6 IR-pipeline, and the two target fixtures (`asm_target_tests.poly`,
  `c_target_tests.poly`).
- Byte-for-byte comparison; unintended codegen changes fail CI. Regenerate
  with `POLY_UPDATE_SNAPSHOTS=1 cargo test -p poly-transpiler --test
  snapshot_tests`.
- Verified the assertions catch real regressions: a one-token C-backend edit
  tripped two snapshots; reverting went green.

### Verification

- `cargo test --workspace`: 383 passed, 0 failed.
- `cargo clippy -p poly-asm-codegen --all-targets`: clean.
- `cargo fmt --all`: applied and verified.
- End-to-end smoke: comprehensive_demo → rust (built+ran), c_target_demo → c
  (binary), asm_target_tests → asm (.S generated).

### JS target design (on hold)

- Added `POLY_JS_DESIGN.md` as a proposal for review. Implementation is on
  hold per review decision.

## v2 preview contract and release hardening (2026-08-23)

Implemented the recommended next hardening steps in order.

### Contract and interface

- Added `POLY_V2_SUPPORT_MATRIX.md` as the frozen Rust/C target contract.
- Added optional top-level `extern rust fn ...` and `extern c fn ...`
  declarations. They are checker-only metadata and provide Poly-side arity,
  argument-type, and return-type checks while native compilers remain
  authoritative for foreign definitions and ABIs.
- Preserved opaque foreign calls for compatibility and target-filtered both
  foreign blocks and explicit declarations before checking/codegen.

### Incomplete behavior audit

- Removed the unfinished `process_config` builtin from checker and Rust
  lowering. It now fails as an unknown function instead of silently emitting
  `()`.
- Added regression coverage for the rejected compatibility path and explicit
  foreign signature checking.
- Removed the generated `compiler/output.txt` artifact.

### Cross-platform validation

- Expanded CI Rust/C validation to Ubuntu, macOS, and Windows.
- Added `POLY_CC` compiler selection with platform defaults and Windows MSYS2
  GCC setup.
- Made generated C project and integration-test executable paths honor the
  platform executable suffix.

### Release documentation

- Added `POLY_PREVIEW_RELEASE_CHECKLIST.md`.
- Updated the v2 spec, grammar, API reference, quick references, migration,
  troubleshooting, C backend guide, audit, roadmap, README, and changelog.
- Maintained v2 documentation audit now includes the support matrix and release
  checklist.

## v2 documentation and source-comment audit (2026-08-22)

Completed the repository-wide documentation and source-comment pass for the
v2 preview. The maintained documentation now reflects the verified compiler
contract, while older v1 guides and release-era examples are explicitly
historical rather than normative.

### Documentation changes

- Added `POLY_DOCUMENTATION_INDEX.md` as the map of current, historical, and
  verification documents.
- Rewrote the maintained API reference, quick reference, cheatsheet, and
  troubleshooting guide around the implemented v2 behavior.
- Corrected current syntax to use `:=` for declarations/assignment and `=` for
  equality; legacy `==` is rejected with a migration diagnostic.
- Corrected append output to `put value to "file" -append`.
- Documented Rust as the default target and the C11 orchestration subset under
  `--target c`; documented explicit `#cpp` rejection.
- Clarified that `#rust` and `#c` blocks are top-level opaque target-language
  definitions and that unsupported target features should use foreign helpers.
- Marked historical v1 documentation and release material so obsolete syntax
  remains available for migration without presenting it as current behavior.

### Source comments and small correctness fixes

- Added why/how comments around AST spans, parser recovery, migration
  diagnostics, lexer errors, source maps, target-neutral types, JSON-RPC
  parsing, C code generation, and CLI target selection.
- Corrected stale AST/parser comments and initializer/redirect suggestions.
- Preserved native Rust operators inside opaque `#rust` fixtures.

### Verification

- `cargo test --workspace -- --test-threads=1`: passed with
  `CARGO_BUILD_JOBS=1`.
- `cargo check --workspace --all-targets`: passed.
- `cargo clippy --workspace --all-targets -- -D warnings`: passed.
- `cargo fmt --all -- --check`: passed.
- Markdown audit: 43 files, 1,284 tilde fence markers, no triple-backtick
  fences.
- Maintained v2 Poly audit: 42 blocks, 0 unmarked failures.
- Rust target `--check` smoke test: passed.
- C target `--check` smoke test: passed.
- Native C11 compile with `-Wall -Wextra -Werror` and execution: passed.

## Remove `putl` keyword (2026-08-19)

Removed `putl` from the language entirely. `put` is now the only output
command — it always appends a newline (like Rust's `println!`). The
`putl` keyword (which suppressed the trailing newline) and the legacy
`put -n` flag are both gone. Users who need raw Rust `print!` can use
raw Rust.

### Compiler changes

- **Lexer**: removed `Putl` variant from `TokenKind` and the
  `"putl"` → `TokenKind::Putl` mapping.
- **Parser**: removed `no_newline: bool` from the `PutStatement` AST
  node, removed `Putl` handling from `parse_statement` and
  `parse_put_statement`, updated `keyword_as_field_name` and
  `substitute_statement`.
- **IR**: removed `no_newline` from the `Put` variant in the
  intermediate representation.
- **Codegen**: simplified `gen_put` to always emit `println!`; removed
  all `no_newline` branches in both the main and expression-style code
  generators.
- **Grammar BNF**: removed `putl` from reserved keywords and from the
  `put_statement` rule.
- **LSP**: updated test fixture.
- **REPL**: updated error-tip message.

### Tests

- All Rust test files: replaced `putl` with `put` in embedded Poly
  source strings.
- Replaced `test_parse_putl_statement_sets_no_newline` with
  `test_putl_is_now_an_identifier` (verifies `putl` parses as a plain
  identifier).
- Updated `test_reject_legacy_put_no_newline_flag` assertion.
- All `.poly` example/test files: `putl` → `put`.
- **344 unit + integration tests pass; all examples compile.**

### Documentation

- Every `.md` file updated: removed `putl` references, cleaned up
  transpilation tables (no more `print!` row), removed `-n` flag docs,
  fixed section headers ("put and putl" → "put"), removed progress
  indicator sections that relied on `putl`.

---

## Follow-up pass 5 (2026-08-17, v1.7.8)

Full documentation syntax audit plus the language features the docs surfaced.

### Documentation audit

- **Every fenced Poly block across all guides now parses.** 193 complete
  (non-fragment) blocks type-check and their generated Rust compiles; 345
  context-dependent teaching snippets are marked `poly fragment` per the
  documentation style guide (they reference fictional helpers like
  `process()`/`is_windows()`/`BuildError`, or Good/Bad duplicate definitions).
  `scripts/check_poly_examples.py` now runs `--check` (parse + type-check +
  Rust compile) on complete blocks instead of `--ast`, so wrong method names
  and type errors in the guides fail CI.
- **Genuine doc bugs fixed**: `.length`→`.len()`, `print`→`put`,
  `to_lower`→`to_lowercase`, `255u8`→`as` casts, `.iter().sum()` chains→
  `reduce`, `get --timeout`/`--default`/`--as` Result/type handling, `get from
  file --timeout N` argument order, `get --as Person`→real types, and the
  if/else syntax template in the spec made into a compiling example.
- **Compiler fixes the docs surfaced**:
  - String mutation: `add s, "text"` / `s += "text"` type-check and compile
    (`String += &str`, amount borrowed for string targets only).
  - `.repeat(n)` on strings and `.join(sep)` on vectors are real methods.
  - Collection loops bind owned values: `loop x in items` lowers to
    `items.iter().cloned()` (enumerate: `.iter().cloned().enumerate()`), so
    the loop variable has element type `T` while the collection stays usable.
  - String/vec/type registration works inside `gen_statement_str` bodies
    (loop/match bodies render through a `&self` path that previously tracked
    nothing): string `+=` in nested loops borrows its amount, and `put buf`
    on a vector declared in a loop body uses `{:?}`. The scope stacks became
    `RefCell`-wrapped so `gen_statement_str` can manage them.

### Vec `clear`/`reserve` and iterator chains

- **`xs.clear()` and `xs.reserve(n)`** type-check (arity/argument validated)
  and lower to the Rust `Vec` methods; the performance guide's pre-allocation
  block now compiles standalone.
- **`xs.iter()` yields owned elements** (`iter().cloned()`), so `sum()`,
  `map(f)`, `filter(p)`, `collect()`, `enumerate()`, and `loop`/`for`
  bindings all see element type `T`. The checker gained an internal
  `PolyType::Iterator(T)` (rejecting non-numeric `sum` and non-callback
  `map`/`filter` arguments); codegen annotates `sum::<T>()` and
  `collect::<Vec<_>>()` via new vec-element-type tracking (from `Vec<T>`
  annotations, array literals, and closure bodies).

### Tooling

- **Playground wasm rebuilt (396K) and smoke-tested in Node** by driving the
  real ABI (`poly_alloc` → `transpile` → `result_*`); higher-order functions
  example transpiles, `+= &(` string appends emit, iter chains emit
  `collect::<Vec<_>>()`, type errors still report, unicode round-trips.
- **LSP verified over stdio**: match-comma and `loop i 1..3` syntax produce
  zero diagnostics; genuine type errors still publish.
- **VS Code grammar**: removed the retired `=>` from operator highlighting.
- Verified: 20 test suites pass, all `examples/*.poly` and `tests/*.poly`
  compile, doc audit 0 failures, CHANGELOG 1.7.8 entry added.

## Follow-up pass 4 (2026-08-16, v1.8.0)

Follow-ups from the tuple index access pass: destructuring, assignment,
enumerate codegen fix, and a playground example.

- **Tuple element assignment**: `pair.0 := 99`, `pair.1 = false`, and
  `add pair.0` mutate tuple elements (assignment targets accept `.N`;
  `starts_assignment_statement` recognizes it; checker validates the type).
- **`for (a, b) in ...` destructuring**: the parser accepts a tuple pattern
  after `for` (stored like `loop` does), the checker declares each name with
  its component type, and codegen emits a Rust tuple pattern.
- **Fixed `for x in xs.enumerate()`**: previously generated the invalid
  `xs.enumerate().iter()`; `gen_for_loop` now mirrors the `loop` lowering
  (`xs.iter().enumerate()`), so the receiver is borrowed and stays usable.
- **Playground**: new Tuples example (index access, nested chains, function
  results, enumerate destructuring, element assignment).
- Verified: 331 workspace tests pass (was 322), clippy/fmt clean, playground
  example runs end-to-end.

## Follow-up pass 3 (2026-08-16, v1.7.6)

Fixes the audit's noted pre-existing limitation: tuple index access.

- **Tuple index access**: `pair.0` and chained `nested.1.0` now parse
  (AST/IR `TupleIndex`), type-check (element type resolved; out-of-bounds and
  non-tuple receivers rejected), and codegen to plain Rust. The lexer is
  context-sensitive after a dot so `t.1.0` lexes as `1`, `.`, `0` like Rust
  instead of a `1.0` float; float literals are otherwise unchanged.
- Verified: 322 workspace tests pass (was 316), clippy/fmt clean, `--ir`
  optimizer path compiles the generated Rust, runtime test runs tuple
  programs end-to-end.

## Follow-up pass 2 (2026-08-16, v1.7.5)

Completes the remaining input stubs and the audit's "other ideas" list:

- **`get --until <delim>` implemented**: reads stdin until the delimiter string
  is found (or EOF) and returns everything before it; the checker warning is
  gone. `get --mask <char>` suppresses terminal echo (best-effort `stty -echo`
  on Unix terminals; plain read on non-Unix or non-terminal stdin).
- **Mini test framework**: `assert(cond)` (panics on false), `pass(msg)`
  (`[PASS] msg`), `fail(msg)` (`[FAIL] msg` + exit code 1), plus `Result`
  accessors `is_ok()`/`is_error()`/`unwrap()`/`unwrap_or(v)` — the
  testing-guide API now type-checks and runs.
- **Checked indexing**: `xs.get(i)` returns `Option<T>` for vectors and
  `Option<char>` for strings (out-of-bounds yields `None` instead of
  panicking); `put` of these prints with `{:?}`.
- **String interpolation**: `"Name: {name}, Age: {age}"` parses into a
  concatenation chain; embedded strings/numbers/bools/chars format in place;
  braces that don't form a parseable expression stay literal.
- **`db_execute(query)` is now real**: it executes the SQL query against a
  shared in-memory SQLite database (`rusqlite`) and returns one string per row
  as `Vec<String>`; the CLI adds `rusqlite` to generated Cargo projects when
  the builtin is used, so CREATE/INSERT/SELECT flows persist across calls. The
  stub warning is gone.
- **Tooling/coverage**: `examples/testing_and_interpolation.poly` demonstrates
  interpolation, checked indexing, and the test helpers; the playground gains
  an "Interpolation & Testing" example; the VS Code TextMate grammar highlights
  `{expr}` interpolation inside double-quoted and `unicode` strings.
- **CI**: new `audit` job runs `cargo audit`.
- Verified: workspace tests pass (incl. new runtime db_execute test), clippy/
  fmt clean, all 21 examples pass `--check`, both doc scripts green, wasm
  rebuilt (380K).

## Follow-up pass (2026-08-16, v1.7.4)

Follow-ups from the v1.7.3 audit-fix pass: runtime execution tests, real
network builtins, and generic substitution at call sites.

- **Runtime execution tests**: the integration suite now compiles *and runs*
  generated programs — line-by-line file reads (`open`/`get_line`/`eof`),
  negative loop steps, plain `get` and `get --as` with piped stdin, Map
  round-trips, and a tokio `spawn` concurrency check. These would have caught
  the v1.7.3 stub bugs (infinite `eof` loop, empty `get_line`, untrimmed `get`).
- **Real network builtins**: `http_get(url)` performs a real HTTP/1.1 GET over a
  tokio TCP connection (URL parsing, raw request, body returned as `Ok`/`Err`);
  `tcp_connect(addr)` establishes a real connection and returns the peer
  address; `spawn <expr>` lowers to `tokio::spawn`. Only `db_execute` (and the
  `--mask`/`--until` flags) remain compile-only stubs with checker warnings.
- **Generic substitution at call sites**: `fn identity<T>(x: T): T` called as
  `identity(42)` now returns `i32` instead of `Unknown`, so mismatched use is
  caught (`var s ustring := identity(42)` errors with `expected String, got
  i32`). Substitution threads through containers (`Vec<T>`, `Map<K, V>`, ...)
  and tuples. Generic bodies stay permissive (`Unknown`), so existing generic
  examples are unaffected.
- **`get` trims stdin**: plain `get` and `get --as <type>` strip the trailing
  newline `read_line` leaves behind, fixing `get` (was returning "Alice\n") and
  `--as i32` parsing (was silently returning 0 on "21\n").

## Audit-fix pass (2026-08-16, v1.7.3)

All items from the 2026-08-15 project review's prioritized follow-up are addressed:

- **Optimizer soundness**: closure-returning functions are excluded from inlining;
  integer comparisons fold to `bool` literals; logical `not` folds only on booleans
  while `~` keeps bitwise semantics. `poly --ir` now verifies the optimized Rust
  compiles before printing, so invalid optimizer output can no longer ship silently.
- **Benchmarks + CI**: `performance_benchmarks.rs` uses comma match syntax; CI runs
  `cargo check --workspace --all-targets`, checks every example with `poly --check`,
  and rebuilds/verifies the checked-in wasm bundle.
- **Runtime APIs**: `open`/`get_line`/`eof` are implemented via `BufReader`;
  `sleep`/`delay`/`exit` lower to real calls; `get --timeout`/`--default`/`--as`/
  `--bytes` are implemented (channel + reader thread, typed parsing) and `get`
  trims the trailing newline. `http_get` does a real HTTP/1.1 GET over tokio TCP,
  `tcp_connect` opens a real connection (returning the peer address), and
  `spawn <expr>` lowers to `tokio::spawn`. Only `db_execute`, `--mask`, and
  `--until` remain stubs (now with checker warnings).
- **Runtime execution tests**: integration tests now compile and *run* generated
  programs — file reads, negative loop steps, `get`/`get --as` with piped stdin,
  Map round-trips, and a tokio `spawn` concurrency check.
- **Match-pattern validation**: unknown names on enum/struct/Result scrutinees are
  rejected instead of silently becoming irrefutable Rust bindings; range patterns
  (`0..=9`) now pass `--check`.
- **Map/Set**: `insert`/`get`/`remove`/`contains_key`/`contains`/`len`/`is_empty`
  type-check and codegen borrows keys; `m[key]`/`m[key] = v` lower correctly;
  keyword method names (`map.get(...)`) parse.
- **Closures**: `var f := |x| x + n; return f` now passes `--check` (`_` behaves as
  unknown; arithmetic on unknown operands is permissive).
- **Loop steps**: negative steps keep magnitude (`10..1 step -2` ->
  `(1..=10).rev().step_by(2)`); constant `step 0` rejected.
- **LSP**: UTF-16-correct hover/completion positions; JSON parser handles surrogate
  pairs.
- **Version metadata**: README/playground now advertise v1.7.3.
- Tests: 13 new checker tests, 7 new optimizer tests, 6 new codegen tests, 4 new
  LSP tests; all 20 example files pass `poly --check`; the wasm was rebuilt (364K).

## Explicit loop variables (2026-08-14)

- `loop` now requires the binding name immediately after the colon, for example
  `loop value 1..3, 7, 19..20` and `loop item in items`.
- The explicit variable is carried through the parser AST, intermediate representation,
  checker, optimizer, and Rust codegen; the old implicit `i`/`j` and collection-name
  heuristics were removed.
- `loop` ranges are inclusive at both endpoints: `1..3` produces `1, 2, 3` and
  lowers to Rust `1..=3`; ordinary non-loop range expressions keep their existing
  exclusive `..` behavior.
- Added parser, checker, and codegen regression coverage and updated examples,
  grammar, cheatsheet, README, guides, and playground source.

## Status

All items in this log are **complete and verified**:

- Workspace build: 0 errors / 0 warnings
- Workspace tests: all pass (20 suites, incl. 34 runtime integration tests)
- Clippy (`--workspace --all-targets`): 0 warnings
- `cargo fmt --all -- --check`: clean
- `scripts/check_markdown.py`: passes (tilde fences, no triple backticks)
- `scripts/check_poly_examples.py`: passes — 538 blocks, 193 complete blocks
  type-check and compile, 345 marked fragments, 0 unmarked failures
- All `examples/*.poly` and `tests/*.poly` pass `poly --check`
- Playground wasm rebuilt (396K) and smoke-tested in Node against the real
  ABI; LSP verified over stdio with the new syntax; VS Code grammar updated

## Higher-order functions (2026-08-13, v1.7.2)

- **Functions can return closures**: `fn make_adder(n: i32): |x: i32| i32` parses,
  `check_return` checks the returned closure literal against the declared
  signature (untyped parameters inherit the declared types), and codegen lowers
  the return type to `impl Fn(i32) -> i32` and emits returned closures with
  `move` so they may capture locals. Closures assigned to a variable and then
  returned are also identified ahead of code generation and emitted with
  `move`. Verified end-to-end: `make_adder(5)(10)` prints `15`,
  `make_adder(100)(1)` prints `101`.
- **Vec `map`/`filter`/`reduce` methods**: `xs.map(|x| x * 2)`,
  `xs.filter(|x| x % 2 == 0)`, `xs.reduce(0, |acc, x| acc + x)`. The checker
  derives the callback signature from the element (and accumulator) types and
  rejects non-function callbacks, wrong parameter counts, and non-`bool` filter
  predicates. Codegen emits `iter().cloned().map/filter/fold(...)` so the
  receiver stays usable; the filter predicate derefs its single parameter.
- **Docs/examples**: `examples/higher_order_functions.poly` (passes `--check`
  and runs), a 7th playground example (`hof`) covering all three features, and
  a README section. The playground demo transpiler now lowers closure-typed fn
  signatures to `impl Fn`.
- Verified: 9 new tests (7 checker, 2 codegen); the wasm was rebuilt and all 7
  playground examples transpile through the real binary. Version bumped to 1.7.2.

### Follow-up: vector printing, string HOFs, and sort_by

- **`put` of vectors prints with `{:?}`**: array literals, vector variables
  (typed or inferred, tracked in a new `vec_scopes` mirroring `string_scopes`),
  and `map`/`filter`/`sort_by`/`split` results now print with debug formatting
  instead of failing to compile (`put xs.map(|x| x * 2)` prints `[2, 4, ...]`).
  File writes (`>`, `>>`) format vectors the same way.
- **Strings support `map`/`filter`/`reduce`** over their characters:
  `"hello".map(|c| c)` yields `Vec<char>`; codegen lowers to `.chars().map/filter/fold`.
- **`sort_by` returns a sorted copy**: `xs.sort_by(|a, b| a > b)` — the checker
  validates a two-parameter boolean comparator, and codegen emits a clone +
  `v.sort_by` wrapper that derefs the references and maps the boolean to
  `Ordering`. Sorting a string is rejected by the checker.
- 6 new tests (3 checker, 3 codegen); `examples/higher_order_functions.poly`
  and the playground `hof` example now demonstrate vector printing, `sort_by`,
  and string `map`. The wasm was rebuilt again (340K).

## Closure type annotations (2026-08-13, v1.7.1)

- **Closure type annotations in parameter positions**: `fn apply(f: |x: i32| i32, v: i32): i32`
  now parses. `parse_type` gained a `Pipe` branch that accepts `|name: type, ...| return_type`
  (parameter names optional, e.g. `|i32| i32`) and maps it to `TypeAnnotation::Function`,
  which already flowed through the generator, codegen (`fn(i32) -> i32`), and checker.
- **Closure literals are checked against the expected signature**: `check_call` resolves the
  callee's declared parameter types up front and `check_argument` checks closure-literal
  arguments against them, so untyped literals inherit the declared types:
  `apply(|x| x * 2, 21)` type-checks. Return-type mismatches (`expected fn(i32) -> i32,
  got fn(i32) -> String`) and arity mismatches are rejected.
- **Function-type compatibility**: `compatible` gained a `Function`/`Function` arm that
  compares params and return structurally, so typed closures stored in variables
  (`var double := |x: i32| x * 2; apply(double, 21)`) pass as function-typed arguments.
- Verified end-to-end: `--check` passes, generated Rust builds and runs (`combine(|a, b| a + b, 2, 3)`
  prints `5`), and the playground wasm was rebuilt (332K) with all 6 examples transpiling.
- **Array iteration is confirmed supported**: `for x in xs` over `Vec<T>` and `String` already
  inferred element types in the checker; added explicit tests and removed it from the known
  limitations list.
- Version bumped to 1.7.1 with matching CHANGELOG entries.

## Bug-fix pass (2026-08-13)

Audit fixes landing with v1.7.0:

- **`while` loops now allow `break`/`continue`**: the checker only bumped
  `loop_depth` for `for`/`loop` ranges, so valid `while ... break` programs
  failed `--check`. The checker now treats if-expressions without an else
  block (the parser's `while` encoding) as loops while checking the body.
- **Nested functions now type-check**: `fn` inside a function body is
  registered as a callable and its body is checked, so `inner(x)` calls from
  the enclosing body no longer report `unknown function`.
- **Builtin `Option`/`Some`/`None` support in the checker**: value
  construction (`Some(42)`, `None`), bare `None,` patterns, and
  `Some(v),` patterns all type-check against `Option<T>` scrutinees;
  mismatches still error.
- **`Map<K,V>`/`Set<T>` empty initializers emit `HashMap::new()`/
  `HashSet::new()`** instead of `vec![]`, so the documented
  `var m Map<ustring, i32> := []` compiles.
- **REPL multi-line input works**: statements that open a block
  (`fn`/`if`/`while`/`for`/`loop`/`match`/`struct`/`enum`/`trait`/`impl`)
  stay buffered until the matching `end <keyword>`, and trailing-`\`
  continuation markers are stripped before parsing (previously the `\`
  reached the lexer and every multi-line entry failed).
- **`poly --check` verifies async programs**: `#[tokio::main]` output is now
  checked in a temporary Cargo project with tokio declared, instead of plain
  `rustc` (which could not resolve the crate). `examples/async_await.poly`
  now passes `--check`.
- **Version bumped to 1.7.0** to match the CHANGELOG (CLI/REPL previously
  reported 1.6.0).
- Rebuilt `playground/poly.wasm` with the fixed checker (332K).

All 20 repo examples (including `async_await.poly`) now pass `poly --check`.

## Completed work

### 1. Span-precise AST

- Top-level statements wrapped in `Spanned<Statement>` with byte spans computed
  from parser token positions (underflow-guarded).
- Nested statement blocks (function bodies, if/match/loop blocks, module bodies,
  unsafe blocks) wrapped in `Spanned<Statement>` via a `Block` alias, so byte
  spans exist for every block in the AST.
- Wired through:
  - `--source-map` registers symbols at exact declaration columns.
  - LSP type-check diagnostics point at the offending statement via
    `statement_symbol_range` instead of scanning source text.
  - LSP positions now use UTF-16 code units per the LSP spec (was counting chars).
- Locked in by `statement_spans_cover_source` test in poly-parser.

### 2. Real `for` loops (end-to-end)

Previously the parser **discarded** the for-loop body (`let _body = ...`).
Now:

- New `ForLoop` AST node (`variable` / `iterable` / `body`) in poly-parser.
- New intermediate-representation variant mapped by the generator.
- Codegen emits idiomatic Rust: `for i in 0..5 { ... }`.
- Optimizer folds the loop body.
- Type checker handles `for` loops; they pass `--check`.
- Macro substitution (`substitute_expression`) handles `ForLoop`.

### 3. Type-checker gaps fixed

- `Type::method(...)` associated-function calls resolve against struct methods.
  Arity is computed correctly for `self` receivers via a new
  `FunctionSignature.has_self` field (the parser declares `self` params
  untyped, so the checker can detect it by name).
- Calling closures stored in variables (`var square := |x| x * x; put square(4)`)
  now type-checks via scope lookup.
- Verified: repo examples and playground examples pass `--check`.

### 4. Web playground: real compiler in the browser

- New dependency-free `poly-wasm` crate exposing `poly_alloc` / `poly_free` /
  `transpile` / `result_*` / `free_result` as `#[no_mangle] extern "C"` exports.
- Playground loads `playground/poly.wasm` and runs the real transpiler, with a
  JS demo fallback when WebAssembly is unavailable.
- Added `compiler/scripts/build_playground_wasm.sh` to rebuild the bundle.
- Playground examples upgraded to the now-supported constructs: `for` loops,
  called closures, and structs with `impl` methods + associated functions
  (`Point::new(...)`, `p1.distance_sq(p2)`).

#### Wasm bundle size: 551KB -> 328KB

- Size optimizations scoped to the wasm build only via `--config` in the build
  script (`opt-level = "z"`, LTO, `codegen-units = 1`, `strip`,
  `panic = "abort"`). The CLI and LSP keep default release settings.

#### Bugs caught during wasm work

- **libc interposition SIGSEGV**: exports were named `alloc`/`free`, colliding
  with libc on native test binaries; renamed to `poly_alloc`/`poly_free`.
- **Pointer truncation**: result block stored `ptr as u32`, breaking native
  64-bit tests; now stores native `usize` fields (works on wasm32 and 64-bit).
- **wasm-only compile error**: `read_usize` used a fixed 8-byte buffer; fixed
  with `[u8; PTR_SIZE]`.
- Added 3 native round-trip tests (Rust output, type errors, unicode) that
  would have caught both bugs instantly.

### 5. VS Code extension (`vscode/`)

- TextMate grammar (`syntaxes/poly.tmLanguage.json`, scope `source.poly`):
  keywords, types, strings, comments, numbers, I/O commands, and
  function/struct/enum/trait/impl/variable scopes.
- Language configuration: line comments (`#`), bracket pairs, indentation rules
  for `if/for/while/loop/match/fn/struct/...` blocks.
- Language-client extension (`client/extension.js`) that launches `poly-lsp`
  with diagnostics, completion, hover, and document symbols; a
  `Poly: Restart Language Server` command; and a `poly.lsp.path` setting with a
  real binary-existence warning.
- `vscode-languageclient` is in `dependencies` so packaged `.vsix` builds work.

### 6. Language server (poly-lsp) documentation

- Full section in `POLY_INTEGRATION_GUIDE.md`: features table (diagnostics /
  completion / hover / symbols), build instructions, ready-to-paste VS Code and
  Neovim config snippets, and a pointer to the shipped VS Code extension.

### 7. Docs & metadata

- `CHANGELOG.md`: 1.7.0 entries for all of the above.
- `README.md`: project structure fixed (was mangled) and updated with
  `poly-wasm`, `poly-lsp`, and `vscode/` entries.

## Files touched (summary)

compiler/Cargo.toml
compiler/scripts/build_playground_wasm.sh
compiler/crates/poly-parser/src/ast.rs
compiler/crates/poly-parser/src/parser.rs
compiler/crates/poly-transpiler/src/checker.rs
compiler/crates/poly-intermediate-representation/src/intermediate_representation.rs
compiler/crates/poly-intermediate-representation/src/generator.rs
compiler/crates/poly-intermediate-representation/src/codegen.rs
compiler/crates/poly-intermediate-representation/src/optimizer.rs
compiler/crates/poly-wasm/Cargo.toml            (new)
compiler/crates/poly-wasm/src/lib.rs             (new)
playground/poly.wasm                              (rebuilt bundle)
playground/index.html
vscode/package.json                               (new)
vscode/language-configuration.json                (new)
vscode/syntaxes/poly.tmLanguage.json              (new)
vscode/client/extension.js                        (new)
vscode/client/check-deps.js                       (new)
vscode/README.md                                  (new)
POLY_INTEGRATION_GUIDE.md
CHANGELOG.md
README.md
PROGRESS.md                                        (this file)

## Known limitations / future work

- `^` is a bitwise operator, not exponentiation; float powers need a library
  call or `sqrt`-style helper.
- `Type::method(receiver, args)` (explicit-receiver call via `::`) hits the
  associated-function arity path; the error message can be confusing.
- The playground wasm could shrink further with `wasm-opt` if installed.

## Project review (2026-08-15)

### Verified working

- `cargo test --workspace -- --test-threads=1` passes across the workspace (260 listed test cases, including parser recovery,
checker, IR, LSP, WASM native round trips, and integration tests).
- `cargo clippy --workspace --all-targets -- -D warnings` passes.
- `cargo fmt --all -- --check` passes.
- `scripts/check_markdown.py` passes: 35 Markdown files and 1,252 tilde fence markers.
- `scripts/check_poly_examples.py` passes: 537 Poly blocks, 378 complete examples parsed, 159 marked fragments, and 0 unmarked
parse failures.
- Every current `examples/*.poly` file passes `poly --check`, including `higher_order_functions.poly` and `async_await.poly`.
- The parser/checker/codegen support explicit loop bindings, inclusive ranges, collection iteration, closures, function-typed
parameters and return values, vector/string higher-order methods, `Option`, nested functions, async syntax, LSP features, and
the native WASM ABI tests.

### Verified failures and risks

- `cargo test --workspace --all-targets` fails because `poly-cli/benches/performance_benchmarks.rs` still contains retired `=>`
match-arm syntax. CI currently runs workspace tests without `--all-targets`, so this regression is not caught.
- The optimized `--ir` path can emit invalid Rust for closure-returning functions: inlining `make_adder` loses the captured
`n`.
The optimizer also folds boolean comparisons into integer literals and the IR codegen maps bitwise-not to logical-not.
- Runtime APIs including `http_get`, `tcp_connect`, `db_execute`, `delay`, `eof`, and `get_line` are placeholder
implementations; generated file/input operations use `unwrap()` and can panic. `spawn` lowers to `spawn_task` without a
complete
visible runtime implementation.
- Generic type checking is permissive: generic type variables are commonly represented as `Unknown`, generic substitutions are
not inferred at call sites, and generic bounds are not semantically validated.
- Source-map line mappings remain best-effort heuristics, despite precise statement spans being available in the AST.
- LSP diagnostics convert to UTF-16, but hover/completion position handling still uses character indexes; non-ASCII text can
therefore produce incorrect locations. The custom JSON parser also lacks full surrogate-pair escape handling.
- `README.md` and `playground/index.html` still advertise v1.6.0 while the compiler workspace is v1.7.2.
- CI does not rebuild/verify the checked-in WASM bundle, run browser tests, package the VS Code extension, or execute benchmark
targets.

### Prioritized follow-up

1. Update benchmark fixtures to comma match syntax and add `--all-targets` to CI.
2. Disable unsafe optimizer inlining for closures/generics/async functions and compile-check optimized output; fix boolean
constant folding and bitwise-not codegen.
3. Decide which runtime APIs are supported versus experimental, then implement them or reject them during checking.
4. Synchronize version metadata and add WASM/VS Code artifact validation to CI.
5. Implement generic substitution/bound checking, UTF-16-safe LSP positions, and source-location propagation through the IR.
6. Add runtime tests for higher-order functions, async behavior, file errors, generic misuse, and optimized output.
