//! Lower a Poly program to SUBLEQ assembly.
//!
//! The generator keeps a small set of conventions:
//!
//! * every [`Ty::Int`] or [`Ty::Bool`] value lives in a dedicated cell;
//! * destinations handed to a helper are always fresh cells, so a helper may
//!   freely clear and reuse its destination;
//! * `__k*` cells hold shared constants (0, 1, -1, 10, 48, ...) and are never
//!   written after initialization;
//! * arrays are static `.word` blocks plus a cell holding the block address.
//!   Element access rewrites the operand word of its own `subleq` instruction,
//!   because SUBLEQ has no indirect addressing. Indexes are not bounds-checked.
//! * all code is emitted first, then the data cells, then an unreachable copy
//!   of every `#subleq` foreign block. The entry point is therefore always the
//!   first generated instruction at address 0.

use std::collections::HashMap;

use poly_parser::{
    ast::{
        BinaryOp, Block, Expression, FunctionDecl, GetExpr, LoopRangePart, Program, Spanned,
        Statement, TypeAnnotation, UnaryOp,
    },
    parse_int_literal_i64,
};

/// The scalar value kinds the SUBLEQ backend understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ty {
    Int,
    Bool,
}

impl Ty {
    fn name(self) -> &'static str {
        match self {
            Ty::Int => "int",
            Ty::Bool => "bool",
        }
    }
}

/// A value produced while lowering an expression.
#[derive(Debug, Clone)]
enum Val {
    /// A cell holding a 64-bit integer or a 0/1 boolean.
    Cell(String, Ty),
    /// A string literal that has not been placed in memory yet.
    Str(Vec<u8>),
    /// The result of calling a function that returns nothing.
    Void,
    /// An array value: the cell holding its base address and its element count.
    Array { len: usize },
}

impl Val {
    fn into_cell(self, what: &str) -> Result<(String, Ty), String> {
        match self {
            Val::Cell(cell, ty) => Ok((cell, ty)),
            Val::Str(_) => Err(format!("{what} must be an int or bool, but it is a string")),
            Val::Array { len, .. } => Err(format!(
                "{what} must be an int or bool, but it is an array of {len} element(s)"
            )),
            Val::Void => Err(format!(
                "{what} must be an int or bool, but the expression returns nothing"
            )),
        }
    }

    fn into_int(self, what: &str) -> Result<String, String> {
        match self.into_cell(what)? {
            (cell, Ty::Int) => Ok(cell),
            (_, Ty::Bool) => Err(format!("{what} must be an int, but it is a bool")),
        }
    }
}

#[derive(Debug, Clone)]
struct Binding {
    cell: String,
    ty: Ty,
    /// Element count for array bindings; `None` for scalars.
    len: Option<usize>,
}

#[derive(Debug, Clone)]
struct LoopContext {
    break_label: String,
    continue_label: String,
    /// Cell of the loop counter, for range loops only.
    counter: Option<String>,
    /// Set when a statement in the loop body assigns to the counter.
    mutated: bool,
}

#[derive(Debug, Clone)]
struct ReturnContext {
    cell: Option<String>,
    end_label: String,
    ty: Option<Ty>,
}

/// Generate assembly for `program`.
pub fn transpile(program: &Program) -> Result<String, String> {
    let mut generator = Generator::new();
    generator.generate(program)?;
    Ok(generator.finish())
}

struct Generator {
    code: String,
    data: Vec<String>,
    next_cell: u32,
    next_label: u32,
    next_const: u32,
    consts: HashMap<i64, String>,
    scopes: Vec<HashMap<String, Binding>>,
    loops: Vec<LoopContext>,
    functions: HashMap<String, FunctionDecl>,
    active: Vec<String>,
    ret: Option<ReturnContext>,
    foreign: Vec<String>,
    main: Vec<Spanned<Statement>>,
}

impl Generator {
    fn new() -> Self {
        Self {
            code: String::new(),
            data: Vec::new(),
            next_cell: 0,
            next_label: 0,
            next_const: 0,
            consts: HashMap::new(),
            scopes: Vec::new(),
            loops: Vec::new(),
            functions: HashMap::new(),
            active: Vec::new(),
            ret: None,
            foreign: Vec::new(),
            main: Vec::new(),
        }
    }

    fn generate(&mut self, program: &Program) -> Result<(), String> {
        let statements = program.statements.clone();

        // Register every function before lowering anything so functions can be
        // called before their declaration in source order. A `fn main` with no
        // parameters and no return type is merged into the entry sequence in
        // source order, mirroring the JavaScript backend.
        for spanned in &statements {
            match &spanned.node {
                Statement::FunctionDeclaration(function) => {
                    if is_entry_main(function) {
                        if let Some(body) = &function.body {
                            self.main.extend(body.clone());
                        }
                    } else {
                        if function.body.is_none() {
                            return Err(format!(
                                "function '{}' has no body, so it cannot be called by a SUBLEQ program",
                                function.name
                            ));
                        }
                        if self
                            .functions
                            .insert(function.name.clone(), function.clone())
                            .is_some()
                        {
                            return Err(format!("duplicate function '{}'", function.name));
                        }
                    }
                }
                Statement::ForeignBlock { language, content } => {
                    if language == "subleq" {
                        self.foreign.push(content.clone());
                    }
                }
                Statement::DependencyDeclaration(_)
                | Statement::UseDeclaration(_)
                | Statement::ExternFunctionDeclaration(_) => {}
                _ => self.main.push(spanned.clone()),
            }
        }

        let main = std::mem::take(&mut self.main);
        self.push_scope();
        for spanned in &main {
            self.statement(&spanned.node)?;
        }
        self.pop_scope();
        self.halt();
        Ok(())
    }

    fn finish(self) -> String {
        let mut source = self.code;
        source.push('\n');
        for entry in &self.data {
            source.push_str(entry);
            source.push('\n');
        }
        for block in &self.foreign {
            let trimmed = block.trim_matches('\n');
            if !trimmed.is_empty() {
                source.push_str(trimmed);
                source.push('\n');
            }
        }
        source
    }

    // ------------------------------------------------------------------
    // Emission primitives
    // ------------------------------------------------------------------

    fn fresh_cell(&mut self) -> String {
        let name = format!("__c{}", self.next_cell);
        self.next_cell += 1;
        self.data.push(format!("{name}: .word 0"));
        name
    }

    fn const_cell(&mut self, value: i64) -> String {
        if let Some(name) = self.consts.get(&value) {
            return name.clone();
        }
        let name = format!("__k{}", self.next_const);
        self.next_const += 1;
        self.data.push(format!("{name}: .word {value}"));
        self.consts.insert(value, name.clone());
        name
    }

    fn new_label(&mut self, hint: &str) -> String {
        let label = format!("__L{}_{hint}", self.next_label);
        self.next_label += 1;
        label
    }

    fn mark(&mut self, label: &str) {
        self.code.push_str(label);
        self.code.push_str(":\n");
    }

    fn emit2(&mut self, a: &str, b: &str) {
        self.code.push_str("subleq ");
        self.code.push_str(a);
        self.code.push_str(", ");
        self.code.push_str(b);
        self.code.push('\n');
    }

