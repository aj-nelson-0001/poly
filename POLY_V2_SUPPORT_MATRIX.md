# Poly v2 Support Matrix

**Status:** Frozen preview contract, current through `2.0.0-preview.24`

This matrix is the implementation contract for the current Rust, C, assembly, JavaScript, Goose, Rattle, and SUBLEQ targets. A
construct marked `Parsed` may exist in the parser and AST without being runnable on every backend. The Goose, Rattle, and
SUBLEQ targets have their own backend documents, [POLY_GOOSE_BLOCKS.md](POLY_GOOSE_BLOCKS.md),
[POLY_RATTLE_BLOCKS.md](POLY_RATTLE_BLOCKS.md), and [POLY_SUBLEQ_BLOCKS.md](POLY_SUBLEQ_BLOCKS.md); their summaries and rules
are appended below rather than given a column in every row.

**No-heap direction:** array literals default to fixed-size arrays (`[T; N]`); `push`/`pop`/`clear`/`reserve` are
rejected on them. Explicit `Vec<T>`, `Map<K, V>`, `Set<T>`, `bytes`, `string`, and `ustring` still lower to heap-backed
Rust types and are being replaced by fixed-size forms. `map` and `filter` on a fixed array still collect into a `Vec` in
the current Rust backend.

## Target Summary

| Area | Rust target | C target | Asm target | JS target | Notes |
|---|---|---|---|---|---|
| Default target | Yes | No | No | No | Rust is selected unless `--target c`, `--target asm`, `--target js`, `--target goose`, `--target rattle`, or `--target subleq` is supplied. `--check` is the exception: it requires an explicit `--target` and rejects a bare invocation. |
| Native validation | `rustc` or temporary Cargo project | C11 compiler | GNU assembler + linker | `node --check` + execution | `POLY_CC` selects the C compiler for CLI checks/builds. The asm target emits and assembles x86-64 `.S` sources on Linux. The JS target emits ES2020 with no runtime dependencies. |
| Foreign block | `#rust` | `#c` | `#asm` | `#js` | Blocks are top-level, opaque, and emitted verbatim. |
| Explicit foreign signature | `extern rust fn ...` | `extern c fn ...` | `extern asm fn ...` | `extern js fn ...` | Signature is checked by Poly and never emitted. |
| External dependencies |`dep name = "version"` | Rejected with a warning | Rejected with a warning | Rejected with a warning | `dep` declarations are Rust-target only: `--project` emits them into `Cargo.toml` and `--check` resolves them via a temporary Cargo project. The C, asm, JS, Goose, Rattle, and SUBLEQ backends warn that `dep` statements are ignored. |
| C++ | Rejected | Rejected | Rejected | Rejected | `#cpp` remains reserved; no C++ backend exists. |

## Language Surface

