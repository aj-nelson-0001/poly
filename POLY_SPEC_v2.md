# Poly Language Specification v2.0

*A minimal, assembly-inspired meta-language that transpiles to Rust, C, assembly, JavaScript, Goose, Rattle, or SUBLEQ.*

---

## 1. Philosophy

Poly is a **thin syntax layer over any systems language.** It handles the simple, boilerplate-heavy parts of programming with
an
assembly-inspired syntax. For everything else — generics, async, closures, traits, pattern matching — users provide definitions
in foreign language blocks (`#rust`, `#c`, `#asm`, `#js`, `#goose`, `#rattle`, `#subleq`).

**Core principles:**
1. Poly provides the orchestration. Foreign blocks provide the definitions.
2. One Poly source file produces one complete source file in the target language.
3. No heap by default. Fixed-size values are the default; heap-backed forms are explicit and are being removed slice by slice.
4. Explicit is better than implicit.
5. Language-agnostic: Poly currently targets Rust, C, assembly, JavaScript, Goose, Rattle, and SUBLEQ; other backends (such as C++)
are reserved for future design.

---

## 2. Program Structure

A Poly program is a single `.poly` file containing two kinds of sections:

- **Poly sections** — syntax that the Poly transpiler transforms into the target language
- **Foreign blocks** — definitions (functions, structs, enums) in the target language

~~~poly
# Foreign block: provides callable definitions
#rust
use tokio::net::TcpListener;

async fn run_server(port: u32) {
    let listener = TcpListener::bind(format!("0.0.0.0:{}", port)).await.unwrap();
    loop {
        let (socket, _) = listener.accept().await.unwrap();
        tokio::spawn(async move {
            // handle connection
        });
    }
}
#endrust

# Poly: orchestrates the calls
fn main()
    var port i32 := 8080
    put "Server starting on port " + port
    run_server(port as u32)
end fn
~~~

The same model covers `--target c` with `#c` blocks and `extern c fn`
declarations, `--target asm` with `#asm` blocks and `extern asm fn`
declarations, `--target js` with `#js` blocks and `extern js fn`
declarations, `--target goose` with `#goose` blocks and `extern
goose fn` declarations, and `--target rattle` with `#rattle` blocks and
`extern rattle fn` declarations. The Goose backend is a preview subset
scoped by [POLY_GOOSE_BLOCKS.md](POLY_GOOSE_BLOCKS.md); Rattle is a
Rust dialect scoped by [POLY_RATTLE_BLOCKS.md](POLY_RATTLE_BLOCKS.md).

### Foreign Blocks

Delimited by `#<lang>` and `#end<lang>`. The content contains target-language definitions at file scope — for example
functions, structs, enums, constants, type aliases, impl blocks, traits, use statements, and required helper definitions. Poly
does not parse or rewrite the content; the selected native compiler validates it.

~~~poly fragment
#rust
fn complex_function(x: &str) -> Result<Vec<u8>, io::Error> {
    // This is a function definition — Poly can call it
    todo!()
}

struct Config {
    width: u32,
    height: u32,
}
#endrust
~~~

**Rules for foreign blocks:**
- Must appear at the top level (not inside Poly function bodies)
- Content is emitted at module scope in the target language
- The program declares `fn main() ... end fn`, which calls into these definitions
- No executable statements — only declarations
- Multiple blocks for the selected language are allowed; they are emitted in order.
- `#rust` is selected by `--target rust`; `#c` is selected by `--target c`; `#asm` by `--target asm`; `#js` by
  `--target js`; `#goose` by `--target goose`; `#rattle` by `--target rattle`; `#subleq` by `--target subleq`. Blocks for non-selected languages are removed
  before checking and generation.
- `#cpp` is reserved for a future backend; any source containing a `#cpp` block is rejected with an explicit
unsupported-backend
diagnostic.
- `extern rust fn ...`, `extern c fn ...`, `extern asm fn ...`,
  `extern js fn ...`, `extern goose fn ...`, and `extern rattle fn ...` declarations are optional
  top-level interface contracts for foreign calls. They are checked by Poly
  and are not emitted. There is no `extern subleq fn`: the SUBLEQ backend
  rejects foreign declarations, and a `#subleq` block is appended verbatim
  after the generated halt rather than called from Poly.
- Both top-level rules are enforced in two layers at parse time: bodies
  parsed with a depth counter (functions, conditionals, loops, macros,
  modules) reject out-of-scope statements before they are built, and
  match-arm bodies — the one nested context without a counter — are checked
  statement-by-statement. A violation is an ordinary parse error
  (`must appear at program scope`), never a later crash.
