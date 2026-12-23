# Poly v2 Troubleshooting Guide

This guide covers failures that can be reproduced with the current compiler.
For the authoritative syntax, see [POLY_GRAMMAR.md](POLY_GRAMMAR.md)
and [POLY_DOCUMENTATION_INDEX.md](POLY_DOCUMENTATION_INDEX.md).

**No-heap direction:** array literals default to fixed-size arrays (`[T; N]`);
`push`/`pop`/`clear`/`reserve` are rejected on them. Explicit `Vec<T>`,
`Map<K, V>`, `Set<T>`, `bytes`, `string`, and `ustring` still lower to
heap-backed Rust types and are being replaced by fixed-size forms.

## Parse Errors

### `==` is rejected

Poly v2 uses `=` for equality and `:=` for initialization and assignment:

~~~poly
fn main()
    var value i32 := 1
    if value = 1
        put unicode "equal"
    end if
    value := value + 1
end fn
~~~

The parser retains `==` only to report a migration diagnostic. Replace it rather than adding another compatibility spelling.

### Declaration initializer errors

Use the type without a colon in `var` declarations. `let` may use a type annotation with a colon:

~~~poly
fn main()
    var count i32 := 0
    var inferred := 42
    let name: ustring := unicode "Alice"
    const limit := 10
end fn
~~~

Do not write `var count: i32 = 0`, `let name = ...`, or `const limit = ...` in v2 examples.

### Block closure errors

Every block has an explicit terminator:

~~~poly
fn main()
    fn greet(name: ustring): ustring
        return unicode "Hello, " + name
    end fn

    if true
        put unicode "yes"
    else
        put unicode "no"
    end if
end fn
~~~

The parser can recover from several errors, but a missing `end` often causes
later statements to be reported in the wrong context. Fix the first
diagnostic first.

### Depth-limit errors

Four parse caps keep deeply nested — usually generated — input from
exhausting the parser's stack:

~~~text
Maximum nested statement depth (128) exceeded
Maximum nested expression depth (32) exceeded
Maximum nested if depth (32) exceeded
operator chain has more than 512 operands; break it into smaller statements
~~~

The first three mean the same thing: flatten the structure. Split nested
blocks into separate functions, remove grouping parens, simplify prefix
chains or nested tuple types, and break a long `if`/`else if` chain into
separate statements or a `match` — chained `else if` arms count toward the
`if` limit, so re-chaining alone does not help. The operand cap is about a
single flat expression instead, so split the chain across several
statements (see below). Hand-written code sits far below these caps; hitting
one usually means the source was generated.

## Output Problems

`put` always writes one newline. The `-n` flag and output capture syntax are not part of the maintained v2 contract.

~~~poly
fn main()
    put unicode "Line 1"
    put unicode "Line 2"
    error unicode "stderr error"
    warn unicode "stderr warning"
    info unicode "stderr info"
end fn
~~~

For file output, use the explicit redirect form:

~~~poly
fn main()
    put unicode "replace" to "output.txt"
    put unicode "append" to "output.txt" -append
end fn
~~~

The Rust and Rattle backends implement redirects. The C, asm, JS, Goose, and SUBLEQ
backends reject them because their contracts are stdout/stderr orchestration only; move
file behavior into a `#c`, `#asm`, `#js`, or `#goose` helper.

## Input Problems

`get` reads stdin or a file and can apply the supported flags. File sources and the input flags are Rust-target features:

~~~poly
fn main()
    var line ustring := get
    var number i32 := get --as i32
    var fallback ustring := get --default unicode "fallback"
    var field ustring := get --until unicode ","
    var bytes_value bytes := get from "data.bin" --bytes 8   # heap-backed bytes (slice pending)
end fn
~~~

The C backend supports plain `get` — with an optional prompt — reading one line
of stdin through an emitted runtime helper; file sources, input flags, and `with`
clauses require a `#c` helper. The asm, JS, and Goose backends reject input
entirely; move input into a foreign helper when targeting them. `bytes` and
`ustring` are still heap-backed in the current Rust backend; fixed-size slices
are pending.

If a Rust input program appears to hang, it is waiting for stdin. Provide input
through the terminal or redirect a file at the process level. Do not rely on
undocumented `is_input_available`, network, or line-editor helpers.

