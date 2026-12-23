# Poly 2.0 Preview Migration Guide

Poly 2.0 preview keeps the compact orchestration syntax and adds explicit target selection. Rust remains the default target; C
is available as a documented C11 subset. Assembly, JavaScript, Goose, Rattle, and SUBLEQ targets are also selectable with `--target
asm`, `--target js`, `--target goose`, `--target rattle`, and `--target subleq`.

Array literals default to fixed-size arrays (`[T; N]`); `push`/`pop`/`clear`/`reserve` are rejected on them. Explicit
`Vec<T>`, `Map<K, V>`, `Set<T>`, `bytes`, `string`, and `ustring` remain heap-backed and are being replaced by fixed-size
forms.

## Target Selection

Use the target flag when a source file contains definitions for more than one backend:

~~~poly fragment
#rust
fn double_value(x: i32) -> i32 { x * 2 }
#endrust

#c
int double_value(int x) { return x * 2; }
#endc

fn main()
    var result i32 := double_value(21)
    put result
end fn
~~~

~~~bash
poly --target rust program.poly
poly --target c program.poly
poly --target c --check program.poly
poly --target c --emit-c program.poly
poly --target asm --emit-asm program.poly
poly --target js --emit-js program.poly
poly --target goose --check program.poly
poly --target goose --emit-goose program.poly
poly --target rattle --check program.poly
poly --target rattle --emit-rattle program.poly
poly --target subleq --check program.poly
poly --target subleq --emit-subleq program.poly
~~~

Only the selected foreign block is emitted. A `#cpp` block is reserved and causes an explicit unsupported-backend error until a
C++ backend is designed. Optional `extern rust fn ...` and `extern c fn ...` declarations let migrated programs opt into
Poly-side foreign-call checks. Goose is selected with `--target goose` and uses a `#goose` block; see
[POLY_GOOSE_BLOCKS.md](POLY_GOOSE_BLOCKS.md) for the block contract. Rattle is selected with `--target rattle` and uses a
`#rattle` block; see [POLY_RATTLE_BLOCKS.md](POLY_RATTLE_BLOCKS.md).

## Foreign Blocks

Move complex target-specific declarations out of Poly syntax and into a top-level foreign block. The contents are opaque to
Poly
and are validated by the native compiler.

~~~poly fragment
#rust
fn double_value(x: i32) -> i32 { x * 2 }
#endrust

fn main()
    var value i32 := 21
    put double_value(value)
end fn
~~~

Foreign block delimiters must be on their own lines. Blocks cannot appear inside Poly functions, loops, or other nested
bodies. Foreign blocks should contain declarations and definitions at target-language scope; Poly always owns the generated
entry point.

## Syntax Changes Since v1.8

The v1.8 syntax migration remains applicable:

- Use `loop i 0..10`, without the legacy `loop:` form.
- Use `name := value` for assignment.
- Use `put value to "file" -append` for append output.
- Use `get from "file"` for file input.

See [POLY_MIGRATION_GUIDE_v1.8.md](docs/archive/POLY_MIGRATION_GUIDE_v1.8.md) for the complete v1.7 to v1.8 syntax table.

## C Preview Scope

The C backend currently supports scalar variables, primitive types, plain structs, simple Poly functions, arithmetic,
conditions, loops, plain stdin `get` (with an optional prompt), tuples, simple `match` patterns, non-capturing closures, and
stdout/stderr output through `put`, `error`, `warn`, and `info`.

File redirects, file input, typed input flags, vectors and arrays (including fixed-size `[T; N]`), capturing closures,
async, and complex Poly types are rejected with diagnostics. Put those operations in a `#c` helper until their C representation is specified.