- `dep name = "version"` declarations are program-scope Cargo crate
  dependencies for the Rust target (see below).

### Depth limits

Parsing is recursive, so four caps turn machine-generated or hostile
input into an ordinary parse error instead of a stack overflow. Each
diagnostic names the cap that was hit:

- `Maximum nested statement depth (128) exceeded` — blocks, match arms,
  macro bodies, and `pub` chains all re-enter one guarded statement entry.
- `Maximum nested expression depth (32) exceeded` — grouping parens, call
  and array arguments, prefix chains, and tuple/reference/array types
  share one budget.
- `Maximum nested if depth (32) exceeded` — `if` statements and chained
  `else if` arms recurse through their own counter. When an `if` chain and
  the expression budget run out at the same nesting level, the if-specific
  diagnostic wins because it names the construct to split.
- `operator chain has more than 512 operands; break it into smaller
  statements` — a *flat* chain of one precedence level has no delimiters
  for the expression counter to count, yet still folds into a tree one
  level deep per operand. The cap counts operands per statement, so
  splitting a long sum across several statements keeps each one legal.

The syntactic caps alone were not sufficient, and the operand cap is not
redundant with them. Rejecting a finished deep tree does not help: the tree
still has to be walked by the type checker, by every backend, and by Rust's
own `Drop` for `Box<Expression>`. The parser therefore refuses to *build*
the tree in the first place.

Hand-written programs sit far below all four limits; CI pins the parser's
stack floor so the margins stay measured rather than assumed.

### External crate dependencies

`dep name = "version"` declares a Cargo crate the program's foreign blocks
rely on. Declarations are program-scope, never emitted into generated source:

~~~poly fragment
dep minifb = "0.27"
dep alsa = "0.9"
~~~

- `poly --project <dir> <file.poly>` writes the declared dependencies into
  the generated `Cargo.toml`.
- `--check` (and a default Rust build) resolves `dep` crates through Cargo
  in a temporary project, so programs with external crates validate
  standalone.
- Dependency declarations carry no runtime semantics; the C, asm, and JS
  backends ignore them.

### Generated-project marker

`--project` writes a `.poly-generated` marker file into the output
directory. Its single record names the owning source:

~~~text
source=../../tetris.poly
~~~

The path is recorded **relative to the generated project** whenever a
stable relative path exists, so committed output is byte-identical across
machines and checkouts; a machine-absolute path is only used as a fallback
when the source and output cannot be relativized (e.g. different filesystem
prefixes). A default Rust build refreshes only directories whose marker
resolves to the source being built — other directories are left untouched —
so the marker is what lets `poly game.poly` safely regenerate its own
project without clobbering unrelated ones.

### Target selection

~~~text
poly --target rust program.poly
poly --target c program.poly
poly --target asm program.poly
poly --target js program.poly
poly --target goose program.poly
poly --target rattle program.poly
poly --target subleq program.poly
~~~

Rust is the default for builds and `--emit-*`, but `--check` must name its target:
`poly --check --target rust program.poly`. A bare `poly --check` is rejected instead of defaulting to Rust, so a check
cannot report on a backend the caller did not ask for.

### Explicit Foreign Signatures

Opaque foreign calls remain valid for compatibility, but an explicit signature can make Poly check the interface before
invoking the native compiler:

~~~poly fragment
extern rust fn native_value(value: i32): i32

#rust
fn native_value(value: i32) -> i32 { value * 2 }
#endrust

var result i32 := native_value(21)
put result
~~~

Use `extern c fn` with `#c` blocks in the same way. The target must match the selected backend, declarations must be top-level,
and the native compiler remains authoritative for the foreign definition and ABI.

`--check` invokes the selected native compiler. The C preview supports scalar
orchestration, plain structs, functions, conditions, loops, arithmetic, and
stdout/stderr output; complex definitions belong in `#c` blocks.

Rules:
- `#<lang>` and `#end<lang>` must appear on their own lines (leading whitespace is allowed).
- The content between them is copied character-for-character into the output.
- Poly comments (`# ...`) inside a foreign block are NOT treated as Poly comments; the content is opaque to Poly.
- End markers are recognized only at the start of a line and are opaque inside foreign code strings and comments.

---

## 3. Variables & Constants

### Variable Declaration

~~~poly fragment
var name Type := value     # mutable, with type
var name := value          # mutable, type inferred
~~~