## Type-Checking Problems

A declaration type must agree with its initializer. For numeric input, make the conversion explicit:

~~~poly
fn main()
    var age i32 := get --as i32
    var total i32 := age + 10
end fn
~~~

Equality and ordering operators require compatible operands. String
concatenation is supported for strings and scalar values on every target:

~~~poly
fn main()
    var name ustring := unicode "Alice"
    if name = unicode "Alice"
        put unicode "matched"
    end if
    put unicode "Hello, " + name
end fn
~~~

Unknown functions or variables are reported by the semantic checker. Functions in
a selected foreign block are registered as opaque calls; their native signature
is still validated by the target compiler. When earlier Poly diagnostics are
useful, add a top-level explicit declaration:

~~~poly
extern c fn double_value(value: i32): i32
~~~

The declaration must match the selected target and is not emitted. It checks the
Poly-visible interface; the C or Rust compiler still validates the foreign
definition and ABI.

## Foreign Blocks and Targets

Use a target-specific block at program scope:

~~~poly
#rust
fn native_value() -> i32 { 42 }
#endrust

fn main()
    var value i32 := native_value()
    put value
end fn
~~~

Select the block matching your `--target`: `#c` for `--target c`, `#asm` for
`--target asm`, `#js` for `--target js`, `#goose` for `--target goose`, `#rattle` for
`--target rattle`, and `#subleq` for `--target subleq`. A
foreign block for another language is rejected. In particular, `#cpp` is not
silently ignored and C++ is not currently supported. See
[POLY_V2_SUPPORT_MATRIX.md](POLY_V2_SUPPORT_MATRIX.md) for the complete target
boundary.

When a target feature is unsupported, the compiler should name the feature and
suggest a foreign helper. Treat that diagnostic as a contract boundary rather
than changing the generated source by hand.

### `operator chain has more than 512 operands`

A single flat expression cannot chain more than 512 operands. The parser
counts operands per statement, so the fix is to split the work rather than to
shorten it:

~~~poly

fn main()

    # Instead of one 600-term sum:

    #   put 1 + 1 + 1 + ...

    var part1 i32 := 1 + 1 + 1  # ... keep each statement under the cap

    var part2 i32 := 1 + 1 + 1

    put part1 + part2

end fn

~~~

The cap is not arbitrary. The precedence ladder folds a flat chain into a
tree one level deep per operand, and the type checker, every backend, and even
Rust's `Drop` then walk that tree recursively — so the parser refuses to build
it rather than discovering the problem later. Grouping with parentheses does not
raise the limit; the operand count is what is measured. See
[POLY_SPEC_v2.md](POLY_SPEC_v2.md#depth-limits) for the other depth caps
(statement 128, expression 32, `if` 32, operand chain 512).

### `--emit-rust` output is one very long line

Formatting is best-effort. If `rustfmt` is missing, fails, or exceeds a 10 s
deadline, the CLI falls back to the unformatted program so the command still
succeeds and the output is still valid Rust — it simply is not wrapped. This
most often shows up on unusually long expressions. Compile the result as usual,
or pipe it through `rustfmt` yourself:

~~~bash
poly --emit-rust program.poly | rustfmt
~~~

## CLI Checks

~~~bash
poly --target rust --check program.poly
poly --target c --check program.poly
poly --emit-rust program.poly
poly --target c --emit-c program.poly
poly --target goose --check program.poly
poly --target goose --emit-goose program.poly
poly --target rattle --check program.poly
poly --target rattle --emit-rattle program.poly
poly --tokens program.poly
poly --ast program.poly

# Select a compiler explicitly when `cc` is not the desired executable.
POLY_CC=clang poly --target c --check program.poly
~~~

`--check` runs lexing, parsing, semantic checking, transpilation, and the
selected native compiler. `--emit-rust` and `--emit-c` show generated output
without compiling it.

## Reporting a Bug

Include:

1. The exact Poly source, preferably reduced to the smallest failing program.
2. The command and target used.
3. The complete diagnostic output.
4. The generated output from `--emit-rust` or `--emit-c` when relevant.
5. Whether the same source behaves differently with the other target.

This information distinguishes parser, semantic checker, backend, and native-compiler failures quickly.
