# Poly Backend Defects

**Status:** all three defects are **fixed** in the development tree (2026-12-04,
after 2.0.0-preview.23 and shipping in 2.0.0-preview.24). Each entry keeps the original repro and observed output,
then records the fix, the code that changed, and the regression test that covers
it.

Three defects were found while compiling one sieve program for every backend.
The full experiment is in
[POLY_TARGET_EXPERIMENT_SIEVE.md](POLY_TARGET_EXPERIMENT_SIEVE.md); the working
variants and the runner that asserts their output are in `tests/sieve/`, and
the same files are kept in `~/Coding/Poly/Primes/`.

Severity is judged by cost to a user writing ordinary Poly: all three turned
valid programs into confusing compiler or gcc errors.

| ID | Target | Symptom | Severity | Status |
| --- | --- | --- | --- | --- |
| DEF-1 | `c` | plain `get` into an integer emits a `char *` assignment | high | fixed |
| DEF-2 | `c` | bare `return` in `main` emits `return;` in `int main(void)` | medium | fixed |
| DEF-3 | `asm` | module-level `const` is not resolved | medium | fixed |

## DEF-1 — `c`: plain `get` into an integer does not compile

The C backend lists plain `get` as supported, and it is for strings, but reading
into an integer assigned the line buffer to the declared type with no conversion.
The emitted line was `int32_t n = __poly_get_line("");`, which gcc rejects twice.

~~~poly
fn main()
    var n i32 := get
    put n
end fn
~~~

~~~bash
poly --target c --check get_int.poly
~~~

~~~text
c compilation error: check.c: In function 'main':
check.c:34:17: error: initialization of 'int32_t' {aka 'int'} from 'char *' makes integer from pointer without a cast [-Wint-conversion]
check.c:35:14: error: format '%s' expects argument of type 'char *', but argument 2 has type 'int32_t' {aka 'int'} [-Werror=format=]
~~~

`get_expression` in `compiler/crates/poly-c-codegen/src/lib.rs` (around line 370)
always returns the `char *` call; nothing downstream narrowed it to the declared
type. `var s string := get` compiled and printed correctly, so the fault was
specific to non-string destinations.

Expected: either parse the line into the declared type (the Rust target does) or
reject the construct with the usual "use a #c helper" guidance, as the same
function already does for file sources and flags.

**Fixed:** the second option, because `__poly_get_line` returns `char *` and the
backend has no integer parser to narrow it with. A new
`reject_get_as_non_string` helper checks the destination type in
`VarDeclaration`, `LetDeclaration`, and `Assignment`, so the program above now
fails at transpile time instead of inside gcc:

~~~text
Transpile error: C backend `get` reads one line of text, so `n` cannot hold it as `int32_t`; declare it as a string and parse it in a #c helper (e.g. strtol)
~~~

The assignment form (`n := get`) is rejected the same way, with the message
omitting the `as <type>` clause. A string destination is still accepted.

Regression test: `rejects_get_into_a_non_string_destination` in
`poly-c-codegen`.

**Approach:** read as a string and parse in a `#c` block — `Sieve-c.poly` uses
`strtol` there, which is now the only supported way to read a number.

## DEF-2 — `c`: bare `return` in `main` emits `return;` in `int main(void)`

~~~poly
fn main()
    put "x"
    return
end fn
~~~

~~~bash
poly --target c --check ret.poly
~~~

~~~text
c compilation error: check.c: In function 'main':
check.c:14:5: error: 'return' with no value, in function returning non-void [-Wreturn-mismatch]
~~~

The statement emitter wrote `return;` whenever the return value was absent
(`compiler/crates/poly-c-codegen/src/lib.rs`, around line 976) without asking
what the enclosing function returns. Poly's `main` returns nothing, so a bare
`return` is the natural way to leave early — precisely what the sieve does on
invalid input.

Expected: lower a bare `return` inside `main` to `return 0;`, or elide it.

**Fixed:** the backend now tracks the C return type of the body it is rendering
in `current_return_type`, set and restored around `function()`. A bare `return`
emits `return;` only when that type is `void` and `return 0;` otherwise, so the
program above compiles and exits with status 0.

Regression test: `bare_return_emits_the_zero_value` in `poly-c-codegen`.