| Construct | Rust | C | Asm | JS | Notes |
|---|---:|---:|---:|---:|---|
| Scalar declarations and assignment | Yes | Yes | Limited | Yes | Primitive values and inferred scalar declarations. |
| Boolean rendering (`put`, `.to_string()`, concat) | Yes | Yes | Yes | Yes | All targets render `true`/`false` text (the C/asm 1/0 output was normalized to the Rust reference behavior). C uses `poly_bool_str`; asm uses `_print_bool`/`_bool_to_string`. |
| Constants and `let` | Yes | Yes | Limited | Yes | C uses native `const`/local declarations. |
| Arithmetic, comparison, logical, bitwise operators | Yes | Yes | Limited | Yes | C uses C11-compatible scalar expressions; integer `/` truncates via `Math.trunc` in JS. Integer overflow is defined on every target: default-width (`i32`) arithmetic wraps two's-complement (rust emits `wrapping_*`, JS masks with `\| 0`, C and asm wrap naturally at 32 bits), and division/modulo by `-1` is guarded in both widths (`INT_MIN / -1` is `INT_MIN`, mod is `0` — no SIGFPE). Declared-`i64` arithmetic stays exact 64-bit on rust/C/asm; JS is exact to the 2^53 double limit. Big integer literals (outside i32) are i64-class on every target. |
| Strings and string concatenation | Yes | Yes | Yes | Yes | All targets support `+` concat in value and `put` position plus `.len()`. C materializes concat with an emitted `poly_concat` helper and `to_string()` on scalars with `poly_int_to_string`/`poly_float_to_string`; asm carves results from a static bump arena (`_str_arena`). String interpolation lowers to concatenation on every target. Asm accepts only `.len()` and integer `.to_string()` method calls; others (including float `.to_string()`) are rejected with guidance. The Rust string lowering is still heap-backed (`String`, `push_str`, `format!`) pending the fixed-size slice. |
| `put`, `error`, `warn`, `info` |Yes | Yes | Limited | Yes | C supports scalar output and diagnostics; JS maps the diagnostics to `console` streams. |
| File output redirects | Yes | No | No | No | C must call a `#c` helper. |
| `get`, stdin, file input | Yes | Limited | No | No | C supports plain `get` (with optional prompt) via an emitted runtime helper; file input and input flags need a `#c` helper. JS rejects all stdin input as browser-hostile. |
| Typed input flags |Yes | No | No | No | `--as`, `--default`, `--mask`, `--until`, `--timeout`, and `--bytes` are Rust runtime behavior. |
| `if`/`else` | Yes | Yes | Limited | Yes | |
| `while` | Yes | Yes | Limited | Yes | |
| Infinite loops | Yes | Yes | Limited | Yes | |
| Inclusive numeric loops | Yes | Yes | Limited | Yes | C currently supports one numeric range per loop. `step` is supported everywhere: literal steps fix the direction at compile time, and variable steps dispatch on the step's runtime sign (a zero step terminates) — identical iteration semantics on every target. |
| Multi-range loops | Yes | No | No | No | C and JS reject multiple range parts. |
| Collection loops | Yes | No | No | Yes | C and asm require a numeric range loop. JS lowers `loop x in` to `for...of`. Goose supports collection loops over fixed-size arrays and strings. |
| `break`/`continue` | Yes | Yes | Limited | Yes | |
| Simple Poly functions | Yes | Yes | Limited | Yes | C functions cannot be async or generic. |
| `requires { <condition> }` contracts | Yes | No | No | No | Rust-target only. Each condition must be `bool`; Rust checks it with `assert!` on entry and may elide array bounds checks it proves. Other targets reject the clause. |
| Structs | Yes | Plain only | Yes | Plain only | C rejects methods and generics; struct literals lower to C99 compound literals. Asm supports program-scope structs: field access, struct-literal variables, struct parameters (passed by reference), and struct-returning functions. JS supports plain structs as factory-style constructor functions; methods and generics are rejected. |
| Enum declarations and variant values | Yes | Limited | Limited | No | C emits `typedef enum` with qualified enumerators; simple variants work in expressions and `match` patterns, payload-carrying variants are rejected. Asm supports unit variants in expressions and `match`; payload-carrying variants are rejected. |
| Traits, impls, modules, aliases | Yes | No | No | No | Use a foreign helper or the Rust target. |
| Generics | Yes | No | No | No | C rejects generic Poly declarations. |
| Closures and higher-order operations | Yes | Limited | No | No | C compiles non-capturing closures (static function + typed pointer); capturing closures are rejected with guidance. |
| Tuples | Yes | Yes | No | Yes | C tuples are anonymous structs with `_N` fields; `.N` index access, nesting, and match over them are supported. JS tuples lower to arrays with `.N` index access. |
| `match` statements |Yes | Limited | No | Yes | C lowers literal, wildcard, range, and identifier arms to an if/else-if chain; structured patterns and guards are rejected. JS lowers literal, wildcard, and unit-enum arms to `switch`. |
| `match` expressions (value position) | Yes | Limited | Limited | Limited | Every target supports literal and wildcard arms in initializers and other value positions. C lowers to a ternary chain (also range and unit-enum patterns; qualified `Enum::Variant` patterns only — the C subset cannot resolve bare variant names) and aborts on an unmatched scrutinee, mirroring the Rust target's panic. JS lowers to an IIFE `switch` (unit-enum patterns subject to the JS enum row) and throws on an unmatched scrutinee. Asm treats the last arm as always-matching. Block arms and guards are rejected in value position on C/JS/asm. |
| `Option`/`Result` | Yes | No | No | No | |
| Vectors and arrays | Yes | No | Limited | Limited | Array literals default to fixed-size arrays (`[T; N]`); `push`/`pop`/`clear`/`reserve` are rejected on them. Explicit `Vec<T>` is heap-backed. Asm supports fixed-size array declarations (`var a := [1, 2, 3]` or `var a [i32; 3] := [1, 2, 3]`) with indexed loads and `a[i] := v` stores; growable vectors use a static bump arena. JS supports array literals and iteration. |
| Async/await and task spawning | Yes | No | No | No | Rust uses Tokio where required. |
| SQLite `db_execute` | Yes | No | No | No | Generated Rust projects add `rusqlite` automatically. |
| Network helpers | Yes | No | No | No | Rust helpers use Tokio TCP. |
| LSP and VS Code tooling | Target-neutral | — | — | — | The language server analyzes Poly syntax and checker behavior, not foreign bodies. |

The asm column reflects the narrow Linux x86-64 subset documented in the release notes: only constructs the backend can emit
without a cross-language runtime representation are marked, and everything else is rejected with guidance.

