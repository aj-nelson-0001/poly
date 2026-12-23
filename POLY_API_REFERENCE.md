# Poly v2 API Reference

This reference documents syntax implemented by the current compiler. Backend-specific behavior is called out explicitly.

**No-heap direction:** array literals default to fixed-size arrays (`[T; N]`); `push`/`pop`/`clear`/`reserve` are
rejected on them. Explicit `Vec<T>`, `Map<K, V>`, `Set<T>`, `bytes`, `string`, and `ustring` still lower to heap-backed
Rust types and are being replaced by fixed-size forms. `map` and `filter` on a fixed array still collect into a `Vec` in
the current Rust backend.

## Declarations and Assignment

~~~poly
fn main()
    var count i32 := 0
    var inferred := 42
    let name: ustring := unicode "Alice"
    const limit := 10
    count := count + 1
    if count = limit
        put unicode "done"
    end if
    put inferred
    put name
end fn
~~~

`:=` initializes declarations and assigns existing bindings. `=` compares values.
The legacy `==` spelling is rejected. `var` types are written without a colon;
`let` type annotations use a colon.

## `put`

~~~poly
fn main()
    put unicode "Hello"
    put 42
    put "value = " + 42
    put unicode "replace" to "output.txt"
    put unicode "append" to "output.txt" -append
end fn
~~~

`put` writes to stdout and always adds a newline. Rust supports `to "file"`
and `-append`. The C backend supports stdout output but rejects file
redirects; use a `#c` helper for C file I/O.

## `error`, `warn`, and `info`

~~~poly
fn main()
    error unicode "fatal diagnostic"
    warn unicode "non-fatal diagnostic"
    info unicode "debug diagnostic"
end fn
~~~

All three commands write to stderr. The generated Rust and C backends prefix the messages with `[ERROR]`, `[WARN]`, or
`[INFO]`.

## `get` and Input Flags

`get` is a Rust-backend input operation. The C backend supports plain `get`
(with an optional prompt) reading a line of stdin through an emitted runtime
helper; file sources, flags, and `with` clauses are rejected with diagnostics.

~~~poly
fn main()
    var line ustring := get
    var prompted ustring := get unicode "Name: "
    var from_file ustring := get from "input.txt"
    var number i32 := get --as i32
    var fallback ustring := get --default unicode "fallback"
    var hidden ustring := get --mask unicode "*"
    var field ustring := get --until unicode ","
    var header bytes := get from "input.bin" --bytes 8   # heap-backed bytes (slice pending)
end fn
~~~

Supported flags:

| Form | Meaning |
|------|---------|
| `--as TYPE` | Convert input to the requested type |
| `--default VALUE` | Use a fallback when input is empty |
| `--mask VALUE` | Suppress terminal echo on supported Rust Unix terminals |
| `--until VALUE` | Read through stdin until the delimiter or EOF |
| `--bytes N` | Read a fixed number of bytes from a file |
| `--timeout N` | Rust input timeout behavior; target support is backend-specific |

The parser also represents `with validate`, `with complete`, and `with encoding`
clauses for compatibility with the broader language model, but they are not part
of the maintained runnable v2 API. Do not use them in current examples.

## Functions and Control Flow

~~~poly
fn double(value: i32): i32
    return value * 2
end fn

fn main()
    var value i32 := double(21)
    if value > 20
        put value
    else
        warn unicode "small value"
    end if
    loop i 0..3
        put i
    end loop
    loop i 10..1 step -1
        put i
    end loop
end fn
~~~

Range endpoints are inclusive. `while condition ... end while` is supported by
the parser and lowers to a loop. `break` and `continue` are valid inside loops.

Collection iteration:

~~~poly
fn main()
    var values := [10, 20, 30]   # fixed-size array
    loop value in values
        put value
    end loop

    loop (index, value) in values.enumerate()
        put index
        put value
    end loop
end fn
~~~

`values` is a fixed-size array; `push` and `pop` are rejected on it. Use an
explicit `Vec<i32>` for a growable vector (heap-backed).

## Foreign Blocks