    fn emit3(&mut self, a: &str, b: &str, c: &str) {
        self.code.push_str("subleq ");
        self.code.push_str(a);
        self.code.push_str(", ");
        self.code.push_str(b);
        self.code.push_str(", ");
        self.code.push_str(c);
        self.code.push('\n');
    }

    fn halt(&mut self) {
        let zero = self.const_cell(0);
        self.emit3(&zero, &zero, "-1");
    }

    fn jump(&mut self, label: &str) {
        let zero = self.const_cell(0);
        self.emit3(&zero, &zero, label);
    }

    fn clear(&mut self, cell: &str) {
        self.emit2(cell, cell);
    }

    /// Branch to `label` when `cell <= 0` without modifying `cell`.
    fn branch_le(&mut self, cell: &str, label: &str) {
        let zero = self.const_cell(0);
        self.emit3(&zero, cell, label);
    }

    /// Branch to `label` when `cell > 0`.
    fn branch_gt(&mut self, cell: &str, label: &str) {
        let skip = self.new_label("gt");
        self.branch_le(cell, &skip);
        self.jump(label);
        self.mark(&skip);
    }

    /// Branch to `label` when `cell >= 0`.
    fn branch_ge(&mut self, cell: &str, label: &str) {
        let skip = self.new_label("ge");
        self.branch_le(cell, &skip);
        self.jump(label);
        self.mark(&skip);
    }

    /// Branch to `label` when `cell < 0`.
    fn branch_lt(&mut self, cell: &str, label: &str) {
        let negated = self.fresh_cell();
        self.neg(&negated, cell);
        self.branch_gt(&negated, label);
    }

    // ------------------------------------------------------------------
    // Cell helpers
    // ------------------------------------------------------------------

    fn is_zero_const(&self, cell: &str) -> bool {
        self.consts.get(&0).map(|zero| zero == cell).unwrap_or(false)
    }

    fn copy(&mut self, dst: &str, src: &str) {
        if dst == src {
            return;
        }
        if self.is_zero_const(src) {
            self.clear(dst);
            return;
        }
        self.clear(dst);
        let temp = self.fresh_cell();
        self.clear(&temp);
        self.emit2(src, &temp);
        self.emit2(&temp, dst);
    }

    fn neg(&mut self, dst: &str, src: &str) {
        self.clear(dst);
        self.emit2(src, dst);
    }

    fn neg_in_place(&mut self, cell: &str) {
        let temp = self.fresh_cell();
        self.neg(&temp, cell);
        self.copy(cell, &temp);
    }

    /// `dst = left + right`; `dst` must be fresh.
    fn add(&mut self, dst: &str, left: &str, right: &str) {
        if self.is_zero_const(left) {
            self.copy(dst, right);
            return;
        }
        if self.is_zero_const(right) {
            self.copy(dst, left);
            return;
        }
        self.clear(dst);
        let temp = self.fresh_cell();
        self.clear(&temp);
        self.emit2(left, &temp);
        self.emit2(right, &temp);
        self.emit2(&temp, dst);
    }

    /// `dst = left - right`; `dst` must be fresh.
    fn sub(&mut self, dst: &str, left: &str, right: &str) {
        self.copy(dst, left);
        if !self.is_zero_const(right) {
            self.emit2(right, dst);
        }
    }

    /// `cell -= value`.
    fn sub_into(&mut self, cell: &str, value: &str) {
        if self.is_zero_const(value) {
            return;
        }
        self.emit2(value, cell);
    }

    /// `cell += value`.
    fn add_into(&mut self, cell: &str, value: &str) {
        if self.is_zero_const(value) {
            return;
        }
        let temp = self.fresh_cell();
        self.clear(&temp);
        self.emit2(value, &temp);
        self.emit2(&temp, cell);
    }

    /// `cell += value` for a compile-time constant.
    fn add_const(&mut self, cell: &str, value: i64) {
        if value == 0 {
            return;
        }
        let negated = self.const_cell(value.wrapping_neg());
        self.emit2(&negated, cell);
    }

    fn set_true(&mut self, dst: &str) {
        self.clear(dst);
        let minus_one = self.const_cell(-1);
        self.emit2(&minus_one, dst);
    }

    fn not(&mut self, dst: &str, src: &str) {
        self.set_true(dst);
        self.emit2(src, dst);
    }

    /// Normalize a value to 0 or 1.
    fn truthy(&mut self, dst: &str, src: &str) {
        let positive = self.new_label("truthy");
        let done = self.new_label("truthy_done");
        self.branch_gt(src, &positive);
        self.clear(dst);
        self.jump(&done);
        self.mark(&positive);
        self.set_true(dst);
        self.mark(&done);
    }

    fn and(&mut self, dst: &str, left: &str, right: &str) {
        self.copy(dst, left);
        let done = self.new_label("and");
        self.branch_le(dst, &done);
        self.copy(dst, right);
        self.mark(&done);
    }

    fn or(&mut self, dst: &str, left: &str, right: &str) {
        self.copy(dst, left);
        let done = self.new_label("or");
        self.branch_gt(dst, &done);
        self.copy(dst, right);
        self.mark(&done);
    }

    /// `dst = (src <= 0) ? 1 : 0`.
    fn truthy_le(&mut self, dst: &str, src: &str) {
        let yes = self.new_label("le");
        let done = self.new_label("le_done");
        self.branch_le(src, &yes);
        self.clear(dst);
        self.jump(&done);
        self.mark(&yes);
        self.set_true(dst);
        self.mark(&done);
    }

    // ------------------------------------------------------------------
    // Comparisons (results are 0/1 booleans)
    // ------------------------------------------------------------------

    fn cmp_le(&mut self, dst: &str, left: &str, right: &str) {
        let diff = self.fresh_cell();
        self.sub(&diff, left, right);
        self.truthy_le(dst, &diff);
    }

    fn cmp_lt(&mut self, dst: &str, left: &str, right: &str) {
        let le = self.fresh_cell();
        self.cmp_le(&le, right, left);
        self.not(dst, &le);
    }

    fn cmp_gt(&mut self, dst: &str, left: &str, right: &str) {
        let le = self.fresh_cell();
        self.cmp_le(&le, left, right);
        self.not(dst, &le);
    }

    fn cmp_ge(&mut self, dst: &str, left: &str, right: &str) {
        self.cmp_le(dst, right, left);
    }

    fn cmp_eq(&mut self, dst: &str, left: &str, right: &str) {
        let a = self.fresh_cell();
        let b = self.fresh_cell();
        self.cmp_le(&a, left, right);
        self.cmp_le(&b, right, left);
        self.and(dst, &a, &b);
    }

    fn cmp_ne(&mut self, dst: &str, left: &str, right: &str) {
        let eq = self.fresh_cell();
        self.cmp_eq(&eq, left, right);
        self.not(dst, &eq);
    }

    // ------------------------------------------------------------------
    // Arithmetic
    // ------------------------------------------------------------------

    fn abs_of(&mut self, dst: &str, src: &str) {
        let zero = self.const_cell(0);
        let negative = self.fresh_cell();
        self.cmp_lt(&negative, src, &zero);
        self.copy(dst, src);
        let done = self.new_label("abs");
        self.branch_le(&negative, &done);
        self.neg(dst, src);
        self.mark(&done);
    }

