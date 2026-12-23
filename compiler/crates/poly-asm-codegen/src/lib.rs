//! Poly to x86-64 assembly code generation (Linux syscalls, AT&T syntax).
//!
//! The assembly backend targets the small orchestration subset of Poly.
//! Complex declarations stay in `#asm` blocks and emitted verbatim.
//!
//! All I/O is done via Linux syscalls (no libc dependency):
//!   - sys_write (syscall 1) for printing strings and integers
//!   - sys_exit  (syscall 60) for termination

use std::fmt::Write;

use poly_parser::ast::{
    self, BinaryOp, Expression, FunctionDecl, Statement, TypeAnnotation, UnaryOp,
};
use poly_parser::parse_int_literal_i64;

/// Generate a complete x86-64 assembly translation unit from a Poly program.
pub fn transpile(program: &ast::Program) -> Result<String, String> {
    let mut generator = AsmGenerator::new();
    generator.generate(program)
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Location {
    Stack(u32),
    Reg(&'static str),
}

/// Runtime diagnostic written when the string arena is exhausted. Both the
/// .data label and the write() length are derived from this constant. The
/// trailing newline is a real byte: write(2) needs no NUL, and gas renders
/// `\n` inside .ascii as the same 0x0a, so the length matches on both sides.
const STR_ARENA_FULL_MSG: &str = "poly: string arena exhausted\n";

/// Fold a module-level `const` initializer down to one integer immediate.
///
/// Module-level consts are referenced from function bodies, which are emitted
/// before the const's own declaration runs, so the value has to be available
/// at translation time. Only integer and bool literals (optionally negated)
/// qualify: the backend has no constant-expression evaluator, and a string
/// const lives in its own `.data` label rather than in a scalar slot. Anything
/// else keeps the existing `Undefined variable` error.
fn const_int_value(expression: &Expression) -> Option<i64> {
    match expression {
        Expression::IntLiteral(raw) => parse_int_literal_i64(raw),
        Expression::BoolLiteral(value) => Some(i64::from(*value)),
        Expression::UnaryOp {
            op: UnaryOp::Neg,
            expr,
        } => match expr.as_ref() {
            Expression::IntLiteral(raw) => parse_int_literal_i64(raw).map(|value| -value),
            _ => None,
        },
        _ => None,
    }
}

struct StackFrame {
    next_offset: u32,
    locals: std::collections::HashMap<String, Location>,
    /// Variable name -> declared struct type name (if any).
    var_types: std::collections::HashMap<String, String>,
    /// Struct parameters passed by reference: the slot holds the struct's
    /// address, so field access dereferences through it.
    byref_structs: std::collections::HashSet<String>,
    /// Monotonic counter for unnamed expression temporaries. Each temp gets a
    /// fresh slot: sharing one slot per expression kind made nested trees
    /// (e.g. `a + b * c`, `vec1.len() + vec2.len()`) clobber each other.
    temp_counter: u64,
}

impl StackFrame {
    fn new() -> Self {
        Self {
            // Offset 0 is reserved (saved frame/base pointer), so the first
            // local slot starts at 8.
            next_offset: 8,
            locals: std::collections::HashMap::new(),
            var_types: std::collections::HashMap::new(),
            byref_structs: std::collections::HashSet::new(),
            temp_counter: 0,
        }
    }

    /// Return the slot for `name`, allocating one if this is its first use.
    fn allocate(&mut self, name: &str) -> Location {
        // Reusing the existing slot keeps repeated references to one variable
        // pointing at the same storage.
        if let Some(loc) = self.locals.get(name) {
            return *loc;
        }
        let loc = Location::Stack(self.next_offset);
        self.locals.insert(name.to_string(), loc);
        self.next_offset += 8;
        loc
    }

    /// Allocate a fresh unnamed temporary slot. Expression results must not
    /// be cached by name: a nested expression tree evaluates its subtrees
    /// before reading them, so shared slots alias and corrupt values.
    fn allocate_temp(&mut self) -> Location {
        self.temp_counter += 1;
        let loc = Location::Stack(self.next_offset);
        self.next_offset += 8;
        loc
    }

    /// Allocate space for a struct variable (multiple 8-byte slots).
    fn allocate_struct(&mut self, name: &str, total_size: u32) -> Location {
        if let Some(loc) = self.locals.get(name) {
            return *loc;
        }
        let loc = Location::Stack(self.next_offset);
        self.locals.insert(name.to_string(), loc);
        // Round up to next multiple of 8
        let slots = total_size.div_ceil(8);
        self.next_offset += slots * 8;
        loc
    }

    fn get(&self, name: &str) -> Option<Location> {
        self.locals.get(name).copied()
    }

    fn frame_size(&self) -> u32 {
        let raw = self.next_offset;
        (raw + 15) & !15
    }
}

/// Tracks the labels of an enclosing loop for break/continue.
struct LoopContext {
    /// Label to jump to for `continue` (re-checks condition).
    continue_label: String,
    /// Label to jump to for `break` (exits the loop).
    break_label: String,
}

#[derive(Clone)]
struct FieldInfo {
    offset: u32,
    size: u32,
}

#[derive(Clone)]
struct EnumInfo {
    tags: std::collections::HashMap<String, i64>,
}

struct AsmGenerator {
    output: String,
    label_counter: usize,
    string_data: Vec<(String, String)>,
    /// Vector literals interned as static `{element_ptr, length}` descriptors:
    /// (descriptor label, element label, element values as pre-rendered qwords).
    /// The asm subset has no heap, so vectors are immutable static data.
    vector_data: Vec<(String, String, Vec<String>)>,
    /// Zero-initialised mutable array blocks backing `[T; N]` declarations:
    /// (descriptor label, element label, element count).
    zero_vectors: Vec<(String, String, usize)>,
    /// Whether any `push`/`pop` method call was emitted; gates the growable
    /// vector runtime (writable descriptors + bump arena helpers).
    uses_vector_methods: bool,
    uses_string_concat: bool,
    loop_stack: Vec<LoopContext>,
    /// Struct name -> (field name -> FieldInfo)
    structs: std::collections::HashMap<String, std::collections::HashMap<String, FieldInfo>>,
    /// Enum name -> EnumInfo
    enums: std::collections::HashMap<String, EnumInfo>,
    /// Function name -> struct type name for functions returning a struct;
    /// used to infer the type of `var x := make()` declarations.
    return_structs: std::collections::HashMap<String, String>,
    /// Functions whose declared return type is a string (`fn f(..): ustring`).
    /// Call results of these are string-valued for `.len()`/concat purposes.
    return_strings: std::collections::HashSet<String>,
    /// Functions declared to return bool (from the pre-pass), so printf-
    /// position call results classify as bool (true/false rendering).
    return_bools: std::collections::HashSet<String>,
    /// Whether any code path can call the bool rendering helpers
    /// (_print_bool/_bool_str/_bool_to_string). Gates their emission; they
    /// depend on the string runtime (_strlen/_str_alloc), so requesting
    /// them also forces the string block on.
    uses_bool_helpers: bool,
    /// Whether the program reads the wall clock via `Timer.now()` (syscall
    /// clock_gettime). Gates emission of the `_poly_timer_now_ms` helper.
    uses_timer: bool,
    /// Whether the put-streaming concat path can emit integer leaves
    /// (`put "v=" + 42`), which call _print_int_nobuf. Gates that helper's
    /// emission — the flag exists because put-streaming chains do not
    /// otherwise touch the string runtime.
    uses_print_nobuf: bool,
    /// Return type of the function currently being emitted, when it is a
    /// struct: struct-returning functions copy the whole struct through
    /// caller-allocated stack space addressed by %rdi, not through %rax.
    current_return_struct: Option<String>,
    /// Set while rendering a declared-`i64`/`u64` initializer (or an
    /// assignment to one) so an integer `^` computes at 64-bit width.
    power_i64_context: std::cell::Cell<bool>,
    /// Module-level `const` names folded to their integer value. Function
    /// bodies are emitted before `_start` declares the const in its own
    /// frame, so a lookup inside a function must be answerable from here.
    module_const_ints: std::collections::HashMap<String, i64>,
}

impl AsmGenerator {
    fn new() -> Self {
        Self {
            output: String::new(),
            label_counter: 0,
            string_data: Vec::new(),
            vector_data: Vec::new(),
            zero_vectors: Vec::new(),
            uses_vector_methods: false,
            uses_string_concat: false,
            loop_stack: Vec::new(),
            structs: std::collections::HashMap::new(),
            enums: std::collections::HashMap::new(),
            return_structs: std::collections::HashMap::new(),
            return_strings: std::collections::HashSet::new(),
            return_bools: std::collections::HashSet::new(),
            uses_bool_helpers: false,
            uses_timer: false,
            uses_print_nobuf: false,
            current_return_struct: None,
            power_i64_context: std::cell::Cell::new(false),
            module_const_ints: std::collections::HashMap::new(),
        }
    }

    fn fresh_label(&mut self, prefix: &str) -> String {
        let id = self.label_counter;
        self.label_counter += 1;
        format!("{prefix}_{id}")
    }

    fn intern_string(&mut self, value: &str) -> String {
        let label = self.fresh_label("str");
        self.string_data.push((label.clone(), value.to_string()));
        label
    }

    /// Intern an array literal as a static descriptor: an element array of
    /// qwords followed by a `{element_ptr, length}` pair. Returns the
    /// descriptor label. Element expressions must already be constant-folded
    /// to i64 values (the asm subset only supports literal arrays).
    fn intern_vector(&mut self, elements: &[i64]) -> String {
        let element_label = self.fresh_label("vec");
        let descriptor_label = self.fresh_label("vecdesc");
        let rendered: Vec<String> = elements.iter().map(|v| v.to_string()).collect();
        self.vector_data
            .push((descriptor_label.clone(), element_label, rendered));
        descriptor_label
    }

    /// Emit a `var a: [T; N]` declaration: a static descriptor whose element
    /// block is either zero-filled or copied from an array literal. Element
    /// writes go through the indexed-store path; the block lives in `.data`, so
    /// the array is writable but not heap-allocated.
    fn emit_array_declaration(
        &mut self,
        name: &str,
        element_ty: &TypeAnnotation,
        size_expr: &Expression,
        value: Option<&Expression>,
        frame: &mut StackFrame,
    ) -> Result<(), String> {
        if !self.is_integer_type(element_ty) && !self.is_bool_type(element_ty) {
            return Err(
                "Assembly backend arrays support only integer or bool elements".to_string(),
            );
        }
        let declared_len = const_int_value(size_expr)
            .and_then(|value| usize::try_from(value).ok())
            .ok_or_else(|| {
                "Assembly backend array sizes must be non-negative integer literals".to_string()
            })?;
        let descriptor = match value {
            None => self.intern_zero_vector(declared_len),
            Some(Expression::ArrayLiteral(elements)) => {
                let mut values = Vec::with_capacity(elements.len());
                for element in elements {
                    values.push(const_int_value(element).ok_or_else(|| {
                        "Assembly backend array literals only support integer/bool elements"
                            .to_string()
                    })?);
                }
                if values.len() != declared_len {
                    return Err(format!(
                        "Array `{name}` is declared with {declared_len} elements but initialised with {}",
                        values.len()
                    ));
                }
                self.intern_vector(&values)
            }
            Some(_) => {
                return Err(
                    "Assembly backend array declarations need an array literal initializer"
                        .to_string(),
                )
            }
        };
        let loc = frame.allocate(name);
        frame
            .var_types
            .insert(name.to_string(), "array".to_string());
        self.emit_string_addr(&descriptor, loc);
        Ok(())
    }

    fn emit_string_data(&mut self) {
        if self.string_data.is_empty() {
            return;
        }
        // #asm blocks may leave the assembler in any section; string and
        // vector data must land in writable .data.
        self.output.push_str("\n.section .data");
        self.output.push_str("\n# String literals\n");
        for (label, content) in &self.string_data {
            let escaped = asm_escape(content);
            let _ = writeln!(self.output, "{label}: .asciz \"{escaped}\"");
        }
    }
    /// Intern a zero-initialised mutable array of `len` qwords and return its
    /// descriptor label. Used for `var a: [int; N]` declarations, whose
    /// elements are stored in writable `.data`.
    fn intern_zero_vector(&mut self, len: usize) -> String {
        let element_label = self.fresh_label("arr");
        let descriptor_label = self.fresh_label("arrdesc");
        self.zero_vectors
            .push((descriptor_label.clone(), element_label, len));
        descriptor_label
    }

    fn emit_vector_data(&mut self) {
        if self.vector_data.is_empty() && self.zero_vectors.is_empty() {
            return;
        }
        // Same as string data: re-establish .data in case a #asm block left
        // the assembler in another section.
        self.output.push_str("\n.section .data");
        self.output.push_str("\n# Vector literals\n");
        for (descriptor_label, element_label, elements) in &self.vector_data {
            let _ = writeln!(
                self.output,
                "{element_label}: .quad {}",
                elements.join(", ")
            );
            let len = elements.len();
            if self.uses_vector_methods {
                // Growable layout: {data_ptr, length, capacity}. The literal
                // elements start in read-only .rodata-style storage, so
                // capacity is 0 — the first push copies them into the arena
                // via _vec_grow.
                let _ = writeln!(
                    self.output,
                    "{descriptor_label}: .quad {element_label}\n.quad {len}\n.quad 0"
                );
            } else {
                // Immutable layout: {data_ptr, length}.
                let _ = writeln!(
                    self.output,
                    "{descriptor_label}: .quad {element_label}\n.quad {len}"
                );
            }
        }
        for (descriptor_label, element_label, len) in &self.zero_vectors {
            let _ = writeln!(self.output, "{element_label}: .zero {}", len * 8);
            if self.uses_vector_methods {
                // Writable block, so capacity equals the declared length.
                let _ = writeln!(
                    self.output,
                    "{descriptor_label}: .quad {element_label}\n.quad {len}\n.quad {len}"
                );
            } else {
                let _ = writeln!(
                    self.output,
                    "{descriptor_label}: .quad {element_label}\n.quad {len}"
                );
            }
        }
    }

    // -------------------------------------------------------------------
    // Top-level generation
    // -------------------------------------------------------------------

    /// Build a complete x86-64 assembly unit from the parsed program.
    ///
    /// Pass 0 registers type metadata, then user functions are emitted (they
    /// must precede `_start`), and finally the `_start` body. String literals
    /// collected along the way are emitted afterwards in `.data`.
    fn generate(&mut self, program: &ast::Program) -> Result<String, String> {
        // Partition the program: foreign blocks, functions, and everything
        // executable (which runs inside the generated `_start`).
        let mut asm_blocks: Vec<String> = Vec::new();
        let mut functions: Vec<FunctionDecl> = Vec::new();
        let mut top_level: Vec<ast::Spanned<Statement>> = Vec::new();

        for statement in &program.statements {
            match &statement.node {
                Statement::ForeignBlock { language, content } if language == "asm" => {
                    asm_blocks.push(content.clone());
                }
                Statement::ForeignBlock { .. } => {}
                Statement::ExternFunctionDeclaration(_) => {}
                // External crates are a Cargo concern; `dep` declarations are
                // consumed by project generation, not assembly emission.
                Statement::DependencyDeclaration(_) => {}
                Statement::FunctionDeclaration(func) => {
                    functions.push(func.clone());
                }
                _ => top_level.push(statement.clone()),
            }
        }

        // Pass 0: pre-register program-scope struct and enum metadata so
        // function bodies (emitted next) can use these types. Without this,
        // registration would only happen when the declaration statement is
        // reached during _start emission - which runs after every function
        // has already been emitted, making program-scope types unusable.
        // Function signatures are collected too, so inferred variables bound
        // to a call result (`var a := make()`) can resolve struct types.
        self.return_structs.clear();
        self.return_strings.clear();
        self.module_const_ints.clear();
        for statement in &program.statements {
            match &statement.node {
                Statement::StructDeclaration(decl) => {
                    let layout = self.compute_struct_layout(&decl.fields);
                    self.structs.insert(decl.name.clone(), layout);
                }
                Statement::EnumDeclaration(decl) => {
                    let mut tags = std::collections::HashMap::new();
                    for (i, variant) in decl.variants.iter().enumerate() {
                        let name = match variant {
                            ast::EnumVariant::Unit(name) => name.clone(),
                            ast::EnumVariant::Tuple(name, _) => name.clone(),
                            ast::EnumVariant::Struct(name, _) => name.clone(),
                        };
                        tags.insert(name, i as i64);
                    }
                    self.enums.insert(decl.name.clone(), EnumInfo { tags });
                }
                // A module-level `const` is declared by a statement that runs
                // inside `_start`, which is emitted after every function body,
                // so a reference from inside a function found no slot and
                // failed with `Undefined variable`. Folding immediate values
                // into a table makes them visible everywhere.
                Statement::ConstDeclaration { name, value } => {
                    if let Some(folded) = const_int_value(value) {
                        self.module_const_ints.insert(name.clone(), folded);
                    }
                }
                Statement::FunctionDeclaration(func) => {
                    if let Some(TypeAnnotation::Named(type_name)) = &func.return_type {
                        if self.structs.contains_key(type_name) {
                            self.return_structs
                                .insert(func.name.clone(), type_name.clone());
                        }
                        if type_name == "string" || type_name == "ustring" {
                            self.return_strings.insert(func.name.clone());
                        }
                        if type_name == "bool" {
                            self.return_bools.insert(func.name.clone());
                        }
                    }
                }
                _ => {}
            }
        }

        // Pass 1a: emit user-defined functions (must come before _start).
        for func in &functions {
            self.emit_function(func)?;
        }
        let funcs_buf = std::mem::take(&mut self.output);

        // Pass 1b: emit _start body so strings are collected. When the
        // program declares `fn main`, _start calls it (mirroring the Rust
        // target, which wraps top-level statements in a generated `fn main`);
        // otherwise top-level statements run directly in _start.
        let has_main = functions.iter().any(|f| f.name == "main");
        self.output.push_str(".section .text\n");
        self.output.push_str(".globl _start\n\n");
        self.output.push_str("_start:\n");
        // _start is entered by the kernel with rsp 16-byte aligned.
        // pushq %rbp makes it 8 mod 16; subq must be 8 mod 16 so rsp is
        // 0 mod 16 for the statements' frame AND for the `callq main`
        // (the ABI requires 16-byte alignment immediately before a call).
        self.output.push_str("    pushq %rbp\n");
        self.output.push_str("    movq %rsp, %rbp\n");
        self.output.push_str("    subq $4088, %rsp\n");
        self.emit_vector_runtime_init();
        if self.uses_string_concat {
            // Arena cursor starts at the arena base (.bss is zero at load; a
            // static .quad of the address would need a PIE-hostile absolute
            // relocation, same as the vector arena cursor).
            self.output
                .push_str("    # Initialize string arena cursor\n");
            self.output.push_str("    leaq _str_arena(%rip), %rax\n");
            self.output
                .push_str("    movq %rax, _str_arena_cursor(%rip)\n");
        }
        let mut frame = StackFrame::new();
        for stmt in &top_level {
            self.emit_statement(&stmt.node, &mut frame)?;
        }
        if has_main {
            let _ = writeln!(self.output, "    callq main");
        }
        self.emit_exit();
        let start_body = std::mem::take(&mut self.output);

        // Pass 2: compose the full translation unit.
        self.output.push_str("# Generated from Poly source code.\n");
        self.output
            .push_str("# Target: x86-64 Linux (AT&T syntax, syscalls)\n\n");
        self.output.push_str(".section .bss\n");
        self.output.push_str(".lcomm _itoa_buf, 32\n\n");
        self.output.push_str(".section .data\n");
        self.output.push_str("_newline: .byte 10\n");
        self.output.push_str("_minus:   .byte 45\n\n");
        for block in &asm_blocks {
            self.output.push_str(block.trim_matches('\n'));
            self.output.push('\n');
        }
        self.emit_string_data();
        self.emit_vector_data();
        // Functions in .text, then _start in .text
        self.output.push_str(".section .text\n\n");
        self.output.push_str(&funcs_buf);
        self.output.push('\n');
        self.output.push_str(&start_body);

        // Runtime helper: _print_int — convert integer in %rdi to decimal
        // and write via sys_write (syscall 1). Also _print_int_nobuf (no newline).
        self.output.push_str("\n# Runtime helpers\n");
        self.output.push_str("_print_int:\n");
        self.output.push_str("    pushq %rbp\n");
        self.output.push_str("    movq %rsp, %rbp\n");
        self.output.push_str("    subq $32, %rsp\n");
        // Handle negative
        self.output.push_str("    movq %rdi, %rax\n");
        self.output.push_str("    testq %rax, %rax\n");
        let digits_label = self.fresh_label("digits");
        let _ = writeln!(self.output, "    jge {digits_label}");
        // Negative: reduce to the absolute value FIRST (the sys_write setup
        // below clobbers %rdi, and the syscall clobbers %rax), stash it in
        // the reserved local slot across the syscall, then print the sign.
        self.output.push_str("    negq %rax\n");
        self.output.push_str("    movq %rax, (%rsp)\n");
        self.output.push_str("    movq $1, %rax\n");
        self.output.push_str("    movq $1, %rdi\n");
        self.output.push_str("    leaq _minus(%rip), %rsi\n");
        self.output.push_str("    movq $1, %rdx\n");
        self.output.push_str("    syscall\n");
        self.output.push_str("    movq (%rsp), %rax\n");
        let _ = writeln!(self.output, "{digits_label}:");
        // Convert digits: rax = absolute value, fill buffer from end
        self.output.push_str("    leaq _itoa_buf+31(%rip), %rcx\n");
        self.output.push_str("    movb $10, (%rcx)\n"); // newline at end
        self.output.push_str("    decq %rcx\n");
        self.output.push_str("    movq $1, %r8\n"); // length counter
        let loop_label = self.fresh_label("itoa");
        let done_label = self.fresh_label("itoa_done");
        let _ = writeln!(self.output, "{loop_label}:");
        self.output.push_str("    xorq %rdx, %rdx\n");
        self.output.push_str("    movq $10, %r9\n");
        self.output.push_str("    divq %r9\n"); // rax=quotient, rdx=remainder
        self.output.push_str("    addb $48, %dl\n"); // to ASCII
        self.output.push_str("    movb %dl, (%rcx)\n");
        self.output.push_str("    decq %rcx\n");
        self.output.push_str("    incq %r8\n");
        self.output.push_str("    testq %rax, %rax\n");
        let _ = writeln!(self.output, "    jnz {loop_label}");
        self.output.push_str("    incq %rcx\n"); // point to first digit
        let _ = writeln!(self.output, "{done_label}:");
        // r8 already counts digits + newline
        // sys_write(1, rcx, r8)
        self.output.push_str("    movq $1, %rax\n");
        self.output.push_str("    movq $1, %rdi\n");
        self.output.push_str("    movq %rcx, %rsi\n");
        self.output.push_str("    movq %r8, %rdx\n");
        self.output.push_str("    syscall\n");
        self.output.push_str("    movq %rbp, %rsp\n");
        self.output.push_str("    popq %rbp\n");
        self.output.push_str("    retq\n\n");

        if self.uses_print_nobuf {
            self.emit_print_int_nobuf();
        }
        // Bool rendering helpers, on request only: they call into the string
        // runtime (_strlen/_str_alloc), so requesting them forces that block
        // on (it is emitted just below).
        if self.uses_bool_helpers {
            self.uses_string_concat = true;
            self.emit_bool_runtime();
        }

        if self.uses_timer {
            self.emit_timer_runtime();
        }

        self.emit_vector_runtime();
        self.emit_string_concat_runtime();

        Ok(std::mem::take(&mut self.output))
    }

    /// `_poly_timer_now_ms`: wall-clock milliseconds since the Unix epoch in
    /// %rax, via the clock_gettime syscall (228) reading CLOCK_REALTIME (0)
    /// into a 16-byte timespec on the stack (tv_sec then tv_nsec), then
    /// assembling `sec * 1000 + nsec / 1_000_000`. The timespec buffer is
    /// stack-local so no .bss backing is needed; the return is a plain i64,
    /// matching the Rust target's SystemTime::now().duration_since(UNIX_EPOCH).
    fn emit_timer_runtime(&mut self) {
        self.output.push_str("_poly_timer_now_ms:\n");
        self.output.push_str("    pushq %rbp\n");
        self.output.push_str("    movq %rsp, %rbp\n");
        // 16-byte timespec: [rbp-16]=tv_sec, [rbp-8]=tv_nsec.
        self.output.push_str("    subq $16, %rsp\n");
        self.output.push_str("    movq $228, %rax\n"); // syscall: clock_gettime
        self.output.push_str("    movq $0, %rdi\n"); // CLOCK_REALTIME
        self.output.push_str("    leaq -16(%rbp), %rsi\n"); // &ts
        self.output.push_str("    xorq %rdx, %rdx\n"); // NULL tz
        self.output.push_str("    syscall\n");
        // ms = sec * 1000 + nsec / 1000000
        self.output.push_str("    movq -16(%rbp), %rax\n"); // tv_sec
        self.output.push_str("    imulq $1000, %rax\n"); // sec*1000
        self.output.push_str("    pushq %rax\n"); // stash sec*1000
        self.output.push_str("    movq -8(%rbp), %rax\n"); // tv_nsec
        self.output.push_str("    xorq %rdx, %rdx\n"); // clear high dividend half
        self.output.push_str("    movq $1000000, %rcx\n");
        self.output.push_str("    divq %rcx\n"); // nsec/1e6 in %rax
        self.output.push_str("    popq %rcx\n"); // sec*1000
        self.output.push_str("    addq %rcx, %rax\n"); // total ms
        self.output.push_str("    movq %rbp, %rsp\n");
        self.output.push_str("    popq %rbp\n");
        self.output.push_str("    retq\n\n");
    }

    /// `_print_int_nobuf`: `_print_int` without the trailing newline — the
    /// put-streaming concat fallback for integer leaves (`put "v=" + 42`).
    /// The old code referenced this symbol without ever emitting it, so any
    /// such program failed to link.
    fn emit_print_int_nobuf(&mut self) {
        self.output.push_str("_print_int_nobuf:\n");
        self.output.push_str("    pushq %rbp\n");
        self.output.push_str("    movq %rsp, %rbp\n");
        self.output.push_str("    subq $32, %rsp\n");
        self.output.push_str("    movq %rdi, %rax\n");
        self.output.push_str("    testq %rax, %rax\n");
        let digits_label = self.fresh_label("digits");
        let _ = writeln!(self.output, "    jge {digits_label}");
        self.output.push_str("    negq %rax\n");
        self.output.push_str("    movq %rax, (%rsp)\n");
        self.output.push_str("    movq $1, %rax\n");
        self.output.push_str("    movq $1, %rdi\n");
        self.output.push_str("    leaq _minus(%rip), %rsi\n");
        self.output.push_str("    movq $1, %rdx\n");
        self.output.push_str("    syscall\n");
        self.output.push_str("    movq (%rsp), %rax\n");
        let _ = writeln!(self.output, "{digits_label}:");
        self.output.push_str("    leaq _itoa_buf+31(%rip), %rcx\n");
        self.output.push_str("    decq %rcx\n");
        // Counter starts at 0 — unlike _print_int, no newline byte follows
        // the digits (its r8=1 counts that newline).
        self.output.push_str("    xorq %r8, %r8\n");
        let loop_label = self.fresh_label("itoa");
        let done_label = self.fresh_label("itoa_done");
        let _ = writeln!(self.output, "{loop_label}:");
        self.output.push_str("    xorq %rdx, %rdx\n");
        self.output.push_str("    movq $10, %r9\n");
        self.output.push_str("    divq %r9\n");
        self.output.push_str("    addb $48, %dl\n");
        self.output.push_str("    movb %dl, (%rcx)\n");
        self.output.push_str("    decq %rcx\n");
        self.output.push_str("    incq %r8\n");
        self.output.push_str("    testq %rax, %rax\n");
        let _ = writeln!(self.output, "    jnz {loop_label}");
        self.output.push_str("    incq %rcx\n");
        let _ = writeln!(self.output, "{done_label}:");
        self.output.push_str("    movq $1, %rax\n");
        self.output.push_str("    movq $1, %rdi\n");
        self.output.push_str("    movq %rcx, %rsi\n");
        self.output.push_str("    movq %r8, %rdx\n");
        self.output.push_str("    syscall\n");
        self.output.push_str("    movq %rbp, %rsp\n");
        self.output.push_str("    popq %rbp\n");
        self.output.push_str("    retq\n\n");
    }

    /// Bool rendering helpers: `_print_bool` (0/1 -> "true"/"false" text +
    /// newline), `_bool_str` (0/1 -> static "true"/"false" address), and
    /// `_bool_to_string` (0/1 -> NUL-terminated arena copy). Matching the
    /// Rust target's Display output keeps all four targets identical. These
    /// call into the string runtime (_strlen/_str_alloc); the caller must
    /// ensure that block is emitted (uses_string_concat forced on).
    fn emit_bool_runtime(&mut self) {
        // _print_bool: 0/1 in %rdi rendered as "false"/"true" + newline.
        // The length comes from _strlen because the renderings differ
        // (4 vs 5 bytes) — never hardcode it.
        self.output.push_str("_print_bool:\n");
        self.output.push_str("    pushq %rbp\n");
        self.output.push_str("    movq %rsp, %rbp\n");
        self.output.push_str("    callq _bool_str\n");
        self.output.push_str("    movq %rax, %rdi\n");
        self.output.push_str("    pushq %rdi\n");
        self.output.push_str("    callq _strlen\n");
        self.output.push_str("    movq %rax, %rdx\n");
        self.output.push_str("    popq %rsi\n");
        self.output.push_str("    movq $1, %rax\n");
        self.output.push_str("    movq $1, %rdi\n");
        self.output.push_str("    syscall\n");
        self.output.push_str("    leaq _newline(%rip), %rsi\n");
        self.output.push_str("    movq $1, %rdx\n");
        self.output.push_str("    movq $1, %rax\n");
        self.output.push_str("    movq $1, %rdi\n");
        self.output.push_str("    syscall\n");
        self.output.push_str("    movq %rbp, %rsp\n");
        self.output.push_str("    popq %rbp\n");
        self.output.push_str("    retq\n\n");

        // _bool_str: 0/1 in %rdi -> %rax = address of "false"/"true".
        // (leaq does not touch flags, so the cmovzq sees testq's ZF.)
        self.output.push_str("_bool_str:\n");
        self.output.push_str("    testq %rdi, %rdi\n");
        self.output.push_str("    leaq _bool_false(%rip), %rax\n");
        self.output.push_str("    leaq _bool_true(%rip), %rcx\n");
        self.output.push_str("    cmovzq %rax, %rcx\n");
        self.output.push_str("    movq %rcx, %rax\n");
        self.output.push_str("    retq\n\n");

        // Bool renderings (4 and 5 bytes; lengths derived via _strlen).
        self.output.push_str("_bool_true: .asciz \"true\"\n");
        self.output.push_str("_bool_false: .asciz \"false\"\n\n");

        // _bool_to_string: 0/1 in %rdi -> %rax = NUL-terminated arena copy
        // of "false"/"true" (a first-class string value, like _int_to_string).
        self.output.push_str("_bool_to_string:\n");
        self.output.push_str("    pushq %rbp\n");
        self.output.push_str("    movq %rsp, %rbp\n");
        self.output.push_str("    pushq %rbx\n");
        self.output.push_str("    callq _bool_str\n");
        self.output.push_str("    movq %rax, %rbx\n");
        self.output.push_str("    movq $6, %rdi\n");
        self.output.push_str("    callq _str_alloc\n");
        self.output.push_str("    movq %rax, %rdi\n");
        self.output.push_str("    xorq %rsi, %rsi\n");
        let bool_ts_label = self.fresh_label("bool_ts");
        let _ = writeln!(self.output, "{bool_ts_label}:");
        self.output.push_str("    movzbl (%rbx,%rsi), %eax\n");
        self.output.push_str("    testb %al, %al\n");
        let bool_ts_done = self.fresh_label("bool_ts_done");
        let _ = writeln!(self.output, "    jz {bool_ts_done}");
        self.output.push_str("    movb %al, (%rdi,%rsi)\n");
        self.output.push_str("    incq %rsi\n");
        let _ = writeln!(self.output, "    jmp {bool_ts_label}");
        let _ = writeln!(self.output, "{bool_ts_done}:");
        self.output.push_str("    movb $0, (%rdi,%rsi)\n");
        self.output.push_str("    movq %rdi, %rax\n");
        self.output.push_str("    popq %rbx\n");
        self.output.push_str("    movq %rbp, %rsp\n");
        self.output.push_str("    popq %rbp\n");
        self.output.push_str("    retq\n\n");
    }

    /// Runtime helpers for growable vectors.
    ///
    /// A growable vector is a writable descriptor `{data_ptr, length,
    /// capacity}` whose element storage comes from a static bump arena
    /// (`_vec_arena`). The arena is never freed (programs are run-once),
    /// which keeps the subset free of allocator complexity while allowing
    /// `push`/`pop` to mutate vectors declared with `var`.
    ///
    /// - `_vec_grow(%rdi=descriptor) -> %rax = new data ptr`: doubles the
    ///   capacity (starting at 8), copies elements into fresh arena space.
    /// - `_vec_push(%rdi=descriptor, %rsi=value)`: appends, growing if
    ///   `length == capacity`.
    /// - `_vec_pop(%rdi=descriptor) -> %rax = value`: removes and returns
    ///   the last element, or 0 when empty.
    fn emit_vector_runtime(&mut self) {
        if !self.uses_vector_methods {
            return;
        }
        self.output.push_str("\n# Growable vector runtime\n");
        // Static bump arena. Growth doubles and never reuses the old block,
        // so lifetime consumption is about twice the final vector size; 8 MiB
        // keeps the 1M-prime sieve (a ~1 MiB flag vector) comfortably inside.
        // It must live in .bss (writable, no disk image) — emitting it in
        // .text made writes fault and absolute references unresolvable in
        // PIE links.
        self.output.push_str("\n.section .bss\n");
        self.output.push_str("_vec_arena:");
        self.output
            .push_str("    .zero 8388608\n_vec_arena_end:\n\n");
        self.output.push_str(".section .text\n");

        // _vec_grow: rdi = descriptor. Returns new data pointer in rax and
        // updates descriptor {data, capacity}; length is caller-managed.
        self.output.push_str("_vec_grow:\n");
        self.output.push_str("    pushq %rbp\n");
        self.output.push_str("    movq %rsp, %rbp\n");
        self.output.push_str("    pushq %rbx\n");
        self.output.push_str("    pushq %r12\n");
        self.output.push_str("    pushq %r13\n");
        self.output.push_str("    pushq %r14\n");
        self.output.push_str("    movq %rdi, %rbx\n"); // rbx = descriptor
                                                       // r12 = new capacity = max(8, capacity * 2)
        self.output.push_str("    movq 16(%rbx), %r12\n");
        self.output.push_str("    testq %r12, %r12\n");
        let have_cap = self.fresh_label("grow_cap");
        let _ = writeln!(self.output, "    jnz {have_cap}");
        self.output.push_str("    movq $8, %r12\n");
        let _ = writeln!(self.output, "{have_cap}:");
        self.output.push_str("    addq %r12, %r12\n");
        // r13 = byte size = capacity * 8
        self.output.push_str("    movq %r12, %r13\n");
        self.output.push_str("    shlq $3, %r13\n");
        // Bump-allocate: r14 = old arena cursor; advance by size.
        self.output
            .push_str("    movq _vec_arena_cursor(%rip), %r14\n");
        self.output.push_str("    movq %r14, %rax\n");
        self.output.push_str("    addq %r13, %rax\n");
        let arena_full = self.fresh_label("grow_full");
        // RIP-relative compare: an immediate `_vec_arena_end` operand would
        // need an absolute 32-bit relocation, which breaks PIE linking.
        self.output
            .push_str("    leaq _vec_arena_end(%rip), %rcx\n");
        self.output.push_str("    cmpq %rcx, %rax\n");
        let _ = writeln!(self.output, "    ja {arena_full}");
        // Commit the bump: cursor lives in a reserved .qword after the arena.
        self.output
            .push_str("    movq %rax, _vec_arena_cursor(%rip)\n");
        let grown = self.fresh_label("grown");
        let _ = writeln!(self.output, "    jmp {grown}");
        // Arena exhausted: fail loudly (diagnostic on stderr, exit code 42)
        // rather than corrupt. Written to fd 2 so diagnostics never mix
        // with program stdout.
        let _ = writeln!(self.output, "{arena_full}:");
        self.output.push_str("    movq $60, %rax\n");
        self.output.push_str("    movq $42, %rdi\n");
        self.output.push_str("    syscall\n");
        let _ = writeln!(self.output, "{grown}:");
        // Copy old elements (length in descriptor[1]) into the new block.
        // %rax is the advanced cursor (the block's *end*), so the copy and
        // the stored descriptor both take the block start from %r14. Using
        // %rax here made every vector point past its own allocation; it only
        // looked correct while a single vector happened to be the last thing
        // in the arena, and faulted as soon as the allocation crossed a page.
        self.output.push_str("    movq 0(%rbx), %rsi\n"); // old data
        self.output.push_str("    movq %r14, %rax\n"); // new data = block start
        self.output.push_str("    movq %rax, %rdi\n");
        self.output.push_str("    movq 8(%rbx), %rcx\n"); // length
        self.output.push_str("    rep movsq\n");
        // Update descriptor: new data pointer and capacity.
        self.output.push_str("    movq %rax, 0(%rbx)\n");
        self.output.push_str("    movq %r12, 16(%rbx)\n");
        self.output.push_str("    popq %r14\n");
        self.output.push_str("    popq %r13\n");
        self.output.push_str("    popq %r12\n");
        self.output.push_str("    popq %rbx\n");
        self.output.push_str("    popq %rbp\n");
        self.output.push_str("    retq\n\n");

        // _vec_push: rdi = descriptor, rsi = element value.
        // The value in %rsi must survive the grow call (`rep movsq` inside
        // _vec_grow clobbers %rsi/%rdi/%rcx), so it is stashed in %r15 —
        // callee-saved and unused by the rest of the runtime.
        self.output.push_str("_vec_push:\n");
        self.output.push_str("    pushq %rbp\n");
        self.output.push_str("    movq %rsp, %rbp\n");
        self.output.push_str("    pushq %rbx\n");
        self.output.push_str("    pushq %r15\n");
        self.output.push_str("    movq %rdi, %rbx\n");
        self.output.push_str("    movq %rsi, %r15\n");
        self.output.push_str("    movq 8(%rbx), %rax\n");
        self.output.push_str("    cmpq 16(%rbx), %rax\n");
        let push_room = self.fresh_label("push_room");
        let _ = writeln!(self.output, "    jb {push_room}");
        self.output.push_str("    movq %rbx, %rdi\n");
        let _ = writeln!(self.output, "    callq _vec_grow");
        let _ = writeln!(self.output, "{push_room}:");
        // data[length] = value; length += 1
        self.output.push_str("    movq 0(%rbx), %rcx\n");
        self.output.push_str("    movq 8(%rbx), %rax\n");
        self.output.push_str("    movq %r15, (%rcx,%rax,8)\n");
        self.output.push_str("    addq $1, %rax\n");
        self.output.push_str("    movq %rax, 8(%rbx)\n");
        self.output.push_str("    popq %r15\n");
        self.output.push_str("    popq %rbx\n");
        self.output.push_str("    popq %rbp\n");
        self.output.push_str("    retq\n\n");

        // _vec_pop: rdi = descriptor. Returns last element (0 if empty).
        self.output.push_str("_vec_pop:\n");
        self.output.push_str("    movq 8(%rdi), %rax\n");
        let pop_have = self.fresh_label("pop_have");
        let _ = writeln!(self.output, "    testq %rax, %rax\n");
        let _ = writeln!(self.output, "    jnz {pop_have}");
        self.output.push_str("    xorq %rax, %rax\n");
        self.output.push_str("    retq\n");
        let _ = writeln!(self.output, "{pop_have}:");
        self.output.push_str("    subq $1, %rax\n");
        self.output.push_str("    movq %rax, 8(%rdi)\n");
        self.output.push_str("    movq 0(%rdi), %rcx\n");
        self.output.push_str("    movq (%rcx,%rax,8), %rax\n");
        self.output.push_str("    retq\n\n");

        // Arena allocation cursor lives in .bss (writable, zero at load).
        // It cannot be initialized statically to `_vec_arena` — a `.quad
        // _vec_arena` in .data would need an absolute 32-bit relocation,
        // which fails under PIE linking — so _start initializes it at
        // runtime (see emit_vector_runtime_init).
        self.output.push_str("\n.section .bss\n");
        self.output.push_str("_vec_arena_cursor: .zero 8\n\n");
        self.output.push_str(".section .text\n");
    }

    /// One-time initialization of the vector arena cursor, emitted at the top
    /// of `_start` before any user code runs.
    fn emit_vector_runtime_init(&mut self) {
        if !self.uses_vector_methods {
            return;
        }
        self.output
            .push_str("    # Initialize growable-vector arena cursor\n");
        self.output.push_str("    leaq _vec_arena(%rip), %rax\n");
        self.output
            .push_str("    movq %rax, _vec_arena_cursor(%rip)\n");
    }

    fn emit_exit(&mut self) {
        self.output.push_str("    # sys_exit(0)\n");
        self.output.push_str("    movq $60, %rax\n");
        self.output.push_str("    xorq %rdi, %rdi\n");
        self.output.push_str("    syscall\n");
    }

    // -------------------------------------------------------------------
    // Functions
    // -------------------------------------------------------------------

    fn emit_function(&mut self, func: &ast::FunctionDecl) -> Result<(), String> {
        if func.is_async || !func.generics.is_empty() {
            return Err(format!(
                "Assembly backend does not support async or generic Poly function `{}`; use a #asm definition",
                func.name
            ));
        }

        let mut frame = StackFrame::new();
        // A struct-returning function receives a hidden first parameter in
        // %rdi: the address of caller-allocated space for the whole struct.
        // Shift the visible parameters' registers accordingly and remember
        // the convention for the return statement.
        let previous_return_struct = self.current_return_struct.take();
        let return_struct = match &func.return_type {
            Some(TypeAnnotation::Named(type_name)) if self.structs.contains_key(type_name) => {
                self.current_return_struct = Some(type_name.clone());
                Some(type_name.clone())
            }
            _ => {
                self.current_return_struct = None;
                None
            }
        };
        let param_regs: &[&str] = if return_struct.is_some() {
            &["%rsi", "%rdx", "%rcx", "%r8", "%r9"]
        } else {
            &["%rdi", "%rsi", "%rdx", "%rcx", "%r8", "%r9"]
        };
        let mut param_moves = String::new();
        for (i, param) in func.params.iter().enumerate() {
            let loc = frame.allocate(&param.name);
            if let Location::Stack(offset) = loc {
                let reg = param_regs.get(i).copied().unwrap_or("%rdi");
                let _ = writeln!(param_moves, "    movq {reg}, -{offset}(%rbp)");
            }
            // Record struct-typed parameters so field access inside the body
            // can resolve layout offsets (mirrors the var-declaration path).
            // Structs are passed by reference; mark them so field access
            // dereferences through the slot.
            if let TypeAnnotation::Named(type_name) = &param.ty {
                if self.structs.contains_key(type_name) {
                    frame
                        .var_types
                        .insert(param.name.clone(), type_name.clone());
                    frame.byref_structs.insert(param.name.clone());
                }
            }
        }
        // Emit the body into a scratch buffer first so that every local and
        // temporary slot (expression immediates, vector index/result spills,
        // for-in cursors) is allocated BEFORE the prologue's `subq` is
        // emitted. Sizing the frame from a per-statement estimate undersized
        // functions with many temporaries: their locals were written below
        // %rsp and clobbered by helper-call frames.
        let saved_output = std::mem::take(&mut self.output);
        if let Some(body) = &func.body {
            for stmt in body {
                self.emit_statement(&stmt.node, &mut frame)?;
            }
        }
        let body_buf = std::mem::take(&mut self.output);
        self.output = saved_output;

        let _ = writeln!(self.output, ".globl {name}", name = func.name);
        let _ = writeln!(self.output, "{name}:", name = func.name);
        self.output.push_str("    pushq %rbp\n");
        self.output.push_str("    movq %rsp, %rbp\n");

        let frame_size = frame.frame_size();
        if frame_size > 0 {
            let _ = writeln!(self.output, "    subq ${frame_size}, %rsp");
        }
        self.output.push_str(&param_moves);
        self.output.push_str(&body_buf);

        self.output.push_str("    movq $0, %rax\n");
        self.output.push_str("    movq %rbp, %rsp\n");
        self.output.push_str("    popq %rbp\n");
        self.output.push_str("    retq\n\n");

        self.current_return_struct = previous_return_struct;
        Ok(())
    }

    // -------------------------------------------------------------------
    // Statements
    // -------------------------------------------------------------------

    fn emit_statement(&mut self, stmt: &Statement, frame: &mut StackFrame) -> Result<(), String> {
        match stmt {
            Statement::VarDeclaration { name, ty, value } => {
                if let Some(TypeAnnotation::Array(element_ty, size_expr)) = ty {
                    return self.emit_array_declaration(
                        name,
                        element_ty,
                        size_expr,
                        value.as_ref(),
                        frame,
                    );
                }
                // Inferred declaration of a string value (`var t := a + "b"`
                // or a string-literal init): record string-ness so `put t`
                // uses the strlen writer and value-position concat treats the
                // variable as a string. Runs before the emit so concat sees
                // the type while rendering its operands, and so a chain whose
                // base is an earlier string variable (`var u := t + s`)
                // classifies correctly via is_string_valued's var lookup.
                if ty.is_none()
                    && value
                        .as_ref()
                        .is_some_and(|value_expr| self.is_string_valued(value_expr, frame))
                {
                    frame.var_types.insert(name.clone(), "ustring".to_string());
                }
                // Inferred declaration of a struct value (`var p := Point
                // { .. }` or `var a := make()`): record the value's struct
                // type so later field access can resolve offsets. Only known
                // structs are recorded; the checker has already rejected
                // unknown types.
                let inferred_struct = if ty.is_none() {
                    match value.as_ref() {
                        Some(Expression::StructLiteral {
                            name: literal_name, ..
                        }) => Some(literal_name.clone()),
                        Some(Expression::Call { func, .. }) => match func.as_ref() {
                            Expression::Identifier(callee) => {
                                self.return_structs.get(callee).cloned()
                            }
                            _ => None,
                        },
                        _ => None,
                    }
                } else {
                    None
                };
                if let Some(struct_name) = &inferred_struct {
                    if self.structs.contains_key(struct_name) {
                        frame.var_types.insert(name.clone(), struct_name.clone());
                    }
                }
                // Allocate with proper size for struct/enum types.
                let loc = if let Some(TypeAnnotation::Named(type_name)) = ty {
                    if let Some(layout) = self.structs.get(type_name) {
                        let total: u32 = layout
                            .values()
                            .map(|f| {
                                // Round each field up to 8-byte slot
                                f.size.div_ceil(8) * 8
                            })
                            .sum();
                        frame.allocate_struct(name, total)
                    } else if self.enums.contains_key(type_name) {
                        frame.allocate_struct(name, 40) // enum tag (8) + up to 4 payload slots (32)
                    } else {
                        frame.allocate(name)
                    }
                } else if let Some(struct_name) = &inferred_struct {
                    // Struct-sized storage so field access and whole-struct
                    // copies address the right slots (allocate_struct returns
                    // the existing slot on repeat calls, so the size must be
                    // correct at first allocation).
                    if self.structs.contains_key(struct_name) {
                        let layout = self
                            .structs
                            .get(struct_name)
                            .ok_or_else(|| "checked contains_key above".to_string())?;
                        let total: u32 = layout.values().map(|f| f.size.div_ceil(8) * 8).sum();
                        frame.allocate_struct(name, total)
                    } else {
                        frame.allocate(name)
                    }
                } else {
                    frame.allocate(name)
                };
                if let Some(ty) = ty {
                    if !self.is_integer_type(ty)
                        && !self.is_bool_type(ty)
                        && !self.is_string_type(ty)
                        && !self.is_struct_type(ty)
                        && !self.is_enum_type(ty)
                        && !self.is_reference_type(ty)
                        && !self.is_vector_type(ty)
                    {
                        return Err(format!(
                            concat!(
                                "Assembly backend does not support type `{ty:?}` for `{name}`; use integer, bool, string, s",
                                "truct, enum, or Vec<T>",
                            ),
                            ty = ty,
                            name = name,
                        ));
                    }
                    // Record vector element types for typed for-in bindings and
                    // typed `put` of indexed elements.
                    if let Some(elem) = Self::vector_element_type(ty) {
                        let elem_name = if Self::vector_element_is_integer(&elem) {
                            "int".to_string()
                        } else if matches!(&elem, TypeAnnotation::Named(n) if n == "char") {
                            "char".to_string()
                        } else if self.is_string_type(&elem) {
                            "string".to_string()
                        } else {
                            "int".to_string()
                        };
                        frame
                            .var_types
                            .insert(format!("__vecelem_{name}"), elem_name);
                    }
                    // Record struct/enum/string types for typed access (fields,
                    // strlen-based `put` of string variables). Declared-`i64`
                    // variables are recorded so `is_i64_expr` keeps their
                    // arithmetic at 64 bits instead of the default 32-bit wrap.
                    if let TypeAnnotation::Named(type_name) = ty {
                        if type_name == "i64" || type_name == "u64" {
                            frame.var_types.insert(name.clone(), type_name.clone());
                        }
                        if self.structs.contains_key(type_name)
                            || self.enums.contains_key(type_name)
                            || type_name == "string"
                            || type_name == "ustring"
                            || type_name == "bool"
                        {
                            frame.var_types.insert(name.clone(), type_name.clone());
                        }
                    }
                }
                if let Some(val) = value {
                    // A declared-`i64`/`u64` initializer renders in an i64
                    // context so an integer `^` (`var big i64 := 2 ^ 40`)
                    // stays 64-bit: neither operand is 64-bit-classified on
                    // its own, so operand classification alone would let the
                    // default-width path truncate the result.
                    let aggregate = matches!(
                        ty,
                        Some(TypeAnnotation::Named(type_name))
                            if self.structs.contains_key(type_name)
                                || self.enums.contains_key(type_name)
                    ) || inferred_struct.is_some();
                    let previous_power_i64 = self.power_i64_context.replace(
                        matches!(ty, Some(TypeAnnotation::Named(n)) if n == "i64" || n == "u64"),
                    );
                    if !aggregate && self.emit_plain_value_to_loc(val, loc, frame)? {
                        self.power_i64_context.set(previous_power_i64);
                        return Ok(());
                    }
                    let expr_loc = self.emit_expr(val, frame);
                    self.power_i64_context.set(previous_power_i64);
                    let expr_loc = expr_loc?;
                    // For struct types, copy field-by-field.
                    if let Some(TypeAnnotation::Named(type_name)) = ty {
                        if let Some(layout) = self.structs.get(type_name) {
                            // Struct: copy field-by-field
                            if let (Location::Stack(dest_off), Location::Stack(src_off)) =
                                (loc, expr_loc)
                            {
                                let mut fields: Vec<&FieldInfo> = layout.values().collect();
                                fields.sort_by_key(|f| f.offset);
                                for field_info in fields {
                                    let _ = writeln!(
                                        self.output,
                                        "    movq -{}(%rbp), %rax",
                                        src_off + field_info.offset
                                    );
                                    let _ = writeln!(
                                        self.output,
                                        "    movq %rax, -{}(%rbp)",
                                        dest_off + field_info.offset
                                    );
                                }
                            }
                        } else if self.enums.contains_key(type_name) {
                            // Enum: copy tag + all 5 qword slots
                            if let (Location::Stack(dest_off), Location::Stack(src_off)) =
                                (loc, expr_loc)
                            {
                                for slot in 0..5u32 {
                                    let _ = writeln!(
                                        self.output,
                                        "    movq -{}(%rbp), %rax",
                                        src_off + slot * 8
                                    );
                                    let _ = writeln!(
                                        self.output,
                                        "    movq %rax, -{}(%rbp)",
                                        dest_off + slot * 8
                                    );
                                }
                            }
                        } else {
                            self.move_to_loc(expr_loc, loc, frame)?;
                        }
                    } else if let Some(struct_name) = &inferred_struct {
                        // Inferred struct-typed declaration: copy one slot
                        // per field (both sides use the slot layout).
                        if let (Location::Stack(dest_off), Location::Stack(src_off)) =
                            (loc, expr_loc)
                        {
                            if let Some(layout) = self.structs.get(struct_name) {
                                let total: u32 =
                                    layout.values().map(|f| f.size.div_ceil(8) * 8).sum();
                                for slot in 0..total / 8 {
                                    let _ = writeln!(
                                        self.output,
                                        "    movq -{}(%rbp), %rax",
                                        src_off + slot * 8
                                    );
                                    let _ = writeln!(
                                        self.output,
                                        "    movq %rax, -{}(%rbp)",
                                        dest_off + slot * 8
                                    );
                                }
                            } else {
                                self.move_to_loc(expr_loc, loc, frame)?;
                            }
                        } else {
                            self.move_to_loc(expr_loc, loc, frame)?;
                        }
                    } else {
                        self.move_to_loc(expr_loc, loc, frame)?;
                    }
                } else {
                    self.emit_store_const(loc, 0);
                }
            }
            Statement::LetDeclaration { name, ty: _, value } => {
                let loc = frame.allocate(name);
                if !self.emit_plain_value_to_loc(value, loc, frame)? {
                    let expr_loc = self.emit_expr(value, frame)?;
                    self.move_to_loc(expr_loc, loc, frame)?;
                }
            }
            Statement::ConstDeclaration { name, value } => {
                let loc = frame.allocate(name);
                if !self.emit_plain_value_to_loc(value, loc, frame)? {
                    let expr_loc = self.emit_expr(value, frame)?;
                    self.move_to_loc(expr_loc, loc, frame)?;
                }
            }
            Statement::Assignment { target, value } => {
                // Indexed store: `a[i] := value`. Same descriptor walk as the
                // read path, then a 64-bit store into the element slot. Bounds
                // stay unchecked (the checker validates types only), matching
                // the read path.
                if let Expression::Index { object, index } = target {
                    let obj_loc = self.emit_expr(object, frame)?;
                    let idx_loc = self.emit_expr(index, frame)?;
                    let val_loc = self.emit_expr(value, frame)?;
                    let ptr_slot = frame.allocate_temp();
                    self.load_to_reg(obj_loc, "%rax", frame)?;
                    self.output.push_str("    movq (%rax), %rax\n");
                    self.move_to_loc(Location::Reg("%rax"), ptr_slot, frame)?;
                    self.load_to_reg(ptr_slot, "%rax", frame)?;
                    self.load_to_reg(idx_loc, "%rcx", frame)?;
                    self.output.push_str("    shlq $3, %rcx\n");
                    self.output.push_str("    addq %rcx, %rax\n");
                    self.load_to_reg(val_loc, "%rdx", frame)?;
                    self.output.push_str("    movq %rdx, (%rax)\n");
                    return Ok(());
                }
                let target_name = match target {
                    Expression::Identifier(n) => n.clone(),
                    _ => {
                        return Err(
                            "Assembly backend only supports assignment to variables".to_string()
                        )
                    }
                };
                let dest = frame
                    .get(&target_name)
                    .ok_or_else(|| format!("Undefined variable `{target_name}`"))?;
                if frame
                    .var_types
                    .get(&target_name)
                    .is_some_and(|ty| ty == "array")
                {
                    return Err(format!(
                        "Cannot assign a whole array to `{target_name}`; assign an index instead"
                    ));
                }
                let dest_is_struct = frame
                    .var_types
                    .get(&target_name)
                    .is_some_and(|ty| self.structs.contains_key(ty));
                if !dest_is_struct && self.emit_plain_value_to_loc(value, dest, frame)? {
                    return Ok(());
                }
                // Assignment to a declared-`i64`/`u64` variable keeps an
                // integer `^` RHS at 64-bit width (same as the declaration).
                let previous_power_i64 = self.power_i64_context.replace(
                    frame
                        .var_types
                        .get(&target_name)
                        .is_some_and(|ty| ty == "i64" || ty == "u64"),
                );
                let expr_loc = self.emit_expr(value, frame);
                self.power_i64_context.set(previous_power_i64);
                let expr_loc = expr_loc?;
                // For struct types, copy field-by-field.
                if let Some(type_name) = frame.var_types.get(&target_name).cloned() {
                    if let Some(layout) = self.structs.get(&type_name) {
                        if let (Location::Stack(dest_off), Location::Stack(src_off)) =
                            (dest, expr_loc)
                        {
                            let mut fields: Vec<&FieldInfo> = layout.values().collect();
                            fields.sort_by_key(|f| f.offset);
                            for field_info in fields {
                                let _ = writeln!(
                                    self.output,
                                    "    movq -{}(%rbp), %rax",
                                    src_off + field_info.offset
                                );
                                let _ = writeln!(
                                    self.output,
                                    "    movq %rax, -{}(%rbp)",
                                    dest_off + field_info.offset
                                );
                            }
                        }
                    } else {
                        self.move_to_loc(expr_loc, dest, frame)?;
                    }
                } else {
                    self.move_to_loc(expr_loc, dest, frame)?;
                }
            }
            Statement::PutStatement { expr, redirect } => {
                if redirect.is_some() {
                    return Err(
                        "Assembly backend file redirects are not implemented; use a #asm helper"
                            .to_string(),
                    );
                }
                self.emit_put(expr, frame)?;
            }
            Statement::ErrorStatement(expr) => {
                self.emit_put_with_prefix("[ERROR] ", expr, frame)?;
            }
            Statement::WarnStatement(expr) => {
                self.emit_put_with_prefix("[WARN] ", expr, frame)?;
            }
            Statement::InfoStatement(expr) => {
                self.emit_put_with_prefix("[INFO] ", expr, frame)?;
            }
            Statement::ReturnStatement(value) => {
                if let Some(return_struct) = self.current_return_struct.clone() {
                    // Struct return: copy every field to caller-allocated
                    // space addressed by %rdi, then return the address.
                    let val = value
                        .as_ref()
                        .ok_or("struct-returning function must return a value")?;
                    let loc = self.emit_expr(val, frame)?;
                    if let (Location::Stack(src_base), Some(layout)) =
                        (loc, self.structs.get(&return_struct))
                    {
                        let mut fields: Vec<&FieldInfo> = layout.values().collect();
                        fields.sort_by_key(|f| f.offset);
                        let total: u32 = layout.values().map(|f| f.size.div_ceil(8) * 8).sum();
                        for field_info in fields {
                            // Mirror the slot convention at the address: field
                            // k lives at rdi + (total - 8 - offset).
                            let delta = total - 8 - field_info.offset;
                            let _ = writeln!(
                                self.output,
                                "    movq -{}(%rbp), %rax",
                                src_base + field_info.offset
                            );
                            let _ = writeln!(self.output, "    movq %rax, {delta}(%rdi)");
                        }
                        let _ = writeln!(self.output, "    movq %rdi, %rax");
                    } else {
                        return Err(format!(
                            "Cannot return struct `{return_struct}`: layout unknown"
                        ));
                    }
                } else if let Some(val) = value {
                    self.emit_expr_to_reg(val, "%rax", frame)?;
                } else {
                    self.output.push_str("    movq $0, %rax\n");
                }
                self.output.push_str("    movq %rbp, %rsp\n");
                self.output.push_str("    popq %rbp\n");
                self.output.push_str("    retq\n");
            }
            Statement::BreakStatement => {
                let ctx = self.loop_stack.last().ok_or("break outside of loop")?;
                let _ = writeln!(self.output, "    jmp {}", ctx.break_label);
            }
            Statement::ContinueStatement => {
                let ctx = self.loop_stack.last().ok_or("continue outside of loop")?;
                let _ = writeln!(self.output, "    jmp {}", ctx.continue_label);
            }
            Statement::ExpressionStatement(expr) => match expr {
                Expression::WhileLoop { condition, body } => {
                    let loop_label = self.fresh_label("while");
                    let body_label = self.fresh_label("while_body");
                    let end_label = self.fresh_label("while_end");
                    self.loop_stack.push(LoopContext {
                        continue_label: loop_label.clone(),
                        break_label: end_label.clone(),
                    });
                    let _ = writeln!(self.output, "    jmp {loop_label}");
                    let _ = writeln!(self.output, "{body_label}:");
                    for stmt in body {
                        self.emit_statement(&stmt.node, frame)?;
                    }
                    let _ = writeln!(self.output, "{loop_label}:");
                    self.emit_expr_to_reg(condition, "%rax", frame)?;
                    self.output.push_str("    testq %rax, %rax\n");
                    let _ = writeln!(self.output, "    jnz {body_label}");
                    let _ = writeln!(self.output, "{end_label}:");
                    self.loop_stack.pop();
                }
                Expression::IfExpression {
                    condition,
                    then_block,
                    else_block: Some(else_block),
                } => {
                    let else_label = self.fresh_label("else");
                    let end_label = self.fresh_label("if_end");
                    self.emit_expr_to_reg(condition, "%rax", frame)?;
                    self.output.push_str("    testq %rax, %rax\n");
                    let _ = writeln!(self.output, "    jz {else_label}");
                    for stmt in then_block {
                        self.emit_statement(&stmt.node, frame)?;
                    }
                    let _ = writeln!(self.output, "    jmp {end_label}");
                    let _ = writeln!(self.output, "{else_label}:");
                    for stmt in else_block {
                        self.emit_statement(&stmt.node, frame)?;
                    }
                    let _ = writeln!(self.output, "{end_label}:");
                }
                Expression::LoopRange {
                    variable,
                    ranges,
                    body,
                } => {
                    if ranges.len() != 1 {
                        return Err(
                            "Assembly backend currently supports one range per loop".to_string()
                        );
                    }
                    let ast::LoopRangePart::Range {
                        start,
                        end,
                        inclusive,
                        step,
                    } = &ranges[0]
                    else {
                        return Err("Assembly backend requires a numeric range loop".to_string());
                    };
                    let descending = step.as_ref().is_some_and(is_negative_expression);
                    let var_loc = frame.allocate(variable);
                    let start_loc = self.emit_expr(start, frame)?;
                    self.move_to_loc(start_loc, var_loc, frame)?;
                    let end_loc = self.emit_expr(end, frame)?;
                    // Save the previous loop's end bound (%r12) before overwriting.
                    let saved_r12_name = self.fresh_label("saved_r12");
                    let saved_r12 = frame.allocate(&saved_r12_name);
                    self.output.push_str("    movq %r12, %rax\n");
                    self.move_to_loc(Location::Reg("%rax"), saved_r12, frame)?;
                    self.move_to_loc(end_loc, Location::Reg("%r12"), frame)?;
                    // Step magnitude for the induction update. A negative
                    // literal arrives as `UnaryOp::Neg` over an `IntLiteral`
                    // (never a leading `-` inside IntLiteral), so unwrap the
                    // negation and SUBTRACT the magnitude; the comparison
                    // above already flipped for descending loops.
                    let step_val: i64 = match step {
                        Some(Expression::IntLiteral(v)) => parse_int_literal_i64(v).unwrap_or(1),
                        Some(Expression::UnaryOp {
                            op: UnaryOp::Neg,
                            expr,
                        }) => match expr.as_ref() {
                            Expression::IntLiteral(v) => -parse_int_literal_i64(v).unwrap_or(1),
                            _ => 1,
                        },
                        _ => 1,
                    };
                    // A literal step's sign is known at compile time. A runtime
                    // step may be negative, and since Poly ranges are inclusive
                    // its sign also picks the terminating bound — the check
                    // below dispatches on the step's sign each iteration. A
                    // zero step falls through to the end label (zero
                    // iterations) rather than hanging.
                    let step_is_literal = matches!(step, Some(Expression::IntLiteral(_)))
                        || matches!(
                            step,
                            Some(Expression::UnaryOp {
                                op: UnaryOp::Neg,
                                expr,
                            }) if matches!(expr.as_ref(), Expression::IntLiteral(_))
                        );
                    let step_slot =
                        if let Some(step_expr) = step.as_ref().filter(|_| !step_is_literal) {
                            // A fresh temp (not a name-keyed slot): nested loops
                            // stepping the same variable by different expressions
                            // must not share one slot.
                            let slot = frame.allocate_temp();
                            let step_loc = self.emit_expr(step_expr, frame)?;
                            self.move_to_loc(step_loc, slot, frame)?;
                            Some(slot)
                        } else {
                            None
                        };

                    let check_label = self.fresh_label("for_check");
                    let body_label = self.fresh_label("for_body");
                    let incr_label = self.fresh_label("for_incr");
                    let end_label = self.fresh_label("for_end");
                    self.loop_stack.push(LoopContext {
                        continue_label: incr_label.clone(),
                        break_label: end_label.clone(),
                    });
                    let _ = writeln!(self.output, "    jmp {check_label}");
                    let _ = writeln!(self.output, "{body_label}:");
                    for stmt in body {
                        self.emit_statement(&stmt.node, frame)?;
                    }
                    let _ = writeln!(self.output, "{incr_label}:");
                    self.load_to_reg(var_loc, "%rax", frame)?;
                    if let Some(slot) = step_slot {
                        // Runtime step: add the stored step value (its sign
                        // carries the direction).
                        self.load_to_reg(slot, "%rcx", frame)?;
                        self.output.push_str("    addq %rcx, %rax\n");
                    } else if step_val < 0 {
                        // |step| beyond the i32 immediate range needs the
                        // 64-bit path (see emit_store_const).
                        if step_val.unsigned_abs() <= i32::MAX as u64 {
                            let _ = writeln!(
                                self.output,
                                "    subq ${}, %rax",
                                step_val.unsigned_abs()
                            );
                        } else {
                            let _ = writeln!(self.output, "    movabsq ${step_val}, %rcx");
                            self.output.push_str("    addq %rcx, %rax\n");
                        }
                    } else if step_val <= i32::MAX as i64 {
                        let _ = writeln!(self.output, "    addq ${step_val}, %rax");
                    } else {
                        let _ = writeln!(self.output, "    movabsq ${step_val}, %rcx");
                        self.output.push_str("    addq %rcx, %rax\n");
                    }
                    self.move_to_loc(Location::Reg("%rax"), var_loc, frame)?;
                    let _ = writeln!(self.output, "{check_label}:");
                    self.load_to_reg(var_loc, "%rax", frame)?;
                    if let Some(slot) = step_slot {
                        // Dispatch on the runtime step's sign; %rax still
                        // holds the loop variable for the comparison.
                        self.load_to_reg(slot, "%rcx", frame)?;
                        self.output.push_str("    testq %rcx, %rcx\n");
                        let _ = writeln!(self.output, "    jg {}_up", check_label);
                        let _ = writeln!(self.output, "    jl {}_down", check_label);
                        let _ = writeln!(self.output, "    jmp {end_label}");
                        let _ = writeln!(self.output, "{}_up:", check_label);
                        self.output.push_str("    cmpq %r12, %rax\n");
                        let up_jmp = if *inclusive { "jle" } else { "jl" };
                        let _ = writeln!(self.output, "    {up_jmp} {body_label}");
                        let _ = writeln!(self.output, "    jmp {end_label}");
                        let _ = writeln!(self.output, "{}_down:", check_label);
                        self.output.push_str("    cmpq %r12, %rax\n");
                        let down_jmp = if *inclusive { "jge" } else { "jg" };
                        let _ = writeln!(self.output, "    {down_jmp} {body_label}");
                        let _ = writeln!(self.output, "    jmp {end_label}");
                    } else {
                        self.output.push_str("    cmpq %r12, %rax\n");
                        let jmp = if descending {
                            if *inclusive {
                                "jge"
                            } else {
                                "jg"
                            }
                        } else if *inclusive {
                            "jle"
                        } else {
                            "jl"
                        };
                        let _ = writeln!(self.output, "    {jmp} {body_label}");
                    }
                    let _ = writeln!(self.output, "{end_label}:");
                    // Restore the previous loop's end bound.
                    self.load_to_reg(saved_r12, "%r12", frame)?;
                    self.loop_stack.pop();
                }
                Expression::ForLoop {
                    variable,
                    iterable,
                    body,
                } => {
                    // Two iterable kinds are supported, both identified by a
                    // descriptor the variable holds:
                    // - strings: a pointer to NUL-terminated data, walked one
                    //   byte at a time (the binding is a char cursor);
                    // - Vec<T>: a static `{element_ptr, length}` descriptor,
                    //   iterated by index with 8-byte elements.
                    let iter_name = match iterable.as_ref() {
                        Expression::Identifier(name) => name.clone(),
                        _ => {
                            return Err(
                                "Assembly backend for-in requires a variable as the iterable"
                                    .to_string(),
                            )
                        }
                    };
                    let iter_loc = frame
                        .get(&iter_name)
                        .ok_or_else(|| format!("Undefined variable `{iter_name}`"))?;
                    let is_vector = frame
                        .var_types
                        .contains_key(&format!("__vecelem_{iter_name}"));
                    let var_loc = frame.allocate(variable);
                    let idx_loc = if is_vector {
                        Some(frame.allocate(&format!("__forin_idx_{variable}")))
                    } else {
                        None
                    };

                    let check_label = self.fresh_label("forin_check");
                    let body_label = self.fresh_label("forin_body");
                    let incr_label = self.fresh_label("forin_incr");
                    let end_label = self.fresh_label("forin_end");
                    self.loop_stack.push(LoopContext {
                        continue_label: incr_label.clone(),
                        break_label: end_label.clone(),
                    });
                    if let Some(idx_loc) = idx_loc {
                        // Vector iteration: index starts at 0.
                        self.emit_store_const(idx_loc, 0);
                        let _ = writeln!(self.output, "    jmp {check_label}");
                        let _ = writeln!(self.output, "{body_label}:");
                        // binding = elements[index]: load the descriptor,
                        // then ptr = desc.ptr + index * 8, value = *ptr.
                        self.load_to_reg(iter_loc, "%rax", frame)?;
                        self.output.push_str("    movq (%rax), %rax\n");
                        self.load_to_reg(idx_loc, "%rcx", frame)?;
                        self.output.push_str("    shlq $3, %rcx\n");
                        self.output.push_str("    addq %rcx, %rax\n");
                        self.output.push_str("    movq (%rax), %rax\n");
                        self.move_to_loc(Location::Reg("%rax"), var_loc, frame)?;
                        // The binding's print routing follows the vector's
                        // element type (int vs char vs string).
                        let elem_name = frame
                            .var_types
                            .get(&format!("__vecelem_{iter_name}"))
                            .cloned()
                            .unwrap_or_else(|| "int".to_string());
                        frame.var_types.insert(variable.clone(), elem_name);
                    } else {
                        // String iteration: the binding is a byte cursor over
                        // NUL-terminated data.
                        if let Location::Stack(var_off) = var_loc {
                            if let Location::Stack(iter_off) = iter_loc {
                                // Initialize the cursor with the string's address.
                                let _ = writeln!(self.output, "    movq -{iter_off}(%rbp), %rax");
                                let _ = writeln!(self.output, "    movq %rax, -{var_off}(%rbp)");
                            }
                        }
                        frame.var_types.insert(variable.clone(), "char".to_string());
                        let _ = writeln!(self.output, "    jmp {check_label}");
                        let _ = writeln!(self.output, "{body_label}:");
                    }
                    for stmt in body {
                        self.emit_statement(&stmt.node, frame)?;
                    }
                    let _ = writeln!(self.output, "{incr_label}:");
                    if let Some(idx_loc) = idx_loc {
                        // Advance the index by one element.
                        self.load_to_reg(idx_loc, "%rax", frame)?;
                        self.output.push_str("    addq $1, %rax\n");
                        self.move_to_loc(Location::Reg("%rax"), idx_loc, frame)?;
                        let _ = writeln!(self.output, "{check_label}:");
                        // Loop while index < descriptor.length (second qword).
                        self.load_to_reg(iter_loc, "%rax", frame)?;
                        self.output.push_str("    movq 8(%rax), %rax\n");
                        self.load_to_reg(idx_loc, "%rcx", frame)?;
                        self.output.push_str("    cmpq %rax, %rcx\n");
                        let _ = writeln!(self.output, "    jl {body_label}");
                    } else {
                        // Advance the cursor by one byte.
                        if let Location::Stack(var_off) = var_loc {
                            let _ = writeln!(self.output, "    incq -{var_off}(%rbp)");
                        }
                        let _ = writeln!(self.output, "{check_label}:");
                        // Loop while the current byte is not the NUL terminator.
                        if let Location::Stack(var_off) = var_loc {
                            let _ = writeln!(self.output, "    movq -{var_off}(%rbp), %rax");
                            self.output.push_str("    movb (%rax), %al\n");
                            self.output.push_str("    testb %al, %al\n");
                        }
                        let _ = writeln!(self.output, "    jnz {body_label}");
                    }
                    let _ = writeln!(self.output, "{end_label}:");
                    self.loop_stack.pop();
                }
                Expression::InfiniteLoop(body) => {
                    let loop_label = self.fresh_label("loop");
                    let end_label = self.fresh_label("loop_end");
                    self.loop_stack.push(LoopContext {
                        continue_label: loop_label.clone(),
                        break_label: end_label.clone(),
                    });
                    let _ = writeln!(self.output, "{loop_label}:");
                    for stmt in body {
                        self.emit_statement(&stmt.node, frame)?;
                    }
                    let _ = writeln!(self.output, "    jmp {loop_label}");
                    let _ = writeln!(self.output, "{end_label}:");
                    self.loop_stack.pop();
                }
                _ => {
                    self.emit_expr(expr, frame)?;
                }
            },
            Statement::ForeignBlock { .. } => {
                return Err("Foreign blocks must be at program scope".to_string());
            }
            Statement::ExternFunctionDeclaration(_) => {
                return Err("Extern declarations must be at program scope".to_string());
            }
            Statement::Block(block) => {
                for stmt in block {
                    self.emit_statement(&stmt.node, frame)?;
                }
            }
            Statement::StructDeclaration(decl) => {
                // Record the struct layout for field access.
                let layout = self.compute_struct_layout(&decl.fields);
                self.structs.insert(decl.name.clone(), layout);
                // Emit no code for the declaration itself.
            }
            Statement::EnumDeclaration(decl) => {
                // Assign integer tags to each variant.
                let mut tags = std::collections::HashMap::new();
                for (i, variant) in decl.variants.iter().enumerate() {
                    let name = match variant {
                        ast::EnumVariant::Unit(name) => name.clone(),
                        ast::EnumVariant::Tuple(name, _) => name.clone(),
                        ast::EnumVariant::Struct(name, _) => name.clone(),
                    };
                    tags.insert(name, i as i64);
                }
                self.enums.insert(decl.name.clone(), EnumInfo { tags });
            }
            Statement::FunctionDeclaration(_)
            | Statement::TraitDeclaration(_)
            | Statement::ImplDeclaration(_)
            | Statement::ModuleDeclaration(_)
            | Statement::UseDeclaration(_)
            | Statement::DependencyDeclaration(_)
            | Statement::TypeDeclaration(_) => {
                return Err(
                    "This Poly declaration is not supported in an assembly function".to_string(),
                );
            }
        }
        Ok(())
    }

    // -------------------------------------------------------------------
    // Expressions
    // -------------------------------------------------------------------

    fn emit_expr(&mut self, expr: &Expression, frame: &mut StackFrame) -> Result<Location, String> {
        match expr {
            Expression::IntLiteral(value) => {
                // Radix-aware: `0xFF`/`0b1010`/`0o755` are valid Poly literals
                // (and `010` is decimal ten, as this target has always
                // treated it), so plain `str::parse` would reject them.
                let v: i64 = parse_int_literal_i64(value)
                    .ok_or_else(|| format!("Invalid integer literal: {value}"))?;
                let loc = frame.allocate(&format!("__imm_{v}"));
                self.emit_store_const(loc, v);
                Ok(loc)
            }
            Expression::BoolLiteral(value) => {
                let v: i64 = if *value { 1 } else { 0 };
                let loc = frame.allocate(&format!("__bool_{v}"));
                self.emit_store_const(loc, v);
                Ok(loc)
            }
            Expression::StringLiteral(value) | Expression::UnicodeStringLiteral(value) => {
                let label = self.intern_string(value);
                let loc = frame.allocate_temp();
                self.emit_string_addr(&label, loc);
                Ok(loc)
            }
            Expression::Identifier(name) => {
                if let Some(loc) = frame.get(name) {
                    return Ok(loc);
                }
                // A module-level `const` has no slot in a function body's
                // frame: functions are emitted before `_start` runs the
                // const's own declaration. Fold it to an immediate instead.
                if let Some(value) = self.module_const_ints.get(name).copied() {
                    let loc = frame.allocate(&format!("__const_{name}"));
                    self.emit_store_const(loc, value);
                    return Ok(loc);
                }
                Err(format!("Undefined variable `{name}`"))
            }
            Expression::BinaryOp { op, left, right } => {
                // String concatenation has two cases:
                //   - put position: emit_put/emit_string_typed_put stream the
                //     pieces directly via sys_write (no allocation), so this
                //     arm never sees those.
                //   - value position: materialize the concatenated string in
                //     the string arena via _poly_concat (NUL-terminated, so
                //     strlen-based `put` of the variable works afterwards).
                if matches!(op, BinaryOp::Add)
                    && (self.is_string_valued(left, frame) || self.is_string_valued(right, frame))
                {
                    self.uses_string_concat = true;
                    return self.emit_value_concat(expr, frame);
                }

                // Plain operands (literals and variable reads) load straight
                // into the two operand registers.  Anything with side effects
                // or temporaries is evaluated first and then loaded, so the
                // second operand cannot clobber the first.
                if self.is_plain_value(left, frame) && self.is_plain_value(right, frame) {
                    self.emit_expr_to_reg(left, "%rax", frame)?;
                    self.emit_expr_to_reg(right, "%rcx", frame)?;
                } else {
                    let left_loc = self.emit_expr(left, frame)?;
                    let right_loc = self.emit_expr(right, frame)?;
                    self.load_to_reg(left_loc, "%rax", frame)?;
                    self.load_to_reg(right_loc, "%rcx", frame)?;
                }
                // Default-width Poly integers are 32-bit two's complement:
                // arithmetic happens at 32 bits and the result is sign-extended
                // to keep the value canonical (matches the wrapping i32 targets).
                // Declared-i64 variables keep exact 64-bit arithmetic.
                let wide = self.is_i64_expr(left, frame)
                    || self.is_i64_expr(right, frame)
                    || (matches!(op, BinaryOp::Power) && self.power_i64_context.get());
                if !wide {
                    self.output.push_str("    movslq %eax, %rax\n");
                    self.output.push_str("    movslq %ecx, %rcx\n");
                }
                match op {
                    BinaryOp::Add if !wide => self.output.push_str("    addl %ecx, %eax\n"),
                    BinaryOp::Sub if !wide => self.output.push_str("    subl %ecx, %eax\n"),
                    BinaryOp::Mul if !wide => self.output.push_str("    imull %ecx, %eax\n"),
                    BinaryOp::Add => self.output.push_str("    addq %rcx, %rax\n"),
                    BinaryOp::Sub => self.output.push_str("    subq %rcx, %rax\n"),
                    BinaryOp::Mul => self.output.push_str("    imulq %rcx, %rax\n"),
                    BinaryOp::Div if !wide => {
                        // INT_MIN / -1 traps on idivl; defined as INT_MIN via
                        // a runtime guard on both operands (a plain min value
                        // with a variable -1 divisor must divide normally).
                        let trap_free = self.fresh_label("div");
                        let int_min = self.fresh_label("divmin");
                        let done = self.fresh_label("divdone");
                        self.output.push_str("    cmpl $-1, %ecx\n");
                        let _ = writeln!(self.output, "    jne {trap_free}");
                        self.output.push_str("    cmpl $-2147483648, %eax\n");
                        let _ = writeln!(self.output, "    jne {trap_free}");
                        let _ = writeln!(self.output, "    jmp {int_min}");
                        let _ = writeln!(self.output, "{trap_free}:");
                        self.output.push_str("    cdq\n");
                        self.output.push_str("    idivl %ecx\n");
                        let _ = writeln!(self.output, "    jmp {done}");
                        let _ = writeln!(self.output, "{int_min}:");
                        self.output.push_str("    xorl %eax, %eax\n");
                        self.output.push_str("    subl $2147483648, %eax\n");
                        let _ = writeln!(self.output, "{done}:");
                    }
                    BinaryOp::Div => {
                        // I64_MIN / -1 traps on idivq; defined as I64_MIN via
                        // a runtime guard on both operands.
                        let trap_free = self.fresh_label("divq");
                        let i64_min = self.fresh_label("divmin64");
                        let done = self.fresh_label("divdone64");
                        self.output.push_str("    cmpq $-1, %rcx\n");
                        let _ = writeln!(self.output, "    jne {trap_free}");
                        self.output
                            .push_str("    movabsq $-9223372036854775808, %r8\n");
                        self.output.push_str("    cmpq %r8, %rax\n");
                        let _ = writeln!(self.output, "    jne {trap_free}");
                        let _ = writeln!(self.output, "    jmp {i64_min}");
                        let _ = writeln!(self.output, "{trap_free}:");
                        self.output.push_str("    cqo\n");
                        self.output.push_str("    idivq %rcx\n");
                        let _ = writeln!(self.output, "    jmp {done}");
                        let _ = writeln!(self.output, "{i64_min}:");
                        self.output
                            .push_str("    movabsq $-9223372036854775808, %rax\n");
                        let _ = writeln!(self.output, "{done}:");
                    }
                    BinaryOp::Mod if !wide => {
                        let trap_free = self.fresh_label("mod");
                        let zero = self.fresh_label("modzero");
                        let done = self.fresh_label("moddone");
                        self.output.push_str("    cmpl $-1, %ecx\n");
                        let _ = writeln!(self.output, "    jne {trap_free}");
                        self.output.push_str("    cmpl $-2147483648, %eax\n");
                        let _ = writeln!(self.output, "    jne {trap_free}");
                        let _ = writeln!(self.output, "    jmp {zero}");
                        let _ = writeln!(self.output, "{trap_free}:");
                        self.output.push_str("    cdq\n");
                        self.output.push_str("    idivl %ecx\n");
                        let _ = writeln!(self.output, "    jmp {done}");
                        let _ = writeln!(self.output, "{zero}:");
                        self.output.push_str("    xorl %edx, %edx\n");
                        let _ = writeln!(self.output, "{done}:");
                        self.output.push_str("    movl %edx, %eax\n");
                    }
                    BinaryOp::Mod => {
                        let trap_free = self.fresh_label("modq");
                        let zero = self.fresh_label("modzero64");
                        let done = self.fresh_label("moddone64");
                        self.output.push_str("    cmpq $-1, %rcx\n");
                        let _ = writeln!(self.output, "    jne {trap_free}");
                        self.output
                            .push_str("    movabsq $-9223372036854775808, %r8\n");
                        self.output.push_str("    cmpq %r8, %rax\n");
                        let _ = writeln!(self.output, "    jne {trap_free}");
                        let _ = writeln!(self.output, "    jmp {zero}");
                        let _ = writeln!(self.output, "{trap_free}:");
                        self.output.push_str("    cqo\n");
                        self.output.push_str("    idivq %rcx\n");
                        let _ = writeln!(self.output, "    jmp {done}");
                        let _ = writeln!(self.output, "{zero}:");
                        self.output.push_str("    xorl %edx, %edx\n");
                        let _ = writeln!(self.output, "{done}:");
                        self.output.push_str("    movq %rdx, %rax\n");
                    }
                    BinaryOp::Power => {
                        // Exponentiation loop: %rax = base, %rcx = exponent.
                        // exp == 0 -> 1; exp < 0 -> 0 (matching the C/Rust/JS
                        // targets' integer-power rule); otherwise the result
                        // is exp wrap-multiplies of the base. The qword loop
                        // is correct for both widths: the !wide path below
                        // truncates via movslq, giving i32 wrap semantics.
                        let loop_label = self.fresh_label("pow_loop");
                        let neg_label = self.fresh_label("pow_neg");
                        let done_label = self.fresh_label("pow_done");
                        self.output.push_str("    movq %rax, %r8\n"); // base
                        self.output.push_str("    movq $1, %rax\n"); // result
                        self.output.push_str("    testq %rcx, %rcx\n");
                        let _ = writeln!(self.output, "    js {neg_label}");
                        let _ = writeln!(self.output, "    jz {done_label}");
                        let _ = writeln!(self.output, "{loop_label}:");
                        self.output.push_str("    imulq %r8, %rax\n");
                        self.output.push_str("    subq $1, %rcx\n");
                        let _ = writeln!(self.output, "    jnz {loop_label}");
                        let _ = writeln!(self.output, "    jmp {done_label}");
                        let _ = writeln!(self.output, "{neg_label}:");
                        self.output.push_str("    xorq %rax, %rax\n");
                        let _ = writeln!(self.output, "{done_label}:");
                    }
                    BinaryOp::Eq => {
                        self.output.push_str("    cmpq %rcx, %rax\n");
                        self.output.push_str("    sete %al\n");
                        self.output.push_str("    movzbq %al, %rax\n");
                    }
                    BinaryOp::NotEq => {
                        self.output.push_str("    cmpq %rcx, %rax\n");
                        self.output.push_str("    setne %al\n");
                        self.output.push_str("    movzbq %al, %rax\n");
                    }
                    BinaryOp::Lt => {
                        self.output.push_str("    cmpq %rcx, %rax\n");
                        self.output.push_str("    setl %al\n");
                        self.output.push_str("    movzbq %al, %rax\n");
                    }
                    BinaryOp::Gt => {
                        self.output.push_str("    cmpq %rcx, %rax\n");
                        self.output.push_str("    setg %al\n");
                        self.output.push_str("    movzbq %al, %rax\n");
                    }
                    BinaryOp::LtEq => {
                        self.output.push_str("    cmpq %rcx, %rax\n");
                        self.output.push_str("    setle %al\n");
                        self.output.push_str("    movzbq %al, %rax\n");
                    }
                    BinaryOp::GtEq => {
                        self.output.push_str("    cmpq %rcx, %rax\n");
                        self.output.push_str("    setge %al\n");
                        self.output.push_str("    movzbq %al, %rax\n");
                    }
                    BinaryOp::And => {
                        self.output.push_str("    testq %rcx, %rcx\n");
                        self.output.push_str("    setnz %cl\n");
                        self.output.push_str("    testq %rax, %rax\n");
                        self.output.push_str("    setnz %al\n");
                        self.output.push_str("    andb %cl, %al\n");
                        self.output.push_str("    movzbq %al, %rax\n");
                    }
                    BinaryOp::Or => {
                        self.output.push_str("    testq %rcx, %rcx\n");
                        self.output.push_str("    setnz %cl\n");
                        self.output.push_str("    testq %rax, %rax\n");
                        self.output.push_str("    setnz %al\n");
                        self.output.push_str("    orb %cl, %al\n");
                        self.output.push_str("    movzbq %al, %rax\n");
                    }
                    BinaryOp::BitAnd => self.output.push_str("    andq %rcx, %rax\n"),
                    BinaryOp::BitOr => self.output.push_str("    orq %rcx, %rax\n"),
                    BinaryOp::BitXor => self.output.push_str("    xorq %rcx, %rax\n"),
                    BinaryOp::Shl if !wide => self.output.push_str("    sall %cl, %eax\n"),
                    BinaryOp::Shr if !wide => self.output.push_str("    sarl %cl, %eax\n"),
                    BinaryOp::Shl => self.output.push_str("    salq %cl, %rax\n"),
                    BinaryOp::Shr => self.output.push_str("    sarq %cl, %rax\n"),
                }
                if !wide {
                    // Sign-extend the 32-bit result to the canonical 64-bit
                    // form used for storage and printing.
                    self.output.push_str("    movslq %eax, %rax\n");
                }
                let loc = frame.allocate_temp();
                self.move_to_loc(Location::Reg("%rax"), loc, frame)?;
                Ok(loc)
            }
            Expression::UnaryOp { op, expr } => {
                self.emit_expr_to_reg(expr, "%rax", frame)?;
                match op {
                    UnaryOp::Neg => self.output.push_str("    negq %rax\n"),
                    UnaryOp::Not => {
                        self.output.push_str("    testq %rax, %rax\n");
                        self.output.push_str("    setz %al\n");
                        self.output.push_str("    movzbq %al, %rax\n");
                    }
                    UnaryOp::BitNot => self.output.push_str("    notq %rax\n"),
                    UnaryOp::Deref => {
                        // A pointer value lives in a stack slot or register;
                        // dereferencing is a single qword load through it.
                        self.output.push_str("    movq (%rax), %rax\n");
                    }
                }
                let loc = frame.allocate_temp();
                self.move_to_loc(Location::Reg("%rax"), loc, frame)?;
                Ok(loc)
            }
            Expression::Call { func, args } => {
                let func_name = match func.as_ref() {
                    Expression::Identifier(n) => n.clone(),
                    _ => {
                        return Err(
                            "Assembly backend only supports direct function calls".to_string()
                        )
                    }
                };
                let param_regs: &[&str] = &["%rdi", "%rsi", "%rdx", "%rcx", "%r8", "%r9"];
                let mut arg_locs = Vec::new();
                let mut arg_struct_types: Vec<Option<String>> = Vec::new();
                for arg in args {
                    // Aggregate arguments (struct literals or struct-typed
                    // variables) are passed by reference: the callee's frame
                    // slot receives the struct's address, and field access
                    // inside the callee dereferences it through that slot.
                    let arg_struct = match arg {
                        Expression::StructLiteral { name, .. }
                            if self.structs.contains_key(name) =>
                        {
                            Some(name.clone())
                        }
                        Expression::Identifier(var_name) => frame
                            .var_types
                            .get(var_name)
                            .cloned()
                            .filter(|type_name| self.structs.contains_key(type_name)),
                        // A struct-returning call evaluates to the caller-
                        // allocated __ret slot: a whole struct block, so pass
                        // it by reference like any other struct value.
                        // Regression: this arm was missing, so `sum(make(..))`
                        // passed the first field's VALUE where the callee
                        // expected the struct's ADDRESS (segfault).
                        Expression::Call { func, .. } => match func.as_ref() {
                            Expression::Identifier(callee) => {
                                self.return_structs.get(callee).cloned()
                            }
                            _ => None,
                        },
                        _ => None,
                    };
                    let loc = self.emit_expr(arg, frame)?;
                    arg_locs.push(loc);
                    arg_struct_types.push(arg_struct);
                }
                // Save callee-saved registers and align stack
                self.output.push_str("    pushq %rbx\n");
                self.output.push_str("    subq $8, %rsp\n"); // maintain 16-byte alignment
                                                             // Struct-returning call: %rdi points to caller-allocated
                                                             // space for the returned struct; visible arguments shift to
                                                             // %rsi onwards (mirrors the callee prologue convention).
                let struct_return = self.return_structs.contains_key(&func_name);
                let ret_slot = format!("__ret_{func_name}");
                if struct_return {
                    // Reserve struct-sized space in this frame and pass its
                    // base address in %rdi; the callee copies fields there.
                    let total_size = {
                        let struct_name = self
                            .return_structs
                            .get(&func_name)
                            .ok_or_else(|| "checked above".to_string())?
                            .clone();
                        let layout = self
                            .structs
                            .get(&struct_name)
                            .ok_or_else(|| "checked above".to_string())?;
                        layout.values().map(|f| f.size.div_ceil(8) * 8).sum::<u32>()
                    };
                    frame.allocate_struct(&ret_slot, total_size);
                    let ret_base = frame
                        .get(&ret_slot)
                        .ok_or("internal: return slot missing")?;
                    if let Location::Stack(base_offset) = ret_base {
                        // Address the struct's lowest slot so address-relative
                        // field offsets (ascending) mirror the slot layout
                        // (descending): base address = rbp-(base+total-8).
                        let _ = writeln!(
                            self.output,
                            "    leaq -{}(%rbp), %rdi",
                            base_offset + total_size - 8
                        );
                    }
                }
                let visible_regs: &[&str] = if struct_return {
                    &param_regs[1..]
                } else {
                    param_regs
                };
                for (i, loc) in arg_locs.iter().enumerate() {
                    let reg = visible_regs.get(i).copied().unwrap_or("%rdi");
                    if let Some(Some(struct_name)) = arg_struct_types.get(i) {
                        // Pass the struct's lowest-slot address; the callee
                        // stores it in its frame slot and field reads go
                        // through it with ascending (total-8-offset) deltas.
                        let total: u32 = self
                            .structs
                            .get(struct_name)
                            .ok_or_else(|| "checked above".to_string())?
                            .values()
                            .map(|f| f.size.div_ceil(8) * 8)
                            .sum();
                        let base = match loc {
                            Location::Stack(offset) => *offset,
                            Location::Reg(_) => {
                                return Err("internal: struct arg not in memory".to_string())
                            }
                        };
                        let _ =
                            writeln!(self.output, "    leaq -{}(%rbp), {reg}", base + total - 8);
                    } else {
                        self.load_to_reg(*loc, reg, frame)?;
                    }
                }
                let _ = writeln!(self.output, "    callq {func_name}");
                self.output.push_str("    addq $8, %rsp\n");
                self.output.push_str("    popq %rbx\n");
                if struct_return {
                    // The whole struct now lives in the caller-allocated
                    // slot; the call expression evaluates to that slot so
                    // field access and copies read from it relative to %rbp.
                    let loc = frame
                        .get(&ret_slot)
                        .ok_or("internal: return slot missing")?;
                    Ok(loc)
                } else {
                    // Fresh temp per call: two calls to the same fn in one
                    // expression would otherwise share one name-keyed slot
                    // and the second call would overwrite the first's value
                    // (e.g. f(1) + f(2) evaluated as f(2) + f(2)).
                    let loc = frame.allocate_temp();
                    self.move_to_loc(Location::Reg("%rax"), loc, frame)?;
                    Ok(loc)
                }
            }
            Expression::MethodCall {
                object,
                method,
                args,
            } => {
                // Scalar `.to_string()`: decimal rendering through the
                // string arena, matching C's poly_int_to_string. Bool
                // operands render "true"/"false" through _bool_to_string,
                // matching every other target's Display output.
                if method == "to_string" && args.is_empty() {
                    self.uses_string_concat = true;
                    let obj_loc = self.emit_expr(object, frame)?;
                    self.load_to_reg(obj_loc, "%rdi", frame)?;
                    if self.is_bool_valued(object, frame) {
                        self.uses_bool_helpers = true;
                        self.output.push_str("    callq _bool_to_string\n");
                    } else {
                        self.output.push_str("    callq _int_to_string\n");
                    }
                    let result_loc = frame.allocate_temp();
                    self.move_to_loc(Location::Reg("%rax"), result_loc, frame)?;
                    return Ok(result_loc);
                }
                // Builtin `Timer` methods. `Timer.now()` captures wall-clock
                // milliseconds since the Unix epoch (i64) via the clock_gettime
                // syscall; `t.epoch_ms()` reads that captured value back (identity).
                // `now` is matched on the AST because its receiver is the `Timer`
                // type name, not a value expression.
                if method == "now"
                    && matches!(object.as_ref(), Expression::Identifier(name) if name == "Timer")
                {
                    self.uses_timer = true;
                    self.output.push_str("    callq _poly_timer_now_ms\n");
                    let result_loc = frame.allocate_temp();
                    self.move_to_loc(Location::Reg("%rax"), result_loc, frame)?;
                    return Ok(result_loc);
                }
                if method == "epoch_ms" && args.is_empty() {
                    return self.emit_expr(object, frame);
                }
                // Growable-vector methods on `Vec<T>` variables. The vector
                // variable holds a writable descriptor; push/pop mutate the
                // descriptor via the runtime helpers (arena-backed storage).
                if let Expression::Identifier(vec_name) = object.as_ref() {
                    let is_vec = frame
                        .var_types
                        .contains_key(&format!("__vecelem_{vec_name}"));
                    if is_vec {
                        let vec_loc = frame
                            .get(vec_name)
                            .ok_or_else(|| format!("Undefined variable `{vec_name}`"))?;
                        self.uses_vector_methods = true;
                        match method.as_str() {
                            "push" if args.len() == 1 => {
                                let value_loc = self.emit_expr(&args[0], frame)?;
                                self.load_to_reg(vec_loc, "%rdi", frame)?;
                                self.load_to_reg(value_loc, "%rsi", frame)?;
                                self.output.push_str("    callq _vec_push\n");
                                let result_loc = frame.allocate_temp();
                                self.emit_store_const(result_loc, 0);
                                return Ok(result_loc);
                            }
                            "pop" if args.is_empty() => {
                                self.load_to_reg(vec_loc, "%rdi", frame)?;
                                self.output.push_str("    callq _vec_pop\n");
                                let result_loc = frame.allocate_temp();
                                self.move_to_loc(Location::Reg("%rax"), result_loc, frame)?;
                                return Ok(result_loc);
                            }
                            "len" if args.is_empty() => {
                                // Length is the descriptor's second qword.
                                let result_loc = frame.allocate_temp();
                                self.load_to_reg(vec_loc, "%rax", frame)?;
                                self.output.push_str("    movq 8(%rax), %rax\n");
                                self.move_to_loc(Location::Reg("%rax"), result_loc, frame)?;
                                return Ok(result_loc);
                            }
                            _ => {
                                return Err(format!(
                                    "Assembly backend supports push/pop/len on vectors; `{method}` is not available"
                                ));
                            }
                        }
                    }
                }
                // String `.len()`: string values are pointers to
                // NUL-terminated bytes, so the arena runtime's `_strlen`
                // (used by concat) answers directly. The object may be a
                // variable, a parenthesized literal, or a concat chain —
                // emit_string_ptr materializes any string-valued shape.
                if method == "len" && args.is_empty() && self.is_string_valued(object, frame) {
                    self.uses_string_concat = true;
                    let ptr_loc = self.emit_string_ptr(object, frame)?;
                    self.load_to_reg(ptr_loc, "%rdi", frame)?;
                    self.output.push_str("    callq _strlen\n");
                    let result_loc = frame.allocate_temp();
                    self.move_to_loc(Location::Reg("%rax"), result_loc, frame)?;
                    return Ok(result_loc);
                }
                Err(
                    concat!(
                        "Assembly backend only supports direct function calls; method calls are limited to vector pus",
                        "h/pop/len and string len",
                    )
                        .to_string(),
                )
            }
            Expression::Parenthesized(inner) => self.emit_expr(inner, frame),
            Expression::AsExpression { expr, ty } => {
                if self.is_integer_type(ty) {
                    self.emit_expr(expr, frame)
                } else {
                    Err("Assembly backend only supports integer casts".to_string())
                }
            }
            Expression::StructLiteral { name, fields } => {
                let layout_init = self
                    .structs
                    .get(name)
                    .ok_or_else(|| format!("Unknown struct `{name}`"))?
                    .clone();
                let total: u32 = layout_init.values().map(|f| f.size.div_ceil(8) * 8).sum();
                let base = frame.allocate_struct(&format!("__struct_{name}"), total);
                // Collect (offset, expr) pairs to avoid borrow conflicts.
                let field_offsets: Vec<(u32, Expression)> = {
                    let layout = self
                        .structs
                        .get(name)
                        .ok_or_else(|| format!("Unknown struct `{name}`"))?
                        .clone();
                    let mut result = Vec::new();
                    for (field_name, expr) in fields {
                        let offset = layout
                            .get(field_name.as_str())
                            .ok_or_else(|| format!("Unknown field `{field_name}` on `{name}"))?
                            .offset;
                        result.push((offset, expr.clone()));
                    }
                    result
                };
                for (offset, expr) in field_offsets {
                    let val_loc = self.emit_expr(&expr, frame)?;
                    if let Location::Stack(base_offset) = base {
                        self.load_to_reg(val_loc, "%rax", frame)?;
                        let _ = writeln!(
                            self.output,
                            "    movq %rax, -{}(%rbp)",
                            base_offset + offset
                        );
                    }
                }
                Ok(base)
            }
            Expression::FieldAccess { object, field } => {
                let obj_loc = self.emit_expr(object, frame)?;
                // Determine the struct type from the variable's declared type.
                let struct_name = match object.as_ref() {
                    Expression::Identifier(var_name) => frame.var_types.get(var_name).cloned(),
                    _ => None,
                };
                if let (Location::Stack(base_offset), Some(sname)) = (obj_loc, &struct_name) {
                    // By-reference struct parameter: the slot holds the
                    // struct's address; fields read at address + offset.
                    if let Expression::Identifier(var_name) = object.as_ref() {
                        if frame.byref_structs.contains(var_name) {
                            let layout = self
                                .structs
                                .get(sname)
                                .ok_or_else(|| format!("Unknown struct `{sname}"))?
                                .clone();
                            let field_info = layout
                                .get(field)
                                .ok_or_else(|| format!("Unknown field `{field}` on `{sname}"))?;
                            // Frame slots store fields at rbp-(base+offset),
                            // so the struct's address (its lowest slot) sees
                            // field k at address + (total - 8 - offset).
                            let total: u32 = layout.values().map(|f| f.size.div_ceil(8) * 8).sum();
                            let delta = total - 8 - field_info.offset;
                            let loc = frame.allocate(&format!("__field_{field}"));
                            let _ = writeln!(self.output, "    movq -{base_offset}(%rbp), %rax");
                            let _ = writeln!(self.output, "    movq {delta}(%rax), %rcx");
                            self.move_to_loc(Location::Reg("%rcx"), loc, frame)?;
                            return Ok(loc);
                        }
                    }
                    let layout = self
                        .structs
                        .get(sname)
                        .ok_or_else(|| format!("Unknown struct `{sname}"))?
                        .clone();
                    let field_info = layout
                        .get(field)
                        .ok_or_else(|| format!("Unknown field `{field}` on `{sname}"))?;
                    let loc = frame.allocate(&format!("__field_{field}"));
                    let _ = writeln!(
                        self.output,
                        "    movq -{}(%rbp), %rax",
                        base_offset + field_info.offset
                    );
                    self.move_to_loc(Location::Reg("%rax"), loc, frame)?;
                    Ok(loc)
                } else {
                    Err(format!(
                        "Cannot access field `{field}`: struct type unknown at codegen time"
                    ))
                }
            }
            Expression::EnumVariant {
                enum_name,
                variant,
                data,
            } => {
                let enum_info = self
                    .enums
                    .get(enum_name)
                    .ok_or_else(|| format!("Unknown enum `{enum_name}"))?
                    .clone();
                let tag = enum_info
                    .tags
                    .get(variant)
                    .ok_or_else(|| format!("Unknown variant `{variant}` on `{enum_name}"))?;
                // Allocate tag (8 bytes) + up to 4 payload slots (32 bytes)
                let loc = frame.allocate_struct(&format!("__enum_{enum_name}_{variant}"), 40);
                self.emit_store_const(loc, *tag);
                // For tuple/struct variant data, store each payload value after the tag.
                if let Some(payload) = data {
                    if let Location::Stack(base_offset) = loc {
                        for (i, expr) in payload.iter().enumerate() {
                            let val_loc = self.emit_expr(expr, frame)?;
                            self.load_to_reg(val_loc, "%rax", frame)?;
                            let _ = writeln!(
                                self.output,
                                "    movq %rax, -{}(%rbp)",
                                base_offset + 8 + (i as u32) * 8
                            );
                        }
                    }
                }
                Ok(loc)
            }
            Expression::MatchExpression { scrutinee, arms } => {
                let scrut_loc = self.emit_expr(scrutinee, frame)?;
                let end_label = self.fresh_label("match_end");
                let mut arm_labels: Vec<String> = Vec::new();
                for i in 0..arms.len() {
                    arm_labels.push(self.fresh_label(&format!("arm_{i}")));
                }
                // Emit pattern tests: each arm falls through to the next
                // on failure, except the last arm which always matches.
                let next_arm_labels: Vec<String> = (0..arms.len())
                    .map(|i| self.fresh_label(&format!("next_arm_{i}")))
                    .collect();
                for (i, arm) in arms.iter().enumerate() {
                    // Emit the fallthrough label for this arm's test block.
                    let _ = writeln!(self.output, "{}:", next_arm_labels[i]);
                    let is_last = i == arms.len() - 1;
                    match &arm.pattern {
                        ast::Pattern::Wildcard => {
                            // Always matches - jump to body.
                            let _ = writeln!(self.output, "    jmp {}", arm_labels[i]);
                        }
                        ast::Pattern::Identifier(_) => {
                            // Binding: always matches, bind in body.
                            let _ = writeln!(self.output, "    jmp {}", arm_labels[i]);
                        }
                        ast::Pattern::Literal(expr) => {
                            let pat_loc = self.emit_expr(expr, frame)?;
                            self.load_to_reg(scrut_loc, "%rax", frame)?;
                            self.load_to_reg(pat_loc, "%rcx", frame)?;
                            self.output.push_str("    cmpq %rcx, %rax\n");
                            if is_last {
                                let _ = writeln!(self.output, "    jmp {}", arm_labels[i]);
                            } else {
                                let _ = writeln!(self.output, "    je {}", arm_labels[i]);
                                let _ = writeln!(self.output, "    jmp {}", next_arm_labels[i + 1]);
                            }
                        }
                        ast::Pattern::Enum {
                            enum_name,
                            variant,
                            inner: _,
                        } => {
                            // Load tag from scrutinee (offset 0) and compare.
                            if let Location::Stack(base) = scrut_loc {
                                let _ = writeln!(self.output, "    movq -{base}(%rbp), %rax");
                                let tag = self
                                    .enums
                                    .get(enum_name)
                                    .and_then(|e| e.tags.get(variant))
                                    .copied()
                                    .unwrap_or(0);
                                let _ = writeln!(self.output, "    cmpq ${tag}, %rax");
                                if is_last {
                                    let _ = writeln!(self.output, "    jmp {}", arm_labels[i]);
                                } else {
                                    let _ = writeln!(self.output, "    je {}", arm_labels[i]);
                                    let _ =
                                        writeln!(self.output, "    jmp {}", next_arm_labels[i + 1]);
                                }
                            } else {
                                let _ = writeln!(self.output, "    jmp {}", arm_labels[i]);
                            }
                        }
                        ast::Pattern::Tuple(_patterns) => {
                            // Tuple pattern: just jump (partial support).
                            let _ = writeln!(self.output, "    jmp {}", arm_labels[i]);
                        }
                        _ => {
                            // Other patterns: treat as wildcard for now.
                            let _ = writeln!(self.output, "    jmp {}", arm_labels[i]);
                        }
                    }
                }

                // Emit arm bodies.
                let result_loc = frame.allocate_temp();
                for (i, arm) in arms.iter().enumerate() {
                    let _ = writeln!(self.output, "{}:", arm_labels[i]);
                    // Bind pattern variables before executing the body.
                    self.bind_pattern_vars(&arm.pattern, scrut_loc, frame)?;
                    match &arm.body {
                        ast::MatchArmBody::Expression(expr) => {
                            let loc = self.emit_expr(expr, frame)?;
                            self.move_to_loc(loc, result_loc, frame)?;
                        }
                        ast::MatchArmBody::Block(block) => {
                            for stmt in block {
                                self.emit_statement(&stmt.node, frame)?;
                            }
                        }
                    }
                    let _ = writeln!(self.output, "    jmp {end_label}");
                }
                let _ = writeln!(self.output, "{end_label}:");
                Ok(result_loc)
            }
            Expression::ArrayLiteral(elements) => {
                // The asm subset has no heap: vectors are immutable static
                // data. Each literal becomes a `{element_ptr, length}`
                // descriptor in .data, and the variable holds the descriptor
                // address (8 bytes, like a string). Only integer elements are
                // supported (chars would need per-element NUL strings).
                let mut values: Vec<i64> = Vec::with_capacity(elements.len());
                for element in elements {
                    match element {
                        Expression::IntLiteral(v) => {
                            let parsed: i64 = parse_int_literal_i64(v)
                                .ok_or_else(|| format!("Invalid integer literal: {v}"))?;
                            values.push(parsed);
                        }
                        Expression::BoolLiteral(b) => values.push(if *b { 1 } else { 0 }),
                        // Chars are stored as code points; `put` of a char
                        // element writes the low byte (ASCII, consistent with
                        // the subset's byte-level string handling).
                        Expression::UnicodeCharLiteral(ch) => values.push(*ch as u64 as i64),
                        _ => {
                            return Err(
                                "Assembly backend array literals only support integer/bool/char elements"
                                    .to_string(),
                            )
                        }
                    }
                }
                let label = self.intern_vector(&values);
                let loc = frame.allocate_temp();
                self.emit_string_addr(&label, loc);
                Ok(loc)
            }
            Expression::Index { object, index } => {
                // Vectors are descriptor-backed static data: load
                // `*(descriptor.ptr + index * 8)`. Bounds are not checked (the
                // checker validates only that object/index type-check).
                let obj_loc = self.emit_expr(object, frame)?;
                let idx_loc = self.emit_expr(index, frame)?;
                let ptr_slot = frame.allocate_temp();
                let result_loc = frame.allocate_temp();
                // ptr = descriptor.ptr (first qword of the descriptor)
                self.load_to_reg(obj_loc, "%rax", frame)?;
                self.output.push_str("    movq (%rax), %rax\n");
                self.move_to_loc(Location::Reg("%rax"), ptr_slot, frame)?;
                // rax = ptr + index * 8
                self.load_to_reg(ptr_slot, "%rax", frame)?;
                self.load_to_reg(idx_loc, "%rcx", frame)?;
                self.output.push_str("    shlq $3, %rcx\n");
                self.output.push_str("    addq %rcx, %rax\n");
                self.output.push_str("    movq (%rax), %rax\n");
                self.move_to_loc(Location::Reg("%rax"), result_loc, frame)?;
                Ok(result_loc)
            }
            Expression::TupleIndex { .. }
            | Expression::Range { .. }
            | Expression::LoopRange { .. }
            | Expression::ForLoop { .. }
            | Expression::InfiniteLoop(_)
            | Expression::WhileLoop { .. }
            | Expression::IfExpression { .. }
            | Expression::Closure { .. }
            | Expression::TryExpression(_)
            | Expression::GetExpression(_)
            | Expression::UnsafeBlock(_)
            | Expression::TupleLiteral(_)
            | Expression::UnicodeCharLiteral(_)
            | Expression::FloatLiteral(_)
            | Expression::ByteLiteral(_) => Err(
                "Expression not supported by the assembly backend; use a #asm helper".to_string(),
            ),
        }
    }

    // -------------------------------------------------------------------
    // `put` via sys_write (syscall 1): fd=1 (stdout), buf=%rsi, len=%rdx
    // -------------------------------------------------------------------

    /// Bind variables introduced by a match pattern.
    fn bind_pattern_vars(
        &mut self,
        pattern: &ast::Pattern,
        scrut_loc: Location,
        frame: &mut StackFrame,
    ) -> Result<(), String> {
        match pattern {
            ast::Pattern::Identifier(name) => {
                let loc = frame.allocate(name);
                self.move_to_loc(scrut_loc, loc, frame)?;
            }
            ast::Pattern::Enum {
                inner: Some(inner_patterns),
                ..
            } => {
                if let Location::Stack(base) = scrut_loc {
                    // Each payload value is at base + 8 + i * 8
                    for (i, pat) in inner_patterns.iter().enumerate() {
                        let data_loc = Location::Stack(base + 8 + (i as u32) * 8);
                        self.bind_pattern_vars(pat, data_loc, frame)?;
                    }
                }
            }
            ast::Pattern::Tuple(patterns) => {
                if let Location::Stack(base) = scrut_loc {
                    for (j, pat) in patterns.iter().enumerate() {
                        let elem_loc = Location::Stack(base + (j as u32 + 1) * 8);
                        self.bind_pattern_vars(pat, elem_loc, frame)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn emit_put(&mut self, expr: &Expression, frame: &mut StackFrame) -> Result<(), String> {
        // Bool-valued expressions render "true"/"false" (matching the Rust
        // target), not 0/1. Must run before the integer fallback.
        if self.is_bool_valued(expr, frame) {
            // _print_bool calls _strlen; force the string runtime block.
            self.uses_string_concat = true;
            self.uses_bool_helpers = true;
            let loc = self.emit_expr(expr, frame)?;
            self.load_to_reg(loc, "%rdi", frame)?;
            self.output.push_str("    # put (bool)\n");
            self.output.push_str("    callq _print_bool\n");
            return Ok(());
        }
        // String-typed expressions: emit the value via sys_write, then a newline.
        if self.is_string_typed_expr(expr) {
            self.emit_string_typed_put(expr, frame)?;
            return Ok(());
        }
        // `n.to_string()` yields a string pointer; printing it through
        // _print_int would emit the arena address. Route string-valued
        // method calls through the strlen writer.
        if let Expression::MethodCall { method, .. } = expr {
            if method == "to_string" {
                let loc = self.emit_expr(expr, frame)?;
                self.load_to_reg(loc, "%r8", frame)?;
                self.output.push_str("    movq %r8, %rsi\n");
                self.output.push_str("    movq %r8, %rdi\n");
                self.output.push_str("    callq _strlen\n");
                self.output.push_str("    movq %rax, %rdx\n");
                self.output.push_str("    movq $1, %rax\n");
                self.output.push_str("    movq $1, %rdi\n");
                self.output.push_str("    syscall\n");
                self.emit_newline();
                return Ok(());
            }
        }
        // An indexed vector element prints per the vector's element type:
        // integer elements through _print_int (the default below), char
        // elements as a single byte, string elements via the strlen writer.
        if let Expression::Index { object, .. } = expr {
            if let Expression::Identifier(vec_name) = object.as_ref() {
                if let Some(elem_name) = frame
                    .var_types
                    .get(&format!("__vecelem_{vec_name}"))
                    .cloned()
                {
                    match elem_name.as_str() {
                        "char" => {
                            // Write the element's low byte through the 32-byte
                            // _itoa_buf scratch area (sys_write needs an
                            // address, and the value itself is a code point).
                            let loc = self.emit_expr(expr, frame)?;
                            self.load_to_reg(loc, "%rax", frame)?;
                            self.output.push_str("    leaq _itoa_buf+31(%rip), %rsi\n");
                            self.output.push_str("    movb %al, (%rsi)\n");
                            self.output.push_str("    movq $1, %rax\n");
                            self.output.push_str("    movq $1, %rdi\n");
                            self.output.push_str("    movq $1, %rdx\n");
                            self.output.push_str("    syscall\n");
                            self.emit_newline();
                            return Ok(());
                        }
                        "string" => {
                            return Err(
                                concat!(
                                    "Assembly backend `put` of a string vector element is not supported; copy it to a strin",
                                    "g variable first",
                                )
                                    .to_string(),
                            );
                        }
                        _ => {
                            // Integer element: fall through to the integer path.
                        }
                    }
                }
            }
        }
        // A bare string-typed variable holds a pointer, not an integer: printing
        // it through _print_int would emit the address. Route it through the
        // strlen-based writer instead.
        if let Expression::Identifier(name) = expr {
            if let Some(type_name) = frame.var_types.get(name).cloned() {
                if type_name == "string" || type_name == "ustring" {
                    self.emit_string_concat(expr, frame)?;
                    self.emit_newline();
                    return Ok(());
                }
                // A for-in cursor over a string points at one byte: write just
                // that character, then the trailing newline.
                if type_name == "char" {
                    let loc = frame
                        .get(name)
                        .ok_or_else(|| format!("Undefined variable `{name}`"))?;
                    self.load_to_reg(loc, "%rsi", frame)?;
                    self.output.push_str("    movq $1, %rax\n");
                    self.output.push_str("    movq $1, %rdi\n");
                    self.output.push_str("    movq $1, %rdx\n");
                    self.output.push_str("    syscall\n");
                    self.emit_newline();
                    return Ok(());
                }
            }
        }
        // Integer / boolean expressions: convert to decimal and write.
        let loc = self.emit_expr(expr, frame)?;
        self.load_to_reg(loc, "%rdi", frame)?;
        self.output.push_str("    # put (integer)\n");
        self.output.push_str("    callq _print_int\n");
        Ok(())
    }

    /// Runtime helpers for value-position string concatenation.
    ///
    /// Strings are pointers to NUL-terminated bytes; results are carved out
    /// of a static bump arena (`_str_arena`, 1 MiB) that is never freed —
    /// programs are run-once, mirroring the vector arena's model.
    ///
    /// - `_str_alloc(%rdi=size) -> %rax = ptr`: bump-allocate `size` bytes
    ///   (16-byte aligned), aborts with a diagnostic on exhaustion.
    /// - `_strlen(%rdi=ptr) -> %rax = length` (bytes before NUL).
    /// - `_poly_concat(%rdi=a, %rsi=b) -> %rax = NUL-terminated a ++ b`.
    fn emit_string_concat_runtime(&mut self) {
        if !self.uses_string_concat {
            return;
        }
        self.output.push_str("\n# String concat runtime\n");
        self.output.push_str("\n.section .bss\n");
        self.output.push_str("_str_arena_cursor: .zero 8\n");
        self.output.push_str("_str_arena:");
        self.output
            .push_str("    .zero 1048576\n_str_arena_end:\n\n");
        self.output.push_str(".section .text\n\n");

        // _str_alloc: rdi = byte size, returns pointer in rax.
        self.output.push_str("_str_alloc:\n");
        self.output.push_str("    pushq %rbp\n");
        self.output.push_str("    movq %rsp, %rbp\n");
        self.output.push_str("    pushq %rbx\n");
        // Round the request up to 16 for predictable alignment.
        self.output.push_str("    addq $15, %rdi\n");
        self.output.push_str("    andq $-16, %rdi\n");
        self.output
            .push_str("    movq _str_arena_cursor(%rip), %rax\n");
        self.output.push_str("    leaq (%rax,%rdi), %rbx\n");
        // Exhaustion check against the arena end.
        self.output
            .push_str("    leaq _str_arena_end(%rip), %rcx\n");
        self.output.push_str("    cmpq %rcx, %rbx\n");
        let ok_label = self.fresh_label("str_alloc_ok");
        let _ = writeln!(self.output, "    jbe {ok_label}");
        // Out of memory: write the diagnostic to stderr (matching the C
        // backend's fputs(stderr)) and exit(42) — the same loud-failure
        // convention as the vector arena's exhaustion path.
        self.output.push_str("    movq $1, %rax\n");
        self.output.push_str("    movq $2, %rdi\n");
        self.output
            .push_str("    leaq _str_arena_full(%rip), %rsi\n");
        let _ = writeln!(self.output, "    movq ${}, %rdx", STR_ARENA_FULL_MSG.len());
        self.output.push_str("    syscall\n");
        self.output.push_str("    movq $60, %rax\n");
        self.output.push_str("    movq $42, %rdi\n");
        self.output.push_str("    syscall\n");
        let _ = writeln!(self.output, "{ok_label}:");
        self.output
            .push_str("    movq %rbx, _str_arena_cursor(%rip)\n");
        self.output.push_str("    popq %rbx\n");
        self.output.push_str("    movq %rbp, %rsp\n");
        self.output.push_str("    popq %rbp\n");
        self.output.push_str("    retq\n\n");

        // _int_to_string: rdi = integer, returns arena pointer to its
        // decimal rendering (NUL-terminated). Digits are generated into the
        // 32-byte _itoa_buf from the end, then copied into fresh arena
        // space. Sign included; INT64_MIN safe because digits are produced
        // from the absolute magnitude via negation per digit.
        self.output.push_str("_int_to_string:\n");
        self.output.push_str("    pushq %rbp\n");
        self.output.push_str("    movq %rsp, %rbp\n");
        self.output.push_str("    pushq %rbx\n");
        self.output.push_str("    pushq %r12\n");
        self.output.push_str("    movq %rdi, %rbx\n"); // value
                                                       // Fill _itoa_buf backwards: rcx = write cursor (one past end).
        self.output.push_str("    leaq _itoa_buf+31(%rip), %rcx\n");
        self.output.push_str("    movb $0, (%rcx)\n"); // NUL terminator
        self.output.push_str("    movq $1, %r12\n"); // byte count (NUL)
        self.output.push_str("    movq %rbx, %rax\n");
        self.output.push_str("    testq %rax, %rax\n");
        let its_nonneg = self.fresh_label("its_nonneg");
        let _ = writeln!(self.output, "    jns {its_nonneg}");
        self.output.push_str("    negq %rax\n");
        let _ = writeln!(self.output, "{its_nonneg}:");
        // Zero must emit one digit: do-while handles it via the first
        // iteration writing '0' before the test.
        let its_loop = self.fresh_label("its_loop");
        let its_done = self.fresh_label("its_done");
        let _ = writeln!(self.output, "{its_loop}:");
        self.output.push_str("    xorq %rdx, %rdx\n");
        self.output.push_str("    movq $10, %r9\n");
        self.output.push_str("    divq %r9\n"); // rax = quotient, rdx = digit
        self.output.push_str("    addb $48, %dl\n");
        self.output.push_str("    decq %rcx\n");
        self.output.push_str("    movb %dl, (%rcx)\n");
        self.output.push_str("    incq %r12\n");
        self.output.push_str("    testq %rax, %rax\n");
        let _ = writeln!(self.output, "    jnz {its_loop}");
        let _ = writeln!(self.output, "{its_done}:");
        // Negative: prepend '-' (absolute magnitude fits i64 except
        // INT64_MIN, whose negation overflows back to itself — the unsigned
        // divq chain above still produces correct digits for it).
        self.output.push_str("    testq %rbx, %rbx\n");
        let its_no_sign = self.fresh_label("its_nosign");
        let _ = writeln!(self.output, "    jns {its_no_sign}");
        self.output.push_str("    decq %rcx\n");
        self.output.push_str("    movb $45, (%rcx)\n"); // '-'
        self.output.push_str("    incq %r12\n");
        let _ = writeln!(self.output, "{its_no_sign}:");
        // Copy rcx.._itoa_buf+31 (r12 bytes) into fresh arena space.
        self.output.push_str("    movq %r12, %rdi\n");
        self.output.push_str("    callq _str_alloc\n");
        self.output.push_str("    movq %rax, %rbx\n"); // out
        self.output.push_str("    leaq _itoa_buf+32(%rip), %rdi\n");
        self.output.push_str("    subq %r12, %rdi\n"); // first byte
        self.output.push_str("    xorq %rcx, %rcx\n");
        let its_copy = self.fresh_label("its_copy");
        let its_copy_done = self.fresh_label("its_copy_done");
        let _ = writeln!(self.output, "{its_copy}:");
        self.output.push_str("    cmpq %r12, %rcx\n");
        let _ = writeln!(self.output, "    jge {its_copy_done}");
        self.output.push_str("    movb (%rdi,%rcx), %al\n");
        self.output.push_str("    movb %al, (%rbx,%rcx)\n");
        self.output.push_str("    incq %rcx\n");
        let _ = writeln!(self.output, "    jmp {its_copy}");
        let _ = writeln!(self.output, "{its_copy_done}:");
        self.output.push_str("    movq %rbx, %rax\n");
        self.output.push_str("    popq %r12\n");
        self.output.push_str("    popq %rbx\n");
        self.output.push_str("    movq %rbp, %rsp\n");
        self.output.push_str("    popq %rbp\n");
        self.output.push_str("    retq\n\n");

        // _strlen: rdi = string ptr, returns byte count (excluding NUL).
        self.output.push_str("_strlen:\n");
        self.output.push_str("    xorq %rax, %rax\n");
        let len_loop = self.fresh_label("strlen");
        let len_done = self.fresh_label("strlen_done");
        let _ = writeln!(self.output, "{len_loop}:");
        self.output.push_str("    cmpb $0, (%rdi,%rax)\n");
        let _ = writeln!(self.output, "    je {len_done}");
        self.output.push_str("    incq %rax\n");
        let _ = writeln!(self.output, "    jmp {len_loop}");
        let _ = writeln!(self.output, "{len_done}:");
        self.output.push_str("    retq\n\n");

        // _poly_concat: rdi = a, rsi = b, returns pointer in rax.
        self.output.push_str("_poly_concat:\n");
        self.output.push_str("    pushq %rbp\n");
        self.output.push_str("    movq %rsp, %rbp\n");
        self.output.push_str("    pushq %rbx\n");
        self.output.push_str("    pushq %r12\n");
        self.output.push_str("    pushq %r13\n");
        self.output.push_str("    pushq %r14\n");
        self.output.push_str("    pushq %r15\n");
        self.output.push_str("    movq %rdi, %r12\n");
        self.output.push_str("    movq %rsi, %r13\n");
        self.output.push_str("    movq %r12, %rdi\n");
        self.output.push_str("    callq _strlen\n");
        self.output.push_str("    movq %rax, %r14\n"); // len_a
        self.output.push_str("    movq %r13, %rdi\n");
        self.output.push_str("    callq _strlen\n");
        self.output.push_str("    movq %rax, %r15\n"); // len_b (rax is about to be clobbered)
                                                       // allocate len_a + len_b + 1
        self.output.push_str("    leaq 1(%r14,%r15), %rdi\n");
        self.output.push_str("    callq _str_alloc\n");
        self.output.push_str("    movq %rax, %rbx\n"); // out ptr
                                                       // memcpy(out, a, len_a) — byte loop (buffers are tiny).
        self.output.push_str("    xorq %rcx, %rcx\n");
        let copy_a = self.fresh_label("concat_a");
        let copy_a_done = self.fresh_label("concat_a_done");
        let _ = writeln!(self.output, "{copy_a}:");
        self.output.push_str("    cmpq %r14, %rcx\n");
        let _ = writeln!(self.output, "    jge {copy_a_done}");
        self.output.push_str("    movb (%r12,%rcx), %al\n");
        self.output.push_str("    movb %al, (%rbx,%rcx)\n");
        self.output.push_str("    incq %rcx\n");
        let _ = writeln!(self.output, "    jmp {copy_a}");
        let _ = writeln!(self.output, "{copy_a_done}:");
        // memcpy(out + len_a, b, len_b + 1) — includes the NUL. The store
        // index is len_a + i: rcx walks b, rdx = r14 + rcx indexes out.
        self.output.push_str("    xorq %rcx, %rcx\n");
        let copy_b = self.fresh_label("concat_b");
        let copy_b_done = self.fresh_label("concat_b_done");
        let _ = writeln!(self.output, "{copy_b}:");
        self.output.push_str("    cmpq %r15, %rcx\n");
        let _ = writeln!(self.output, "    jg {copy_b_done}");
        self.output.push_str("    movb (%r13,%rcx), %al\n");
        self.output.push_str("    leaq (%r14,%rcx), %rdx\n");
        self.output.push_str("    movb %al, (%rbx,%rdx)\n");
        self.output.push_str("    incq %rcx\n");
        let _ = writeln!(self.output, "    jmp {copy_b}");
        let _ = writeln!(self.output, "{copy_b_done}:");
        self.output.push_str("    movq %rbx, %rax\n");
        self.output.push_str("    popq %r15\n");
        self.output.push_str("    popq %r14\n");
        self.output.push_str("    popq %r13\n");
        self.output.push_str("    popq %r12\n");
        self.output.push_str("    popq %rbx\n");
        self.output.push_str("    movq %rbp, %rsp\n");
        self.output.push_str("    popq %rbp\n");
        self.output.push_str("    retq\n\n");

        // Diagnostic for arena exhaustion. The length written by the
        // failure path comes from the same constant as the bytes, so the
        // old hardcoded 36 (6 bytes of adjacent .data over-read into
        // stdout) cannot regress.
        self.output.push_str("\n.section .data\n");
        // Emit the gas-escaped form (\n as two source chars); the write()
        // length uses the real-byte constant, and gas renders the escape to
        // the same 0x0a, so the two stay equal by construction.
        let _ = writeln!(
            self.output,
            "_str_arena_full: .ascii \"{}\"",
            STR_ARENA_FULL_MSG.replace('\n', "\\n")
        );
        self.output.push_str(".section .text\n");
    }

    fn emit_newline(&mut self) {
        self.output.push_str("    movq $1, %rax\n");
        self.output.push_str("    movq $1, %rdi\n");
        self.output.push_str("    leaq _newline(%rip), %rsi\n");
        self.output.push_str("    movq $1, %rdx\n");
        self.output.push_str("    syscall\n");
    }

    /// Emit a `put` for a string-typed expression: write value then newline.
    fn emit_string_typed_put(
        &mut self,
        expr: &Expression,
        frame: &mut StackFrame,
    ) -> Result<(), String> {
        match expr {
            Expression::StringLiteral(value) | Expression::UnicodeStringLiteral(value) => {
                let label = self.intern_string(value);
                let len = interned_string_len(value);
                self.output.push_str("    # put (string literal)\n");
                let _ = writeln!(self.output, "    movq $1, %rax");
                self.output.push_str("    movq $1, %rdi\n");
                let _ = writeln!(self.output, "    leaq {label}(%rip), %rsi");
                let _ = writeln!(self.output, "    movq ${len}, %rdx");
                self.output.push_str("    syscall\n");
            }
            Expression::BinaryOp {
                op: BinaryOp::Add,
                left,
                right,
            } => {
                // A chain can mix any leaf kinds (strings, bools, ints,
                // to_string results); the int fallback calls
                // _print_int_nobuf, so request its emission.
                self.uses_print_nobuf = true;
                self.output.push_str("    # put (string concat)\n");
                self.emit_string_concat(left, frame)?;
                self.emit_string_concat(right, frame)?;
            }
            _ => {
                // Fallback: treat as integer
                let loc = self.emit_expr(expr, frame)?;
                self.load_to_reg(loc, "%rdi", frame)?;
                self.output.push_str("    # put (integer)\n");
                self.output.push_str("    callq _print_int\n");
                return Ok(());
            }
        }
        // Trailing newline
        self.emit_newline();
        Ok(())
    }

    fn emit_put_with_prefix(
        &mut self,
        prefix: &str,
        expr: &Expression,
        frame: &mut StackFrame,
    ) -> Result<(), String> {
        // Write prefix string
        let label = self.intern_string(prefix);
        let len = interned_string_len(prefix);
        let _ = writeln!(self.output, "    movq $1, %rax");
        self.output.push_str("    movq $1, %rdi\n");
        let _ = writeln!(self.output, "    leaq {label}(%rip), %rsi");
        let _ = writeln!(self.output, "    movq ${len}, %rdx");
        self.output.push_str("    syscall\n");
        // Write value
        self.emit_put(expr, frame)
    }

    /// Emit a string piece for concatenation (no newline).
    fn emit_string_concat(
        &mut self,
        expr: &Expression,
        frame: &mut StackFrame,
    ) -> Result<(), String> {
        match expr {
            Expression::StringLiteral(value) | Expression::UnicodeStringLiteral(value) => {
                let label = self.intern_string(value);
                let len = interned_string_len(value);
                self.output.push_str("    movq $1, %rax\n");
                self.output.push_str("    movq $1, %rdi\n");
                let _ = writeln!(self.output, "    leaq {label}(%rip), %rsi");
                let _ = writeln!(self.output, "    movq ${len}, %rdx");
                self.output.push_str("    syscall\n");
                Ok(())
            }
            Expression::Identifier(name) => {
                // Dispatch by the variable's recorded type: string variables
                // are written through a strlen loop; bool variables render
                // "true"/"false"; anything else (int, unknown) is a scalar
                // and prints in decimal (the old code strlen-looped the raw
                // value, reading garbage addresses).
                match frame.var_types.get(name).map(String::as_str) {
                    Some("bool") => {
                        self.uses_bool_helpers = true;
                        let loc = frame
                            .get(name)
                            .ok_or_else(|| format!("Undefined variable `{name}`"))?;
                        self.load_to_reg(loc, "%rdi", frame)?;
                        self.output.push_str("    callq _bool_str\n");
                        self.output.push_str("    movq %rax, %rdi\n");
                        self.output.push_str("    pushq %rdi\n");
                        self.output.push_str("    callq _strlen\n");
                        self.output.push_str("    movq %rax, %rdx\n");
                        self.output.push_str("    popq %rsi\n");
                        self.output.push_str("    movq $1, %rax\n");
                        self.output.push_str("    movq $1, %rdi\n");
                        self.output.push_str("    syscall\n");
                        Ok(())
                    }
                    Some("string") | Some("ustring") => {
                        // String variable: sys_write with the strlen-looped
                        // length; the buffer is NUL-terminated.
                        let loc = frame
                            .get(name)
                            .ok_or_else(|| format!("Undefined variable `{name}`"))?;
                        self.load_to_reg(loc, "%r8", frame)?; // r8 = string ptr
                                                              // strlen loop
                        let loop_label = self.fresh_label("strlen");
                        let end_label = self.fresh_label("strlen_end");
                        self.output.push_str("    xorq %rdx, %rdx\n"); // length counter
                        let _ = writeln!(self.output, "{loop_label}:");
                        self.output.push_str("    movb (%r8,%rdx), %al\n");
                        self.output.push_str("    testb %al, %al\n");
                        let _ = writeln!(self.output, "    jz {end_label}");
                        self.output.push_str("    incq %rdx\n");
                        let _ = writeln!(self.output, "    jmp {loop_label}");
                        let _ = writeln!(self.output, "{end_label}:");
                        // sys_write
                        self.output.push_str("    movq $1, %rax\n");
                        self.output.push_str("    movq $1, %rdi\n");
                        self.output.push_str("    movq %r8, %rsi\n");
                        // rdx already has length
                        self.output.push_str("    syscall\n");
                        Ok(())
                    }
                    _ => {
                        // Scalar variable: decimal rendering, no newline.
                        let loc = frame
                            .get(name)
                            .ok_or_else(|| format!("Undefined variable `{name}`"))?;
                        self.load_to_reg(loc, "%rdi", frame)?;
                        self.output.push_str("    callq _print_int_nobuf\n");
                        Ok(())
                    }
                }
            }
            Expression::BinaryOp {
                op: BinaryOp::Add,
                left,
                right,
            } => {
                self.emit_string_concat(left, frame)?;
                self.emit_string_concat(right, frame)?;
                Ok(())
            }
            _ if self.is_bool_valued(expr, frame) => {
                // Bool operand inside a `put "b=" + flag()` chain: write the
                // "true"/"false" text without a newline (the chain's last
                // element / emit_string_typed_put adds it).
                self.uses_string_concat = true;
                self.uses_bool_helpers = true;
                let loc = self.emit_expr(expr, frame)?;
                self.load_to_reg(loc, "%rdi", frame)?;
                self.output.push_str("    callq _bool_str\n");
                self.output.push_str("    movq %rax, %rdi\n");
                self.output.push_str("    pushq %rdi\n");
                self.output.push_str("    callq _strlen\n");
                self.output.push_str("    movq %rax, %rdx\n");
                self.output.push_str("    popq %rsi\n");
                self.output.push_str("    movq $1, %rax\n");
                self.output.push_str("    movq $1, %rdi\n");
                self.output.push_str("    syscall\n");
                Ok(())
            }
            _ if self.is_string_valued(expr, frame) => {
                // String-valued leaf (`n.to_string()`): strlen-write the
                // rendered text — printing the raw value through _print_int
                // would emit an arena *address*.
                self.uses_string_concat = true;
                let loc = self.emit_expr(expr, frame)?;
                self.load_to_reg(loc, "%r8", frame)?;
                self.output.push_str("    movq %r8, %rdi\n");
                self.output.push_str("    callq _strlen\n");
                self.output.push_str("    movq %rax, %rdx\n");
                self.output.push_str("    movq %r8, %rsi\n");
                self.output.push_str("    movq $1, %rax\n");
                self.output.push_str("    movq $1, %rdi\n");
                self.output.push_str("    syscall\n");
                Ok(())
            }
            _ => {
                // Fall back: integer leaf, decimal rendering without a
                // newline (`put "v=" + 42`).
                let loc = self.emit_expr(expr, frame)?;
                self.load_to_reg(loc, "%rdi", frame)?;
                self.output.push_str("    callq _print_int_nobuf\n");
                Ok(())
            }
        }
    }

    /// Check whether an expression evaluates to a string-typed value.
    fn is_string_typed_expr(&self, expr: &Expression) -> bool {
        match expr {
            Expression::StringLiteral(_) | Expression::UnicodeStringLiteral(_) => true,
            Expression::BinaryOp {
                op: BinaryOp::Add,
                left,
                right,
            } => self.is_string_typed_expr(left) || self.is_string_typed_expr(right),
            _ => false,
        }
    }

    /// Whether an expression evaluates to a bool at runtime: literals,
    /// comparisons/logical combinators, `not x`, bool variables, and calls
    /// to functions declared `fn ..(): bool`. Parens are transparent. Used
    /// by the put path so bools print true/false like the Rust target.
    fn is_bool_valued(&self, expr: &Expression, frame: &StackFrame) -> bool {
        match expr {
            Expression::BoolLiteral(_) => true,
            Expression::Parenthesized(inner) => self.is_bool_valued(inner, frame),
            Expression::UnaryOp {
                op: UnaryOp::Not, ..
            } => true,
            Expression::BinaryOp {
                op:
                    BinaryOp::Eq
                    | BinaryOp::NotEq
                    | BinaryOp::Lt
                    | BinaryOp::Gt
                    | BinaryOp::LtEq
                    | BinaryOp::GtEq
                    | BinaryOp::And
                    | BinaryOp::Or,
                ..
            } => true,
            Expression::Identifier(name) => {
                matches!(frame.var_types.get(name).map(String::as_str), Some("bool"))
            }
            Expression::Call { func, .. } => match func.as_ref() {
                Expression::Identifier(callee) => self.return_bools.contains(callee),
                _ => false,
            },
            _ => false,
        }
    }

    /// Whether an expression evaluates to a string at runtime: literals,
    /// concat chains, or variables recorded as string-typed in `frame`.
    /// Parens are transparent. This is the value-position oracle — distinct
    /// from `is_string_typed_expr` (literals and chains, used by the put
    /// path).
    fn is_string_valued(&self, expr: &Expression, frame: &StackFrame) -> bool {
        match expr {
            Expression::Parenthesized(inner) => self.is_string_valued(inner, frame),
            Expression::BinaryOp {
                op: BinaryOp::Add,
                left,
                right,
            } => self.is_string_valued(left, frame) || self.is_string_valued(right, frame),
            Expression::Identifier(name) => {
                matches!(
                    frame.var_types.get(name).map(String::as_str),
                    Some("string") | Some("ustring")
                )
            }
            // Calls to functions declaring a string return type are
            // string-valued (`put build(2000).len()`), like the struct
            // tracking in return_structs.
            // Scalar `.to_string()` yields an arena string pointer, so an
            // inferred declaration (`var s := n.to_string()`) must classify
            // as string-valued — otherwise `s` is typed as an integer and
            // later `s.len()` / `put s` take the wrong path. `.len()`
            // deliberately does NOT match: it returns an integer.
            Expression::MethodCall { method, args, .. }
                if method == "to_string" && args.is_empty() =>
            {
                true
            }
            Expression::Call { func, .. } => match func.as_ref() {
                Expression::Identifier(callee) => self.return_strings.contains(callee),
                _ => false,
            },
            _ => matches!(
                expr,
                Expression::StringLiteral(_) | Expression::UnicodeStringLiteral(_)
            ),
        }
    }

    /// Materialize a value-position string concatenation: build each operand
    /// (pointers to NUL-terminated bytes, per the string-variable convention)
    /// then call `_poly_concat(a, b)` left-associatively. The result pointer
    /// lands in a fresh temp slot. Chains allocate one intermediate buffer
    /// per `+` — fine for the demo scale of the asm subset.
    fn emit_value_concat(
        &mut self,
        expr: &Expression,
        frame: &mut StackFrame,
    ) -> Result<Location, String> {
        let (left, right) = match expr {
            Expression::BinaryOp {
                op: BinaryOp::Add,
                left,
                right,
            } => (left.as_ref(), right.as_ref()),
            _ => return Err("emit_value_concat called on non-concat expression".to_string()),
        };
        let left_loc = self.emit_string_ptr(left, frame)?;
        let right_loc = self.emit_string_ptr(right, frame)?;
        self.load_to_reg(left_loc, "%rdi", frame)?;
        self.load_to_reg(right_loc, "%rsi", frame)?;
        self.output.push_str("    callq _poly_concat\n");
        let out = frame.allocate_temp();
        match out {
            Location::Stack(offset) => {
                let _ = writeln!(self.output, "    movq %rax, -{offset}(%rbp)");
            }
            Location::Reg(reg) => {
                let _ = writeln!(self.output, "    movq %rax, {reg}");
            }
        }
        Ok(out)
    }

    /// Emit code leaving the address of a NUL-terminated byte string for
    /// `expr` in a fresh temp slot. Literals intern to .data; identifiers
    /// load the stored pointer; concat chains recurse through
    /// `emit_value_concat`.
    fn emit_string_ptr(
        &mut self,
        expr: &Expression,
        frame: &mut StackFrame,
    ) -> Result<Location, String> {
        match expr {
            Expression::StringLiteral(value) | Expression::UnicodeStringLiteral(value) => {
                let label = self.intern_string(value);
                let loc = frame.allocate_temp();
                self.emit_string_addr(&label, loc);
                Ok(loc)
            }
            Expression::Identifier(name) => frame
                .get(name)
                .ok_or_else(|| format!("Undefined variable `{name}`")),
            Expression::Parenthesized(inner) => self.emit_string_ptr(inner, frame),
            Expression::BinaryOp {
                op: BinaryOp::Add, ..
            } if self.is_string_valued(expr, frame) => {
                self.uses_string_concat = true;
                self.emit_value_concat(expr, frame)
            }
            // `n.to_string()` renders through _int_to_string, which returns
            // an arena pointer — exactly what a string value is here. A call
            // to a string-returning function likewise yields a pointer in
            // %rax (Poly's asm ABI returns scalars/pointers in %rax).
            // Scalar `.to_string()` renders through _int_to_string (or
            // _bool_to_string for bool operands), which returns an arena
            // pointer — exactly what a string value is here. A call to a
            // string-returning function likewise yields a pointer in %rax
            // (Poly's asm ABI returns scalars/pointers in %rax).
            Expression::MethodCall {
                method,
                object,
                args,
            } if method == "to_string" && args.is_empty() => {
                self.uses_string_concat = true;
                if self.is_bool_valued(object, frame) {
                    self.uses_bool_helpers = true;
                    let obj_loc = self.emit_expr(object, frame)?;
                    self.load_to_reg(obj_loc, "%rdi", frame)?;
                    self.output.push_str("    callq _bool_to_string\n");
                    let result_loc = frame.allocate_temp();
                    self.move_to_loc(Location::Reg("%rax"), result_loc, frame)?;
                    return Ok(result_loc);
                }
                self.emit_expr(expr, frame)
            }
            Expression::Call { .. } if self.is_string_valued(expr, frame) => {
                self.emit_expr(expr, frame)
            }
            other => Err(format!(
                "assembly backend cannot use this expression as a string value: {other:?}"
            )),
        }
    }

    // -------------------------------------------------------------------
    // Register / memory helpers
    // -------------------------------------------------------------------

    /// True when the expression is known 64-bit: a declared `i64` variable
    /// or a literal outside the i32 range (matches the C target's promotion).
    fn is_i64_expr(&self, expression: &Expression, frame: &StackFrame) -> bool {
        match expression {
            Expression::IntLiteral(value) => match parse_int_literal_i64(value) {
                Some(v) => !(i32::MIN as i64..=i32::MAX as i64).contains(&v),
                // Not parseable or outside i64: classify as wide, matching
                // the C target's promotion of oversized literals.
                None => true,
            },
            Expression::Identifier(name) => frame
                .var_types
                .get(name)
                .is_some_and(|ty| ty == "i64" || ty == "u64" || ty == "int64_t"),
            Expression::Parenthesized(inner) => self.is_i64_expr(inner, frame),
            Expression::UnaryOp { expr, .. } => self.is_i64_expr(expr, frame),
            // A cast to a 64-bit integer type makes the value 64-bit even
            // when the operand is a small literal: `1 as u64` must shift
            // with salq/sarq, not the 32-bit sall/sarl. Without this arm
            // the whole expression classified as narrow and `1 << 32`
            // silently wrapped to the low 32 bits.
            Expression::AsExpression { ty, .. } => matches!(
                ty.as_ref(),
                TypeAnnotation::Named(name) if name == "i64" || name == "u64" || name == "int64_t"
            ),
            // Arithmetic with a 64-bit operand widens the result (matches
            // the C target's is_i64_valued classification).
            Expression::BinaryOp { op, left, right } => {
                // Power is value-true to its base only: `2 ^ 40` under a
                // 64-bit classification must keep 64-bit precision, which
                // the qword pow loop already provides (the !wide truncation
                // via movslq is skipped when wide).
                match op {
                    BinaryOp::Power => self.is_i64_expr(left, frame),
                    _ => {
                        matches!(
                            op,
                            BinaryOp::Add
                                | BinaryOp::Sub
                                | BinaryOp::Mul
                                | BinaryOp::Div
                                | BinaryOp::Mod
                        ) && (self.is_i64_expr(left, frame) || self.is_i64_expr(right, frame))
                    }
                }
            }
            _ => false,
        }
    }

    fn emit_store_const(&mut self, loc: Location, value: i64) {
        // `movq $imm` only encodes a sign-extended 32-bit immediate; larger
        // constants need `movabsq` (register) or a scratch sequence (memory).
        // Without this, literals like `-2147483648` fail to assemble.
        let fits_i32 = (i32::MIN as i64..=i32::MAX as i64).contains(&value);
        match loc {
            Location::Stack(offset) => {
                if fits_i32 {
                    let _ = writeln!(self.output, "    movq ${value}, -{offset}(%rbp)");
                } else {
                    // Scratch via the red-zone-free push/pop pair: no live
                    // register is clobbered and no extra slot is allocated.
                    let _ = writeln!(self.output, "    movabsq ${value}, %rax");
                    self.output.push_str("    pushq %rax\n");
                    let _ = writeln!(self.output, "    popq -{offset}(%rbp)");
                }
            }
            Location::Reg(reg) => {
                if fits_i32 {
                    let _ = writeln!(self.output, "    movq ${value}, {reg}");
                } else {
                    let _ = writeln!(self.output, "    movabsq ${value}, {reg}");
                }
            }
        }
    }

    fn emit_string_addr(&mut self, label: &str, loc: Location) {
        match loc {
            Location::Stack(offset) => {
                let _ = writeln!(self.output, "    leaq {label}(%rip), %rax");
                let _ = writeln!(self.output, "    movq %rax, -{offset}(%rbp)");
            }
            Location::Reg(reg) => {
                let _ = writeln!(self.output, "    leaq {label}(%rip), {reg}");
            }
        }
    }

    fn move_to_loc(
        &mut self,
        src: Location,
        dst: Location,
        _frame: &StackFrame,
    ) -> Result<(), String> {
        match (src, dst) {
            (Location::Stack(s), Location::Stack(d)) => {
                let _ = writeln!(self.output, "    movq -{s}(%rbp), %rax");
                let _ = writeln!(self.output, "    movq %rax, -{d}(%rbp)");
            }
            (Location::Stack(s), Location::Reg(d)) => {
                let _ = writeln!(self.output, "    movq -{s}(%rbp), {d}");
            }
            (Location::Reg(s), Location::Stack(d)) => {
                let _ = writeln!(self.output, "    movq {s}, -{d}(%rbp)");
            }
            (Location::Reg(s), Location::Reg(d)) => {
                if s != d {
                    let _ = writeln!(self.output, "    movq {s}, {d}");
                }
            }
        }
        Ok(())
    }

    fn load_to_reg(&mut self, loc: Location, reg: &str, _frame: &StackFrame) -> Result<(), String> {
        match loc {
            Location::Stack(offset) => {
                let _ = writeln!(self.output, "    movq -{offset}(%rbp), {reg}");
            }
            Location::Reg(src) => {
                if src != reg {
                    let _ = writeln!(self.output, "    movq {src}, {reg}");
                }
            }
        }
        Ok(())
    }

    /// True when `expr` is a plain value: an integer or bool literal, a local
    /// variable read, a module-level integer constant, or a parenthesized
    /// plain value.  Plain values have no side effects and need no temporary
    /// stack slot.
    fn is_plain_value(&self, expr: &Expression, frame: &StackFrame) -> bool {
        match expr {
            Expression::IntLiteral(value) => parse_int_literal_i64(value).is_some(),
            Expression::BoolLiteral(_) => true,
            Expression::Identifier(name) => {
                frame.get(name).is_some() || self.module_const_ints.contains_key(name)
            }
            Expression::Parenthesized(inner) => self.is_plain_value(inner, frame),
            _ => false,
        }
    }

    /// Store a plain value directly into `loc` without a temporary slot.
    /// Returns `Ok(false)` when `expr` needs normal expression evaluation.
    fn emit_plain_value_to_loc(
        &mut self,
        expr: &Expression,
        loc: Location,
        frame: &mut StackFrame,
    ) -> Result<bool, String> {
        match expr {
            Expression::IntLiteral(value) => {
                let Some(value) = parse_int_literal_i64(value) else {
                    return Ok(false);
                };
                self.emit_store_const(loc, value);
                Ok(true)
            }
            Expression::BoolLiteral(value) => {
                self.emit_store_const(loc, if *value { 1 } else { 0 });
                Ok(true)
            }
            Expression::Identifier(name) => {
                if let Some(src) = frame.get(name) {
                    self.move_to_loc(src, loc, frame)?;
                    Ok(true)
                } else if let Some(value) = self.module_const_ints.get(name).copied() {
                    self.emit_store_const(loc, value);
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
            Expression::Parenthesized(inner) => self.emit_plain_value_to_loc(inner, loc, frame),
            _ => Ok(false),
        }
    }

    /// Evaluate `expr` and leave the result in `reg`, without a temporary
    /// stack slot for plain values.
    fn emit_expr_to_reg(
        &mut self,
        expr: &Expression,
        reg: &'static str,
        frame: &mut StackFrame,
    ) -> Result<(), String> {
        match expr {
            Expression::IntLiteral(value) => {
                if let Some(value) = parse_int_literal_i64(value) {
                    self.emit_store_const(Location::Reg(reg), value);
                    return Ok(());
                }
            }
            Expression::BoolLiteral(value) => {
                self.emit_store_const(Location::Reg(reg), if *value { 1 } else { 0 });
                return Ok(());
            }
            Expression::Identifier(name) => {
                if let Some(src) = frame.get(name) {
                    self.load_to_reg(src, reg, frame)?;
                    return Ok(());
                }
                if let Some(value) = self.module_const_ints.get(name).copied() {
                    self.emit_store_const(Location::Reg(reg), value);
                    return Ok(());
                }
            }
            Expression::Parenthesized(inner) => {
                return self.emit_expr_to_reg(inner, reg, frame);
            }
            _ => {}
        }
        let loc = self.emit_expr(expr, frame)?;
        self.load_to_reg(loc, reg, frame)
    }

    // -------------------------------------------------------------------
    // Type helpers
    // -------------------------------------------------------------------

    fn is_integer_type(&self, ty: &TypeAnnotation) -> bool {
        matches!(ty, TypeAnnotation::Named(name) if matches!(
            name.as_str(),
            "i8" | "u8" | "i16" | "u16" | "i32" | "u32" | "i64" | "u64" | "byte" | "char" | "usize"
        ))
    }

    fn is_bool_type(&self, ty: &TypeAnnotation) -> bool {
        matches!(ty, TypeAnnotation::Named(name) if name == "bool")
    }

    fn is_string_type(&self, ty: &TypeAnnotation) -> bool {
        matches!(ty, TypeAnnotation::Named(name) if name == "string" || name == "ustring")
    }

    /// A reference type (`&T`) is a plain 8-byte pointer. Values of this type
    /// only come from `extern asm` helpers or `#asm` blocks, which are the
    /// asm target's only way to source a reference (there is no Poly-level
    /// address-of expression).
    fn is_reference_type(&self, ty: &TypeAnnotation) -> bool {
        matches!(ty, TypeAnnotation::Reference(_, _))
    }

    /// `Vec<T>` annotations are supported as immutable static descriptor-backed
    /// vectors (no heap in the asm subset).
    fn is_vector_type(&self, _ty: &TypeAnnotation) -> bool {
        // The parameter keeps the call site symmetric with the other type
        // helpers; `Vec` is a dedicated annotation variant.
        matches!(_ty, TypeAnnotation::Vec(_))
    }

    /// The element type annotation of a `Vec<T>` annotation.
    fn vector_element_type(ty: &TypeAnnotation) -> Option<TypeAnnotation> {
        match ty {
            TypeAnnotation::Vec(inner) => Some((**inner).clone()),
            _ => None,
        }
    }

    /// Whether the vector element type prints as an integer (vs a char).
    fn vector_element_is_integer(elem: &TypeAnnotation) -> bool {
        matches!(elem, TypeAnnotation::Named(name) if matches!(
            name.as_str(),
            "i8" | "u8" | "i16" | "u16" | "i32" | "u32" | "i64" | "u64" | "byte" | "usize" | "isize"
        ))
    }

    fn is_struct_type(&self, ty: &TypeAnnotation) -> bool {
        matches!(ty, TypeAnnotation::Named(name) if self.structs.contains_key(name))
    }

    fn is_enum_type(&self, ty: &TypeAnnotation) -> bool {
        matches!(ty, TypeAnnotation::Named(name) if self.enums.contains_key(name))
    }

    /// Return the size in bytes for a simple type.
    fn type_size(&self, ty: &TypeAnnotation) -> u32 {
        match ty {
            TypeAnnotation::Named(name) => match name.as_str() {
                "i8" | "u8" | "byte" | "char" | "bool" => 1,
                "i16" | "u16" => 2,
                "i32" | "u32" | "f32" => 4,
                "i64" | "u64" | "f64" | "usize" | "isize" => 8,
                "string" | "ustring" => 8, // pointer
                _ => {
                    // Struct type: sum of field sizes
                    self.structs
                        .get(name)
                        .map_or(8, |fields| fields.values().map(|f| f.size).sum::<u32>())
                }
            },
            _ => 8, // pointers
        }
    }

    /// Return the layout for a struct type, computing field offsets.
    fn compute_struct_layout(
        &self,
        fields: &[ast::StructField],
    ) -> std::collections::HashMap<String, FieldInfo> {
        let mut layout = std::collections::HashMap::new();
        let mut offset: u32 = 0;
        for field in fields {
            let size = self.type_size(&field.ty);
            // Each field occupies a full 8-byte slot (movq granularity)
            layout.insert(field.name.clone(), FieldInfo { offset, size });
            offset += 8;
        }
        layout
    }
}

fn is_negative_expression(expression: &Expression) -> bool {
    matches!(
        expression,
        Expression::UnaryOp {
            op: UnaryOp::Neg,
            ..
        }
    ) || matches!(expression, Expression::IntLiteral(value) if value.starts_with('-'))
}

/// Escape a Poly string for inclusion in a generated `.ascii`/`.asciz` directive.
///
/// NUL and the remaining C0 control characters are emitted as fixed-width
/// three-digit octal (`\NNN`): a raw NUL would terminate the assembler's
/// string early and truncate the runtime value, and the fixed width stops the
/// next character from being read as extra digits. DEL (`0x7f`) is escaped for
/// the same reason. Characters above `0x7f` pass through as UTF-8.
fn asm_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ if (ch as u32) < 0x20 || ch as u32 == 0x7f => {
                out.push_str(&format!("\\{:03o}", ch as u32))
            }
            _ => out.push(ch),
        }
    }
    out
}

/// Runtime byte length of a string literal interned into `.data`.
///
/// Every escape `asm_escape` emits stands for exactly one byte, and
/// non-ASCII characters pass through as their UTF-8 bytes, so the length of the
/// assembled data equals the original Rust string's byte length. Using
/// `asm_escape(value).len()` instead would count escape *source* characters
/// (`\n` as two, `\000` as four) and make every `write` syscall over-read the
/// label.
fn interned_string_len(value: &str) -> i64 {
    value.len() as i64
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use poly_lexer::Lexer;
    use poly_parser::Parser;

    #[test]
    fn asm_escape_covers_nul_and_every_control_character() {
        // Regression: a raw NUL in a `.ascii` directive terminates the
        // assembler's string early and truncates the runtime value.
        assert_eq!(asm_escape("a\0b"), "a\\000b");
        assert_eq!(asm_escape("\u{1b}[0m"), "\\033[0m");
        assert_eq!(asm_escape("\u{7f}"), "\\177");
        assert_eq!(asm_escape("\u{0}"), "\\000");
        assert_eq!(asm_escape("a\\b\"c\nd\re\tf"), "a\\\\b\\\"c\\nd\\re\\tf");
        // Fixed-width octal: the next character is never read as a digit.
        assert_eq!(asm_escape("\u{1}f"), "\\001f");
        assert_eq!(asm_escape("\u{1}7"), "\\0017");
        assert_eq!(asm_escape("héllo→"), "héllo→");
    }

    #[test]
    fn module_level_const_resolves_inside_functions() -> Result<(), Box<dyn std::error::Error>> {
        // Regression: `const COUNT := 10` at module scope only got a stack
        // slot while `_start` was emitted, which runs after every function
        // body, so a reference inside `fn main` failed to compile with
        // `Undefined variable `COUNT``.
        let output = transpile_source("const COUNT := 10\nfn main()\nput COUNT\nend fn")?;
        assert!(output.contains("movq $10, -"), "{output}");
        // Negated immediates fold too.
        let output = transpile_source("const BASE := -3\nfn main()\nput BASE\nend fn")?;
        assert!(output.contains("movq $-3, -"), "{output}");
        Ok(())
    }

    fn transpile_source(source: &str) -> Result<String, String> {
        let (tokens, errors) = Lexer::lex(source);
        assert!(errors.is_empty(), "{errors:?}");
        let mut parser = Parser::new(&tokens);
        let program = parser.parse().map_err(|e| e.to_string())?;
        transpile(&program)
    }

    #[test]
    fn descending_range_loop_subtracts_step_magnitude() -> Result<(), Box<dyn std::error::Error>> {
        // Regression: a negative literal step lexes as UnaryOp::Neg over an
        // IntLiteral, which the step parser didn't match, so the induction
        // fell back to +1 while the comparison flipped to jge — an infinite
        // loop. The update must SUBTRACT the step magnitude.
        let output = transpile_source("fn main()\nloop i 10..1 step -1\nput i\nend loop\nend fn")?;
        assert!(
            output.contains("subq $1, %rax"),
            "expected subq for descending step: {}",
            output
        );
        assert!(
            output.contains("jge for_body"),
            "descending check must be jge"
        );
        Ok(())
    }

    #[test]
    fn descending_range_loop_step_minus_two() -> Result<(), Box<dyn std::error::Error>> {
        let output = transpile_source("fn main()\nloop i 10..1 step -2\nput i\nend loop\nend fn")?;
        assert!(
            output.contains("subq $2, %rax"),
            "expected subq $2 for step -2: {output}"
        );
        Ok(())
    }

    #[test]
    fn ascending_range_loop_adds_step() -> Result<(), Box<dyn std::error::Error>> {
        let output = transpile_source("fn main()\nloop i 0..10 step 2\nput i\nend loop\nend fn")?;
        assert!(output.contains("addq $2, %rax"));
        assert!(
            output.contains("jle for_body"),
            "ascending check must be jle"
        );
        Ok(())
    }

    #[test]
    fn out_of_range_immediates_use_movabs() -> Result<(), Box<dyn std::error::Error>> {
        // Regression: `0 - 2147483648` emitted `movq $2147483648`, which GNU
        // as rejects (32-bit immediates are sign-extended only). Large
        // constants must take movabsq (register) or the push/pop path (mem).
        let output = transpile_source("fn main()\nput 0 - 2147483648\nend fn")?;
        assert!(
            output.contains("movabsq $2147483648"),
            "expected movabsq for the large constant: {output}"
        );
        assert!(
            !output.contains("movq $2147483648"),
            "32-bit movq must not encode a large immediate: {output}"
        );
        // Storing a large constant into a stack slot still uses the
        // push/pop scratch pair (register-immediate form is covered above).
        let stored = transpile_source("fn main()\nvar x i64 := 2147483648\nput x\nend fn")?;
        assert!(
            stored.contains("movabsq $2147483648")
                && stored.contains("pushq %rax")
                && stored.contains("popq"),
            "memory stores need the push/pop scratch: {stored}"
        );
        Ok(())
    }

    #[test]
    fn runtime_step_uses_sign_dispatch() -> Result<(), Box<dyn std::error::Error>> {
        // Regression: a non-literal step used to be ignored (the induction
        // fell back to +1 with the ascending check), so a runtime-negative
        // step silently looped forever or zero times. A runtime step must
        // store its value in a slot and dispatch the comparison on its sign.
        let output = transpile_source(
            "fn main()\nvar s i32 := -1\nloop i 10..1 step s\nput i\nend loop\nend fn",
        )?;
        assert!(
            output.contains("addq %rcx, %rax"),
            "induction must add the stored step: {output}"
        );
        assert!(
            output.contains("jg for_check_") && output.contains("jl for_check_"),
            "check must dispatch on the step's sign: {output}"
        );
        assert!(
            output.contains("_up:") && output.contains("_down:"),
            "{output}"
        );
        Ok(())
    }

    #[test]
    fn literal_step_still_uses_static_fast_path() -> Result<(), Box<dyn std::error::Error>> {
        // Literal steps must not grow a runtime dispatch: no sign test, and
        // the induction stays an immediate add/sub.
        let output = transpile_source("fn main()\nloop i 0..10 step 2\nput i\nend loop\nend fn")?;
        assert!(!output.contains("for_check_up"), "{output}");
        assert!(output.contains("addq $2, %rax"));
        Ok(())
    }

    fn instruction_count(asm: &str) -> usize {
        asm.lines()
            .map(str::trim)
            .filter(|line| {
                !line.is_empty()
                    && !line.ends_with(':')
                    && !line.starts_with('.')
                    && !line.starts_with('#')
            })
            .count()
    }

    #[test]
    fn simple_expressions_instruction_count_stays_bounded() -> Result<(), Box<dyn std::error::Error>>
    {
        // Instruction-count gate for the plain-value fast path.  Constants and
        // local reads must load straight into registers instead of going
        // through immediate stack slots, so the generated code for this fixed
        // program must stay at or below the recorded count.
        let output = transpile_source(
            "fn main()\nvar a i32 := 7\nvar b i32 := a + 3\nwhile b > 0\nb := b - 1\nend while\nput b\nend fn",
        )?;
        let count = instruction_count(&output);
        assert!(
            count <= 86,
            "asm instruction count grew to {count} (limit 86):\n{output}"
        );
        Ok(())
    }

    #[test]
    fn emits_asm_header_and_exit() -> Result<(), Box<dyn std::error::Error>> {
        let output = transpile_source("put 42")?;
        assert!(output.contains(".globl _start"));
        assert!(output.contains("movq $60")); // sys_exit
        assert!(output.contains("callq _print_int"));
        Ok(())
    }

    #[test]
    fn emits_asm_foreign_block() -> Result<(), Box<dyn std::error::Error>> {
        let output = transpile_source("#asm\nmy_func:\n    retq\n#endasm\nvar x i32 := 1\nput x")?;
        assert!(output.contains("my_func:"));
        Ok(())
    }

    #[test]
    fn supports_integer_arithmetic() -> Result<(), Box<dyn std::error::Error>> {
        let output = transpile_source("var x i32 := 10 + 20\nput x")?;
        // Default-width ints add at 32 bits (wrapping semantics).
        assert!(output.contains("addl"), "{output}");
        Ok(())
    }

    #[test]
    fn value_position_string_concat_uses_arena() -> Result<(), Box<dyn std::error::Error>> {
        // Regression: value-position concat used to silently store 0 in the
        // target slot, segfaulting later when the variable was printed as a
        // string pointer. It now materializes through the _str_arena bump
        // allocator (_poly_concat) and inferred string vars are recorded so
        // `put` uses the strlen writer.
        let output = transpile_source(
            "var s ustring := \"ab\"\nvar t ustring := s + \"cd\"\nvar u := t + s\nput t\nput u",
        )?;
        assert!(output.contains("callq _poly_concat"), "{output}");
        assert!(output.contains("_str_arena"), "{output}");
        // Both puts must take the strlen-writer path (string-typed
        // variable): two inline strlen loops, no _print_int of pointers.
        assert!(
            output.matches("jz strlen_end_").count() >= 2,
            "expected strlen-based puts for t and u: {output}"
        );
        assert!(!output.contains("callq _print_int"), "{output}");
        Ok(())
    }

    #[test]
    fn string_len_calls_strlen_helper() -> Result<(), Box<dyn std::error::Error>> {
        let output = transpile_source("var s ustring := \"hello\"\nvar n := s.len()\nput n")?;
        assert!(output.contains("callq _strlen"), "{output}");
        Ok(())
    }

    #[test]
    fn supports_string_put() -> Result<(), Box<dyn std::error::Error>> {
        let output = transpile_source(r#"put "hello world""#)?;
        assert!(output.contains("sys_write") || output.contains("movq $1, %rax"));
        assert!(output.contains(".asciz"));
        Ok(())
    }

    #[test]
    fn supports_string_variable() -> Result<(), Box<dyn std::error::Error>> {
        let output = transpile_source(
            r#"var name string := "Poly"
put name"#,
        )?;
        // String variables hold pointers: put must use the strlen-based
        // sys_write path, never _print_int (which would print the address).
        assert!(output.contains("leaq str_"));
        assert!(!output.contains("callq _print_int"));
        Ok(())
    }

    #[test]
    fn supports_if_else() -> Result<(), Box<dyn std::error::Error>> {
        let output =
            transpile_source("var x i32 := 10\nif x > 5,\n    put 1\nelse\n    put 0\nend if")?;
        assert!(output.contains("jz"));
        assert!(output.contains("jmp"));
        Ok(())
    }

    #[test]
    fn supports_while_loop() -> Result<(), Box<dyn std::error::Error>> {
        let output = transpile_source("var i i32 := 0\nwhile i < 5\n    i := i + 1\nend while")?;
        assert!(output.contains("while"));
        assert!(output.contains("cmpq"));
        Ok(())
    }

    #[test]
    fn supports_loop_range() -> Result<(), Box<dyn std::error::Error>> {
        let output = transpile_source("loop i 0..10\n    put i\nend loop")?;
        assert!(output.contains("for"));
        assert!(output.contains("addq"));
        Ok(())
    }

    #[test]
    fn supports_for_in_string_loop() -> Result<(), Box<dyn std::error::Error>> {
        let output = transpile_source("var s string := \"ab\"\nfor c in s\n    put c\nend for")?;
        // The cursor walks the NUL-terminated data one byte at a time.
        assert!(output.contains("forin_check"));
        assert!(output.contains("forin_body"));
        assert!(output.contains("movb (%rax), %al"));
        assert!(output.contains("testb %al, %al"));
        assert!(output.contains("incq"));
        Ok(())
    }

    #[test]
    fn supports_vector_literal_and_indexing() -> Result<(), Box<dyn std::error::Error>> {
        let output =
            transpile_source("var xs Vec<i32> := [10, 20, 30]\nvar a i32 := xs[1]\nput a")?;
        // Static descriptor data: element array plus {ptr, length} pair.
        assert!(output.contains("vec_"));
        assert!(output.contains("vecdesc_"));
        assert!(output.contains(".quad 10, 20, 30"));
        assert!(output.contains(".quad 3"));
        // Indexed load: ptr = desc.ptr, element = *(ptr + index * 8).
        assert!(output.contains("shlq $3, %rcx"));
        assert!(output.contains("movq (%rax), %rax"));
        Ok(())
    }

    #[test]
    fn supports_vector_push_pop_len() -> Result<(), Box<dyn std::error::Error>> {
        let output = transpile_source(
            "var xs Vec<i32> := []\nxs.push(5)\nvar last i32 := xs.pop()\nput xs.len()",
        )?;
        // Growable runtime: arena helpers are emitted and called.
        assert!(output.contains("_vec_arena"));
        assert!(output.contains("callq _vec_push"));
        assert!(output.contains("callq _vec_pop"));
        // Length reads the writable descriptor's second qword.
        assert!(output.contains("movq 8(%rax), %rax"));
        // Growable descriptors carry a capacity slot (initially 0: the first
        // push copies the (empty) elements into the arena).
        assert!(output.contains(".quad 0"));
        // The arena cursor is initialized at run time (PIE-safe).
        assert!(output.contains("movq %rax, _vec_arena_cursor(%rip)"));
        Ok(())
    }

    #[test]
    fn growable_runtime_stashes_push_value_across_grow() -> Result<(), Box<dyn std::error::Error>> {
        let output = transpile_source("var xs Vec<i32> := [1]\nxs.push(5)\nput xs[1]")?;
        // The element value must survive _vec_grow's `rep movsq` (which
        // clobbers rsi/rdi/rcx), so push stashes it in the callee-saved %r15.
        assert!(output.contains("movq %rsi, %r15"));
        assert!(output.contains("movq %r15, (%rcx,%rax,8)"));
        Ok(())
    }

    #[test]
    fn supports_for_in_over_vector() -> Result<(), Box<dyn std::error::Error>> {
        let output =
            transpile_source("var xs Vec<i32> := [1, 2]\nfor x in xs\n    put x\nend for")?;
        // Vector for-in iterates by index against the descriptor length.
        assert!(output.contains("movq 8(%rax), %rax"));
        assert!(output.contains("shlq $3, %rcx"));
        assert!(output.contains("cmpq %rax, %rcx"));
        Ok(())
    }

    #[test]
    fn supports_fixed_size_array_declarations() -> Result<(), Box<dyn std::error::Error>> {
        let output = transpile_source("var a [i32; 3] := [1, 2, 3]\na[1] := 7\nput a[1]")?;
        assert!(output.contains(".quad 1, 2, 3"), "got: {output}");
        // Indexed access shifts by three bits (qword elements) and stores
        // through the descriptor's data pointer.
        assert!(output.contains("shlq $3"), "got: {output}");
        assert!(output.contains("movq %rdx, (%rax)"), "got: {output}");
        Ok(())
    }

    #[test]
    fn rejects_non_integer_vector_elements() -> Result<(), Box<dyn std::error::Error>> {
        let err = transpile_source_err("var xs Vec<i32> := [\"a\", \"b\"]\nput xs[0]")?;
        assert!(err.contains("only support integer"));
        Ok(())
    }

    #[test]
    fn for_in_rejects_non_variable_iterables() -> Result<(), Box<dyn std::error::Error>> {
        let err = transpile_source_err("for c in \"ab\"\n    put c\nend for")?;
        assert!(err.contains("requires a variable"));
        Ok(())
    }

    #[test]
    fn supports_dereference() -> Result<(), Box<dyn std::error::Error>> {
        // Pointers only arise from #asm helpers; the `*expr` prefix lowers to
        // a single qword load through the pointer.
        let output = transpile_source(concat!(
            "#asm\nget_ptr:\n    leaq val(%rip), %rax\n    retq\n#endasm\nvar p i32 := get_ptr()\nvar v i",
            "32 := *p\nput v",
        ))?;
        assert!(output.contains("movq (%rax), %rax"));
        Ok(())
    }

    #[test]
    fn supports_boolean_expressions() -> Result<(), Box<dyn std::error::Error>> {
        let output = transpile_source(
            "var a bool := true\nvar b bool := false\nvar c bool := a != b\nput c",
        )?;
        assert!(output.contains("setne"));
        assert!(output.contains("movzbq"));
        Ok(())
    }

    #[test]
    fn supports_string_concatenation_put() -> Result<(), Box<dyn std::error::Error>> {
        let output = transpile_source(r#"put "hello " + "world""#)?;
        // Should emit multiple sys_write calls for each piece
        assert!(output.contains("_newline"));
        Ok(())
    }

    #[test]
    fn supports_error_put() -> Result<(), Box<dyn std::error::Error>> {
        let output = transpile_source(r#"error "something failed""#)?;
        assert!(output.contains("[ERROR]"));
        Ok(())
    }

    #[test]
    fn rejects_unsupported_types() -> Result<(), Box<dyn std::error::Error>> {
        let err = transpile_source_err(r#"var x f64 := 3.14"#)?;
        assert!(err.contains("does not support type"));
        Ok(())
    }

    #[test]
    fn uses_syscalls_not_libc() -> Result<(), Box<dyn std::error::Error>> {
        let output = transpile_source("put 42")?;
        // Should use syscall, not printf
        assert!(output.contains("syscall"));
        assert!(!output.contains("callq printf"));
        Ok(())
    }

    #[test]
    fn function_emission() -> Result<(), Box<dyn std::error::Error>> {
        let output =
            transpile_source("fn double(v: i32): i32\n    return v * 2\nend fn\nput double(21)")?;
        assert!(output.contains(".globl double"));
        assert!(output.contains("double:"));
        assert!(output.contains("retq"));
        Ok(())
    }

    #[test]
    fn radix_literals_emit_decimal_immediates() -> Result<(), Box<dyn std::error::Error>> {
        // Regression: plain `str::parse` rejected `0xFF`/`0b1010`/`0o755`
        // outright ("Invalid integer literal") even though the lexer and
        // spec accept them, while `010` was always decimal ten here.
        let output = transpile_source(
            "var a i32 := 010\nvar b i32 := 0xFF\nvar c i32 := 0o755\nvar d i32 := 0b1010\nput a\nput b\nput c\nput d",
        )?;
        assert!(output.contains("movq $10,"), "got: {output}");
        assert!(output.contains("movq $255,"), "got: {output}");
        assert!(output.contains("movq $493,"), "got: {output}");
        for raw in ["010", "0o755", "0b1010", "0xFF"] {
            assert!(!output.contains(raw), "{raw} survived into asm: {output}");
        }
        Ok(())
    }

    fn transpile_source_err(source: &str) -> Result<String, String> {
        let (tokens, errors) = Lexer::lex(source);
        assert!(errors.is_empty(), "{errors:?}");
        let mut parser = Parser::new(&tokens);
        let program = parser.parse().map_err(|e| e.to_string())?;
        transpile(&program)
            .err()
            .ok_or_else(|| "expected transpile to fail".to_string())
    }
}