**Approach:** `Sieve-c.poly` now uses the bare `return` in its invalid-input
branch, which is shorter than the earlier `if`/`else` restructure.

## DEF-3 — `asm`: module-level `const` is unresolved

~~~poly
const COUNT := 10

fn main()
    put COUNT
end fn
~~~

~~~bash
poly --target asm --emit-asm module_const.poly
# Error: Undefined variable `COUNT`
~~~

`compiler/crates/poly-asm-codegen/src/lib.rs` handled
`Statement::ConstDeclaration` at function scope, but a module-level `const` never
enters a stack frame, so every later lookup fell through to `Undefined variable`.
The const is declared before `main` and is visible to every other backend.

The same `const` **inside** `main` always worked:

~~~poly
fn main()
    const COUNT := 10
    put COUNT
end fn
~~~

This one was easy to miss because `--check` then defaulted to the Rust backend:
a bare `poly --check module_const.poly` reported `rust code compiles` and never
touched the assembly emitter. At the time only the target-named invocation
reported the fault, since `--check` runs the selected backend rather than
short-circuiting it:

~~~bash
poly --check module_const.poly               # now: Error: --check needs an explicit --target ...
poly --target asm --check module_const.poly  # before the fix: Error: Undefined variable `COUNT`
~~~

A bare `--check` is now rejected, so this class of mistake fails loudly instead
of validating the wrong backend.

Expected: module-level constants folded the same way as function-scope ones.

**Fixed:** pass 0 folds module-level `const` declarations whose value is an
integer or boolean literal (optionally negated) into a new `module_const_ints`
table, which `emit_expr`'s identifier lookup consults before reporting an
undefined variable. Each use materialises a `__const_<name>` slot holding the
literal, so `put COUNT` now emits `movq $10, -8(%rbp)` and no error.

Regression test: `module_level_const_resolves_inside_functions` in
`poly-asm-codegen`, which checks both `movq $10, -` and the negated
`movq $-3, -`.

**Approach:** `Sieve-asm.poly` declares `const PRIME_COUNT := 10` at module level
and uses it inside `main`, so the variant doubles as the end-to-end regression
test.

## Regression coverage

- Inline tests: the three named tests above live beside the emitters in
  `poly-c-codegen` and `poly-asm-codegen`.
- End-to-end: `tests/sieve/` holds the six variants plus `run-sieve-tests.sh`
  and `run-sieve-asm.sh`. The runner builds each variant in a temporary
  directory and asserts the primes it prints (10 checks: `n = 10` for every
  runnable target, the invalid-input message on `rust`/`c`/`goose`/`subleq`, and
  the 25-prime JS case).
- CLI: `compiler/crates/poly-cli/tests/asm_check_tests.rs` proves `--target asm
  --check` runs the emitter (an assembly-only file redirect fails it) and that
  the same path accepts a module-level `const`, so the check cannot silently
  drift from `--emit-asm`.
- CI: `.github/workflows/ci.yml` runs the runner on Linux against the release
  binary. The runner resolves `POLY` to an absolute path before changing
  directory and skips targets whose toolchain (`cargo`, `node`, `goose`) is
  absent, so the step stays portable. Rattle has its own CLI coverage in
  `compiler/crates/poly-cli/tests/rattle_target_tests.rs` and no variant in the
  sieve runner.

## Not defects, but limits worth knowing

These are documented backend scope, not bugs, and they are the real reason the
sieve is not portable:

- `c` has no vectors or arrays; `asm` supports fixed-size arrays
  (`var a := [1, 2, 3]`) and growable vectors over a static bump arena;
  `subleq` supports fixed-size arrays but not growable vectors; `js` has
  fixed-size array literals but no `.push`; only `rust` has a heap-backed
  growable buffer.
- `js` refuses `get` as browser-hostile and `goose` has no `get` at all, so only
  `rust`, `c` (via `#c`), and `subleq` read stdin.
- `subleq` collapses values to one cell and inlines functions, so an early
  `return` is rejected there rather than supported.
- `rattle` reuses the Rust backend surface and has no sieve variant, so this
  list adds no separate Rattle entry; see
  [POLY_RATTLE_BLOCKS.md](POLY_RATTLE_BLOCKS.md).