    /// `dst = left * right` by repeated addition of the magnitudes, with the
    /// sign applied at the end.
    fn multiply(&mut self, dst: &str, left: &str, right: &str) {
        let zero = self.const_cell(0);
        let left_neg = self.fresh_cell();
        let right_neg = self.fresh_cell();
        self.cmp_lt(&left_neg, left, &zero);
        self.cmp_lt(&right_neg, right, &zero);

        let abs_left = self.fresh_cell();
        let abs_right = self.fresh_cell();
        self.abs_of(&abs_left, left);
        self.abs_of(&abs_right, right);

        let negative = self.fresh_cell();
        self.cmp_ne(&negative, &left_neg, &right_neg);

        self.clear(dst);
        let counter = self.fresh_cell();
        self.copy(&counter, &abs_right);
        let one = self.const_cell(1);

        let loop_label = self.new_label("mul");
        let done = self.new_label("mul_done");
        self.mark(&loop_label);
        self.branch_le(&counter, &done);
        self.add_into(dst, &abs_left);
        self.emit2(&one, &counter);
        self.jump(&loop_label);
        self.mark(&done);

        let positive = self.new_label("mul_positive");
        self.branch_le(&negative, &positive);
        self.neg_in_place(dst);
        self.mark(&positive);
    }

    /// Return either the quotient or the remainder of `left / right`.
    ///
    /// A zero divisor prints a diagnostic and halts the whole program.
    fn divide(&mut self, remainder: bool, left: &str, right: &str) -> String {
        let zero = self.const_cell(0);
        let is_zero = self.fresh_cell();
        self.cmp_eq(&is_zero, right, &zero);

        let normal = self.new_label("div_normal");
        self.branch_le(&is_zero, &normal);
        self.print_bytes(b"division by zero\n");
        self.halt();
        self.mark(&normal);

        let left_neg = self.fresh_cell();
        let right_neg = self.fresh_cell();
        self.cmp_lt(&left_neg, left, &zero);
        self.cmp_lt(&right_neg, right, &zero);

        let quotient_neg = self.fresh_cell();
        self.cmp_ne(&quotient_neg, &left_neg, &right_neg);

        let rem = self.fresh_cell();
        let abs_right = self.fresh_cell();
        self.abs_of(&rem, left);
        self.abs_of(&abs_right, right);

        let quotient = self.fresh_cell();
        self.clear(&quotient);

        let loop_label = self.new_label("div");
        let done = self.new_label("div_done");
        self.mark(&loop_label);
        let diff = self.fresh_cell();
        self.sub(&diff, &rem, &abs_right);
        self.branch_lt(&diff, &done);
        self.sub_into(&rem, &abs_right);
        self.add_const(&quotient, 1);
        self.jump(&loop_label);
        self.mark(&done);

        let quotient_positive = self.new_label("div_q");
        self.branch_le(&quotient_neg, &quotient_positive);
        self.neg_in_place(&quotient);
        self.mark(&quotient_positive);

        let remainder_positive = self.new_label("div_r");
        self.branch_le(&left_neg, &remainder_positive);
        self.neg_in_place(&rem);
        self.mark(&remainder_positive);

        if remainder {
            rem
        } else {
            quotient
        }
    }

    // ------------------------------------------------------------------
    // Output
    // ------------------------------------------------------------------

    fn print_byte(&mut self, byte: u8) {
        let cell = self.const_cell(i64::from(byte));
        self.emit2(&cell, "-1");
    }

    fn print_byte_cell(&mut self, cell: &str) {
        self.emit2(cell, "-1");
    }