The initializer may be any expression, including a `match` expression,
which is a concise way to derive an initial value from a scrutinee:

~~~poly fragment
var frames i32 := match level
    0, 48
    1, 43
    _, 2
end match
~~~

Every target supports `match` in value position (C via a ternary chain,
JS via an IIFE `switch`, asm via jump chains). Literal and wildcard arms
work everywhere; a wildcard arm is required so an unmatched scrutinee has
a defined fallback (C aborts and JS throws otherwise, mirroring the Rust
target's panic). Guarded and block arms remain statement-form features.

### Constant Declaration

~~~poly fragment
const NAME := value        # immutable, module-scope
~~~

### Immutable Binding

~~~poly fragment
let name: Type := value   # immutable, block-scope; the type is optional
~~~

### Assignment

~~~poly fragment
name := value              # explicit assignment
name = other               # equality comparison, not assignment
~~~

### Mutation

~~~poly fragment
name := name + value       # explicit re-assignment
add name, value            # shorthand for name := name + value
sub name, value            # shorthand for name := name - value
inc name                   # shorthand for name := name + 1
dec name                   # shorthand for name := name - 1
vector.pop()               # explicit Vec only (heap-backed); remove last element
~~~

`add name, value` and `sub name, value` add or subtract `value` from
`name`. They are shorthand for the explicit re-assignment and lower to
`name := name + value` / `name := name - value`, so the target is a plain
variable name and the comma is required (`add name value` without the comma
is rejected).

`inc name` and `dec name` are operand-free commands that lower to
`name := name + 1` / `name := name - 1`; the target is again a plain
variable name.

Compound assignment operators (`+=`, `-=`) and the bare comma-less
`add name value` / `sub name value` statements remain retired syntax: the
parser rejects them and suggests the explicit `name := name + value` form.

---

## 4. Types

| Poly Type | Rust Equivalent | Description |
|-----------|----------------|-------------|
| `bool` | `bool` | Boolean |
| `i8` / `u8` | `i8` / `u8` | 8-bit integer |
| `i16` / `u16` | `i16` / `u16` | 16-bit integer |
| `i32` / `u32` | `i32` / `u32` | 32-bit integer |
| `i64` / `u64` | `i64` / `u64` | 64-bit integer |
| `i128` / `u128` | `i128` / `u128` | 128-bit integer (Rust target only) |
| `f32` | `f32` | 32-bit float |
| `f64` | `f64` | 64-bit float |
| `isize` / `usize` | `isize` / `usize` | Platform integer |
| `char` / `uchar` | `char` | Unicode scalar value (4 bytes) |
| `string` | `String` | Byte-oriented string (heap-backed; fixed-size slice pending) |
| `ustring` | `String` | UTF-8 Unicode string (heap-backed; fixed-size slice pending) |
| `byte` | `u8` | Raw byte |
| `bytes` | `Vec<u8>` | Byte buffer (heap-backed; fixed-size slice pending) |
| `[T; N]` | `[T; N]` | Fixed-size array; length known at compile time |
| `ptr T` | `*const T` | Raw pointer |

**No-heap direction:** array literals default to fixed-size arrays (`[T; N]`),
and `push`/`pop`/`clear`/`reserve` are rejected on them. Explicit `Vec<T>`,
`Map<K, V>`, `Set<T>`, `bytes`, `string`, and `ustring` still lower to
heap-backed Rust types (`Vec`, `HashMap`, `HashSet`, `String`) and are being
replaced by fixed-size forms. `map`/`filter` on a fixed array still collect
into a `Vec` in the current Rust backend. Do not treat those forms as heap-free
yet.

**Complex types** (generics, enums, traits) should be written in `#rust` blocks using native Rust syntax. Tuples (`(i32, i32)`,
indexed as `pair.0`) are part of the Poly surface.

---

## 5. I/O: The `put` Command

`put` writes to stdout with a trailing newline.

~~~poly fragment
put "Hello, World!"
put variable
put "x = " + x + ", y = " + y
~~~

### File Output

~~~poly fragment
put expr to "file.txt"             # write (overwrite)
put expr to "file.txt" -append     # append
put expr to "file.txt" -prepend    # prepend (before existing contents)
~~~

### Stderr

~~~poly fragment
error "something went wrong"       # [ERROR] prefix
warn "deprecated"                  # [WARN] prefix
info "debug info"                  # [INFO] prefix
~~~

### String Interpolation

~~~poly fragment
var name := "Alice"
put "Hello, {name}!"
~~~

---

## 6. I/O: The `get` Command

~~~poly fragment
var x := get                        # read from stdin
var x ustring := get                # typed read (heap-backed string)
var x := get from "file.txt"        # read from file
var x := get from "file.txt" --bytes 42  # read N bytes (heap-backed bytes)
~~~

### Flags

~~~poly fragment
get --timeout 3000                  # timeout in ms
get --default "fallback"            # default on empty
get --mask "*"                      # hide input (passwords)
get --until ","                     # read until delimiter
~~~

### Input Conversion

~~~poly fragment
var age i32 := get --as i32
~~~

The parser retains `with validate`, `with complete`, and `with encoding` as compatibility forms, but they are not part of
the maintained runnable v2 API.

---

## 7. Control Flow

### If/Else

~~~poly fragment
if condition,
    # do something
else if other_condition,
    # do other thing
else,
    # default
end if
~~~

All `else if` arms and the final `else` share one `end if`, which the
innermost arm owns. An `if` statement nested directly inside an `else`
is not valid Poly; fold the nested condition into the chain as an
`else if` arm.

### While

~~~poly fragment
while condition
    # loop body
    break           # exit loop
    continue        # skip to next iteration
end while
~~~

### Loop (Infinite)

~~~poly fragment
loop
    # runs forever until break
end loop
~~~

### Loop Ranges

~~~poly fragment
loop i 0..10
    put i
end loop

loop i 0..10 step 2
    put i
end loop

loop i 10..1 step -1
    put i
end loop

loop i 1..3, 7, 19..20
    put i
end loop
~~~

Range endpoints are inclusive. The range start may be any expression — a
literal, a constant, an index, or a call (`loop i BUF..TOTAL - 1`). The parser
distinguishes a range loop from an infinite loop whose first statement begins
with an identifier: a body statement like `acc := acc + 1` or `tick()` keeps
the loop infinite.

**Step semantics** (identical on every target):

- A **literal** step's sign is known at compile time: a negative step iterates
  downward from the start bound, a positive step upward. The direction is fixed
  even when the bounds would imply the opposite (`10..1 step 2` visits nothing).
  A literal zero step is rejected at compile time (`loop range step must not be
  zero`).
- A **non-literal** step (a variable or expression) picks its direction from its
  runtime value each iteration: a positive step compares against the upper
  bound, a negative step against the lower bound, and a zero step yields zero
  iterations (the loop terminates rather than hanging).
- In all cases an iteration runs only while the step has not carried the loop
  variable past the terminating bound.

~~~poly fragment
const TOTAL := 5
const BUF := 2

loop i BUF..TOTAL - 1      # start bound may be any expression
    put i
end loop

loop 0..TOTAL - 1          # var-less form: the counter is discarded
    put "x"
end loop
~~~

### Collection Iteration

~~~poly fragment
loop item in collection
    put item
end loop
~~~

---

## 8. Functions

~~~poly
fn sum(a: i32, b: i32): i32
    return a + b
end fn

fn greet(name: ustring)
    put "Hello, " + name + "!"
end fn
~~~

`ustring` is still heap-backed (`String`) in the current Rust backend; the
fixed-size string slice is pending.

A function or method can declare one or more `requires { <condition> }` clauses
before its body. Each condition must have type `bool`. The Rust target checks
the conditions with `assert!` on entry and can drop array bounds checks that
they prove unnecessary. The other targets reject `requires`.

~~~poly fragment
fn first_value(values: Vec<i32>, i: i32): i32
    requires { values.len() > 0 }
    requires { i >= 0 and i < values.len() }
    return values[i]
end fn
~~~

**Complex functions** (generics, closures, async, trait bounds) go in `#rust` blocks:

~~~rust
#rust
fn process<T: Display + Clone>(items: Vec<T>) -> Vec<String> {
    items.iter().map(|x| format!("{}", x)).collect()
}

async fn fetch(url: &str) -> Result<String, reqwest::Error> {
    Ok(reqwest::get(url).await?.text().await?)
}
#endrust
~~~

---

## 9. Structs

Simple structs with plain fields:

~~~poly
struct Point
    x: f32
    y: f32
end struct
~~~

Poly also supports `impl` blocks with methods that take and return `self`:

~~~poly fragment
struct Counter
    n: i32
end struct

impl Counter
    fn bump(self): Counter
        self.n := self.n + 1
        return self
    end fn
end impl

var c := Counter { n: 0 }
c := c.bump()
put c.n    # 1
~~~

Poly moves values: calling a method consumes the receiver, so methods follow
the take-and-return pattern (`s := s.bump()`) and callers must reassign. Two
corollaries worth knowing:

- `self.method(self.field, ...)` moves `self` before the arguments evaluate.
  Copy fields to locals first, then call.
- A method that only reads state cannot be called repeatedly for its return
  value (the receiver is consumed). Stash the answer in a Copy-typed field
  instead and read the field.

**Complex structs (methods, default values, generics)** may also go in
`#rust` blocks when the Poly surface is not enough.

### Reserved words

`spawn` and `step` are reserved words and cannot be used as identifiers or
method names (`spawn expr` launches `expr` as an async task — a Tokio task on
the Rust target — and `step` introduces the loop-range step clause). Rename
such methods (for example `spawn_piece`). `validate` is likewise reserved for
the parser-only `with validate` compatibility clause and cannot name
variables, functions, or methods.

---

## 10. Removed Assembly-Style Operators

The bare, comma-less `add` / `sub` mutation statements and compound
assignment operators from earlier versions are retired. The parser rejects
them with a migration hint pointing at the explicit form:

| Retired syntax | Replacement |
|------|-------------|
| `x += n` | `x := x + n` |
| `x -= n` | `x := x - n` |
| `add x n` | `x := x + n` |
| `sub x n` | `x := x - n` |

`add`, `sub`, `inc`, and `dec` are live commands, not retired: only the
bare, comma-less `add x n` / `sub x n` shapes are rejected. Their comma
forms `add x, n` / `sub x, n` desugar to `x := x + n` / `x := x - n` and
the operand-free `inc x` / `dec x` desugar to `x := x + 1` /
`x := x - 1` (see §3, Mutation).

### Exponentiation

`a ^ b` raises `a` to the power `b`. It binds tighter than `*` and `/` and
is right-associative: `2 * 3 ^ 2` is `2 * (3 ^ 2)`, and `2 ^ 3 ^ 2` is
`2 ^ (3 ^ 2)`. The result keeps the numeric class of its operands (the
checker rejects mixed integer/float operands without an explicit `as`
cast, like every other arithmetic operator):

| Poly | Meaning | Rust equivalent |
|------|---------|-----------------|
| `x ^ 2` | `x` squared (int) | `x.wrapping_pow(2 as u32)` |
| `f ^ 2.0` | float power | `f.powf(2.0)` |

Integer overflow wraps identically on every target. An exponent that
is negative at runtime yields `0` on every target (a negative exponent
has no integer result). Constant expressions fold at compile time when
the exponent is in `0..=63` and the result fits `i64` (`3 ^ 4` becomes
`81`); anything else stays a runtime computation. For fractional powers,
use a float base (`2.0 ^ 0.5`).

### Bitwise

| Poly | Rust |
|------|------|
| `a bitand b` | `a & b` |
| `a bitor b` | `a \| b` |
| `a xor b` | `a ^ b` (write `xor` in Poly; a literal `^` in Poly means power) |
| `bitnot a` | `!a` |
| `a shift left n` (or `a << n`) | `a << n` |
| `a shift right n` (or `a >> n`) | `a >> n` |

---

## 11. Literals

| Poly | Description |
|------|-------------|
| `42` | Decimal integer |
| `0xFF` | Hexadecimal |
| `0b1010` | Binary |
| `0o77` | Octal |
| `3.14` | Float |
| `"hello"` | ASCII string |
| `unicode "hello"` | Unicode string |
| `true` / `false` | Boolean |
| `[0x48, 0x65]` | Fixed-size array literal (default) |

Decimal digits with leading zeros are still decimal: `010` is ten, not
octal. Octal needs the `0o` prefix (`0o10` is eight).

---

## 12. Operators

### Arithmetic
`+` `-` `*` `/` `mod`

### Comparison
`=` `!=` `<` `>` `<=` `>=`

### Strict same-type checking

Equality (`=` / `!=`) and ordering comparisons are strictly same-type: the
checker rejects mixed integer or numeric comparisons (`u64 = i64`, `f64 =
i64`) with `equality comparison: expected <T>, got <U>`. Arithmetic is the
same: mixing integer and float operands (`1 + 0.5`, `count + total_f64`) is
rejected with a diagnostic telling you to cast one operand with `as`. This
keeps every backend honest — without the rule the rust target rejected the
program outright while c and js silently accepted it with different results.

~~~poly fragment
const FONT_A := 240            # untyped consts infer i32
var bits u64 := FONT_A as u64  # assignment is also strictly typed
var row i64 := 0
if bits as i64 = row      # explicit cast required for mixed types
    put "hit"
end if
~~~

### Logical
`and` `or` `not`

### Bitwise
`bitand` `bitor` `xor` `bitnot` `shift left` / `shift right` (alternatively `<<` `>>`)

### Assignment

`:=` assigns and initializes. `=` compares values. The compound spellings
`+=` and `-=` listed in older drafts are retired syntax, rejected with a
migration hint.

### Range

`..` `..=`

### Path
`::`

---

## 13. Comments

~~~poly
# This is a Poly comment (runs to end of line)
~~~

~~~rust
#rust
// This is a Rust comment inside a Rust block
/* block comment */
#endrust
~~~

---

## 14. Transpilation Model

~~~
source.poly
    │
    ├── #rust blocks ──→ Declarations emitted at module scope
    │
    ├── Poly sections ──→ Lexer → Parser → AST → Codegen → fn main() { ... }
    │
    └── output.rs
            │
            └──→ rustc (or cargo build)
~~~

### Example Transpilation

**Input:**
~~~poly
#rust
fn rust_multiply(x: i32, y: i32) -> i32 {
    x * y
}
#endrust

fn main()
    var count i32 := 0
    loop i 0..5
        count := count + 1
    end loop
    put "Count: " + count
    put "Rust says: " + rust_multiply(count, 2)
end fn
~~~

**Output** (verbatim `--emit-rust`; the foreign block lands after
`fn main`, and `put` of a concatenated string lowers to `format!` — the current
heap-backed string lowering):
~~~rust
// Generated from Poly source code
#![allow(
    unused_variables,
    unused_mut,
    unused_imports,
    dead_code,
    unused_parens,
    unreachable_patterns
)]