## Goose Target Summary

The Goose backend (`--target goose`) is the fifth target: it lowers Poly orchestration to Goose source that passes `goose
check` and runs under `goose run`, with `#goose ... #endgoose` blocks copied verbatim at file scope and `extern goose fn ...`
declarations checked by Poly but never emitted. Its surface follows the JS column plus vector literals and mutators; explicit
`Vec<T>` is heap-backed in the Rust target, while fixed-size arrays are the
default. A compact row-by-row scope, the type mapping, the rejection list, and
the toolchain fallback behavior are maintained in
[POLY_GOOSE_BLOCKS.md](POLY_GOOSE_BLOCKS.md) against the implementation in `compiler/crates/poly-goose-codegen/src/lib.rs`.
Like the columns above, every rejection names the limitation and the matching `#goose` escape hatch, so nothing lowers to a
placeholder silently.

## Rattle Target Summary

The Rattle backend (`--target rattle`) is a Rust dialect: it reuses the Rust
code generator, writes `.rt` files with a `#![dialect(Rust)]` marker, and keeps
`#rattle ... #endrattle` blocks and `extern rattle fn ...` declarations under
the Rattle name. Its surface matches Rust except that `requires` contracts are
rejected. `--check` runs `rattle check`, with `POLY_RATTLE` as the override; a
default build warns when the toolchain is missing. See
[POLY_RATTLE_BLOCKS.md](POLY_RATTLE_BLOCKS.md).

## SUBLEQ Target Summary

The SUBLEQ backend (`--target subleq`) is the sixth target: it lowers a scalar, loop-friendly Poly subset to SUBLEQ assembly,
assembles it to 64-bit cell image, and runs it in a VM embedded in the compiler, so it needs no external toolchain.
`#subleq ... #endsubleq` blocks are appended verbatim after the generated halt. Fixed-size integer arrays are supported
(`var a := [1, 2, 3]` or `var a [i32; 3] := [1, 2, 3]`, indexed loads, `a[i] := v` stores) by patching the operand word of a load or store
instruction, since SUBLEQ has no indirect addressing; indexes are not bounds-checked. There is no general-purpose type
mapping: every integer annotation collapses to one 64-bit cell. The generator folds constant expressions, updates
self-assignments in place, specializes constant multiplication and division, and the embedded VM reads stdin before
execution and buffers stdout until the program halts. `requires` contracts are rejected on this target. The full supported surface, type mapping, rejection list, and
diagnostic behavior are maintained in [POLY_SUBLEQ_BLOCKS.md](POLY_SUBLEQ_BLOCKS.md) against the implementation in
`compiler/crates/poly-subleq-codegen/src/`.

## Foreign Interface Rules

Opaque foreign calls remain supported for compatibility:

~~~poly fragment
#c
int double_value(int value) { return value * 2; }
#endc

fn main()
    var result i32 := double_value(21)
    put result
end fn
~~~

Use an explicit declaration when Poly-side argument and return checks are desirable:

~~~poly fragment
extern c fn double_value(value: i32): i32

#c
int double_value(int value) { return value * 2; }
#endc

fn main()
    var result i32 := double_value(21)
    put result
end fn
~~~

Rules:

- `extern rust fn`, `extern c fn`, `extern asm fn`, `extern js fn`, `extern goose fn`, and `extern rattle fn` declarations must be top-level.
- The target name must match the selected backend; declarations for other targets are removed before checking and generation.
- Explicit declarations validate arity and Poly-visible types.
- The native compiler remains authoritative for the foreign definition, ABI, pointer layout, ownership, lifetimes, calling
convention, and target-specific types. For the JS target the browser or Node runtime is authoritative.
- An explicit declaration does not emit a duplicate prototype or function body.
- By default, existing calls without an explicit declaration remain permissive and are validated by `rustc` or the C compiler.
`poly --strict` rejects such calls at check time instead; use it in CI when every foreign call should be declared.

## Unsupported Behavior

Unsupported target constructs fail with a diagnostic during `--check` or generation. They must not silently lower to
placeholder
values. The preview intentionally prefers a clear rejection and a foreign helper boundary over an invented cross-language
runtime representation.

## Verification Contract

The repository CI must run:

~~~bash
python3 scripts/check_markdown.py
python3 scripts/check_poly_examples.py --poly-bin compiler/target/release/poly  # every markdown file, as CI runs it
cd compiler
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace -- --test-threads=1
cargo check --workspace --all-targets
~~~

The C target is additionally checked and executed on every supported CI operating system with `POLY_CC` set to the platform
compiler. The asm target fixture (`tests/extern_asm_deref.poly`) is checked, compiled, executed, and its output verified on
Linux.