    fn print_bytes(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.print_byte(*byte);
        }
    }

    fn print_bool(&mut self, cell: &str) {
        let yes = self.new_label("bool_true");
        let done = self.new_label("bool_done");
        self.branch_gt(cell, &yes);
        self.print_bytes(b"false");
        self.jump(&done);
        self.mark(&yes);
        self.print_bytes(b"true");
        self.mark(&done);
    }

    fn print_digit(&mut self, digit: &str) {
        let ascii = self.fresh_cell();
        let forty_eight = self.const_cell(48);
        self.add(&ascii, digit, &forty_eight);
        self.print_byte_cell(&ascii);
    }

    fn print_power(&mut self, value: &str, started: &str, power: i64) {
        let power_cell = self.const_cell(power);
        let digit = self.fresh_cell();
        self.clear(&digit);

        let loop_label = self.new_label("pi");
        let loop_done = self.new_label("pi_done");
        self.mark(&loop_label);
        let diff = self.fresh_cell();
        self.sub(&diff, value, &power_cell);
        self.add_const(&diff, 1);
        self.branch_le(&diff, &loop_done);
        self.sub_into(value, &power_cell);
        self.add_const(&digit, 1);
        self.jump(&loop_label);
        self.mark(&loop_done);

        let print = self.new_label("pi_print");
        let skip = self.new_label("pi_skip");
        self.branch_gt(&digit, &print);
        self.branch_le(started, &skip);
        self.mark(&print);
        self.print_digit(&digit);
        self.set_true(started);
        self.mark(&skip);
    }

    fn print_units(&mut self, value: &str, started: &str) {
        let power = self.const_cell(1);
        let digit = self.fresh_cell();
        self.clear(&digit);

        let loop_label = self.new_label("pi");
        let loop_done = self.new_label("pi_done");
        self.mark(&loop_label);
        let diff = self.fresh_cell();
        self.sub(&diff, value, &power);
        self.add_const(&diff, 1);
        self.branch_le(&diff, &loop_done);
        self.sub_into(value, &power);
        self.add_const(&digit, 1);
        self.jump(&loop_label);
        self.mark(&loop_done);

        self.print_digit(&digit);
        self.set_true(started);
    }

    fn print_int(&mut self, value: &str) {
        let x = self.fresh_cell();
        self.copy(&x, value);
        let negative = self.fresh_cell();
        self.neg(&negative, &x);

        let positive = self.new_label("pi_pos");
        let zero_case = self.new_label("pi_zero");
        let done = self.new_label("pi_end");

        self.branch_gt(&x, &positive);
        self.branch_le(&negative, &zero_case);

        self.print_byte(b'-');
        self.copy(&x, &negative);
        self.jump(&positive);

        self.mark(&zero_case);
        self.print_byte(b'0');
        self.jump(&done);

        self.mark(&positive);
        let started = self.fresh_cell();
        self.clear(&started);
        for power in [
            1_000_000_000_000_000_000,
            100_000_000_000_000_000,
            10_000_000_000_000_000,
            1_000_000_000_000_000,
            100_000_000_000_000,
            10_000_000_000_000,
            1_000_000_000_000,
            100_000_000_000,
            10_000_000_000,
            1_000_000_000,
            100_000_000,
            10_000_000,
            1_000_000,
            100_000,
            10_000,
            1_000,
            100,
            10,
        ] {
            self.print_power(&x, &started, power);
        }
        self.print_units(&x, &started);
        self.mark(&done);
    }

    fn render(&mut self, expr: &Expression) -> Result<(), String> {
        match self.expr(expr)? {
            Val::Str(bytes) => self.print_bytes(&bytes),
            Val::Cell(cell, Ty::Int) => self.print_int(&cell),
            Val::Cell(cell, Ty::Bool) => self.print_bool(&cell),
            Val::Void => return Err("cannot print a value that returns nothing".to_string()),
            Val::Array { len, .. } => {
                return Err(format!(
                    "cannot print a whole array ({len} elements); index an element instead"
                ))
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------------
    // Input
    // ------------------------------------------------------------------

    fn read_int(&mut self, dst: &str, prompt: Option<&[u8]>) {
        if let Some(prompt) = prompt {
            self.print_bytes(prompt);
        }

        let acc = self.fresh_cell();
        let negative = self.fresh_cell();
        self.clear(&acc);
        self.clear(&negative);

        let ch = self.fresh_cell();
        let ten = self.const_cell(10);
        let cr = self.const_cell(13);
        let minus = self.const_cell(45);
        let zero_char = self.const_cell(48);
        let nine_char = self.const_cell(57);

        let loop_label = self.new_label("get");
        let done = self.new_label("get_done");
        self.mark(&loop_label);

        // `-1` in the A field is the input device.
        self.emit2("-1", &ch);

        let negated = self.fresh_cell();
        self.neg(&negated, &ch);
        self.branch_gt(&negated, &done);

        let is_newline = self.fresh_cell();
        self.cmp_eq(&is_newline, &ch, &ten);
        self.branch_gt(&is_newline, &done);

        let is_cr = self.fresh_cell();
        self.cmp_eq(&is_cr, &ch, &cr);
        self.branch_gt(&is_cr, &done);

        let is_minus = self.fresh_cell();
        self.cmp_eq(&is_minus, &ch, &minus);
        let digit_test = self.new_label("get_digit");
        self.branch_le(&is_minus, &digit_test);
        self.set_true(&negative);
        self.jump(&loop_label);
        self.mark(&digit_test);

        let at_least_zero = self.fresh_cell();
        let at_most_nine = self.fresh_cell();
        self.cmp_ge(&at_least_zero, &ch, &zero_char);
        self.cmp_le(&at_most_nine, &ch, &nine_char);
        let is_digit = self.fresh_cell();
        self.and(&is_digit, &at_least_zero, &at_most_nine);
        self.branch_le(&is_digit, &loop_label);

        let digit = self.fresh_cell();
        self.sub(&digit, &ch, &zero_char);
        let scaled = self.fresh_cell();
        self.multiply(&scaled, &acc, &ten);
        let sum = self.fresh_cell();
        self.add(&sum, &scaled, &digit);
        self.copy(&acc, &sum);
        self.jump(&loop_label);

        self.mark(&done);
        let positive = self.new_label("get_positive");
        self.branch_le(&negative, &positive);
        self.neg_in_place(&acc);
        self.mark(&positive);
        self.copy(dst, &acc);
    }

    fn get_expression(&mut self, get: &GetExpr) -> Result<Val, String> {
        if get.source.is_some() {
            return Err(
                "the SUBLEQ backend only supports reading stdin; file redirects are not supported"
                    .to_string(),
            );
        }
        if !get.flags.is_empty() {
            return Err("the SUBLEQ backend does not support 'get' flags".to_string());
        }
        if get.with_clause.is_some() {
            return Err("the SUBLEQ backend does not support 'get ... with ...'".to_string());
        }
        let prompt = match &get.prompt {
            Some(prompt) => match self.expr(prompt)? {
                Val::Str(bytes) => Some(bytes),
                _ => return Err("the 'get' prompt must be a string literal".to_string()),
            },
            None => None,
        };
        let dst = self.fresh_cell();
        self.read_int(&dst, prompt.as_deref());
        Ok(Val::Cell(dst, Ty::Int))
    }

    // ------------------------------------------------------------------
    // Arrays
    // ------------------------------------------------------------------

    /// Lower `var a: [T; N] := [...]` or `var a Vec<T> := [...]` to a static
    /// block of words plus a cell holding the block's address.
    fn declare_array(
        &mut self,
        name: &str,
        size: Option<&Expression>,
        value: &Expression,
    ) -> Result<(), String> {
        let Expression::ArrayLiteral(elements) = value else {
            return Err(format!(
                "array '{name}' needs an array literal initializer in the SUBLEQ backend"
            ));
        };
        let declared_len = match size {
            Some(size) => {
                let len = literal_step(size)
                    .ok_or_else(|| "SUBLEQ array sizes must be integer literals".to_string())?;
                Some(
                    usize::try_from(len)
                        .map_err(|_| "SUBLEQ array sizes must be non-negative".to_string())?,
                )
            }
            None => None,
        };
        if let Some(declared_len) = declared_len {
            if declared_len != elements.len() {
                return Err(format!(
                    "array '{name}' is declared with {declared_len} elements but initialised with {}",
                    elements.len()
                ));
            }
        }

        let mut values = Vec::with_capacity(elements.len());
        for element in elements {
            let value = match element {
                Expression::BoolLiteral(value) => i64::from(*value),
                other => literal_step(other).ok_or_else(|| {
                    "SUBLEQ array literals only support integer or bool literals".to_string()
                })?,
            };
            values.push(value);
        }

        let block = self.new_label("arr");
        let base = self.new_label("arraddr");
        if values.is_empty() {
            self.data.push(format!("{block}: .zero 0"));
        } else {
            let rendered: Vec<String> = values.iter().map(i64::to_string).collect();
            self.data
                .push(format!("{block}: .word {}", rendered.join(", ")));
        }
        self.data.push(format!("{base}: .word {block}"));
        self.bind_array(name, base, values.len());
        Ok(())
    }

    /// Load `name[index]`, patching the `subleq` source operand with the
    /// computed element address (SUBLEQ has no indirect addressing).
    fn array_load(&mut self, object: &Expression, index: &Expression) -> Result<Val, String> {
        let (base, _len) = self.indexed_array(object)?;
        let index = self.expr(index)?.into_int("array index")?;
        let address = self.fresh_cell();
        self.add(&address, &base, &index);

        let dst = self.fresh_cell();
        self.clear(&dst);
        let operand = self.new_label("aload");
        let done = self.new_label("aload_done");
        // `operand` is the A field of the next instruction; writing the element
        // address there makes the load read mem[addr] without indirection.
        self.copy(&operand, &address);
        self.mark(&operand);
        self.emit3(&operand, &dst, &done);
        self.mark(&done);
        self.neg_in_place(&dst);
        Ok(Val::Cell(dst, Ty::Int))
    }

    /// Store `value` into `name[index]`; the element address is written into
    /// the `subleq` destination operand, so the store is self-modifying.
    fn array_store(
        &mut self,
        object: &Expression,
        index: &Expression,
        value: &Expression,
    ) -> Result<(), String> {
        let (base, _len) = self.indexed_array(object)?;
        let index = self.expr(index)?.into_int("array index")?;
        let (value, _) = self
            .expr(value)?
            .into_cell("value assigned to an array element")?;
        let address = self.fresh_cell();
        self.add(&address, &base, &index);

        let negated = self.fresh_cell();
        self.neg(&negated, &value);

        // A store must modify its `B` operand, and a label on a `subleq` line
        // marks its `A` word, so patched instructions are laid out as raw
        // words: every slot that needs the runtime element address gets its
        // own label, and `copy` fills it in before the instruction runs.
        // `subleq addr, addr` zeroes the element, then `subleq negated, addr`
        // adds the value (because `negated` holds `-value`).
        let clear_a = self.new_label("astore_clear");
        let clear_b = self.new_label("astore_clear_dest");
        let clear_done = self.new_label("astore_clear_done");
        let add_a = self.new_label("astore_add");
        let add_b = self.new_label("astore_add_dest");
        let done = self.new_label("astore_done");

        self.copy(&clear_a, &address);
        self.copy(&clear_b, &address);
        self.copy(&add_b, &address);

        self.mark(&clear_a);
        self.code.push_str(".word 0\n");
        self.code.push_str(&format!("{clear_b}: .word 0\n"));
        self.code.push_str(&format!(".word {clear_done}\n"));
        self.mark(&clear_done);
        self.jump(&add_a);

        self.mark(&add_a);
        self.code.push_str(&format!(".word {negated}\n"));
        self.code.push_str(&format!("{add_b}: .word 0\n"));
        self.code.push_str(&format!(".word {done}\n"));
        self.mark(&done);
        Ok(())
    }

    /// Resolve the array variable being indexed; element addresses are
    /// `base + index` words, and the index is not bounds-checked.
    fn indexed_array(&self, object: &Expression) -> Result<(String, usize), String> {
        let Expression::Identifier(name) = object else {
            return Err("the SUBLEQ backend only supports indexing array variables".to_string());
        };
        let binding = self.lookup(name)?;
        match binding.len {
            Some(len) => Ok((binding.cell, len)),
            None => Err(format!("'{name}' is not an array")),
        }
    }

    // ------------------------------------------------------------------
    // Expressions
    // ------------------------------------------------------------------

    fn expr(&mut self, expr: &Expression) -> Result<Val, String> {
        match expr {
            Expression::IntLiteral(text) => {
                let value = parse_int_literal_i64(text).ok_or_else(|| {
                    format!("integer literal '{text}' does not fit in a 64-bit cell")
                })?;
                Ok(Val::Cell(self.const_cell(value), Ty::Int))
            }
            Expression::BoolLiteral(value) => {
                Ok(Val::Cell(self.const_cell(i64::from(*value)), Ty::Bool))
            }
            Expression::StringLiteral(text) => Ok(Val::Str(text.clone().into_bytes())),
            Expression::UnicodeStringLiteral(text) => Ok(Val::Str(text.clone().into_bytes())),
            Expression::Identifier(name) => {
                let binding = self.lookup(name)?;
                if let Some(len) = binding.len {
                    Ok(Val::Array { len })
                } else {
                    Ok(Val::Cell(binding.cell, binding.ty))
                }
            }
            Expression::Index { object, index } => self.array_load(object, index),
            Expression::Parenthesized(inner) => self.expr(inner),
            Expression::BinaryOp { op, left, right } => self.binary(op.clone(), left, right),
            Expression::UnaryOp { op, expr } => self.unary(op.clone(), expr),
            Expression::Call { func, args } => self.call(func, args),
            Expression::GetExpression(get) => self.get_expression(get),
            other => Err(unsupported_expression(other)),
        }
    }

    fn binary(
        &mut self,
        op: BinaryOp,
        left: &Expression,
        right: &Expression,
    ) -> Result<Val, String> {
        match op {
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod => {
                let left = self.expr(left)?.into_int("left operand")?;
                let right = self.expr(right)?.into_int("right operand")?;
                let cell = match op {
                    BinaryOp::Add => {
                        let dst = self.fresh_cell();
                        self.add(&dst, &left, &right);
                        dst
                    }
                    BinaryOp::Sub => {
                        let dst = self.fresh_cell();
                        self.sub(&dst, &left, &right);
                        dst
                    }
                    BinaryOp::Mul => {
                        let dst = self.fresh_cell();
                        self.multiply(&dst, &left, &right);
                        dst
                    }
                    BinaryOp::Div => self.divide(false, &left, &right),
                    BinaryOp::Mod => self.divide(true, &left, &right),
                    _ => unreachable!(),
                };
                Ok(Val::Cell(cell, Ty::Int))
            }
            BinaryOp::Eq
            | BinaryOp::NotEq
            | BinaryOp::Lt
            | BinaryOp::Gt
            | BinaryOp::LtEq
            | BinaryOp::GtEq => {
                let left = self.expr(left)?.into_cell("left operand")?.0;
                let right = self.expr(right)?.into_cell("right operand")?.0;
                let dst = self.fresh_cell();
                match op {
                    BinaryOp::Eq => self.cmp_eq(&dst, &left, &right),
                    BinaryOp::NotEq => self.cmp_ne(&dst, &left, &right),
                    BinaryOp::Lt => self.cmp_lt(&dst, &left, &right),
                    BinaryOp::Gt => self.cmp_gt(&dst, &left, &right),
                    BinaryOp::LtEq => self.cmp_le(&dst, &left, &right),
                    BinaryOp::GtEq => self.cmp_ge(&dst, &left, &right),
                    _ => unreachable!(),
                }
                Ok(Val::Cell(dst, Ty::Bool))
            }
            BinaryOp::And | BinaryOp::Or => {
                let left = self.expr(left)?.into_cell("left operand")?.0;
                let right = self.expr(right)?.into_cell("right operand")?.0;
                let left = {
                    let normalized = self.fresh_cell();
                    self.truthy(&normalized, &left);
                    normalized
                };
                let right = {
                    let normalized = self.fresh_cell();
                    self.truthy(&normalized, &right);
                    normalized
                };
                let dst = self.fresh_cell();
                if op == BinaryOp::And {
                    self.and(&dst, &left, &right);
                } else {
                    self.or(&dst, &left, &right);
                }
                Ok(Val::Cell(dst, Ty::Bool))
            }
            BinaryOp::Power
            | BinaryOp::BitAnd
            | BinaryOp::BitOr
            | BinaryOp::BitXor
            | BinaryOp::Shl
            | BinaryOp::Shr => Err(format!(
                "the SUBLEQ backend does not support the '{op:?}' operator"
            )),
        }
    }

    fn unary(&mut self, op: UnaryOp, expr: &Expression) -> Result<Val, String> {
        match op {
            UnaryOp::Neg => {
                let value = self.expr(expr)?.into_int("operand of '-'")?;
                let dst = self.fresh_cell();
                self.neg(&dst, &value);
                Ok(Val::Cell(dst, Ty::Int))
            }
            UnaryOp::Not => {
                let value = self.expr(expr)?.into_cell("operand of 'not'")?.0;
                let normalized = self.fresh_cell();
                self.truthy(&normalized, &value);
                let dst = self.fresh_cell();
                self.not(&dst, &normalized);
                Ok(Val::Cell(dst, Ty::Bool))
            }
            UnaryOp::BitNot | UnaryOp::Deref => Err(format!(
                "the SUBLEQ backend does not support the '{op:?}' operator"
            )),
        }
    }

    fn call(&mut self, func: &Expression, args: &[Expression]) -> Result<Val, String> {
        let Expression::Identifier(name) = func else {
            return Err(
                "the SUBLEQ backend only supports calls to named Poly functions".to_string(),
            );
        };
        let declaration = self
            .functions
            .get(name)
            .cloned()
            .ok_or_else(|| format!("unknown function '{name}'"))?;

        if self.active.iter().any(|active| active == name) {
            return Err(format!(
                "recursive function '{name}' is not supported by the SUBLEQ backend"
            ));
        }
        if declaration.is_async {
            return Err(format!(
                "async function '{name}' is not supported by the SUBLEQ backend"
            ));
        }
        if !declaration.generics.is_empty() {
            return Err(format!(
                "generic function '{name}' is not supported by the SUBLEQ backend"
            ));
        }
        if args.len() != declaration.params.len() {
            return Err(format!(
                "function '{name}' expects {} argument(s), but {} were supplied",
                declaration.params.len(),
                args.len()
            ));
        }

        let mut parameter_types = Vec::new();
        for parameter in &declaration.params {
            parameter_types.push(scalar_ty(&parameter.ty)?);
            if parameter.default.is_some() {
                return Err(format!(
                    "default parameter values are not supported by the SUBLEQ backend (function '{name}')"
                ));
            }
        }

        let return_ty = declaration
            .return_type
            .as_ref()
            .map(scalar_ty)
            .transpose()?;

        let mut argument_cells = Vec::new();
        for (index, argument) in args.iter().enumerate() {
            let value = self.expr(argument)?;
            let (cell, _) =
                value.into_cell(&format!("argument {} of function '{name}'", index + 1))?;
            argument_cells.push(cell);
        }

        let return_cell = return_ty.map(|ty| {
            let cell = self.fresh_cell();
            self.clear(&cell);
            (cell, ty)
        });

        let end_label = self.new_label("return");
        let saved_loops = std::mem::take(&mut self.loops);
        let saved_return = self.ret.take();

        self.ret = Some(ReturnContext {
            cell: return_cell.as_ref().map(|(cell, _)| cell.clone()),
            end_label: end_label.clone(),
            ty: return_ty,
        });

        self.push_scope();
        for ((parameter, ty), argument) in declaration
            .params
            .iter()
            .zip(parameter_types)
            .zip(argument_cells)
        {
            let cell = self.fresh_cell();
            self.copy(&cell, &argument);
            self.bind(&parameter.name, cell, ty);
        }

        self.active.push(name.clone());
        if let Some(body) = &declaration.body {
            for spanned in body {
                self.statement(&spanned.node)?;
            }
        }
        self.active.pop();

        self.mark(&end_label);
        self.pop_scope();
        self.ret = saved_return;
        self.loops = saved_loops;

        match return_cell {
            Some((cell, ty)) => Ok(Val::Cell(cell, ty)),
            None => Ok(Val::Void),
        }
    }

    // ------------------------------------------------------------------
    // Statements
    // ------------------------------------------------------------------

    fn statement(&mut self, statement: &Statement) -> Result<(), String> {
        match statement {
            Statement::VarDeclaration { name, ty, value } => {
                // Arrays are static word blocks. The parser requires an
                // initializer for a declared `[T; N]` array, and the type
                // checker accepts an array-literal initializer only on a
                // `Vec<T>` annotation, so both shapes lower the same way.
                match (ty, value) {
                    (Some(TypeAnnotation::Array(_, size)), Some(value)) => {
                        return self.declare_array(name, Some(size.as_ref()), value);
                    }
                    (_, Some(value @ Expression::ArrayLiteral(_))) => {
                        return self.declare_array(name, None, value);
                    }
                    _ => {}
                }
                let declared = ty.as_ref().map(scalar_ty).transpose()?;
                let cell = self.fresh_cell();
                match value {
                    Some(value) => {
                        let (source, inferred) = self
                            .expr(value)?
                            .into_cell(&format!("initializer of '{name}'"))?;
                        self.copy(&cell, &source);
                        self.bind(name, cell, declared.unwrap_or(inferred));
                    }
                    None => {
                        let ty = declared.ok_or_else(|| {
                            format!("variable '{name}' needs a type annotation or an initializer")
                        })?;
                        self.clear(&cell);
                        self.bind(name, cell, ty);
                    }
                }
                Ok(())
            }
            Statement::LetDeclaration { name, ty, value } => {
                let declared = ty.as_ref().map(scalar_ty).transpose()?;
                let (source, inferred) = self
                    .expr(value)?
                    .into_cell(&format!("initializer of '{name}'"))?;
                let cell = self.fresh_cell();
                self.copy(&cell, &source);
                self.bind(name, cell, declared.unwrap_or(inferred));
                Ok(())
            }
            Statement::ConstDeclaration { name, value } => {
                let (source, ty) = self
                    .expr(value)?
                    .into_cell(&format!("value of constant '{name}'"))?;
                let cell = self.fresh_cell();
                self.copy(&cell, &source);
                self.bind(name, cell, ty);
                Ok(())
            }
            Statement::Assignment { target, value } => {
                if let Expression::Index { object, index } = target {
                    return self.array_store(object, index, value);
                }
                let Expression::Identifier(name) = target else {
                    return Err(
                        "the SUBLEQ backend only supports assigning to scalar variables or array elements"
                            .to_string(),
                    );
                };
                let binding = self.lookup(name)?;
                if binding.len.is_some() {
                    return Err(format!(
                        "cannot assign a whole array to '{name}'; assign '{name}[i]' instead"
                    ));
                }
                for context in self.loops.iter_mut().rev() {
                    if context.counter.as_deref() == Some(binding.cell.as_str()) {
                        context.mutated = true;
                        break;
                    }
                }
                if binding.ty == Ty::Int {
                    if let Expression::BinaryOp { op, left, right } = value {
                        if is_side_effect_free(right) && self.refers_to_cell(left, &binding.cell) {
                            match op {
                                BinaryOp::Add => {
                                    let right = self
                                        .expr(right)?
                                        .into_int(&format!("value assigned to '{name}'"))?;
                                    self.add_into(&binding.cell, &right);
                                    return Ok(());
                                }
                                BinaryOp::Sub => {
                                    let right = self
                                        .expr(right)?
                                        .into_int(&format!("value assigned to '{name}'"))?;
                                    self.sub_into(&binding.cell, &right);
                                    return Ok(());
                                }
                                _ => {}
                            }
                        }
                    }
                }
                let (source, _) = self
                    .expr(value)?
                    .into_cell(&format!("value assigned to '{name}'"))?;
                self.copy(&binding.cell, &source);
                Ok(())
            }
            Statement::PutStatement { expr, redirect } => {
                if redirect.is_some() {
                    return Err(
                        "the SUBLEQ backend does not support output redirection".to_string()
                    );
                }
                self.render(expr)?;
                self.print_byte(b'\n');
                Ok(())
            }
            Statement::ErrorStatement(expr) => {
                self.print_bytes(b"[ERROR] ");
                self.render(expr)?;
                self.print_byte(b'\n');
                Ok(())
            }
            Statement::WarnStatement(expr) => {
                self.print_bytes(b"[WARN] ");
                self.render(expr)?;
                self.print_byte(b'\n');
                Ok(())
            }
            Statement::InfoStatement(expr) => {
                self.print_bytes(b"[INFO] ");
                self.render(expr)?;
                self.print_byte(b'\n');
                Ok(())
            }
            Statement::Block(block) => self.block(block),
            Statement::ReturnStatement(value) => self.return_statement(value.as_ref()),
            Statement::BreakStatement => {
                let label = self
                    .loops
                    .last()
                    .ok_or_else(|| "'break' outside a loop is not supported".to_string())?
                    .break_label
                    .clone();
                self.jump(&label);
                Ok(())
            }
            Statement::ContinueStatement => {
                let label = self
                    .loops
                    .last()
                    .ok_or_else(|| "'continue' outside a loop is not supported".to_string())?
                    .continue_label
                    .clone();
                self.jump(&label);
                Ok(())
            }
            Statement::ExpressionStatement(expr) => self.expression_statement(expr),
            Statement::ForeignBlock { language, content } => {
                if language == "subleq" {
                    self.foreign.push(content.clone());
                }
                Ok(())
            }
            Statement::FunctionDeclaration(_) => {
                Err("the SUBLEQ backend only supports top-level function declarations".to_string())
            }
            Statement::UseDeclaration(_) | Statement::DependencyDeclaration(_) => Ok(()),
            Statement::ExternFunctionDeclaration(_) => Err(
                "the SUBLEQ backend does not support 'extern' function declarations".to_string(),
            ),
            Statement::StructDeclaration(_) => {
                Err("the SUBLEQ backend does not support structs".to_string())
            }
            Statement::EnumDeclaration(_) => {
                Err("the SUBLEQ backend does not support enums".to_string())
            }
            Statement::TraitDeclaration(_) => {
                Err("the SUBLEQ backend does not support traits".to_string())
            }
            Statement::ImplDeclaration(_) => {
                Err("the SUBLEQ backend does not support impl blocks".to_string())
            }
            Statement::ModuleDeclaration(_) => {
                Err("the SUBLEQ backend does not support modules".to_string())
            }
            Statement::TypeDeclaration(_) => {
                Err("the SUBLEQ backend does not support type aliases".to_string())
            }
        }
    }

    fn block(&mut self, block: &Block) -> Result<(), String> {
        self.push_scope();
        for spanned in block {
            self.statement(&spanned.node)?;
        }
        self.pop_scope();
        Ok(())
    }

    fn return_statement(&mut self, value: Option<&Expression>) -> Result<(), String> {
        let context = self
            .ret
            .clone()
            .ok_or_else(|| "'return' outside a function is not supported".to_string())?;
        if let Some(expression) = value {
            let cell = context.cell.ok_or_else(|| {
                "cannot return a value from a function with no return type".to_string()
            })?;
            let (source, source_ty) = self.expr(expression)?.into_cell("return value")?;
            if let Some(expected) = context.ty {
                if expected != source_ty {
                    return Err(format!(
                        "return value is a {}, but the function returns a {}",
                        source_ty.name(),
                        expected.name()
                    ));
                }
            }
            self.copy(&cell, &source);
        }
        self.jump(&context.end_label);
        Ok(())
    }

    fn expression_statement(&mut self, expr: &Expression) -> Result<(), String> {
        match expr {
            Expression::IfExpression {
                condition,
                then_block,
                else_block,
            } => self.if_statement(condition, then_block, else_block.as_ref()),
            Expression::WhileLoop { condition, body } => self.while_statement(condition, body),
            Expression::LoopRange {
                variable,
                ranges,
                body,
            } => self.loop_range_statement(variable, ranges, body),
            Expression::InfiniteLoop(body) => self.infinite_statement(body),
            other => {
                let _ = self.expr(other)?;
                Ok(())
            }
        }
    }

    fn if_statement(
        &mut self,
        condition: &Expression,
        then_block: &Block,
        else_block: Option<&Block>,
    ) -> Result<(), String> {
        let condition = self.expr(condition)?.into_cell("if condition")?.0;
        let else_label = self.new_label("else");
        let end_label = self.new_label("if_end");
        self.branch_le(&condition, &else_label);
        self.block(then_block)?;
        self.jump(&end_label);
        self.mark(&else_label);
        if let Some(else_block) = else_block {
            self.block(else_block)?;
        }
        self.mark(&end_label);
        Ok(())
    }

    fn while_statement(&mut self, condition: &Expression, body: &Block) -> Result<(), String> {
        let start = self.new_label("while");
        let end = self.new_label("while_end");
        self.mark(&start);
        let condition = self.expr(condition)?.into_cell("while condition")?.0;
        self.branch_le(&condition, &end);
        self.loops.push(LoopContext {
            break_label: end.clone(),
            continue_label: start.clone(),
            counter: None,
            mutated: false,
        });
        self.block(body)?;
        self.loops.pop();
        self.jump(&start);
        self.mark(&end);
        Ok(())
    }

    fn infinite_statement(&mut self, body: &Block) -> Result<(), String> {
        let start = self.new_label("loop");
        let end = self.new_label("loop_end");
        self.mark(&start);
        self.loops.push(LoopContext {
            break_label: end.clone(),
            continue_label: start.clone(),
            counter: None,
            mutated: false,
        });
        self.block(body)?;
        self.loops.pop();
        self.jump(&start);
        self.mark(&end);
        Ok(())
    }

    /// True when `expr` names `cell` directly (parentheses are transparent).
    fn refers_to_cell(&self, expr: &Expression, cell: &str) -> bool {
        match expr {
            Expression::Parenthesized(inner) => self.refers_to_cell(inner, cell),
            Expression::Identifier(name) => self
                .lookup(name)
                .map(|binding| binding.len.is_none() && binding.cell == cell)
                .unwrap_or(false),
            _ => false,
        }
    }

    fn loop_range_statement(
        &mut self,
        variable: &str,
        ranges: &[LoopRangePart],
        body: &Block,
    ) -> Result<(), String> {
        if ranges.len() != 1 {
            return Err(
                "the SUBLEQ backend supports exactly one range part per 'loop'".to_string(),
            );
        }
        let LoopRangePart::Range {
            start,
            end,
            inclusive,
            step,
        } = &ranges[0]
        else {
            return Err(
                "the SUBLEQ backend does not support iterating over collections; use a numeric range"
                    .to_string(),
            );
        };
        let start_cell = self.expr(start)?.into_int("range start")?;
        let end_cell = self.expr(end)?.into_int("range end")?;
        let step_value = match step {
            Some(step) => literal_step(step).ok_or_else(|| {
                "the SUBLEQ backend requires a literal step in a loop range".to_string()
            })?,
            None => 1,
        };
        if step_value == 0 {
            return Err("the step of a numeric loop must not be zero".to_string());
        }

        // Snapshot before emitting the loop header so a body that assigns to
        // the loop variable can fall back to recomputing the bound each pass.
        let snapshot = (
            self.code.clone(),
            self.data.clone(),
            self.next_cell,
            self.next_label,
            self.next_const,
            self.consts.clone(),
        );

        let counter = self.fresh_cell();
        self.copy(&counter, &start_cell);

        // `remaining` counts distance to the loop exit in the direction of
        // travel. A positive value means another iteration is due, so the
        // loop head needs one branch instead of a compare plus two branches.
        let remaining = self.fresh_cell();
        if step_value > 0 {
            self.sub(&remaining, &end_cell, &start_cell);
        } else {
            self.sub(&remaining, &start_cell, &end_cell);
        }
        if *inclusive {
            self.add_const(&remaining, 1);
        }

        self.push_scope();
        self.bind(variable, counter.clone(), Ty::Int);

        let start_label = self.new_label("range");
        let continue_label = self.new_label("range_next");
        let end_label = self.new_label("range_end");
        self.mark(&start_label);
        self.branch_le(&remaining, &end_label);

        self.loops.push(LoopContext {
            break_label: end_label.clone(),
            continue_label: continue_label.clone(),
            counter: Some(counter.clone()),
            mutated: false,
        });
        let body_result = self.block(body);
        let context = self.loops.pop();
        self.pop_scope();
        body_result?;
        let mutated = context.map(|context| context.mutated).unwrap_or(false);
        if mutated {
            self.code = snapshot.0;
            self.data = snapshot.1;
            self.next_cell = snapshot.2;
            self.next_label = snapshot.3;
            self.next_const = snapshot.4;
            self.consts = snapshot.5;
            return self.loop_range_statement_fallback(
                variable,
                &start_cell,
                &end_cell,
                step_value,
                *inclusive,
                body,
            );
        }

        self.mark(&continue_label);
        self.add_const(&counter, step_value);
        let remaining_step = if step_value > 0 {
            step_value.wrapping_neg()
        } else {
            step_value
        };
        self.add_const(&remaining, remaining_step);
        self.jump(&start_label);
        self.mark(&end_label);
        Ok(())
    }

    /// Range loop that re-evaluates the bound each pass. Used when the body
    /// assigns to the loop variable, so mutating it still steers the loop.
    fn loop_range_statement_fallback(
        &mut self,
        variable: &str,
        start_cell: &str,
        end_cell: &str,
        step_value: i64,
        inclusive: bool,
        body: &Block,
    ) -> Result<(), String> {
        let counter = self.fresh_cell();
        self.copy(&counter, start_cell);
        let limit = self.fresh_cell();
        self.copy(&limit, end_cell);

        self.push_scope();
        self.bind(variable, counter.clone(), Ty::Int);

        let start_label = self.new_label("range");
        let continue_label = self.new_label("range_next");
        let end_label = self.new_label("range_end");
        self.mark(&start_label);

        let diff = self.fresh_cell();
        self.sub(&diff, &counter, &limit);
        if step_value > 0 {
            if inclusive {
                self.branch_gt(&diff, &end_label);
            } else {
                self.branch_ge(&diff, &end_label);
            }
        } else if inclusive {
            self.branch_lt(&diff, &end_label);
        } else {
            self.branch_le(&diff, &end_label);
        }

        self.loops.push(LoopContext {
            break_label: end_label.clone(),
            continue_label: continue_label.clone(),
            counter: Some(counter.clone()),
            mutated: false,
        });
        self.block(body)?;
        self.loops.pop();

        self.mark(&continue_label);
        self.add_const(&counter, step_value);
        self.jump(&start_label);
        self.mark(&end_label);
        self.pop_scope();
        Ok(())
    }

    // ------------------------------------------------------------------
    // Scopes
    // ------------------------------------------------------------------

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn bind(&mut self, name: &str, cell: String, ty: Ty) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(
                name.to_string(),
                Binding {
                    cell,
                    ty,
                    len: None,
                },
            );
        }
    }

    fn bind_array(&mut self, name: &str, base: String, len: usize) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(
                name.to_string(),
                Binding {
                    cell: base,
                    ty: Ty::Int,
                    len: Some(len),
                },
            );
        }
    }

    fn lookup(&self, name: &str) -> Result<Binding, String> {
        for scope in self.scopes.iter().rev() {
            if let Some(binding) = scope.get(name) {
                return Ok(binding.clone());
            }
        }
        Err(format!("unknown variable '{name}'"))
    }
}