fn main() {
    let mut count: i32 = 0;
    for i in 0..=5 {
        count = (count).wrapping_add(1_i32);
    }
    println!("{}", format!("{}{}", String::from("Count: "), count));
    println!(
        "{}",
        format!("{}{}", String::from("Rust says: "), rust_multiply(count, 2))
    );
}

fn rust_multiply(x: i32, y: i32) -> i32 {
    x * y
}
~~~

---

## 15. What Belongs Where

| Feature | Poly | `#rust` block (opaque target-language definitions) |
|---------|------|---------------|
| Variables | ✅ | |
| Constants | ✅ | |
| `put` / `get` I/O | ✅ | |
| File I/O (`to` / `from`) | ✅ | |
| `error` / `warn` / `info` | ✅ | |
| Explicit mutation (`x := x + 1`) | ✅ | |
| `if` / `while` / `loop` | ✅ | |
| Tuples (`pair.0`) | ✅ | |
| Simple `fn` (no generics) | ✅ | |
| Simple `struct` (no methods) | ✅ | |
| `impl` methods (take-and-return `self`) | ✅ | |
| Primitives + strings | ✅ | |
| | | `#rust`/`#c` fn (with generics, async, closures) |
| | | `#rust`/`#c` struct (with methods, default values) |
| | | enum (with data, methods) |
| | | trait + impl |
| | | use / mod |
| | | const / type alias |