Foreign blocks are selected by target and emitted at target-language scope. Keep
them at program scope: the parser rejects foreign blocks (and `extern fn`
declarations) in every nested context, in two layers — a depth counter covers
function/if/loop/macro bodies and modules, and a statement-level check covers
match-arm bodies, the one nested context without a counter. Either way the
failure is an ordinary parse error, never a later crash.

~~~poly
#rust
fn native_value() -> i32 { 42 }
#endrust

fn main()
    var value i32 := native_value()
    put value
end fn
~~~

~~~poly
#c
int native_value(void) { return 42; }
#endc

fn main()
    var value i32 := native_value()
    put value
end fn
~~~

`#goose` blocks are accepted only for `--target goose` and are emitted into the
generated Goose program (see [POLY_GOOSE_BLOCKS.md](POLY_GOOSE_BLOCKS.md)).
`#rattle` blocks are accepted only for `--target rattle`; they use Rust syntax
and are copied into the generated Rattle source (`.rt`, marked
`#![dialect(Rust)]`). The target reuses the Rust backend surface and rejects
`requires` contracts; see [POLY_RATTLE_BLOCKS.md](POLY_RATTLE_BLOCKS.md).
`#cpp` is explicitly rejected. Foreign calls without declarations remain opaque to
Poly semantic checking; the selected target's compiler validates the actual call
after generation.
Add an optional target-aware declaration when you want Poly to check the
interface first:

~~~poly
extern c fn native_value(value: i32): i32
~~~

The declaration is checker-only, must match the selected target, and does not replace native compiler validation. See
[POLY_V2_SUPPORT_MATRIX.md](POLY_V2_SUPPORT_MATRIX.md) for the per-target rules.

## Targets and CLI

~~~bash
poly --target rust --check program.poly
poly --target c --check program.poly
poly --emit-rust program.poly
poly --target c --emit-c program.poly
poly --target asm --emit-asm program.poly
poly --target js --emit-js program.poly
poly --target goose --emit-goose program.poly
poly --target rattle --emit-rattle program.poly
poly --target rattle --check program.poly
poly --target subleq --check program.poly
poly --target subleq --emit-subleq program.poly
poly --tokens program.poly
poly --ast program.poly
poly --intermediate-representation program.poly
~~~

Rust is the default target. The C backend currently supports scalar declarations,
numeric expressions and control flow, calls to foreign C helpers, plain stdin
`get` with an optional prompt, tuples, struct literals, simple `match` patterns,
non-capturing closures, and stdout/stderr diagnostics. It rejects Rust-specific
input flags, file redirects, vectors, complex collection operations, and
unsupported expression forms with diagnostics. See
[POLY_V2_SUPPORT_MATRIX.md](POLY_V2_SUPPORT_MATRIX.md) for the frozen target
contract.

The SUBLEQ backend (`--target subleq`) lowers a scalar, loop-friendly subset to SUBLEQ assembly and runs it in a VM embedded
in the compiler; `--emit-subleq` prints the assembly without running it. It needs no external toolchain, but it rejects
foreign declarations and the broader Poly surface — see [POLY_SUBLEQ_BLOCKS.md](POLY_SUBLEQ_BLOCKS.md) for its supported
constructs.

The Rattle backend (`--target rattle`) emits Rust-dialect source from `#rattle`
blocks and `extern rattle fn` declarations. `--emit-rattle` prints the source
without compiling; `--check` validates it with `rattle check` (set
`POLY_RATTLE` to choose the compiler). The default build warns and continues
when the toolchain is missing. `--project` writes `main.rt`, `main.poly`, and a
README. See [POLY_RATTLE_BLOCKS.md](POLY_RATTLE_BLOCKS.md).

## Errors and Results

The parser and semantic checker report errors with source context. Target-native
errors are returned after the generated target source is compiled. `Result` and
pattern matching remain valid Poly model constructs, but only the Rust backend
currently provides the complete support expected for them.

Use `--check` when validating a program; use `--emit-rust` or `--emit-c` to inspect the generated target source.