fn is_entry_main(function: &FunctionDecl) -> bool {
    function.name == "main"
        && function.params.is_empty()
        && function.return_type.is_none()
        && !function.is_async
        && function.generics.is_empty()
}

/// True when evaluating `expr` cannot call a function or change a variable.
/// Array reads are allowed; the operand rewrite they do does not touch scalar
/// variables, and reads itself has no side effect.
fn is_side_effect_free(expr: &Expression) -> bool {
    match expr {
        Expression::IntLiteral(_) | Expression::BoolLiteral(_) | Expression::Identifier(_) => true,
        Expression::Parenthesized(inner) => is_side_effect_free(inner),
        Expression::UnaryOp { expr, .. } => is_side_effect_free(expr),
        Expression::BinaryOp { left, right, .. } => {
            is_side_effect_free(left) && is_side_effect_free(right)
        }
        Expression::Index { object, index } => {
            is_side_effect_free(object) && is_side_effect_free(index)
        }
        _ => false,
    }
}

fn literal_step(expr: &Expression) -> Option<i64> {
    match expr {
        Expression::IntLiteral(text) => parse_int_literal_i64(text),
        Expression::UnaryOp {
            op: UnaryOp::Neg,
            expr,
        } => match expr.as_ref() {
            Expression::IntLiteral(text) => {
                parse_int_literal_i64(text).map(|value| value.wrapping_neg())
            }
            _ => None,
        },
        Expression::Parenthesized(inner) => literal_step(inner),
        _ => None,
    }
}