**Rule of thumb:** Poly orchestrates. Foreign blocks define. No executable code in foreign blocks.

---

## 16. Example: Full Program

The final REPL-style example below is a historical teaching fragment (it shows
top-level statements from before the explicit `fn main()` rule); current
programs declare `fn main() ... end fn` and put executable statements inside
it.

~~~poly fragment
# Foreign block: provide the data structures and functions
#rust
use std::collections::HashMap;

struct Record {
    key: String,
    value: String,
}

fn parse_command(input: &str) -> (String, String, String) {
    let parts: Vec<&str> = input.splitn(3, ' ').collect();
    (
        parts[0].to_string(),
        parts.get(1).unwrap_or(&"").to_string(),
        parts.get(2).unwrap_or(&"").to_string(),
    )
}
#endrust

# Poly: orchestrate the CLI
var running bool := true
put "Commands: set <key> <value>, get <key>, quit"

while running
    put "> "
    var input ustring := get   # heap-backed string (slice pending)
    var cmd, key, value := parse_command(input)

    if cmd = "quit"
        running := false
    else if cmd = "set"
        put "Set " + key + " = " + value
    else if cmd = "get"
        put "Getting: " + key
    else
        warn "Unknown command: " + cmd
    end if
end while

put "Goodbye!"
~~~