fn scalar_ty(ty: &TypeAnnotation) -> Result<Ty, String> {
    let TypeAnnotation::Named(name) = ty else {
        return Err("the SUBLEQ backend only supports scalar int and bool types".to_string());
    };
    match name.as_str() {
        "bool" => Ok(Ty::Bool),
        "int" | "uint" | "byte" | "sbyte" | "short" | "ushort" | "long" | "ulong" | "i8"
        | "i16" | "i32" | "i64" | "i128" | "u8" | "u16" | "u32" | "u64" | "u128" | "isize"
        | "usize" => Ok(Ty::Int),
        "f32" | "f64" | "float" | "double" => Err(format!(
            "the SUBLEQ backend does not support the floating-point type '{name}'"
        )),
        "string" | "ustring" | "str" | "String" => Err(format!(
            "the SUBLEQ backend does not support string variables (type '{name}')"
        )),
        other => Err(format!(
            "the SUBLEQ backend does not support the type '{other}'"
        )),
    }
}

fn unsupported_expression(expr: &Expression) -> String {
    let what = match expr {
        Expression::FloatLiteral(_) => "floating-point literals",
        Expression::UnicodeCharLiteral(_) => "unicode character literals",
        Expression::ByteLiteral(_) => "byte literals",
        Expression::MethodCall { .. } => "method calls",
        Expression::Index { .. } => "indexing",
        Expression::FieldAccess { .. } => "field access",
        Expression::TupleIndex { .. } => "tuple indexing",
        Expression::IfExpression { .. } => "if expressions used as values",
        Expression::WhileLoop { .. } => "while loops used as values",
        Expression::MatchExpression { .. } => "match expressions",
        Expression::Closure { .. } => "closures",
        Expression::ArrayLiteral(_) => "array literals",
        Expression::TupleLiteral(_) => "tuple literals",
        Expression::StructLiteral { .. } => "struct literals",
        Expression::EnumVariant { .. } => "enum variants",
        Expression::LoopRange { .. } => "loop expressions used as values",
        Expression::ForLoop { .. } => "for loops",
        Expression::InfiniteLoop(_) => "infinite loops used as values",
        Expression::AsExpression { .. } => "type casts",
        Expression::TryExpression(_) => "the try operator",
        Expression::UnsafeBlock(_) => "unsafe blocks",
        Expression::Range { .. } => "range values",
        _ => "this expression",
    };
    format!("the SUBLEQ backend does not support {what}")
}
