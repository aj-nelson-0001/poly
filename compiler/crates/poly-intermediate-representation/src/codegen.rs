//! intermediate representation → Rust code generation.
//!
//! This generator lowers the intermediate representation to idiomatic Rust.  It intentionally mirrors
//! the direct AST generator's behavior for the core language while keeping the
//! walk driven by the flat intermediate representation (which the optimizer may have rewritten).
//!
//! The generator tracks a fair amount of context as it walks: Rust requires
//! `mut` on reassigned parameters, `String`/vector types affect how values are
//! formatted, and enum variants must be qualified. The `IntermediateRepresentationCodeGen`
//! struct below keeps that context in its fields.

/// Collect the parameter names a function body assigns to (directly or in a
/// nested statement), so the Rust signature can mark them `mut`.
///
/// Rust rejects assigning to a parameter that is not declared `mut`, so this
/// scan must catch assignments anywhere in the body, including inside `if`,
/// `match`, loop, and block bodies.
fn assigned_param_names(function: &Function) -> HashSet<String> {
    // Only assignments to *parameters* matter; locals are declared `mut`
    // independently.

    let param_names: HashSet<String> = function.params.iter().map(|p| p.name.clone()).collect();
    let mut assigned = HashSet::new();
    /// Walk a statement list looking for assignments to parameters.
    fn walk(stmts: &[Statement], params: &HashSet<String>, assigned: &mut HashSet<String>) {
        for stmt in stmts {
            match stmt {
                Statement::Assignment { target, .. } | Statement::Mutation { target, .. } => {
                    if let Expr::Identifier(name) = target {
                        if params.contains(name) {
                            assigned.insert(name.clone());
                        }
                    }
                }
                Statement::If {
                    then_block,
                    else_block,
                    ..
                } => {
                    walk(then_block, params, assigned);
                    if let Some(else_block) = else_block {
                        walk(else_block, params, assigned);
                    }
                }
                Statement::Expression(expr) => walk_expr(expr, params, assigned),
                Statement::Match { arms, .. } => {
                    for arm in arms {
                        if let MatchArmBody::Block(block) = &arm.body {
                            walk(block, params, assigned);
                        }
                    }
                }
                Statement::Block(block) => {
                    walk(block, params, assigned);
                }
                Statement::NestedFunction(inner) => {
                    // A nested fn cannot rebind the outer fn's parameters.
                    let _ = inner;
                }
                _ => {}
            }
        }
    }
    // Loop and match shapes only occur in expression position; their bodies
    // are statement lists, so assignments inside them must be found too.
    fn walk_expr(expr: &Expr, params: &HashSet<String>, assigned: &mut HashSet<String>) {
        match expr {
            Expr::If {
                then_block,
                else_block,
                ..
            } => {
                walk(then_block, params, assigned);
                if let Some(else_block) = else_block {
                    walk(else_block, params, assigned);
                }
            }
            Expr::LoopRange { body, .. } => {
                // Range bounds and steps are expressions, not statements, so
                // only the body can contain assignments.
                walk(body, params, assigned);
            }
            Expr::ForLoop { body, .. } => walk(body, params, assigned),
            Expr::InfiniteLoop(body) => walk(body, params, assigned),
            Expr::WhileLoop { body, .. } => walk(body, params, assigned),
            Expr::UnsafeBlock(body) => walk(body, params, assigned),
            Expr::Match { arms, .. } => {
                for arm in arms {
                    if let MatchArmBody::Block(block) = &arm.body {
                        walk(block, params, assigned);
                    }
                }
            }
            _ => {}
        }
    }
    walk(&function.body, &param_names, &mut assigned);
    assigned
}

use std::cell::Cell;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use poly_parser::{int_literal_text, parse_int_literal_i64};

use crate::intermediate_representation::*;

/// Remove redundant parentheses so contract clauses match structurally.
fn strip_parens(mut expr: &Expr) -> &Expr {
    while let Expr::Parenthesized(inner) = expr {
        expr = inner;
    }
    expr
}

/// Read an integer literal, accepting both `Literal::Int("-1")` and a
/// negated positive literal produced by the parser.
fn literal_int(expr: &Expr) -> Option<i64> {
    match strip_parens(expr) {
        Expr::Literal(Literal::Int(text)) => text.parse::<i64>().ok(),
        Expr::UnaryOp {
            op: UnaryOp::Neg,
            expr,
        } => literal_int(expr).and_then(|value| value.checked_neg()),
        _ => None,
    }
}

/// Structural equality for the expression shapes that appear in simple
/// contract clauses (identifiers, integer/bool literals, operators, field and
/// method access, and indexing).
fn exprs_structurally_equal(left: &Expr, right: &Expr) -> bool {
    match (strip_parens(left), strip_parens(right)) {
        (Expr::Identifier(a), Expr::Identifier(b)) => a == b,
        (Expr::Literal(Literal::Int(a)), Expr::Literal(Literal::Int(b))) => a == b,
        (Expr::Literal(Literal::Bool(a)), Expr::Literal(Literal::Bool(b))) => a == b,
        (
            Expr::BinaryOp {
                op: left_op,
                left: left_left,
                right: left_right,
            },
            Expr::BinaryOp {
                op: right_op,
                left: right_left,
                right: right_right,
            },
        ) => {
            left_op == right_op
                && exprs_structurally_equal(left_left, right_left)
                && exprs_structurally_equal(left_right, right_right)
        }
        (
            Expr::UnaryOp {
                op: left_op,
                expr: left_expr,
            },
            Expr::UnaryOp {
                op: right_op,
                expr: right_expr,
            },
        ) => {
            std::mem::discriminant(left_op) == std::mem::discriminant(right_op)
                && exprs_structurally_equal(left_expr, right_expr)
        }
        (
            Expr::FieldAccess {
                object: left_object,
                field: left_field,
            },
            Expr::FieldAccess {
                object: right_object,
                field: right_field,
            },
        ) => left_field == right_field && exprs_structurally_equal(left_object, right_object),
        (
            Expr::MethodCall {
                object: left_object,
                method: left_method,
                args: left_args,
            },
            Expr::MethodCall {
                object: right_object,
                method: right_method,
                args: right_args,
            },
        ) => {
            left_method == right_method
                && left_args.len() == right_args.len()
                && exprs_structurally_equal(left_object, right_object)
                && left_args
                    .iter()
                    .zip(right_args.iter())
                    .all(|(a, b)| exprs_structurally_equal(a, b))
        }
        (
            Expr::Index {
                object: left_object,
                index: left_index,
            },
            Expr::Index {
                object: right_object,
                index: right_index,
            },
        ) => {
            exprs_structurally_equal(left_object, right_object)
                && exprs_structurally_equal(left_index, right_index)
        }
        _ => false,
    }
}

/// True when evaluating `expr` has no side effects, so it can be evaluated
/// once instead of twice (or reordered) without changing behavior.
fn expr_is_side_effect_free(expr: &Expr) -> bool {
    match expr {
        Expr::Literal(_) | Expr::Identifier(_) => true,
        Expr::Parenthesized(inner)
        | Expr::UnaryOp { expr: inner, .. }
        | Expr::As { expr: inner, .. }
        | Expr::Try(inner) => expr_is_side_effect_free(inner),
        Expr::BinaryOp { left, right, .. } => {
            expr_is_side_effect_free(left) && expr_is_side_effect_free(right)
        }
        Expr::FieldAccess { object, .. } | Expr::TupleIndex { object, .. } => {
            expr_is_side_effect_free(object)
        }
        Expr::Index { object, index } => {
            expr_is_side_effect_free(object) && expr_is_side_effect_free(index)
        }
        _ => false,
    }
}

/// Flatten an `and` chain into its individual conjuncts.
fn collect_conjuncts(expr: &Expr, out: &mut Vec<Expr>) {
    match strip_parens(expr) {
        Expr::BinaryOp {
            op: BinaryOp::And,
            left,
            right,
        } => {
            collect_conjuncts(left, out);
            collect_conjuncts(right, out);
        }
        other => out.push(other.clone()),
    }
}

/// Match `<object>.len()` and return the receiver expression.
fn len_call_object(expr: &Expr) -> Option<&Expr> {
    match strip_parens(expr) {
        Expr::MethodCall {
            object,
            method,
            args,
        } if method == "len" && args.is_empty() => Some(object),
        _ => None,
    }
}

/// Match `object.len() - 1`.
fn is_len_minus_one(expr: &Expr, object: &Expr) -> bool {
    match strip_parens(expr) {
        Expr::BinaryOp {
            op: BinaryOp::Sub,
            left,
            right,
        } => {
            literal_int(right) == Some(1)
                && len_call_object(left)
                    .is_some_and(|receiver| exprs_structurally_equal(receiver, object))
        }
        _ => false,
    }
}

/// True when a conjunct proves `<index> >= 0`.
fn proves_non_negative(conjunct: &Expr, index: &Expr) -> bool {
    match strip_parens(conjunct) {
        Expr::BinaryOp {
            op: BinaryOp::GtEq,
            left,
            right,
        } => {
            (literal_int(right) == Some(0) && exprs_structurally_equal(left, index))
                || (literal_int(left) == Some(0) && exprs_structurally_equal(right, index))
        }
        Expr::BinaryOp {
            op: BinaryOp::Gt,
            left,
            right,
        } => {
            (literal_int(right) == Some(-1) && exprs_structurally_equal(left, index))
                || (literal_int(left) == Some(-1) && exprs_structurally_equal(right, index))
        }
        _ => false,
    }
}

/// True when a conjunct proves `<index> < <object>.len()`.
fn proves_upper_bound(conjunct: &Expr, object: &Expr, index: &Expr) -> bool {
    match strip_parens(conjunct) {
        Expr::BinaryOp {
            op: BinaryOp::Lt,
            left,
            right,
        } => {
            (exprs_structurally_equal(left, index)
                && len_call_object(right)
                    .is_some_and(|receiver| exprs_structurally_equal(receiver, object)))
                || (len_call_object(left)
                    .is_some_and(|receiver| exprs_structurally_equal(receiver, object))
                    && exprs_structurally_equal(right, index))
        }
        Expr::BinaryOp {
            op: BinaryOp::LtEq,
            left,
            right,
        } => exprs_structurally_equal(left, index) && is_len_minus_one(right, object),
        Expr::BinaryOp {
            op: BinaryOp::GtEq,
            left,
            right,
        } => is_len_minus_one(left, object) && exprs_structurally_equal(right, index),
        _ => false,
    }
}

/// Extract the receiver object from a `<object>.len() - 1` expression.
fn len_minus_one_object(expr: &Expr) -> Option<&Expr> {
    match strip_parens(expr) {
        Expr::BinaryOp {
            op: BinaryOp::Sub,
            left,
            right,
        } if literal_int(right) == Some(1) => len_call_object(left),
        _ => None,
    }
}

/// True when a `requires` clause list proves `object[index]` is in bounds.
fn clauses_prove_index_in_bounds(clauses: &[Expr], object: &Expr, index: &Expr) -> bool {
    clauses.iter().any(|clause| {
        let mut conjuncts = Vec::new();
        collect_conjuncts(clause, &mut conjuncts);
        conjuncts
            .iter()
            .any(|conjunct| proves_non_negative(conjunct, index))
            && conjuncts
                .iter()
                .any(|conjunct| proves_upper_bound(conjunct, object, index))
    })
}

/// Root variable name of a simple lvalue-like expression.
fn root_identifier(expr: &Expr) -> Option<&str> {
    match strip_parens(expr) {
        Expr::Identifier(name) => Some(name),
        Expr::FieldAccess { object, .. } | Expr::TupleIndex { object, .. } => {
            root_identifier(object)
        }
        _ => None,
    }
}

/// True when assigning `target` reassigns the loop variable.
fn target_assigns_variable(target: &Expr, variable: &str) -> bool {
    match strip_parens(target) {
        Expr::Identifier(name) => name == variable,
        Expr::FieldAccess { object, .. } | Expr::TupleIndex { object, .. } => {
            target_assigns_variable(object, variable)
        }
        // Writing an element does not change the index variable.
        Expr::Index { .. } => false,
        _ => true,
    }
}

/// True when assigning or mutating `target` can change the indexed object or
/// its length (including assigning one of its parent fields).
fn target_invalidates_object(target: &Expr, object: &Expr) -> bool {
    if exprs_structurally_equal(target, object) {
        return true;
    }
    match strip_parens(object) {
        Expr::FieldAccess { object: inner, .. } | Expr::TupleIndex { object: inner, .. } => {
            target_invalidates_object(target, inner)
        }
        _ => false,
    }
}

/// True when a declaration or binding name hides the loop variable or the
/// object's root variable.
fn declared_name_invalidates(name: &str, variable: &str, object: &Expr) -> bool {
    name == variable || root_identifier(object).is_some_and(|root| name == root)
}

/// True when a method-call receiver can change the proven object's length.
fn receiver_invalidates_object(receiver: &Expr, object: &Expr) -> bool {
    if exprs_structurally_equal(receiver, object) {
        return true;
    }
    match (root_identifier(receiver), root_identifier(object)) {
        (Some(receiver_root), Some(object_root)) => {
            receiver_root == object_root && matches!(strip_parens(receiver), Expr::Identifier(_))
        }
        _ => false,
    }
}

/// True when an argument can pass the proven object to a callee that might
/// change its length.
fn argument_invalidates_object(argument: &Expr, object: &Expr) -> bool {
    if exprs_structurally_equal(argument, object) {
        return true;
    }
    match (root_identifier(argument), root_identifier(object)) {
        (Some(argument_root), Some(object_root)) => {
            argument_root == object_root && matches!(strip_parens(argument), Expr::Identifier(_))
        }
        _ => false,
    }
}

fn block_invalidates_loop_bounds(block: &[Statement], variable: &str, object: &Expr) -> bool {
    block
        .iter()
        .any(|statement| statement_invalidates_loop_bounds(statement, variable, object))
}

fn match_arms_invalidate_loop_bounds(arms: &[MatchArm], variable: &str, object: &Expr) -> bool {
    arms.iter().any(|arm| {
        arm.guard
            .as_ref()
            .is_some_and(|guard| expr_invalidates_loop_bounds(guard, variable, object))
            || match &arm.body {
                MatchArmBody::Expression(expr) => {
                    expr_invalidates_loop_bounds(expr, variable, object)
                }
                MatchArmBody::Block(block) => {
                    block_invalidates_loop_bounds(block, variable, object)
                }
            }
    })
}

/// True when generating `body` inside a loop can break the loop-range bound
/// facts (loop variable reassigned/shadowed, object reassigned, shadowed, or
/// mutated through a length-changing method/call).
fn statements_invalidate_loop_bounds(body: &[Statement], variable: &str, object: &Expr) -> bool {
    block_invalidates_loop_bounds(body, variable, object)
}

fn statement_invalidates_loop_bounds(statement: &Statement, variable: &str, object: &Expr) -> bool {
    match statement {
        Statement::VarDecl { name, value, .. } => {
            declared_name_invalidates(name, variable, object)
                || value
                    .as_ref()
                    .is_some_and(|value| expr_invalidates_loop_bounds(value, variable, object))
        }
        Statement::LetDecl { name, value, .. } => {
            declared_name_invalidates(name, variable, object)
                || expr_invalidates_loop_bounds(value, variable, object)
        }
        Statement::Assignment { target, value } => {
            target_assigns_variable(target, variable)
                || target_invalidates_object(target, object)
                || expr_invalidates_loop_bounds(value, variable, object)
        }
        Statement::Mutation { target, value, .. } => {
            target_assigns_variable(target, variable)
                || target_invalidates_object(target, object)
                || value
                    .as_ref()
                    .is_some_and(|value| expr_invalidates_loop_bounds(value, variable, object))
        }
        Statement::Return(Some(expr))
        | Statement::Put { expr, .. }
        | Statement::Error(expr)
        | Statement::Warn(expr)
        | Statement::Info(expr)
        | Statement::Expression(expr) => expr_invalidates_loop_bounds(expr, variable, object),
        Statement::Return(None) | Statement::Break | Statement::Continue => false,
        Statement::ForeignBlock { .. } => true,
        Statement::If {
            condition,
            then_block,
            else_block,
            ..
        } => {
            expr_invalidates_loop_bounds(condition, variable, object)
                || block_invalidates_loop_bounds(then_block, variable, object)
                || else_block
                    .as_ref()
                    .is_some_and(|block| block_invalidates_loop_bounds(block, variable, object))
        }
        Statement::Match { scrutinee, arms } => {
            expr_invalidates_loop_bounds(scrutinee, variable, object)
                || match_arms_invalidate_loop_bounds(arms, variable, object)
        }
        Statement::Block(body) => block_invalidates_loop_bounds(body, variable, object),
        Statement::NestedFunction(function) => {
            block_invalidates_loop_bounds(&function.body, variable, object)
        }
    }
}

fn get_invalidates_loop_bounds(get: &GetExpr, variable: &str, object: &Expr) -> bool {
    get.prompt
        .as_ref()
        .is_some_and(|expr| expr_invalidates_loop_bounds(expr, variable, object))
        || get
            .source
            .as_ref()
            .is_some_and(|expr| expr_invalidates_loop_bounds(expr, variable, object))
        || get.flags.iter().any(|flag| match flag {
            GetFlag::Timeout(expr)
            | GetFlag::Default(expr)
            | GetFlag::Mask(expr)
            | GetFlag::Until(expr)
            | GetFlag::Bytes(expr) => expr_invalidates_loop_bounds(expr, variable, object),
            GetFlag::As(_) => false,
        })
        || get.with_clause.as_ref().is_some_and(|clause| match clause {
            WithClause::Validate(expr)
            | WithClause::Complete(expr)
            | WithClause::Encoding(expr) => expr_invalidates_loop_bounds(expr, variable, object),
        })
}

fn expr_invalidates_loop_bounds(expr: &Expr, variable: &str, object: &Expr) -> bool {
    match expr {
        Expr::Literal(_) | Expr::Identifier(_) => false,
        Expr::BinaryOp { left, right, .. }
        | Expr::Range {
            start: left,
            end: right,
            ..
        } => {
            expr_invalidates_loop_bounds(left, variable, object)
                || expr_invalidates_loop_bounds(right, variable, object)
        }
        Expr::UnaryOp { expr, .. }
        | Expr::Parenthesized(expr)
        | Expr::Try(expr)
        | Expr::As { expr, .. } => expr_invalidates_loop_bounds(expr, variable, object),
        Expr::Call { func, args } => {
            args.iter()
                .any(|argument| argument_invalidates_object(argument, object))
                || expr_invalidates_loop_bounds(func, variable, object)
                || args
                    .iter()
                    .any(|argument| expr_invalidates_loop_bounds(argument, variable, object))
        }
        Expr::MethodCall {
            object: receiver,
            args,
            ..
        } => {
            receiver_invalidates_object(receiver, object)
                || expr_invalidates_loop_bounds(receiver, variable, object)
                || args
                    .iter()
                    .any(|argument| expr_invalidates_loop_bounds(argument, variable, object))
        }
        Expr::Index {
            object: inner,
            index,
        } => {
            expr_invalidates_loop_bounds(inner, variable, object)
                || expr_invalidates_loop_bounds(index, variable, object)
        }
        Expr::FieldAccess { object: inner, .. } | Expr::TupleIndex { object: inner, .. } => {
            expr_invalidates_loop_bounds(inner, variable, object)
        }
        Expr::If {
            condition,
            then_block,
            else_block,
        } => {
            expr_invalidates_loop_bounds(condition, variable, object)
                || block_invalidates_loop_bounds(then_block, variable, object)
                || else_block
                    .as_ref()
                    .is_some_and(|block| block_invalidates_loop_bounds(block, variable, object))
        }
        Expr::Match { scrutinee, arms } => {
            expr_invalidates_loop_bounds(scrutinee, variable, object)
                || match_arms_invalidate_loop_bounds(arms, variable, object)
        }
        Expr::Closure { params, body } => {
            params
                .iter()
                .any(|param| declared_name_invalidates(&param.name, variable, object))
                || expr_invalidates_loop_bounds(body, variable, object)
        }
        Expr::Array(items) | Expr::Tuple(items) => items
            .iter()
            .any(|item| expr_invalidates_loop_bounds(item, variable, object)),
        Expr::Struct { fields, .. } => fields
            .iter()
            .any(|(_, value)| expr_invalidates_loop_bounds(value, variable, object)),
        Expr::Enum { data, .. } => data.as_ref().is_some_and(|items| {
            items
                .iter()
                .any(|item| expr_invalidates_loop_bounds(item, variable, object))
        }),
        Expr::LoopRange {
            variable: inner_variable,
            ranges,
            body,
        } => {
            declared_name_invalidates(inner_variable, variable, object)
                || ranges.iter().any(|part| match part {
                    LoopRangePart::Range {
                        start, end, step, ..
                    } => {
                        expr_invalidates_loop_bounds(start, variable, object)
                            || expr_invalidates_loop_bounds(end, variable, object)
                            || step.as_ref().is_some_and(|step| {
                                expr_invalidates_loop_bounds(step, variable, object)
                            })
                    }
                    LoopRangePart::Value(value) => {
                        expr_invalidates_loop_bounds(value, variable, object)
                    }
                })
                || block_invalidates_loop_bounds(body, variable, object)
        }
        Expr::ForLoop {
            variable: inner_variable,
            iterable,
            body,
        } => {
            declared_name_invalidates(inner_variable, variable, object)
                || expr_invalidates_loop_bounds(iterable, variable, object)
                || block_invalidates_loop_bounds(body, variable, object)
        }
        Expr::InfiniteLoop(body) | Expr::UnsafeBlock(body) => {
            block_invalidates_loop_bounds(body, variable, object)
        }
        Expr::WhileLoop { condition, body } => {
            expr_invalidates_loop_bounds(condition, variable, object)
                || block_invalidates_loop_bounds(body, variable, object)
        }
        Expr::Get(get) => get_invalidates_loop_bounds(get, variable, object),
    }
}

/// Generates Rust source from an intermediate representation program.
pub struct IntermediateRepresentationCodeGen {
    indent: usize,
    output: String,
    /// 1-based line number of the next character appended to `output`.
    /// Maintained only by `writeln`/`writeln_fmt` (the two paths that append
    /// to `self.output`), so every recorded mapping is exact.
    current_line: usize,
    /// Names whose values have Poly's `string` type (needed for `+` lowering).
    /// Mutated from `&self` inside `gen_statement_str` (loop/match bodies),
    /// hence the cell.
    string_scopes: RefCell<Vec<HashSet<String>>>,
    /// Poly type name of named values.
    type_scopes: RefCell<Vec<HashMap<String, String>>>,
    /// Names whose values are vectors (needed for `{:?}` put formatting).
    vec_scopes: RefCell<Vec<HashSet<String>>>,
    /// Vector names mapped to their element type name (for `.iter().sum()`
    /// turbofish and iterator chains).
    vec_element_scopes: RefCell<Vec<HashMap<String, String>>>,
    /// Functions whose return annotation lowers to Rust `String`.
    string_functions: HashSet<String>,
    /// Variables declared `i64` (their arithmetic must stay 64-bit and
    /// out-of-i32 literals in their initializers must not be typed as i32).
    int64_variables: RefCell<HashSet<String>>,
    /// Whether an integer `^` expression should compute at 64-bit width.
    /// Set while rendering a declared-`i64` initializer.
    power_i64_context: Cell<bool>,
    /// True when rendering inside a `u64` context (declared-`u64` function
    /// return/params, or the body of a `var x u64` assignment): big integer
    /// literals suffix `_u64` instead of `_i64` (E0308, e.g. tetris glyphs).
    u64_context: Cell<bool>,
    /// Stack of untyped closure parameter name sets for the closure body
    /// currently being rendered; reads of these names cast to `i32`.
    untyped_closure_params: RefCell<Vec<Vec<String>>>,
    /// Methods keyed by receiver type and method name whose return type is `String`.
    string_methods: HashSet<(String, String)>,
    /// String constants emitted as `&str` and converted at use sites.
    string_constants: HashSet<String>,
    /// Unqualified enum variant names -> Rust-qualified names.
    enum_variants: HashMap<String, String>,
    /// Named fields for struct-style enum variants.
    enum_struct_fields: HashMap<(String, String), Vec<String>>,
    /// Payload types per bare variant name (first declaration wins, the same
    /// convention as `enum_variants`); unit variants are absent.
    variant_payload_types: HashMap<String, Vec<Type>>,
    /// Return types of top-level functions: needed to type the payloads a
    /// `match divide(..)` pattern binds (`Ok(answer)` -> `f64`).
    function_return_types: HashMap<String, Type>,
    /// Recursive enum fields that require `Box` indirection in Rust.
    recursive_enum_fields: HashSet<(String, String, usize)>,
    /// Whether generated code needs `std::io::Write`.
    needs_io_write: RefCell<bool>,
    /// Whether generated code needs `std::io::BufRead` (file line reading).
    /// Set from `&self` expression generation, hence the cell.
    needs_bufread: RefCell<bool>,
    /// Whether generated code needs the shared SQLite connection static
    /// (`db_execute` lowers to rusqlite calls).
    needs_rusqlite: RefCell<bool>,
    /// Match bindings whose values are boxed recursive enum fields.
    boxed_bindings: RefCell<Vec<HashSet<String>>>,
    /// Names extracted from nested boxed patterns and their owned expressions.
    pattern_aliases: RefCell<Vec<HashMap<String, String>>>,
    /// Whether the expression currently being generated is a `return` value;
    /// closures rendered under this flag capture with `move` so returned
    /// closures that capture locals satisfy Rust's lifetime rules.
    closure_move: RefCell<bool>,
    /// Per-function names returned from a `return` statement. Closure
    /// declarations bound to these names must own their captures as well.
    returned_closure_names: RefCell<Vec<HashSet<String>>>,
    /// Exact target-line → source-byte-offset mappings for statements whose
    /// source location is known.  Filled while emitting `main_body` and
    /// function bodies; the source-map layer converts offsets to lines.
    statement_locations: Vec<(usize, usize)>,
    /// Source byte offset of the statement currently being emitted, when
    /// known.  Set by the emit loops around `gen_statement`.
    active_statement_offset: Option<usize>,
    /// Stack of `requires` clauses for the function bodies currently being
    /// generated.  The top scope drives unchecked indexing lowering.
    active_requires: RefCell<Vec<Vec<Expr>>>,
    /// Stack of bound-fact conjunct scopes proven by enclosing loop ranges.
    /// Each scope carries its own lower and upper bound facts.
    active_loop_facts: RefCell<Vec<Vec<Expr>>>,
}

impl IntermediateRepresentationCodeGen {
    /// Create a new intermediate representation code generator.
    pub fn new() -> Self {
        Self {
            indent: 0,
            output: String::with_capacity(4096),
            string_scopes: RefCell::new(vec![HashSet::new()]),
            type_scopes: RefCell::new(vec![HashMap::new()]),
            vec_scopes: RefCell::new(vec![HashSet::new()]),
            vec_element_scopes: RefCell::new(vec![HashMap::new()]),
            string_functions: HashSet::new(),
            power_i64_context: Cell::new(false),
            int64_variables: RefCell::new(HashSet::new()),
            u64_context: Cell::new(false),
            untyped_closure_params: RefCell::new(Vec::new()),
            string_methods: HashSet::new(),
            string_constants: HashSet::new(),
            enum_variants: HashMap::new(),
            enum_struct_fields: HashMap::new(),
            variant_payload_types: HashMap::new(),
            function_return_types: HashMap::new(),
            recursive_enum_fields: HashSet::new(),
            needs_io_write: RefCell::new(false),
            needs_bufread: RefCell::new(false),
            needs_rusqlite: RefCell::new(false),
            boxed_bindings: RefCell::new(Vec::new()),
            pattern_aliases: RefCell::new(Vec::new()),
            closure_move: RefCell::new(false),
            returned_closure_names: RefCell::new(Vec::new()),
            current_line: 1,
            statement_locations: Vec::new(),
            active_statement_offset: None,
            active_requires: RefCell::new(Vec::new()),
            active_loop_facts: RefCell::new(Vec::new()),
        }
    }

    /// True when the active function's `requires` clauses or an enclosing
    /// loop range prove that `object[index]` is in bounds.
    fn index_is_proven_in_bounds(&self, object: &Expr, index: &Expr) -> bool {
        {
            let active = self.active_requires.borrow();
            if let Some(clauses) = active.last() {
                if clauses_prove_index_in_bounds(clauses, object, index) {
                    return true;
                }
            }
        }
        self.active_loop_facts.borrow().iter().any(|conjuncts| {
            conjuncts
                .iter()
                .any(|conjunct| proves_non_negative(conjunct, index))
                && conjuncts
                    .iter()
                    .any(|conjunct| proves_upper_bound(conjunct, object, index))
        })
    }

    /// Build the lower/upper bound facts proven inside a single-range,
    /// no-step loop over `start..end`, but only when the body cannot
    /// invalidate them.
    fn loop_range_bounds_facts(
        &self,
        variable: &str,
        start: &Expr,
        end: &Expr,
        body: &[Statement],
    ) -> Option<Vec<Expr>> {
        if !literal_int(start).is_some_and(|value| value >= 0) {
            return None;
        }
        let object = len_minus_one_object(end)?;
        if statements_invalidate_loop_bounds(body, variable, object) {
            return None;
        }
        let lower = Expr::BinaryOp {
            op: BinaryOp::GtEq,
            left: Box::new(Expr::Identifier(variable.to_string())),
            right: Box::new(Expr::Literal(Literal::Int("0".to_string()))),
        };
        let upper = Expr::BinaryOp {
            op: BinaryOp::LtEq,
            left: Box::new(Expr::Identifier(variable.to_string())),
            right: Box::new(end.clone()),
        };
        Some(vec![lower, upper])
    }

    /// Lower `arr[idx] = arr[idx] <bitop> rhs` to the compound assignment
    /// `arr[idx] <bitop>= rhs` when `arr[idx]` is side-effect free. The
    /// compound form evaluates the index once and needs one bounds check
    /// instead of two, which matters for the bit-sieve inner loop. Only
    /// bitwise operators qualify: they cannot panic on overflow, so the
    /// wrapping semantics of arithmetic assignments stay untouched.
    fn compound_index_assignment(
        &self,
        target: &Expr,
        value: &Expr,
    ) -> Result<Option<String>, String> {
        let Expr::Index { object, .. } = target else {
            return Ok(None);
        };
        if self.is_string_expr(object) || self.is_map_expr(object) {
            return Ok(None);
        }
        if !expr_is_side_effect_free(target) {
            return Ok(None);
        }
        let Expr::BinaryOp { op, left, right } = value else {
            return Ok(None);
        };
        let compound = match op {
            BinaryOp::BitAnd => "&=",
            BinaryOp::BitOr => "|=",
            BinaryOp::BitXor => "^=",
            _ => return Ok(None),
        };
        if !exprs_structurally_equal(left, target) {
            return Ok(None);
        }
        let previous_power_i64 = self.power_i64_context.replace(self.is_int64_expr(target));
        let lvalue = self.gen_lvalue(target);
        let rhs = if self.is_u64_expr(left) || self.is_u64_expr(right) {
            self.gen_u64_operand(right)
        } else if self.is_int64_expr(left) || self.is_int64_expr(right) {
            self.gen_expr(right)
                .map(|rendered| format!("({}) as i64", rendered))
        } else {
            self.gen_expr(right)
        };
        self.power_i64_context.set(previous_power_i64);
        Ok(Some(format!("{} {} {};", lvalue?, compound, rhs?)))
    }

    /// Render an assignment target, using unchecked writes for indexes the
    /// active `requires` clauses prove in bounds.
    fn gen_lvalue(&self, expr: &Expr) -> Result<String, String> {
        match expr {
            Expr::Index { object, index } => {
                if self.is_string_expr(object) || self.is_map_expr(object) {
                    return self.gen_expr(expr);
                }
                if self.index_is_proven_in_bounds(object, index) {
                    let object_str = self.gen_expr(object)?;
                    let index_str = self.gen_expr(index)?;
                    Ok(format!(
                        "(*unsafe {{ {}.get_unchecked_mut(({}) as usize) }})",
                        object_str, index_str
                    ))
                } else {
                    self.gen_expr(expr)
                }
            }
            Expr::FieldAccess { object, field } => {
                Ok(format!("{}.{}", self.gen_lvalue(object)?, field))
            }
            Expr::TupleIndex { object, index } => {
                Ok(format!("{}.{}", self.gen_lvalue(object)?, index))
            }
            Expr::Parenthesized(inner) => Ok(format!("({})", self.gen_lvalue(inner)?)),
            _ => self.gen_expr(expr),
        }
    }

    /// Generate Rust source for the intermediate representation program.
    pub fn generate(&mut self, program: &Program) -> Result<String, String> {
        self.collect_metadata(program);

        self.writeln("// Generated from Poly source code");
        self.writeln(
            "#![allow(unused_variables, unused_mut, unused_imports, dead_code, unused_parens, unreachable_patterns)]",
        );
        self.writeln("");

        for use_decl in &program.uses {
            self.writeln(&format!("use {};", use_decl));
        }
        if !program.uses.is_empty() {
            self.writeln("");
        }

        for constant in &program.constants {
            self.gen_constant(constant)?;
        }
        if !program.constants.is_empty() {
            self.writeln("");
        }
        for alias in &program.type_aliases {
            self.writeln(&format!(
                "type {} = {};",
                alias.name,
                self.gen_type(&alias.ty)?
            ));
        }
        if !program.type_aliases.is_empty() {
            self.writeln("");
        }
        for structure in &program.structs {
            self.gen_struct(structure)?;
            self.writeln("");
        }
        for enumeration in &program.enums {
            self.gen_enum(enumeration)?;
            self.writeln("");
        }
        for trait_decl in &program.traits {
            self.gen_trait(trait_decl)?;
            self.writeln("");
        }
        for implementation in &program.impls {
            self.gen_impl(implementation)?;
            self.writeln("");
        }
        for function in &program.functions {
            self.gen_function(function, false)?;
            self.writeln("");
        }

        // Emit top-level #rust blocks verbatim (outside fn main)
        for rust_block in &program.top_level_rust_blocks {
            self.warn_if_rust_block_has_executable_code(rust_block);
            for line in rust_block.lines() {
                if line.trim().is_empty() {
                    self.writeln("");
                } else {
                    self.writeln(line);
                }
            }
            self.writeln("");
        }

        let has_async = program.functions.iter().any(|f| f.is_async)
            || program.main_body.iter().any(statement_contains_await);

        if !program.main_body.is_empty() {
            if has_async {
                self.writeln("#[tokio::main]");
            }
            self.writeln(if has_async {
                "async fn main() {"
            } else {
                "fn main() {"
            });
            self.indent += 1;
            self.enter_scope();
            for (statement, location) in program
                .main_body
                .iter()
                .zip(program.main_body_locations.iter())
            {
                self.active_statement_offset = location.map(|loc| loc.byte_offset);
                self.gen_statement(statement)?;
            }
            self.active_statement_offset = None;
            self.exit_scope();
            self.indent -= 1;
            self.writeln("}");
        }

        let mut result = String::new();
        result.push_str(&self.output);
        if *self.needs_io_write.borrow() {
            result.push_str("\nuse std::io::Write;\n");
        }
        if *self.needs_bufread.borrow() {
            result.push_str("\nuse std::io::BufRead;\n");
        }
        if *self.needs_rusqlite.borrow() {
            // One shared in-memory SQLite connection for the whole program, so
            // `CREATE TABLE` / `INSERT` / `SELECT` calls across separate
            // `db_execute(...).await` blocks see the same database.
            result.push_str(
                concat!(
                    "\nstatic __POLY_DB: std::sync::OnceLock<std::sync::Mutex<rusqlite::Connection>> = std::sync:",
                    ":OnceLock::new();\n",
                ),
            );
        }
        Ok(result)
    }

    fn collect_metadata(&mut self, program: &Program) {
        for function in &program.functions {
            if let Some(return_type) = &function.return_type {
                // Recorded so `match divide(..)` arms can type their payloads.
                self.function_return_types
                    .insert(function.name.clone(), return_type.clone());
            }
            if function
                .return_type
                .as_ref()
                .is_some_and(Self::is_string_type)
            {
                self.string_functions.insert(function.name.clone());
            }
        }
        for structure in &program.structs {
            for method in &structure.methods {
                if method
                    .return_type
                    .as_ref()
                    .is_some_and(Self::is_string_type)
                {
                    self.string_methods
                        .insert((structure.name.clone(), method.name.clone()));
                }
            }
        }
        for enumeration in &program.enums {
            for variant in &enumeration.variants {
                if !variant.fields.is_empty() {
                    // Payload types per variant (first declaration wins),
                    // used to type match-arm bindings like `Rect(w, h)`.
                    self.variant_payload_types
                        .entry(variant.name.clone())
                        .or_insert_with(|| {
                            variant
                                .fields
                                .iter()
                                .map(|field| field.ty.clone())
                                .collect()
                        });
                }
                self.enum_variants.insert(
                    variant.name.clone(),
                    format!("{}::{}", enumeration.name, variant.name),
                );
                match (&variant.is_struct, &variant.fields) {
                    (true, fields) => {
                        self.enum_struct_fields.insert(
                            (enumeration.name.clone(), variant.name.clone()),
                            fields.iter().map(|field| field.name.clone()).collect(),
                        );
                        for (index, field) in fields.iter().enumerate() {
                            if matches!(&field.ty, Type::Named(name) if name == &enumeration.name) {
                                self.recursive_enum_fields.insert((
                                    enumeration.name.clone(),
                                    variant.name.clone(),
                                    index,
                                ));
                            }
                        }
                    }
                    (false, fields) => {
                        for (index, field) in fields.iter().enumerate() {
                            if matches!(&field.ty, Type::Named(name) if name == &enumeration.name) {
                                self.recursive_enum_fields.insert((
                                    enumeration.name.clone(),
                                    variant.name.clone(),
                                    index,
                                ));
                            }
                        }
                    }
                }
            }
            for method in &enumeration.methods {
                if method
                    .return_type
                    .as_ref()
                    .is_some_and(Self::is_string_type)
                {
                    self.string_methods
                        .insert((enumeration.name.clone(), method.name.clone()));
                }
            }
        }
        for implementation in &program.impls {
            for method in &implementation.methods {
                if method
                    .return_type
                    .as_ref()
                    .is_some_and(Self::is_string_type)
                {
                    self.string_methods
                        .insert((implementation.type_name.clone(), method.name.clone()));
                }
            }
        }
        for constant in &program.constants {
            if matches!(
                constant.value,
                Expr::Literal(Literal::String(_) | Literal::UnicodeString(_))
            ) {
                self.string_constants.insert(constant.name.clone());
                self.declare_string(constant.name.clone());
            }
        }
    }

    fn gen_constant(&mut self, constant: &Constant) -> Result<(), String> {
        match &constant.value {
            Expr::Literal(Literal::String(value))
            | Expr::Literal(Literal::UnicodeString(value)) => {
                self.declare_string(constant.name.clone());
                self.string_constants.insert(constant.name.clone());
                self.writeln(&format!("const {}: &str = {:?};", constant.name, value));
            }
            value => {
                if self.is_string_expr(value) {
                    self.declare_string(constant.name.clone());
                }
                // Rust allows `const X = ...;` with the type inferred from the
                // initializer; a `: _` placeholder is not allowed on item
                // signatures, so annotate literals explicitly instead.
                let ty = match value {
                    Expr::Literal(Literal::Int(_)) => Some("i32"),
                    Expr::Literal(Literal::Float(_)) => Some("f64"),
                    Expr::Literal(Literal::Bool(_)) => Some("bool"),
                    Expr::Literal(Literal::Char(_)) => Some("char"),
                    _ => None,
                };
                match ty {
                    Some(ty) => self.writeln(&format!(
                        "const {}: {} = {};",
                        constant.name,
                        ty,
                        self.gen_expr(value)?
                    )),
                    None => self.writeln(&format!(
                        "const {} = {};",
                        constant.name,
                        self.gen_expr(value)?
                    )),
                }
            }
        }
        Ok(())
    }

    fn gen_function(&mut self, function: &Function, is_method: bool) -> Result<(), String> {
        self.enter_scope();
        self.returned_closure_names
            .borrow_mut()
            .push(collect_returned_binding_names(&function.body));
        let generics = self.gen_generics(&function.generics);
        // Poly parameters have value semantics: assigning to one rebinds the
        // local copy, so the Rust lowering must mark assigned parameters
        // `mut` (C/JS/asm rebind their locals unconditionally). Without this,
        // valid Poly hits rustc E0384.
        let mut_param_names = assigned_param_names(function);
        let params: Vec<String> = function
            .params
            .iter()
            .map(|p| {
                let ty = self.gen_type(&p.ty)?;
                Ok(if p.name == "self" && is_method {
                    "mut self".to_string()
                } else if p.name == "self" {
                    "self".to_string()
                } else if mut_param_names.contains(&p.name) {
                    format!("mut {}: {}", p.name, ty)
                } else {
                    format!("{}: {}", p.name, ty)
                })
            })
            .collect::<Result<Vec<String>, String>>()?;
        // A function-typed return annotation lowers to `impl Fn` so the body
        // can return closure literals (which capture) as well as fn pointers.
        let ret = match &function.return_type {
            Some(Type::Function { params, ret }) => {
                let rendered: Vec<String> = params
                    .iter()
                    .map(|t| self.gen_type(t))
                    .collect::<Result<Vec<String>, String>>()?;
                format!(
                    " -> impl Fn({}) -> {}",
                    rendered.join(", "),
                    self.gen_type(ret)?
                )
            }
            Some(ty) => format!(" -> {}", self.gen_type(ty)?),
            None => String::new(),
        };
        // Big integer literals in a `u64` context (declared-`u64` return,
        // parameters, or locals) must suffix `_u64`, not `_i64` (E0308).
        let previous_u64 = self.u64_context.replace(
            function
                .return_type
                .as_ref()
                .is_some_and(|ty| matches!(ty, Type::Named(n) if n == "u64"))
                || function
                    .params
                    .iter()
                    .any(|p| matches!(&p.ty, Type::Named(n) if n == "u64")),
        );

        for parameter in &function.params {
            if let Some(type_name) = named_type_name(&parameter.ty) {
                self.declare_type(parameter.name.clone(), type_name);
            }
            if Self::is_string_type(&parameter.ty) {
                self.declare_string(parameter.name.clone());
            }
            if Self::is_vec_type(&parameter.ty) {
                self.declare_vec(parameter.name.clone());
            }
        }

        if function.is_async && function.name == "main" {
            self.writeln("#[tokio::main]");
        }
        let async_prefix = if function.is_async { "async " } else { "" };
        self.writeln_fmt(format_args!(
            "{}fn {}{}({}){} {{",
            async_prefix,
            function.name,
            generics,
            params.join(", "),
            ret
        ))?;
        self.indent += 1;
        // Emit entry contract assertions before activating the function's
        // clauses, so the assertions' own index reads stay checked.
        for condition in &function.requires {
            let rendered = self.gen_expr(condition)?;
            let message = format!(
                "Poly contract violated in `{}`: requires `{}`",
                function.name, rendered
            )
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
            self.writeln(&format!("assert!({}, \"{}\");", rendered, message));
        }
        self.active_requires
            .borrow_mut()
            .push(function.requires.clone());
        for (statement, location) in function.body.iter().zip(function.body_locations.iter()) {
            self.active_statement_offset = location.map(|loc| loc.byte_offset);
            self.gen_statement(statement)?;
        }
        self.active_statement_offset = None;
        self.active_requires.borrow_mut().pop();
        self.indent -= 1;
        self.writeln("}");
        self.returned_closure_names.borrow_mut().pop();
        self.u64_context.set(previous_u64);
        self.exit_scope();
        Ok(())
    }

    fn gen_generics(&self, generics: &[GenericParam]) -> String {
        if generics.is_empty() {
            return String::new();
        }
        let rendered: Vec<String> = generics
            .iter()
            .map(|param| {
                if param.bounds.is_empty() {
                    param.name.clone()
                } else {
                    format!("{}: {}", param.name, param.bounds.join(" + "))
                }
            })
            .collect();
        format!("<{}>", rendered.join(", "))
    }

    fn gen_struct(&mut self, structure: &Struct) -> Result<(), String> {
        let generics = self.gen_generics(&structure.generics);
        self.writeln_fmt(format_args!("struct {}{} {{", structure.name, generics))?;
        self.indent += 1;
        for field in &structure.fields {
            self.writeln_fmt(format_args!(
                "{}: {},",
                field.name,
                self.gen_type(&field.ty)?
            ))?;
        }
        self.indent -= 1;
        self.writeln("}");

        if !structure.methods.is_empty() {
            self.writeln_fmt(format_args!("impl{generics} {} {{", structure.name))?;
            self.indent += 1;
            for method in &structure.methods {
                self.gen_function(method, true)?;
            }
            self.indent -= 1;
            self.writeln("}");
        }
        Ok(())
    }

    fn gen_enum(&mut self, enumeration: &Enum) -> Result<(), String> {
        self.writeln("#[derive(Debug, Clone)]");
        self.writeln_fmt(format_args!("enum {} {{", enumeration.name))?;
        self.indent += 1;
        for variant in &enumeration.variants {
            if variant.is_struct {
                self.writeln_fmt(format_args!("{} {{", variant.name))?;
                self.indent += 1;
                for field in &variant.fields {
                    let ty = if matches!(&field.ty, Type::Named(name) if name == &enumeration.name)
                    {
                        format!("Box<{}>", self.gen_type(&field.ty)?)
                    } else {
                        self.gen_type(&field.ty)?
                    };
                    self.writeln_fmt(format_args!("{}: {},", field.name, ty))?;
                }
                self.indent -= 1;
                self.writeln("},");
            } else if variant.fields.is_empty() {
                self.writeln_fmt(format_args!("{},", variant.name))?;
            } else {
                let types: Vec<String> = variant
                    .fields
                    .iter()
                    .enumerate()
                    .map(|(index, field)| {
                        let ty = self.gen_type(&field.ty)?;
                        Ok(
                            if self.recursive_enum_fields.contains(&(
                                enumeration.name.clone(),
                                variant.name.clone(),
                                index,
                            )) {
                                format!("Box<{ty}>")
                            } else {
                                ty
                            },
                        )
                    })
                    .collect::<Result<Vec<String>, String>>()?;
                self.writeln_fmt(format_args!("{}({}),", variant.name, types.join(", ")))?;
            }
        }
        self.indent -= 1;
        self.writeln("}");

        if !enumeration.methods.is_empty() {
            self.writeln_fmt(format_args!("impl {} {{", enumeration.name))?;
            self.indent += 1;
            for method in &enumeration.methods {
                self.gen_function(method, true)?;
            }
            self.indent -= 1;
            self.writeln("}");
        }
        Ok(())
    }

    fn gen_trait(&mut self, trait_decl: &Trait) -> Result<(), String> {
        self.writeln(&format!("trait {} {{", trait_decl.name));
        self.indent += 1;
        for method in &trait_decl.methods {
            let params: Vec<String> = method
                .params
                .iter()
                .map(|p| {
                    Ok(if p.name == "self" {
                        "self".to_string()
                    } else {
                        format!("{}: {}", p.name, self.gen_type(&p.ty)?)
                    })
                })
                .collect::<Result<Vec<String>, String>>()?;
            let ret = method
                .return_type
                .as_ref()
                .map(|ty| self.gen_type(ty))
                .transpose()?
                .map(|rust_ty| format!(" -> {}", rust_ty))
                .unwrap_or_default();
            let async_prefix = if method.is_async { "async " } else { "" };
            self.writeln(&format!(
                "{}fn {}({}){};",
                async_prefix,
                method.name,
                params.join(", "),
                ret
            ));
        }
        self.indent -= 1;
        self.writeln("}");
        Ok(())
    }

    fn gen_impl(&mut self, implementation: &Impl) -> Result<(), String> {
        if let Some(trait_name) = &implementation.trait_name {
            self.writeln(&format!(
                "impl {} for {} {{",
                trait_name, implementation.type_name
            ));
        } else {
            self.writeln(&format!("impl {} {{", implementation.type_name));
        }
        self.indent += 1;
        for method in &implementation.methods {
            self.gen_function(method, true)?;
        }
        self.indent -= 1;
        self.writeln("}");
        Ok(())
    }

    fn gen_statement(&mut self, statement: &Statement) -> Result<(), String> {
        match statement {
            Statement::VarDecl { name, ty, value } => {
                if let Some(type_name) = ty.as_ref().and_then(named_type_name) {
                    self.declare_type(name.clone(), type_name);
                } else if let Some(Expr::Struct {
                    name: type_name, ..
                }) = value
                {
                    self.declare_type(name.clone(), type_name.clone());
                } else if let Some(type_name) = value.as_ref().and_then(|v| self.expr_enum_type(v))
                {
                    self.declare_type(name.clone(), type_name);
                }
                let value_is_string = ty.is_none()
                    && value
                        .as_ref()
                        .is_some_and(|value| self.is_string_expr(value));
                if ty
                    .as_ref()
                    .is_some_and(|ty| matches!(ty, Type::Named(n) if n == "i64" || n == "u64"))
                {
                    self.int64_variables.borrow_mut().insert(name.clone());
                }
                if ty.as_ref().is_some_and(Self::is_string_type) || value_is_string {
                    self.declare_string(name.clone());
                }
                if ty.as_ref().is_some_and(Self::is_vec_type)
                    || value.as_ref().is_some_and(|value| self.is_vec_expr(value))
                {
                    self.declare_vec(name.clone());
                }
                let element_type = ty
                    .as_ref()
                    .map(|ty| self.vec_element_type_of_type(ty))
                    .transpose()?
                    .flatten()
                    .or_else(|| {
                        value
                            .as_ref()
                            .and_then(|value| self.array_element_type(value))
                    });
                if let Some(element) = element_type {
                    self.declare_vec_element(name.clone(), element);
                }
                let ty_str = ty
                    .as_ref()
                    .map(|ty| self.gen_type(ty))
                    .transpose()?
                    .unwrap_or_default();
                match value {
                    Some(value) => {
                        let value_str = self.gen_decl_value(name, value, ty.as_ref())?;
                        if ty.is_some() {
                            self.writeln_fmt(format_args!(
                                "let mut {}: {} = {};",
                                name, ty_str, value_str
                            ))?;
                        } else {
                            self.writeln_fmt(format_args!("let mut {} = {};", name, value_str))?;
                        }
                    }
                    None => {
                        if ty.is_some() {
                            self.writeln_fmt(format_args!("let mut {}: {};", name, ty_str))?;
                        } else {
                            self.writeln_fmt(format_args!("let mut {};", name))?;
                        }
                    }
                }
            }
            Statement::LetDecl { name, ty, value } => {
                if let Some(type_name) = ty.as_ref().and_then(named_type_name) {
                    self.declare_type(name.clone(), type_name);
                } else if let Expr::Struct {
                    name: type_name, ..
                } = value
                {
                    self.declare_type(name.clone(), type_name.clone());
                }
                let value_is_string = ty.is_none() && self.is_string_expr(value);
                if ty.as_ref().is_some_and(Self::is_string_type) || value_is_string {
                    self.declare_string(name.clone());
                }
                if ty.as_ref().is_some_and(Self::is_vec_type) || self.is_vec_expr(value) {
                    self.declare_vec(name.clone());
                }
                let element_type = ty
                    .as_ref()
                    .map(|ty| self.vec_element_type_of_type(ty))
                    .transpose()?
                    .flatten()
                    .or_else(|| self.array_element_type(value));
                if let Some(element) = element_type {
                    self.declare_vec_element(name.clone(), element);
                }
                let ty_str = ty
                    .as_ref()
                    .map(|ty| self.gen_type(ty))
                    .transpose()?
                    .unwrap_or_default();
                let value_str = self.gen_decl_value(name, value, ty.as_ref())?;
                if ty.is_some() {
                    self.writeln_fmt(format_args!("let {}: {} = {};", name, ty_str, value_str))?;
                } else {
                    self.writeln_fmt(format_args!("let {} = {};", name, value_str))?;
                }
            }
            Statement::Assignment { target, value } => {
                // `m[key] = value` on a Map inserts rather than indexing
                // (`HashMap` has no `IndexMut` for owned keys).
                if let Expr::Index { object, index } = target {
                    if self.is_map_expr(object) {
                        let object_str = self.gen_expr(object)?;
                        let index_str = self.gen_expr(index)?;
                        let value_str = self.gen_expr(value)?;
                        self.writeln(&format!(
                            "{}.insert({}, {});",
                            object_str, index_str, value_str
                        ));
                        return Ok(());
                    }
                }
                // String-builder pattern: `s := s + <string>` assigns the
                // variable its own value plus a suffix. Lowering to
                // `s = format!(...)` (the generic path) allocates a fresh
                // String and copies the whole prefix every iteration —
                // quadratic over loops. In-place `push_str` amortizes to
                // amortized-O(1) appends. Only the shape `target :=
                // target + suffix` qualifies; anything else falls through.
                if let Expr::Identifier(name) = target {
                    if let Some(suffixes) = self.string_concat_suffix(value, name) {
                        for suffix in suffixes {
                            let suffix_str = self.gen_expr(suffix)?;
                            self.writeln_fmt(format_args!(
                                "{}.push_str(&({}));",
                                name, suffix_str
                            ))?;
                        }
                        return Ok(());
                    }
                }
                if let Some(compound) = self.compound_index_assignment(target, value)? {
                    self.writeln(&compound);
                    return Ok(());
                }
                let previous_power_i64 = self.power_i64_context.replace(self.is_int64_expr(target));
                let target_str = self.gen_lvalue(target);
                let value_str = self.gen_expr(value);
                self.power_i64_context.set(previous_power_i64);
                self.writeln_fmt(format_args!("{} = {};", target_str?, value_str?))?;
            }
            Statement::Mutation { target, op, value } => {
                let target_str = self.gen_lvalue(target)?;
                // String append lowers to `String += &str` (borrowed amount);
                // declared-i64 and vector targets keep plain `+=`. A u64
                // target wraps at 64 bits via `wrapping_*` with the amount
                // coerced to `u64` (plain `+=` of an i32-typed amount is
                // E0308). Every other numeric target wraps by definition —
                // a plain `+=` on a default-width i32 would panic in a
                // debug build on overflow.
                if let Expr::Identifier(target_name) = target {
                    if self
                        .type_scopes
                        .borrow()
                        .iter()
                        .rev()
                        .find_map(|scope| scope.get(target_name).cloned())
                        .is_some_and(|ty| ty == "u64")
                    {
                        let operator = match op {
                            MutationOp::Add | MutationOp::Inc => "wrapping_add",
                            MutationOp::Sub | MutationOp::Dec => "wrapping_sub",
                        };
                        let amount = value
                            .as_ref()
                            .map(|value| self.gen_u64_operand(value))
                            .transpose()?
                            .unwrap_or_else(|| "1_u64".to_string());
                        self.writeln_fmt(format_args!(
                            "{} = ({}).{}({});",
                            target_str, target_str, operator, amount
                        ))?;
                        return Ok(());
                    }
                }
                if self.is_string_expr(target)
                    || self.is_int64_expr(target)
                    || self.is_vec_expr(target)
                {
                    let operator = match op {
                        MutationOp::Add => "+=",
                        MutationOp::Sub => "-=",
                        MutationOp::Inc => "+=",
                        MutationOp::Dec => "-=",
                    };
                    let amount = value
                        .as_ref()
                        .map(|value| self.gen_expr(value))
                        .transpose()?
                        .unwrap_or_else(|| "1".to_string());
                    let amount = if matches!(op, MutationOp::Add | MutationOp::Inc)
                        && self.is_string_expr(target)
                    {
                        format!("&({})", amount)
                    } else {
                        amount
                    };
                    self.writeln_fmt(format_args!("{} {} {};", target_str, operator, amount))?;
                    return Ok(());
                }
                let amount = value
                    .as_ref()
                    .map(|value| self.gen_expr(value))
                    .transpose()?
                    .unwrap_or_else(|| "1".to_string());
                self.writeln_fmt(format_args!(
                    "{} = ({}).{}({});",
                    target_str,
                    target_str,
                    match op {
                        MutationOp::Add | MutationOp::Inc => "wrapping_add",
                        MutationOp::Sub | MutationOp::Dec => "wrapping_sub",
                    },
                    amount
                ))?;
            }
            Statement::Return(value) => match value {
                Some(value) => {
                    // Closures in return position capture with `move` so the
                    // returned closure owns any locals it references.
                    *self.closure_move.borrow_mut() = true;
                    let rendered = self.gen_expr(value)?;
                    *self.closure_move.borrow_mut() = false;
                    self.writeln_fmt(format_args!("return {};", rendered))?;
                }
                None => self.writeln("return;"),
            },
            Statement::Break => self.writeln("break;"),
            Statement::Continue => self.writeln("continue;"),
            Statement::Put { expr, redirect } => self.gen_put(expr, redirect.as_ref())?,
            Statement::Error(expr) => {
                let expr_str = self.gen_expr(expr)?;
                self.writeln_fmt(format_args!("eprintln!(\"[ERROR] {{}}\", {});", expr_str))?;
            }
            Statement::Warn(expr) => {
                let expr_str = self.gen_expr(expr)?;
                self.writeln_fmt(format_args!("eprintln!(\"[WARN] {{}}\", {});", expr_str))?;
            }
            Statement::Info(expr) => {
                let expr_str = self.gen_expr(expr)?;
                self.writeln_fmt(format_args!("eprintln!(\"[INFO] {{}}\", {});", expr_str))?;
            }
            Statement::Expression(expr) => {
                // `>` and `>>` were legacy file-redirect spellings; redirects
                // are now exclusively `put ... to "file"`, so a top-level
                // binary expression statement is generated as an ordinary
                // expression.
                if let Expr::WhileLoop { condition, body } = expr {
                    // While loops are their own IR node; no more guessing a
                    // loop from an if-without-else.
                    let cond = self.gen_expr(condition)?;
                    self.writeln_fmt(format_args!("while {} {{", cond))?;
                    self.indent += 1;
                    self.enter_scope();
                    for statement in body {
                        self.gen_statement(statement)?;
                    }
                    self.exit_scope();
                    self.indent -= 1;
                    self.writeln("}");
                    return Ok(());
                }
                let expr_str = self.gen_expr(expr)?;
                match expr {
                    Expr::If { .. }
                    | Expr::LoopRange { .. }
                    | Expr::ForLoop { .. }
                    | Expr::InfiniteLoop(_)
                    | Expr::Match { .. } => {
                        self.writeln(&expr_str);
                    }
                    _ => self.writeln_fmt(format_args!("{};", expr_str))?,
                }
            }
            Statement::If {
                condition,
                then_block,
                else_block,
                is_while,
            } => {
                if *is_while {
                    let cond = self.gen_expr(condition)?;
                    self.writeln_fmt(format_args!("while {} {{", cond))?;
                    self.indent += 1;
                    self.enter_scope();
                    for statement in then_block {
                        self.gen_statement(statement)?;
                    }
                    self.exit_scope();
                    self.indent -= 1;
                    self.writeln("}");
                    return Ok(());
                }
                let cond = self.gen_expr(condition)?;
                self.writeln_fmt(format_args!("if {} {{", cond))?;
                self.indent += 1;
                self.enter_scope();
                for statement in then_block {
                    self.gen_statement(statement)?;
                }
                self.exit_scope();
                self.indent -= 1;
                match else_block {
                    Some(else_block) if !else_block.is_empty() => {
                        self.writeln("} else {");
                        self.indent += 1;
                        self.enter_scope();
                        for statement in else_block {
                            self.gen_statement(statement)?;
                        }
                        self.exit_scope();
                        self.indent -= 1;
                        self.writeln("}");
                    }
                    _ => self.writeln("}"),
                }
            }
            Statement::Match { scrutinee, arms } => {
                let scrutinee_str = self.gen_expr(scrutinee)?;
                let scrutinee_str = if self.is_string_expr(scrutinee) {
                    format!("({}).as_str()", scrutinee_str)
                } else {
                    scrutinee_str
                };
                self.writeln_fmt(format_args!("match {} {{", scrutinee_str))?;
                self.indent += 1;
                self.enter_scope();
                for arm in arms {
                    self.declare_pattern_float_bindings(&arm.pattern, scrutinee);
                    let (pattern_str, pattern_guards) =
                        self.gen_pattern_with_guards(&arm.pattern)?;
                    let mut boxed_bindings = HashSet::new();
                    self.collect_boxed_pattern_bindings(&arm.pattern, &mut boxed_bindings);
                    self.boxed_bindings.borrow_mut().push(boxed_bindings);
                    let mut aliases = HashMap::new();
                    self.collect_pattern_aliases(&arm.pattern, &mut aliases);
                    self.pattern_aliases.borrow_mut().push(aliases);
                    let body_str = match &arm.body {
                        MatchArmBody::Expression(expr) => self.gen_expr(expr)?,
                        MatchArmBody::Block(statements) => {
                            let mut block = String::from("{\n");
                            self.indent += 1;
                            self.enter_scope();
                            for statement in statements {
                                let mut temp = String::new();
                                std::mem::swap(&mut temp, &mut self.output);
                                let saved = self.indent;
                                let generated = self.gen_statement_str(statement)?;
                                self.indent = saved;
                                self.output = temp;
                                // Write indent directly to avoid String allocation
                                for _ in 0..self.indent {
                                    block.push_str("    ");
                                }
                                block.push_str(&generated);
                                block.push('\n');
                            }
                            self.exit_scope();
                            self.indent -= 1;
                            for _ in 0..self.indent {
                                block.push_str("    ");
                            }
                            block.push('}');
                            block
                        }
                    };
                    let body_str = body_str.trim_end_matches(';').to_string();
                    let mut guards = pattern_guards;
                    if let Some(guard) = &arm.guard {
                        guards.push(self.gen_expr(guard)?);
                    }
                    if guards.is_empty() {
                        self.writeln(&format!("    {} => {},", pattern_str, body_str));
                    } else {
                        self.writeln(&format!(
                            "    {} if {} => {},",
                            pattern_str,
                            guards.join(" && "),
                            body_str
                        ));
                    }
                    self.pattern_aliases.borrow_mut().pop();
                    self.boxed_bindings.borrow_mut().pop();
                }
                self.exit_scope();
                self.indent -= 1;
                self.writeln("}");
            }
            Statement::Block(statements) => {
                self.writeln("{");
                self.indent += 1;
                self.enter_scope();
                for statement in statements {
                    self.gen_statement(statement)?;
                }
                self.exit_scope();
                self.indent -= 1;
                self.writeln("}");
            }
            Statement::NestedFunction(function) => self.gen_function(function, false)?,
            Statement::ForeignBlock { language, content } if language == "rust" => {
                // Foreign blocks are normally hoisted to module scope. Keep
                // nested Rust blocks opaque if one reaches this path.
                self.warn_if_rust_block_has_executable_code(content);
                for line in content.lines() {
                    if line.trim().is_empty() {
                        self.writeln("");
                    } else {
                        self.writeln(line);
                    }
                }
            }
            Statement::ForeignBlock { .. } => {}
        }
        Ok(())
    }

    /// Collect the operands of a string-concatenation `+` chain into a
    /// flat list so codegen can emit one `format!` per chain instead of a
    /// nested `format!` per `+` (which is quadratic in chain length).
    /// Non-string leaves (numbers, chars) are kept as-is; `format!` renders
    /// them with `Display`, matching the old nested behavior.
    fn collect_string_concat_operands(
        &self,
        expr: &Expr,
        out: &mut Vec<String>,
    ) -> Result<(), String> {
        if let Expr::BinaryOp {
            op: BinaryOp::Add,
            left,
            right,
        } = expr
        {
            if self.is_string_expr(left) || self.is_string_expr(right) {
                self.collect_string_concat_operands(left, out)?;
                self.collect_string_concat_operands(right, out)?;
                return Ok(());
            }
        }
        out.push(self.gen_expr(expr)?);
        Ok(())
    }

    /// For `s := s + ...` on a string variable, return every appended
    /// operand in source order (`[x]` for `s + x`; `[a, b]` for
    /// `s + a + b`, which parses as `(s + a) + b` — the head `s` sits at
    /// the left spine). Returns `None` for any other shape so the generic
    /// assignment path is used. Non-string leaves (numbers, chars) are
    /// accepted too — `push_str(&42.to_string())` matches the old
    /// `format!` semantics exactly.
    fn string_concat_suffix<'a>(&self, value: &'a Expr, name: &str) -> Option<Vec<&'a Expr>> {
        let (left, right) = match value {
            Expr::BinaryOp {
                op: BinaryOp::Add,
                left,
                right,
            } if self.is_string_expr(left) || self.is_string_expr(right) => (left, right),
            _ => return None,
        };
        if matches!(left.as_ref(), Expr::Identifier(id) if id == name) {
            Some(vec![right.as_ref()])
        } else {
            // `(s + a) + b`: recurse to find `s` at the head, then append
            // every operand after it in source order.
            let mut suffixes = self.string_concat_suffix(left, name)?;
            suffixes.push(right.as_ref());
            Some(suffixes)
        }
    }

    /// The `println!`/`format!` spec used for a put value: `{:?}` for vectors
    /// (which do not implement `Display`), `{}` otherwise.
    fn put_format_spec(&self, expr: &Expr) -> &'static str {
        // Vector-like values and checked-index `Option` results print with
        // debug formatting (`{:?}`), since neither implements `Display`.
        if self.is_vec_expr(expr)
            || matches!(expr, Expr::MethodCall { method, .. } if method == "get")
        {
            "{:?}"
        } else {
            "{}"
        }
    }

    /// Warn if a `#rust` block looks like it contains executable code at
    /// the top level. Poly foreign blocks should only contain declarations
    /// (fn, struct, enum, const, impl, trait, use, etc.).
    fn warn_if_rust_block_has_executable_code(&self, block: &str) {
        let declaration_prefixes = [
            "fn ",
            "pub fn ",
            "pub(crate) fn ",
            "async fn ",
            "pub async fn ",
            "struct ",
            "pub struct ",
            "enum ",
            "pub enum ",
            "const ",
            "pub const ",
            "static ",
            "pub static ",
            "type ",
            "pub type ",
            "impl ",
            "pub impl ",
            "impl<",
            "trait ",
            "pub trait ",
            "use ",
            "pub use ",
            "mod ",
            "pub mod ",
            "extern ",
            "unsafe fn ",
            "pub unsafe fn ",
            "#[", // attribute like #[derive(...)]
            "//", // comment
            "/*", // block comment
        ];
        let executable_prefixes = [
            "let ",
            "let mut ",
            "println!",
            "eprintln!",
            "print!",
            "eprint!",
            "for ",
            "if ",
            "while ",
            "loop ",
            "match ",
            "return ",
            "return;",
            "break",
            "continue",
            "assert!",
            "assert_eq!",
            "assert_ne!",
            "dbg!",
            "todo!",
            "unimplemented!",
            "unreachable!",
            "panic!",
        ];
        // Track brace depth to only check top-level lines
        let mut depth: i32 = 0;
        for line in block.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            // Count brace changes to track nesting depth
            for ch in trimmed.chars() {
                match ch {
                    '{' => depth += 1,
                    '}' => depth -= 1,
                    _ => {}
                }
            }
            // Only check lines at depth 0 (top-level, before entering any block)
            // After the first '{', we're inside a function/struct/enum body
            if depth <= 0 && !trimmed.starts_with('}') {
                let is_declaration = declaration_prefixes
                    .iter()
                    .any(|prefix| trimmed.starts_with(prefix));
                let is_executable = executable_prefixes
                    .iter()
                    .any(|prefix| trimmed.starts_with(prefix));
                if !is_declaration && is_executable {
                    eprintln!(
                        "[WARN] #rust block contains executable code at top level: `{}`",
                        trimmed.chars().take(60).collect::<String>()
                    );
                    eprintln!("       Poly #rust blocks should only contain declarations (fn, struct, enum, etc.)");
                    eprintln!("       Executable code should be in Poly sections.");
                    break; // one warning per block is enough
                }
            }
        }
    }

    fn gen_put(&mut self, expr: &Expr, redirect: Option<&Redirect>) -> Result<(), String> {
        // Legacy `put x > "file"` / `put x >> "file"` handling was removed:
        // redirects are now only `put ... to "file"` (the Redirect field).

        let expr_str = self.gen_expr(expr)?;
        let spec = self.put_format_spec(expr);
        match redirect {
            Some(Redirect::Write(path)) => {
                let path_str = self.gen_expr(path)?;
                *self.needs_io_write.borrow_mut() = true;
                self.writeln_fmt(format_args!(
                    concat!(
                        "std::fs::write({}, format!(\"{}\\n\", {})).unwrap_or_else(|e| {{ eprintln!(\"Poly runtime er",
                        "ror: {{e}}\"); std::process::exit(1) }});",
                    ),
                    path_str, spec, expr_str
                ))?;
            }
            Some(Redirect::Append(path)) => {
                let path_str = self.gen_expr(path)?;
                *self.needs_io_write.borrow_mut() = true;
                self.writeln_fmt(format_args!(
                    concat!(
                        "{{ let mut f = std::fs::OpenOptions::new().append(true).create(true).open({}).unwrap_or_else",
                        "(|e| {{ eprintln!(\"Poly runtime error: {{e}}\"); std::process::exit(1) }}); writeln!(f, \"{",
                        "}\", {}).unwrap_or_else(|e| {{ eprintln!(\"Poly runtime error: {{e}}\"); std::process::exit(",
                        "1) }}); }}",
                    ),
                    path_str, spec, expr_str
                ))?;
            }
            Some(Redirect::Prepend(path)) => {
                let path_str = self.gen_expr(path)?;
                self.writeln_fmt(format_args!(
                    concat!(
                        "{{ let mut content = std::fs::read_to_string({})",
                        ".unwrap_or_else(|e| if e.kind() == std::io::ErrorKind::NotFound {{ String::new() }}",
                        " else {{ eprintln!(\"Poly runtime error: {{e}}\"); std::process::exit(1) }});",
                        " content.insert_str(0, &format!(\"{}\\n\", {}));",
                        " std::fs::write({}, content).unwrap_or_else(|e| {{ eprintln!(\"Poly runtime error: {{e}}\");",
                        " std::process::exit(1) }}); }}",
                    ),
                    path_str, spec, expr_str, path_str
                ))?;
            }
            None => {
                self.writeln_fmt(format_args!("println!(\"{}\", {});", spec, expr_str))?;
            }
        }
        Ok(())
    }

    fn gen_expr(&self, expr: &Expr) -> Result<String, String> {
        Ok(match expr {
            Expr::Literal(Literal::Int(value)) => self.gen_int_literal(value),
            Expr::Literal(Literal::Float(value)) => value.clone(),
            Expr::Literal(Literal::String(value))
            | Expr::Literal(Literal::UnicodeString(value)) => {
                format!("String::from({:?})", value)
            }
            Expr::Literal(Literal::Char(value)) => format!("{:?}", value),
            Expr::Literal(Literal::Bool(value)) => {
                // Avoid String allocation for boolean literals
                if *value {
                    "true".to_string()
                } else {
                    "false".to_string()
                }
            }
            Expr::Literal(Literal::Bytes(bytes)) => {
                let hex: Vec<String> = bytes.iter().map(|b| format!("0x{:02X}", b)).collect();
                format!("vec![{}]", hex.join(", "))
            }
            Expr::Identifier(name) => {
                if let Some(alias) = self
                    .pattern_aliases
                    .borrow()
                    .iter()
                    .rev()
                    .find_map(|aliases| aliases.get(name))
                {
                    alias.clone()
                } else if self.is_boxed_binding(name) {
                    format!("*{}", name)
                } else if self.string_constants.contains(name) {
                    format!("{}.to_string()", name)
                } else {
                    // Avoid clone when returning the name as-is (most common case)
                    match self.enum_variants.get(name) {
                        Some(qualified) => qualified.clone(),
                        None => name.clone(),
                    }
                }
            }
            Expr::BinaryOp { op, left, right } => {
                if matches!(op, BinaryOp::Power) {
                    return self.gen_power_expr(left, right);
                }
                let l = self.gen_expr(left)?;
                let r = self.gen_expr(right)?;
                if matches!(op, BinaryOp::Add)
                    && (self.is_string_expr(left) || self.is_string_expr(right))
                {
                    // Flatten the whole `a + b + c` chain into ONE `format!`
                    // call. Naive per-node `format!("{}{}", l, r)` nesting
                    // re-copies the accumulated prefix at every level, which
                    // makes long concatenations quadratic; a single flattened
                    // call copies each operand exactly once.
                    let mut operands = Vec::new();
                    self.collect_string_concat_operands(expr, &mut operands)?;
                    let specs = "{}".repeat(operands.len());
                    format!("format!(\"{}\", {})", specs, operands.join(", "))
                } else if self.is_float_valued_expr(left) || self.is_float_valued_expr(right) {
                    // Float arithmetic keeps plain operators (no wrapping,
                    // no 32-bit narrowing).
                    let op_str = self.gen_binary_op(op);
                    format!("({} {} {})", l, op_str, r)
                } else if self.is_u64_expr(left) || self.is_u64_expr(right) {
                    // Declared-`u64` involvement stays unsigned 64-bit: wrap
                    // two's complement, logical `>>`. This must precede the
                    // i64 coercion path, which would corrupt both (E0308 on
                    // assignment, arithmetic shift). Shifts of non-u64
                    // amounts keep plain operators — u64 receivers already
                    // anchor inference.
                    let op_str = self.gen_binary_op(op);
                    if matches!(op, BinaryOp::Shl | BinaryOp::Shr)
                        && !self.is_u64_expr(right)
                        && !self.is_int64_expr(right)
                    {
                        format!("(({}) {} ({}))", l, op_str, r)
                    } else {
                        format!(
                            "(({}) {} ({} as u64))",
                            l,
                            op_str,
                            self.gen_u64_operand(right)?
                        )
                    }
                } else if self.is_int64_expr(left) || self.is_int64_expr(right) {
                    // 64-bit involvement (declared-i64 variables or big
                    // literals): coerce both sides to i64 so the result keeps
                    // 64-bit precision and the literal isn't typed as i32.
                    // All four targets define i64 overflow as two's-complement
                    // wrap (the asm target's native behavior), so the Rust
                    // lowering wraps explicitly.
                    let func = match op {
                        BinaryOp::Add => "wrapping_add",
                        BinaryOp::Sub => "wrapping_sub",
                        BinaryOp::Mul => "wrapping_mul",
                        BinaryOp::Div => "wrapping_div", // i64::MIN / -1 panics on plain `/`
                        BinaryOp::Mod => "wrapping_rem",
                        _ => {
                            let op_str = self.gen_binary_op(op);
                            return Ok(format!("((({}) as i64) {} ({} as i64))", l, op_str, r));
                        }
                    };
                    format!("((({}) as i64).{func}(({}) as i64))", l, r)
                } else if let Some(wrapped) = self.wrap_arith_expr(op, left, right, &l, &r) {
                    wrapped
                } else if matches!(op, BinaryOp::Div | BinaryOp::Mod)
                    && self.is_proven_int_expr(left)
                    && self.is_proven_int_expr(right)
                {
                    // i32::MIN / -1 traps (SIGFPE); define div as INT_MIN and
                    // mod as 0 like the guarded C/asm targets. Requires proven
                    // int operands (see `is_proven_int_expr`).
                    let func = if matches!(op, BinaryOp::Div) {
                        "wrapping_div"
                    } else {
                        "wrapping_rem"
                    };
                    let l = self.suffix_i32_operand(left, &l);
                    let r = self.suffix_i32_operand(right, &r);
                    format!("(({}).{func}({}))", l, r)
                } else if matches!(op, BinaryOp::Shl | BinaryOp::Shr)
                    && self.is_proven_int_expr(left)
                {
                    // Shift amounts are masked mod 32, matching the x86
                    // hardware behavior the asm target inherits. `wrapping_shl`
                    // takes a u32 rhs; cast so i32 variable amounts still work.
                    let l = self.suffix_i32_operand(left, &l);
                    if matches!(op, BinaryOp::Shl) {
                        format!("(({}).wrapping_shl(({}) as u32))", l, r)
                    } else {
                        format!("(({}).wrapping_shr(({}) as u32))", l, r)
                    }
                } else {
                    let op_str = self.gen_binary_op(op);
                    format!("({} {} {})", l, op_str, r)
                }
            }
            Expr::UnaryOp { op, expr } => {
                let e = self.gen_expr(expr)?;
                let op_str = match op {
                    UnaryOp::Neg => "-",
                    UnaryOp::Not => "!",
                    UnaryOp::BitNot => "!",
                    UnaryOp::Deref => "*",
                };
                format!("({}{})", op_str, e)
            }
            Expr::Call { func, args } => {
                let func_str = self.gen_expr(func)?;
                let args_str: Vec<String> = args
                    .iter()
                    .map(|a| {
                        let rendered = self.gen_expr(a)?;
                        if let Expr::Identifier(name) = a {
                            if self.is_boxed_binding(name) {
                                return Ok(format!("({}).clone()", rendered));
                            }
                            if self.is_string_expr(a) {
                                return Ok(format!("{}.clone()", rendered));
                            }
                            if self.expression_type_name(a).is_some_and(|type_name| {
                                self.enum_variants.values().any(|qualified| {
                                    qualified.starts_with(&format!("{}::", type_name))
                                })
                            }) {
                                return Ok(format!("{}.clone()", rendered));
                            }
                        }
                        Ok(rendered)
                    })
                    .collect::<Result<Vec<String>, String>>()?;
                if let Expr::Identifier(name) = func.as_ref() {
                    if let Some(qualified) = self.enum_variants.get(name) {
                        let (enum_name, variant) = qualified
                            .split_once("::")
                            .map(|(e, v)| (e.to_string(), v.to_string()))
                            .unwrap_or_else(|| (String::new(), name.clone()));
                        let values = args_str
                            .iter()
                            .enumerate()
                            .map(|(index, value)| {
                                if self.recursive_enum_fields.contains(&(
                                    enum_name.clone(),
                                    variant.clone(),
                                    index,
                                )) {
                                    format!("Box::new({})", value)
                                } else {
                                    value.clone()
                                }
                            })
                            .collect::<Vec<_>>();
                        if let Some(fields) = self
                            .enum_struct_fields
                            .get(&(enum_name.clone(), variant.clone()))
                        {
                            let rendered = fields
                                .iter()
                                .zip(values.iter())
                                .map(|(field, value)| format!("{}: {}", field, value))
                                .collect::<Vec<_>>();
                            return Ok(format!("{} {{ {} }}", qualified, rendered.join(", ")));
                        }
                        return Ok(format!("{}({})", qualified, values.join(", ")));
                    }
                }
                match func_str.as_str() {
                    "open" if args.len() == 1 => {
                        // Lower to a buffered reader so `get_line`/`eof` can
                        // be implemented on top of `BufRead`.
                        *self.needs_bufread.borrow_mut() = true;
                        format!(
                            concat!(
                                "std::io::BufReader::new(std::fs::File::open({}).unwrap_or_else(|e| {{ eprintln!(\"Poly run",
                                "time error: {{e}}\"); std::process::exit(1) }}))",
                            ),
                            args_str.join(", ")
                        )
                    }
                    "str" | "to_string" if args.len() == 1 => {
                        format!("format!(\"{}\", {})", "{}", args_str[0])
                    }
                    "Error" if args.len() <= 1 => format!(
                        "Err({})",
                        args_str
                            .first()
                            .cloned()
                            .unwrap_or_else(|| "()".to_string())
                    ),
                    "max" if args.len() == 2 => {
                        format!(
                            "({}).max({})",
                            self.gen_numeric_arg(&args[0])?,
                            self.gen_numeric_arg(&args[1])?
                        )
                    }
                    "min" if args.len() == 2 => {
                        format!(
                            "({}).min({})",
                            self.gen_numeric_arg(&args[0])?,
                            self.gen_numeric_arg(&args[1])?
                        )
                    }
                    "abs" if args.len() == 1 => {
                        format!("({}).abs()", self.gen_numeric_arg(&args[0])?)
                    }
                    "sqrt" if args.len() == 1 => {
                        format!("({}).sqrt()", self.gen_numeric_arg(&args[0])?)
                    }
                    "pow" if args.len() == 2 => {
                        let base = self.gen_numeric_arg(&args[0])?;
                        let exponent = self.gen_numeric_arg(&args[1])?;
                        // Rust's integer `pow` takes a `u32` exponent and
                        // floats use `powf`, so adapt the Poly signature
                        // `pow(base, exponent)` to the matching method.
                        let base_is_float = match &args[0] {
                            Expr::Literal(Literal::Float(_)) => true,
                            Expr::UnaryOp {
                                op: UnaryOp::Neg,
                                expr,
                            } => matches!(expr.as_ref(), Expr::Literal(Literal::Float(_))),
                            _ => false,
                        };
                        if base_is_float {
                            format!("({}).powf({})", base, exponent)
                        } else {
                            format!("({}).pow({} as u32)", base, exponent)
                        }
                    }
                    "sleep" if args.len() == 1 => format!(
                        "std::thread::sleep(std::time::Duration::from_millis({} as u64))",
                        args_str[0]
                    ),
                    "delay" if args.len() == 1 => format!(
                        "tokio::time::sleep(std::time::Duration::from_millis({} as u64))",
                        args_str[0]
                    ),
                    "exit" if args.len() == 1 => {
                        format!("std::process::exit({})", args_str[0])
                    }
                    // `http_get` and `tcp_connect` are real (if minimal)
                    // tokio TCP implementations: `http_get` speaks a raw
                    // HTTP/1.1 GET and returns the response body, and
                    // `tcp_connect` establishes the connection and returns the
                    // peer address. `db_execute` runs the query against a
                    // shared in-memory SQLite database (rusqlite) and returns
                    // each row as a `|`-joined string of its `{:?}` values;
                    // the database persists across calls within one program.
                    "http_get" if args.len() == 1 => self.gen_http_get(&args_str[0]),
                    "tcp_connect" if args.len() == 1 => self.gen_tcp_connect(&args_str[0]),
                    "db_execute" if args.len() == 1 => self.gen_db_execute(&args_str[0]),
                    // Mini test-framework builtins: `assert(cond)` panics on
                    // failure (matching Rust's `assert!`), `pass(msg)` prints a
                    // PASS marker, and `fail(msg)` prints FAIL and exits
                    // non-zero so CI and scripts can detect the failure.
                    "assert" if args.len() == 1 => {
                        format!("assert!({}, \"assertion failed\")", args_str[0])
                    }
                    "pass" if args.len() == 1 => {
                        format!("{{ println!(\"[PASS] {{}}\", {}); }}", args_str[0])
                    }
                    "fail" if args.len() == 1 => {
                        format!(
                            "{{ println!(\"[FAIL] {{}}\", {}); std::process::exit(1); }}",
                            args_str[0]
                        )
                    }
                    "spawn_task" if args.len() == 1 => {
                        // `spawn <expr>` spawns a tokio task running the
                        // expression (which must be a future, e.g. an async
                        // call, `http_get(url)`, or `delay(ms)`).
                        format!("tokio::spawn({})", args_str[0])
                    }
                    _ => format!("{}({})", func_str, args_str.join(", ")),
                }
            }
            Expr::MethodCall {
                object,
                method,
                args,
            } => {
                if method == "await" {
                    let object_str = self.gen_expr(object)?;
                    return Ok(format!("{}.await", object_str));
                }
                let object_str = self.gen_expr(object)?;
                let args_str: Vec<String> = args
                    .iter()
                    .map(|a| self.gen_expr(a))
                    .collect::<Result<Vec<String>, String>>()?;
                match method.as_str() {
                    // Builtin `Timer` methods. `Timer.now()` captures the current
                    // wall-clock time (Unix epoch milliseconds, `i64`); reading it
                    // back via `t.epoch_ms()` is the identity on the captured value.
                    // `now` is matched on the AST (the receiver is the `Timer` type
                    // name, so its rendered form is ignored).
                    "now"
                        if matches!(object.as_ref(), Expr::Identifier(name) if name == "Timer") =>
                    {
                        "std::time::SystemTime::now()
                             .duration_since(std::time::UNIX_EPOCH)
                             .unwrap()
                             .as_millis() as i64"
                            .to_string()
                    }
                    "epoch_ms" if args.is_empty() => format!("({} as i64)", object_str),
                    "eof" => {
                        // `BufRead::fill_buf` peeks without consuming; an empty
                        // buffer (or a failed read) means end-of-file.
                        *self.needs_bufread.borrow_mut() = true;
                        format!(
                            "{{ {}.fill_buf().map(|buffer| buffer.is_empty()).unwrap_or(true) }}",
                            object_str
                        )
                    }
                    "get_line" => {
                        *self.needs_bufread.borrow_mut() = true;
                        format!(
                            concat!(
                                "{{ let mut __poly_line = String::new(); let _ = {}.read_line(&mut __poly_line).unwrap_or_e",
                                "lse(|e| {{ eprintln!(\"Poly runtime error: {{e}}\"); std::process::exit(1) }}); __poly_lin",
                                "e.trim_end().to_string() }}",
                            ),
                            object_str
                        )
                    }
                    "len" => format!("({}.len() as i32)", object_str),
                    "clear" if args.is_empty() => format!("{}.clear()", object_str),
                    // `pop` returns the last element; an empty vector yields
                    // the element default (0/false) instead of unwrapping an
                    // Option, matching the checker's non-Option `pop` type.
                    "pop" if args.is_empty() => format!(
                        "{{ let __poly_popped = {}.pop(); __poly_popped.unwrap_or_default() }}",
                        object_str
                    ),
                    "reserve" if args.len() == 1 => {
                        format!("{}.reserve({} as usize)", object_str, args_str[0])
                    }
                    // `xs.iter()` yields owned elements (`iter().cloned()`) so
                    // chained `map`/`filter`/`sum` and loop bindings see `T`
                    // instead of `&T`, matching the checker's element type.
                    "iter" if args.is_empty() => format!("{}.iter().cloned()", object_str),
                    // `.sum()` is generic in Rust, so annotate the element type
                    // when it is known (from the collection's declaration or an
                    // array literal); otherwise plain `.sum()` still works when
                    // the surrounding binding/argument pins the type.
                    "sum" if args.is_empty() => match self.vec_element_type_of(object) {
                        Some(element) => format!("{}.sum::<{}>()", object_str, element),
                        None => format!("{}.sum()", object_str),
                    },
                    // `.collect()` is generic over the collection type; `Vec<_>`
                    // pins it and lets the element be inferred from the chain.
                    "collect" if args.is_empty() => format!("{}.collect::<Vec<_>>()", object_str),
                    "contains" if args.len() == 1 && self.is_string_expr(object) => {
                        format!("{}.contains({}.as_str())", object_str, args_str[0])
                    }
                    "contains" if args.len() == 1 && self.is_set_expr(object) => {
                        format!("{}.contains(&{})", object_str, args_str[0])
                    }
                    "to_string" => {
                        // Floats take Display, not Debug: Rust's own
                        // `12.0_f64.to_string()` is "12", and the C
                        // (`poly_float_to_string`) and JS (`String(..)`)
                        // backends print "12" too. Debug would print "12.0".
                        if self.is_string_expr(object) || self.is_float_valued_expr(object) {
                            format!("{}.to_string()", object_str)
                        } else {
                            format!("format!(\"{{:?}}\", {})", object_str)
                        }
                    }
                    "pad_left" if args.len() == 1 => format!(
                        "format!(\"{{:>width$}}\", {}, width = {})",
                        object_str, args_str[0]
                    ),
                    "repeat" if args.len() == 1 => format!(
                        "{}.repeat({} as usize)",
                        object_str, args_str[0]
                    ),
                    "split" if args.len() == 1 => format!(
                        "{}.split({}.as_str()).map(|part| part.to_string()).collect::<Vec<String>>()",
                        object_str, args_str[0]
                    ),
                    "starts_with" | "ends_with"
                        if args.len() == 1 && self.is_string_expr(object) =>
                    {
                        format!("{}.{}({}.as_str())", object_str, method, args_str[0])
                    }
                    "replace" if args.len() == 2 => format!(
                        "{}.replace({}.as_str(), {}.as_str())",
                        object_str, args_str[0], args_str[1]
                    ),
                    // Higher-order methods iterate owned elements: `.chars()`
                    // for strings, `iter().cloned()` for vectors, so the
                    // receiver stays usable afterwards. When the receiver is
                    // already an iterator (from `.iter()`), the chain stays
                    // lazy and no prefix or `.collect()` is added.
                    "map" if args.len() == 1 => {
                        if self.is_iterator_expr(object) {
                            format!("{}.map({})", object_str, args_str[0])
                        } else {
                            let iter = if self.is_string_expr(object) {
                                "chars()"
                            } else {
                                "iter().cloned()"
                            };
                            format!(
                                "{}.{}.map({}).collect::<Vec<_>>()",
                                object_str, iter, args_str[0]
                            )
                        }
                    }
                    "reduce" if args.len() == 2 => {
                        let iter = if self.is_string_expr(object) {
                            "chars()"
                        } else {
                            "iter().cloned()"
                        };
                        format!(
                            "{}.{}.fold({}, {})",
                            object_str, iter, args_str[0], args_str[1]
                        )
                    }
                    "filter" if args.len() == 1 => {
                        if self.is_iterator_expr(object) {
                            format!("{}.filter({})", object_str, self.gen_filter_callback(&args[0])?)
                        } else {
                            let iter = if self.is_string_expr(object) {
                                "chars()"
                            } else {
                                "iter().cloned()"
                            };
                            format!(
                                "{}.{}.filter({}).collect::<Vec<_>>()",
                                object_str,
                                iter,
                                self.gen_filter_callback(&args[0])?
                            )
                        }
                    }
                    // `xs.join(sep)` concatenates string elements with the
                    // separator; Rust's slice `join` works on `Vec<String>`.
                    "join" if args.len() == 1 => format!(
                        "{}.join({}.as_str())",
                        object_str, args_str[0]
                    ),
                    "sort_by" if args.len() == 1 => format!(
                        "{{ let mut v = {}.clone(); v.sort_by({}); v }}",
                        object_str,
                        self.gen_sort_callback(&args[0])?
                    ),
                    // Map accessors borrow their keys: `HashMap::get(&key)`;
                    // Set `remove` borrows its element too. These must be
                    // matched before the generic Vec `get` arm, which the
                    // loose `is_vec_expr` heuristic also matches for Map- and
                    // Set-typed identifiers.
                    "get" | "contains_key" | "remove"
                        if args.len() == 1 && self.is_map_expr(object) =>
                    {
                        format!("{}.{}(&{})", object_str, method, args_str[0])
                    }
                    "remove" if args.len() == 1 && self.is_set_expr(object) => {
                        format!("{}.remove(&{})", object_str, args_str[0])
                    }
                    // Checked (non-panicking) indexing: `xs.get(i)` returns
                    // `Option<T>` for vectors and `Option<char>` for strings.
                    "get" if args.len() == 1 && self.is_vec_expr(object) => {
                        format!("{}.get({} as usize).cloned()", object_str, args_str[0])
                    }
                    "get" if args.len() == 1 && self.is_string_expr(object) => {
                        format!("{}.chars().nth({} as usize)", object_str, args_str[0])
                    }
                    // Result test-framework accessors.
                    "is_ok" if args.is_empty() => format!("{}.is_ok()", object_str),
                    "is_error" if args.is_empty() => format!("{}.is_err()", object_str),
                    "unwrap" if args.is_empty() => format!(concat!(
                        "{}.clone().expect(\"Poly unwrap() called on None or Err value\")",
                    ), object_str),
                    "unwrap_or" if args.len() == 1 => {
                        format!("{}.clone().unwrap_or({})", object_str, args_str[0])
                    }
                    // String methods that return `&str` in Rust (`trim`,
                    // `to_uppercase`-style transformations are already owned,
                    // but `trim` is not) are re-owned so the result matches the
                    // checker's `String` type.
                    _ if self.is_string_expr(object)
                        && matches!(method.as_str(), "trim") =>
                    {
                        format!("{}.trim().to_string()", object_str)
                    }
                    _ => format!("{}.{}({})", object_str, method, args_str.join(", ")),
                }
            }
            Expr::Index { object, index } => {
                let object_str = self.gen_expr(object)?;
                let index_str = self.gen_expr(index)?;
                if self.is_string_expr(object) {
                    format!(
                        "{}.chars().nth({} as usize).expect(\"string index out of bounds\")",
                        object_str, index_str
                    )
                } else if self.is_map_expr(object) {
                    format!(
                        "{}.get(&{}).map(|v| v.clone()).unwrap_or_default()",
                        object_str, index_str
                    )
                } else if self.index_is_proven_in_bounds(object, index) {
                    format!(
                        "(*unsafe {{ {}.get_unchecked(({}) as usize) }})",
                        object_str, index_str
                    )
                } else {
                    format!("{}[({}) as usize]", object_str, index_str)
                }
            }
            Expr::FieldAccess { object, field } => {
                format!("{}.{}", self.gen_expr(object)?, field)
            }
            Expr::TupleIndex { object, index } => {
                format!("{}.{}", self.gen_expr(object)?, index)
            }
            Expr::Parenthesized(expr) => format!("({})", self.gen_expr(expr)?),
            Expr::If {
                condition,
                then_block,
                else_block,
            } => {
                // The parser encodes `while` statements as an if-expression
                // without an else block. While loops nested inside other
                // blocks (match arms, if bodies, loop bodies) are rendered
                // through this expression path, so a real loop must be
                // emitted here too — otherwise the loop body would run once
                // like a plain `if`.
                if else_block.is_none() {
                    let cond = self.gen_expr(condition)?;
                    let mut result = format!("while {} {{\n", cond);
                    self.enter_scope();
                    for statement in then_block {
                        result.push_str(&format!("    {}\n", self.gen_statement_str(statement)?));
                    }
                    self.exit_scope();
                    result.push_str("}\n");
                    return Ok(result);
                }
                let cond = self.gen_expr(condition)?;
                let mut result = format!("if {} {{\n", cond);
                self.enter_scope();
                for (index, statement) in then_block.iter().enumerate() {
                    let generated = self.gen_statement_str(statement)?;
                    let generated = if index + 1 == then_block.len()
                        && !matches!(
                            statement,
                            Statement::Expression(Expr::MethodCall { method, .. })
                                if method == "await"
                        )
                        && matches!(statement, Statement::Expression(_))
                    {
                        generated.trim_end_matches(';').to_string()
                    } else {
                        generated
                    };
                    result.push_str(&format!("    {}\n", generated));
                }
                self.exit_scope();
                match else_block {
                    Some(else_block) if !else_block.is_empty() => {
                        result.push_str("} else {\n");
                        self.enter_scope();
                        for (index, statement) in else_block.iter().enumerate() {
                            let generated = self.gen_statement_str(statement)?;
                            let generated = if index + 1 == else_block.len()
                                && !matches!(
                                    statement,
                                    Statement::Expression(Expr::MethodCall { method, .. })
                                        if method == "await"
                                )
                                && matches!(statement, Statement::Expression(_))
                            {
                                generated.trim_end_matches(';').to_string()
                            } else {
                                generated
                            };
                            result.push_str(&format!("    {}\n", generated));
                        }
                        self.exit_scope();
                        result.push_str("}\n");
                    }
                    _ => result.push_str("}\n"),
                }
                result
            }
            Expr::Match { scrutinee, arms } => {
                let scrutinee_str = self.gen_expr(scrutinee)?;
                let scrutinee_str = if self.is_string_expr(scrutinee) {
                    format!("({}).as_str()", scrutinee_str)
                } else {
                    scrutinee_str
                };
                let mut result = format!("match {} {{\n", scrutinee_str);
                self.enter_scope();
                for arm in arms {
                    self.declare_pattern_float_bindings(&arm.pattern, scrutinee);
                    let (pattern_str, pattern_guards) =
                        self.gen_pattern_with_guards(&arm.pattern)?;
                    let mut boxed_bindings = HashSet::new();
                    self.collect_boxed_pattern_bindings(&arm.pattern, &mut boxed_bindings);
                    self.boxed_bindings.borrow_mut().push(boxed_bindings);
                    let mut aliases = HashMap::new();
                    self.collect_pattern_aliases(&arm.pattern, &mut aliases);
                    self.pattern_aliases.borrow_mut().push(aliases);
                    let body_str = match &arm.body {
                        MatchArmBody::Expression(expr) => self.gen_expr(expr)?,
                        MatchArmBody::Block(statements) => {
                            let mut block = String::from("{\n");
                            self.enter_scope();
                            for (index, statement) in statements.iter().enumerate() {
                                let generated = self.gen_statement_str(statement)?;
                                let generated = if index + 1 == statements.len()
                                    && matches!(statement, Statement::Expression(_))
                                {
                                    generated.trim_end_matches(';').to_string()
                                } else {
                                    generated
                                };
                                block.push_str(&format!("        {}\n", generated));
                            }
                            self.exit_scope();
                            block.push_str("    }");
                            block
                        }
                    };
                    let body_str = body_str.trim_end_matches(';').to_string();
                    let mut guards = pattern_guards;
                    if let Some(guard) = &arm.guard {
                        guards.push(self.gen_expr(guard)?);
                    }
                    if guards.is_empty() {
                        result.push_str(&format!("    {} => {},\n", pattern_str, body_str));
                    } else {
                        result.push_str(&format!(
                            "    {} if {} => {},\n",
                            pattern_str,
                            guards.join(" && "),
                            body_str
                        ));
                    }
                    self.pattern_aliases.borrow_mut().pop();
                    self.boxed_bindings.borrow_mut().pop();
                }
                self.exit_scope();
                result.push('}');
                result
            }
            Expr::Closure { params, body } => {
                let mut untyped_params: Vec<String> = Vec::new();
                for p in params.iter() {
                    if self.gen_type(&p.ty)? == "_" {
                        untyped_params.push(p.name.clone());
                    }
                }
                let params_str: Vec<String> = params
                    .iter()
                    .map(|p| {
                        let ty = self.gen_type(&p.ty)?;
                        Ok(if ty == "_" {
                            p.name.clone()
                        } else if p.name == "self" {
                            format!("mut self: {}", ty)
                        } else {
                            format!("{}: {}", p.name, ty)
                        })
                    })
                    .collect::<Result<Vec<String>, String>>()?;
                let prefix = if *self.closure_move.borrow() {
                    "move "
                } else {
                    ""
                };
                // Untyped closure parameters would otherwise leave the body's
                // wrapping_* method calls type-ambiguous (E0282). Anchor them
                // to the default int width by casting reads of the parameter.
                let body_str = if untyped_params.is_empty() {
                    self.gen_expr(body)?
                } else {
                    self.with_untyped_param_casts(&untyped_params, |codegen| {
                        codegen.gen_expr(body)
                    })?
                };
                format!("{}|{}| {}", prefix, params_str.join(", "), body_str)
            }
            Expr::Array(elements) => {
                let elems: Vec<String> = elements
                    .iter()
                    .map(|e| self.gen_expr(e))
                    .collect::<Result<Vec<String>, String>>()?;
                format!("vec![{}]", elems.join(", "))
            }
            Expr::Tuple(elements) => {
                let elems: Vec<String> = elements
                    .iter()
                    .map(|e| self.gen_expr(e))
                    .collect::<Result<Vec<String>, String>>()?;
                format!("({})", elems.join(", "))
            }
            Expr::Struct { name, fields } => {
                let field_strs: Vec<String> = fields
                    .iter()
                    .map(|(name, value)| {
                        self.gen_expr(value)
                            .map(|rendered| format!("{}: {}", name, rendered))
                    })
                    .collect::<Result<Vec<String>, String>>()?;
                format!("{} {{ {} }}", name, field_strs.join(", "))
            }
            Expr::Enum {
                enum_name,
                variant,
                data,
            } => {
                let qualified = if enum_name.is_empty() {
                    match variant.as_str() {
                        "Error" => "Err".to_string(),
                        "Timeout" => "Err".to_string(),
                        _ => self
                            .enum_variants
                            .get(variant)
                            .cloned()
                            .unwrap_or_else(|| variant.clone()),
                    }
                } else {
                    format!("{}::{}", enum_name, variant)
                };
                match data {
                    Some(args) => {
                        let args_str: Vec<String> = args
                            .iter()
                            .enumerate()
                            .map(|(index, arg)| {
                                let value = self.gen_expr(arg)?;
                                let resolved = if enum_name.is_empty() {
                                    qualified.split_once("::").map(|(name, _)| name.to_string())
                                } else {
                                    Some(enum_name.clone())
                                };
                                Ok(
                                    if resolved.is_some_and(|name| {
                                        self.recursive_enum_fields.contains(&(
                                            name,
                                            variant.clone(),
                                            index,
                                        ))
                                    }) {
                                        format!("Box::new({})", value)
                                    } else {
                                        value
                                    },
                                )
                            })
                            .collect::<Result<Vec<String>, String>>()?;
                        let resolved = if enum_name.is_empty() {
                            qualified.split_once("::").map(|(name, _)| name.to_string())
                        } else {
                            Some(enum_name.clone())
                        };
                        if let Some(resolved) = resolved {
                            if let Some(fields) = self
                                .enum_struct_fields
                                .get(&(resolved.clone(), variant.clone()))
                            {
                                let values = fields
                                    .iter()
                                    .zip(args_str.iter())
                                    .map(|(field, value)| format!("{}: {}", field, value))
                                    .collect::<Vec<_>>();
                                return Ok(format!("{} {{ {} }}", qualified, values.join(", ")));
                            }
                        }
                        format!("{}({})", qualified, args_str.join(", "))
                    }
                    None => qualified,
                }
            }
            Expr::Range {
                start,
                end,
                inclusive,
            } => {
                let s = self.gen_expr(start)?;
                let e = self.gen_expr(end)?;
                if *inclusive {
                    format!("{}..={}", s, e)
                } else {
                    format!("{}..{}", s, e)
                }
            }
            Expr::LoopRange {
                variable,
                ranges,
                body,
            } => self.gen_loop_range(variable, ranges, body)?,
            Expr::ForLoop {
                variable,
                iterable,
                body,
            } => self.gen_for_loop(variable, iterable, body)?,
            Expr::InfiniteLoop(body) => {
                let mut result = "loop {\n".to_string();
                for statement in body {
                    result.push_str(&format!("    {}\n", self.gen_statement_str(statement)?));
                }
                result.push('}');
                result
            }
            Expr::WhileLoop { condition, body } => {
                let mut result = format!("while {} {{\n", self.gen_expr(condition)?);
                for statement in body {
                    result.push_str(&format!("    {}\n", self.gen_statement_str(statement)?));
                }
                result.push('}');
                result
            }
            Expr::Try(expr) => format!("{}?", self.gen_expr(expr)?),
            Expr::As { expr, ty } => {
                format!("{} as {}", self.gen_expr(expr)?, self.gen_type(ty)?)
            }
            Expr::Get(get) => self.gen_get(get)?,
            Expr::UnsafeBlock(statements) => {
                let mut result = "unsafe {\n".to_string();
                for statement in statements {
                    result.push_str(&format!("    {}\n", self.gen_statement_str(statement)?));
                }
                result.push('}');
                result
            }
        })
    }

    /// Renders `expr` with reads of the given untyped closure parameters cast
    /// to `i32`, anchoring inference so wrapping method calls type-check.
    fn with_untyped_param_casts(
        &self,
        params: &[String],
        render: impl FnOnce(&Self) -> Result<String, String>,
    ) -> Result<String, String> {
        self.untyped_closure_params
            .borrow_mut()
            .push(params.to_vec());
        let result = render(self);
        self.untyped_closure_params.borrow_mut().pop();
        result
    }

    /// Structurally int-classified expression (no float involvement). Used to
    /// decide whether an inferred-typed declaration should anchor to `i32`.
    fn is_int_classified(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Literal(Literal::Int(_)) => true,
            Expr::Literal(Literal::Float(_)) => false,
            Expr::Literal(_) => false,
            Expr::Parenthesized(inner) => self.is_int_classified(inner),
            Expr::UnaryOp {
                op: UnaryOp::Neg,
                expr,
            } => self.is_int_classified(expr),
            Expr::BinaryOp { op, left, right } => {
                matches!(
                    op,
                    BinaryOp::Add
                        | BinaryOp::Sub
                        | BinaryOp::Mul
                        | BinaryOp::Div
                        | BinaryOp::Mod
                        | BinaryOp::Power
                        | BinaryOp::BitAnd
                        | BinaryOp::BitOr
                        | BinaryOp::BitXor
                        | BinaryOp::Shl
                        | BinaryOp::Shr
                ) && self.is_int_classified(left)
                    && self.is_int_classified(right)
            }
            _ => false,
        }
    }

    /// True when the expression is float-valued (structural or via the known
    /// type of an identifier). The wrapping path must not capture floats.
    fn is_float_valued_expr(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Literal(Literal::Float(_)) => true,
            Expr::Literal(Literal::Int(_)) => false,
            Expr::Literal(_) => false,
            Expr::Parenthesized(inner) => self.is_float_valued_expr(inner),
            Expr::UnaryOp {
                op: UnaryOp::Neg,
                expr,
            } => self.is_float_valued_expr(expr),
            Expr::BinaryOp { op, left, right } => {
                if matches!(
                    op,
                    BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod
                ) {
                    self.is_float_valued_expr(left) || self.is_float_valued_expr(right)
                } else {
                    false
                }
            }
            Expr::Identifier(name) => self
                .type_scopes
                .borrow()
                .iter()
                .rev()
                .find_map(|scope| scope.get(name).cloned())
                .is_some_and(|ty| ty == "f64" || ty == "f32"),
            _ => false,
        }
    }

    /// Register the float payload types a match pattern binds (`Rect(w, h)`,
    /// `Ok(answer)`) in `type_scopes`, so `is_float_valued_expr` treats those
    /// names as `f64`. Without this, `.to_string()` on a match-bound float
    /// lowered to Debug formatting (`12.0`) instead of Display (`12`),
    /// diverging from Rust's own `f64::to_string` and from the C/JS targets.
    fn declare_pattern_float_bindings(&self, pattern: &Pattern, scrutinee: &Expr) {
        let Pattern::Enum {
            enum_name,
            variant,
            inner,
        } = pattern
        else {
            return;
        };
        let Some(inner) = inner else { return };
        let payloads = self.pattern_payload_types(enum_name, variant, scrutinee);
        for (binding, payload) in inner.iter().zip(payloads.iter()) {
            self.declare_pattern_binding_type(binding, payload);
        }
    }

    /// Payload types one enum pattern binds: the scrutinee's `Result<T, E>`
    /// generics for `Ok(..)`/`Error(..)` arms, otherwise the variant's
    /// declared field types.
    fn pattern_payload_types(&self, enum_name: &str, variant: &str, scrutinee: &Expr) -> Vec<Type> {
        if matches!(variant, "Ok" | "Error") {
            if let Some((ok, err)) = self.result_scrutinee_payloads(scrutinee) {
                return if variant == "Ok" { vec![ok] } else { vec![err] };
            }
        }
        self.enum_payload_types(enum_name, variant)
            .cloned()
            .unwrap_or_default()
    }

    /// The `Result<T, E>` payload types of a scrutinee that calls a function
    /// annotated `Result<T, E>` (e.g. `match divide(10.0, 2.0)`).
    fn result_scrutinee_payloads(&self, scrutinee: &Expr) -> Option<(Type, Type)> {
        let expr = match scrutinee {
            Expr::Parenthesized(inner) => inner.as_ref(),
            other => other,
        };
        let Expr::Call { func, .. } = expr else {
            return None;
        };
        let Expr::Identifier(name) = func.as_ref() else {
            return None;
        };
        match self.function_return_types.get(name)? {
            Type::Result(ok, err) => Some(((**ok).clone(), (**err).clone())),
            Type::Generic {
                name: generic,
                args,
            } if generic == "Result" && args.len() == 2 => Some((args[0].clone(), args[1].clone())),
            _ => None,
        }
    }

    /// Field types of an enum variant, qualified by the pattern's enum name
    /// when present (`Shape::Rect(..)`) and by the bare variant name for
    /// unqualified patterns (`Rect(..)`), mirroring `enum_variants`.
    fn enum_payload_types(&self, enum_name: &str, variant: &str) -> Option<&Vec<Type>> {
        if !enum_name.is_empty() {
            let qualified = format!("{enum_name}::{variant}");
            if self.enum_variants.get(variant).map(String::as_str) != Some(qualified.as_str()) {
                return None;
            }
        }
        self.variant_payload_types.get(variant)
    }

    /// Register one pattern binding when its payload type is a float.
    fn declare_pattern_binding_type(&self, pattern: &Pattern, payload: &Type) {
        match pattern {
            Pattern::Identifier(name) => {
                if let Ok(rendered) = self.gen_type(payload) {
                    if matches!(rendered.as_str(), "f64" | "f32") {
                        self.declare_type(name.clone(), rendered);
                    }
                }
            }
            Pattern::Binding { name, pattern } => {
                self.declare_pattern_binding_type(&Pattern::Identifier(name.clone()), payload);
                self.declare_pattern_binding_type(pattern, payload);
            }
            Pattern::Tuple(patterns) => {
                if let Type::Tuple(types) = payload {
                    for (binding, ty) in patterns.iter().zip(types.iter()) {
                        self.declare_pattern_binding_type(binding, ty);
                    }
                }
            }
            _ => {}
        }
    }

    /// Render an expression anchoring bare integer literals to `i32` so an
    /// inferred-typed declaration (`var x := 10`) becomes concretely `i32`
    /// and can later take `wrapping_*` method calls (E0689).
    fn render_anchored_int(&self, expr: &Expr) -> Result<String, String> {
        Ok(match expr {
            Expr::Literal(Literal::Int(v)) => format!("{}_i32", int_literal_text(v)),
            Expr::Parenthesized(inner) => format!("({})", self.render_anchored_int(inner)?),
            Expr::UnaryOp {
                op: UnaryOp::Neg,
                expr,
            } => {
                format!("(-{})", self.render_anchored_int(expr)?)
            }
            Expr::BinaryOp {
                op: BinaryOp::Power,
                left,
                right,
            } => {
                // Power is a method call, not an infix operator; keep the
                // int-literal anchoring semantics of the operands.
                self.gen_power_expr(left, right)?
            }
            Expr::BinaryOp { op, left, right } => {
                let op_str = self.gen_binary_op(op);
                format!(
                    "({} {} {})",
                    self.render_anchored_int(left)?,
                    op_str,
                    self.render_anchored_int(right)?
                )
            }
            // Tuple literals: anchor int-classified elements so element
            // assignment (`nums.1 := nums.1 + 1`) has a concrete type; bool,
            // float, and string elements already have definite types.
            Expr::Tuple(elements) => {
                let rendered: Vec<String> = elements
                    .iter()
                    .map(|element| {
                        if self.is_int_classified(element) && !self.is_float_valued_expr(element) {
                            self.render_anchored_int(element)
                        } else {
                            self.gen_expr(element)
                        }
                    })
                    .collect::<Result<Vec<String>, String>>()?;
                format!("({})", rendered.join(", "))
            }
            other => self.gen_expr(other)?,
        })
    }

    /// Render an integer literal for expression position. Rust types unsuffixed
    /// literals by inference and defaults standalone big values to i32 (E3028),
    /// while Poly's other targets keep declared-`i64` values 64-bit — so any
    /// literal outside the i32 range gets an explicit `i64` suffix (or `u64`
    /// inside a `u64` context, where the value may exceed i64's range).
    fn gen_int_literal(&self, value: &str) -> String {
        // Normalise to plain decimal first: Rust happens to understand
        // `0x`/`0b`/`0o` and reads `010` as decimal ten, but every other
        // target and every width decision below must agree on the same
        // number, so decimal is the canonical emitted form.
        let text = int_literal_text(value);
        match parse_int_literal_i64(value) {
            Some(v) if (i32::MIN as i64..=i32::MAX as i64).contains(&v) => text,
            Some(_) if self.u64_context.get() => format!("{text}_u64"),
            Some(_) => format!("{text}_i64"),
            // Literals beyond i64 (u64-level magnitudes) render unsuffixed;
            // Rust still types them by context, matching the C target.
            None => text,
        }
    }

    /// True when the expression involves a declared-`u64` variable (or a big
    /// literal inside a `u64` context): its arithmetic must stay *unsigned*
    /// 64-bit — logical `>>`, u64 wrap — which the signed i64-coercion path
    /// would corrupt (E0308 on assignment, arithmetic shift on `>>`).
    fn is_u64_expr(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Identifier(name) => self
                .type_scopes
                .borrow()
                .iter()
                .rev()
                .find_map(|scope| scope.get(name).cloned())
                .is_some_and(|ty| ty == "u64"),
            Expr::Literal(Literal::Int(value)) => {
                self.u64_context.get()
                    && match parse_int_literal_i64(value) {
                        Some(v) => !(i32::MIN as i64..=i32::MAX as i64).contains(&v),
                        None => true,
                    }
            }
            Expr::Parenthesized(inner) => self.is_u64_expr(inner),
            Expr::UnaryOp {
                op: UnaryOp::Neg,
                expr,
            } => self.is_u64_expr(expr),
            Expr::BinaryOp { op, left, right } => {
                matches!(
                    op,
                    BinaryOp::Add
                        | BinaryOp::Sub
                        | BinaryOp::Mul
                        | BinaryOp::Div
                        | BinaryOp::Mod
                        | BinaryOp::Power
                        | BinaryOp::BitAnd
                        | BinaryOp::BitOr
                        | BinaryOp::BitXor
                        | BinaryOp::Shl
                        | BinaryOp::Shr
                ) && (self.is_u64_expr(left) || self.is_u64_expr(right))
            }
            _ => false,
        }
    }

    /// Render one operand of a u64-context operation, coercing to `u64`.
    /// Bare literals keep their context-driven suffix (`1_u64`), so a plain
    /// `(1)` would still infer correctly — but the explicit cast keeps mixed
    /// expressions (u64 var with i32 variable) unambiguous.
    fn gen_u64_operand(&self, expr: &Expr) -> Result<String, String> {
        let rendered = self.gen_expr(expr)?;
        Ok(if matches!(expr, Expr::Literal(Literal::Int(_))) {
            rendered // already suffixed `_u64` by the u64 context
        } else {
            format!("({}) as u64", rendered)
        })
    }

    /// True when the expression is known to be a 64-bit value: a declared
    /// `i64` variable, or an integer literal outside the i32 range (the C
    /// target promotes such literals to `long`, so the other targets must
    /// stay 64-bit too).
    fn is_int64_expr(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Identifier(name) => {
                // The scoped declaration wins over the generator-wide
                // `int64_variables` set: a local `var g i32` must not inherit
                // 64-bit-ness from an outer/global `var g u64` (tetris has
                // exactly that collision). u64 is classified by
                // `is_u64_expr`; treating it as i64 here would coerce
                // through signed casts.
                if let Some(ty) = self
                    .type_scopes
                    .borrow()
                    .iter()
                    .rev()
                    .find_map(|scope| scope.get(name).cloned())
                {
                    return ty == "i64";
                }
                self.int64_variables.borrow().contains(name)
            }
            Expr::Literal(Literal::Int(value)) => match parse_int_literal_i64(value) {
                Some(v) => !(i32::MIN as i64..=i32::MAX as i64).contains(&v),
                None => true,
            },
            Expr::Parenthesized(inner) => self.is_int64_expr(inner),
            Expr::UnaryOp {
                op: UnaryOp::Neg,
                expr,
            } => self.is_int64_expr(expr),
            // Arithmetic involving a 64-bit operand lowers to the i64-coercion
            // path, so its result is 64-bit too (subtree recursion keeps the
            // enclosing operation from re-narrowing it to i32).
            Expr::BinaryOp { op, left, right } => {
                // Power is value-true to its base only, not to either
                // operand: `2 ^ 40` an i64 declaration must keep 64-bit
                // result precision, but the base (2) is ordinary i32-class
                // — so classify by the base operand, not by either side.
                match op {
                    BinaryOp::Power => self.is_int64_expr(left),
                    _ => {
                        matches!(
                            op,
                            BinaryOp::Add
                                | BinaryOp::Sub
                                | BinaryOp::Mul
                                | BinaryOp::Div
                                | BinaryOp::Mod
                        ) && (self.is_int64_expr(left) || self.is_int64_expr(right))
                    }
                }
            }
            _ => false,
        }
    }

    /// True when the receiver is concretely a default-width integer *in the
    /// emitted Rust*: an i32-range literal (rendered `_i32`-suffixed) or a
    /// variable codegen registered under a narrow int type. Inferred-numeric
    /// sites (loop variables, match pattern bindings, untyped closure
    /// re-bindings) return `false` — rustc cannot anchor a method call on an
    /// ambiguous receiver there (E0689), and the binding may not even be an
    /// integer (E0599 on `f64`), so arithmetic falls back to plain operators,
    /// which are inference-agnostic.
    fn is_proven_int_expr(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Literal(Literal::Int(value)) => match parse_int_literal_i64(value) {
                Some(v) => (i32::MIN as i64..=i32::MAX as i64).contains(&v),
                None => false, // out-of-i32 literals take the i64 path
            },
            Expr::Identifier(name) => self
                .type_scopes
                .borrow()
                .iter()
                .rev()
                .find_map(|scope| scope.get(name).cloned())
                .is_some_and(|ty| {
                    matches!(ty.as_str(), "i8" | "i16" | "i32" | "u8" | "u16" | "u32")
                }),
            Expr::Parenthesized(inner) => self.is_proven_int_expr(inner),
            _ => false,
        }
    }

    /// Default-width (`i32`) integer arithmetic is defined to wrap with
    /// two's-complement semantics on every target. Rust debug builds deny
    /// overflow, so its lowering must use the explicit wrapping ops; the C
    /// and asm targets already wrap naturally. Only `+`/`-`/`*` fold into
    /// this helper — division/modulo keep their own paths. Declared-`i64`
    /// operands keep exact 64-bit arithmetic.
    ///
    /// Wrapping ops are emitted only when *both* operands are provably
    /// integer in the emitted Rust (`is_proven_int_expr`); otherwise the
    /// plain operator renders and rustc infers the operand types (loop
    /// variables are `u32`, pattern bindings can be `f64`).
    fn wrap_arith_expr(
        &self,
        op: &BinaryOp,
        left_expr: &Expr,
        right_expr: &Expr,
        left: &str,
        right: &str,
    ) -> Option<String> {
        let func = match op {
            BinaryOp::Add => "wrapping_add",
            BinaryOp::Sub => "wrapping_sub",
            BinaryOp::Mul => "wrapping_mul",
            _ => return None,
        };
        if self.is_int64_expr(left_expr) && self.is_int64_expr(right_expr) {
            return None; // declared-i64 arithmetic stays exact 64-bit
        }
        if self.is_float_valued_expr(left_expr) || self.is_float_valued_expr(right_expr) {
            return None; // float arithmetic keeps plain `+`/`-`/`*`
        }
        if !self.is_proven_int_expr(left_expr) || !self.is_proven_int_expr(right_expr) {
            return None; // inference-agnostic sites keep plain operators
        }
        // A bare literal has no inference anchor for the method call (E0689),
        // so literal operands carry an explicit _i32 suffix here. Parenthesized
        // literals are equally bare (`(2147483647).wrapping_add(1)`), so they
        // are unwrapped and suffixed too.
        let l = self.suffix_i32_operand(left_expr, left);
        let r = self.suffix_i32_operand(right_expr, right);
        Some(format!("({}).{func}({})", l, r))
    }

    /// Suffix a literal operand with `_i32` when it is in i32 range; unwrap
    /// parenthesized/negated literal shells first.
    fn suffix_i32_operand(&self, e: &Expr, rendered: &str) -> String {
        match e {
            Expr::Literal(Literal::Int(v)) => match parse_int_literal_i64(v) {
                Some(x) if (i32::MIN as i64..=i32::MAX as i64).contains(&x) => {
                    format!("{}_i32", int_literal_text(v))
                }
                _ => rendered.to_string(),
            },
            Expr::Parenthesized(inner) => self.suffix_i32_operand(inner, rendered),
            Expr::UnaryOp {
                op: UnaryOp::Neg,
                expr,
            } => match expr.as_ref() {
                // Keep the sign: `-2` must suffix to `-2_i32`, not `2_i32`.
                Expr::Literal(Literal::Int(v)) => match parse_int_literal_i64(v) {
                    Some(x) if (i32::MIN as i64..=i32::MAX as i64).contains(&x) => {
                        format!("-{}_i32", int_literal_text(v))
                    }
                    _ => rendered.to_string(),
                },
                inner => self.suffix_i32_operand(inner, rendered),
            },
            _ => rendered.to_string(),
        }
    }

    /// Render a numeric argument for `abs`/`sqrt`/`pow`/`min`/`max`. Plain
    /// literals are ambiguous in Rust (`(-42).abs()` is E0689), so annotate
    /// them with their inferred type; other expressions (variables, calls)
    /// already carry a concrete type.
    fn gen_numeric_arg(&self, expr: &Expr) -> Result<String, String> {
        Ok(match expr {
            Expr::Literal(Literal::Int(value)) => {
                format!("{}_i32", int_literal_text(value))
            }
            Expr::Literal(Literal::Float(value)) => format!("{value}_f64"),
            Expr::UnaryOp {
                op: UnaryOp::Neg,
                expr,
            } => match expr.as_ref() {
                Expr::Literal(Literal::Int(value)) => {
                    format!("-{}_i32", int_literal_text(value))
                }
                Expr::Literal(Literal::Float(value)) => format!("-{value}_f64"),
                _ => self.gen_expr(expr)?,
            },
            _ => self.gen_expr(expr)?,
        })
    }

    /// Absolute value of a loop step expression (`-2` -> `2`), used by the
    /// reversed-step iterator lowering.
    fn gen_step_magnitude(&self, step: &Expr) -> Result<String, String> {
        Ok(match step {
            Expr::UnaryOp {
                op: UnaryOp::Neg,
                expr,
            } => self.gen_expr(expr)?,
            Expr::Literal(Literal::Int(value)) => {
                int_literal_text(value.strip_prefix('-').unwrap_or(value))
            }
            other => self.gen_expr(other)?,
        })
    }

    /// Render `for variable in iterable { body }` with the loop variable
    /// carrying the element type of the iterable.
    fn gen_for_loop(
        &self,
        variable: &str,
        iterable: &Expr,
        body: &[Statement],
    ) -> Result<String, String> {
        let mut result = String::new();
        // Iterate by value (`iter().cloned()`) so `for x in collection` binds
        // the element type `T` (matching the checker) while still borrowing
        // the collection instead of moving it (so it stays usable after the
        // loop). Plain ranges such as `0..10` do not support `.iter()`, so
        // leave them untouched. The logic mirrors the collection-loop
        // lowering in `gen_loop_range`: strings iterate via `.chars()`, and
        // temporaries (array literals, method results) are consumed directly.
        let iterator = if self.is_string_expr(iterable) {
            format!("{}.chars()", self.gen_expr(iterable)?)
        } else {
            match iterable {
                Expr::Range { .. } => self.gen_expr(iterable)?,
                Expr::MethodCall {
                    object,
                    method,
                    args,
                    ..
                } => {
                    let object_str = self.gen_expr(object)?;
                    if method == "enumerate" && args.is_empty() {
                        if self.is_string_expr(object) {
                            format!("{}.chars().enumerate()", object_str)
                        } else if self.is_iterator_expr(object) {
                            format!("{}.enumerate()", object_str)
                        } else {
                            format!("{}.iter().cloned().enumerate()", object_str)
                        }
                    } else {
                        // Method results (map/filter/split/...) are owned
                        // temporaries and can be consumed directly.
                        self.gen_expr(iterable)?
                    }
                }
                Expr::Identifier(_) => format!("{}.iter().cloned()", self.gen_expr(iterable)?),
                Expr::Array(_) => self.gen_expr(iterable)?,
                _ => format!("[{}]", self.gen_expr(iterable)?),
            }
        };
        result.push_str(&format!("for {} in {} {{\n", variable, iterator));
        self.enter_scope();
        for statement in body {
            result.push_str(&format!("    {}\n", self.gen_statement_str(statement)?));
        }
        self.exit_scope();
        result.push('}');
        Ok(result)
    }

    fn gen_loop_range(
        &self,
        variable: &str,
        ranges: &[LoopRangePart],
        body: &[Statement],
    ) -> Result<String, String> {
        let mut result = String::with_capacity(128);
        let mut loop_facts_pushed = false;
        if ranges.len() == 1 {
            match &ranges[0] {
                LoopRangePart::Range {
                    start,
                    end,
                    inclusive: _,
                    step,
                } => {
                    let s = self.gen_expr(start)?;
                    let e = self.gen_expr(end)?;
                    // Poly loop ranges include both endpoints, unlike ordinary
                    // Poly/Rust range expressions.
                    let range = format!("{}..={}", s, e);
                    let iterator = if let Some(step) = step {
                        let is_negative = matches!(
                            step,
                            Expr::UnaryOp {
                                op: UnaryOp::Neg,
                                ..
                            }
                        ) || matches!(step, Expr::Literal(Literal::Int(value)) if value.starts_with('-'));
                        let is_literal = matches!(step, Expr::Literal(Literal::Int(_)))
                            || matches!(
                                step,
                                Expr::UnaryOp {
                                    op: UnaryOp::Neg,
                                    expr,
                                } if matches!(expr.as_ref(), Expr::Literal(Literal::Int(_)))
                            );
                        if is_negative && is_literal {
                            format!(
                                "({}..={}).rev().step_by({} as usize)",
                                e,
                                s,
                                self.gen_step_magnitude(step)?
                            )
                        } else if is_literal {
                            format!("({}).step_by({} as usize)", range, self.gen_expr(step)?)
                        } else {
                            // A runtime step may be negative, and since Poly
                            // ranges are inclusive the step's sign also picks
                            // the terminating bound. The step is snapshotted
                            // once at loop entry (matching the c/js/asm step
                            // slots), then the iterator re-enters the matching
                            // direction's sequence from each visited value. A
                            // zero step yields nothing, so the loop
                            // terminates.
                            let step_str = self.gen_expr(step)?;
                            format!(
                                concat!(
                                    "{{ let __poly_st = ({step_str}); std::iter::once({s}).flat_map(move |__poly_sv| -> Box",
                                    "<dyn Iterator<Item = _>> {{ if __poly_st > 0 && __poly_sv <= {e} {{ Box::new(({s}..={e",
                                    "}).step_by(__poly_st as usize).skip(((__poly_sv - {s}) as usize) / (__poly_st as usize",
                                    "))) }} else if __poly_st < 0 && __poly_sv >= {e} {{ Box::new(({e}..={s}).rev().step_by",
                                    "((-(__poly_st)) as usize).skip((({s} - __poly_sv) as usize) / ((-(__poly_st)) as usize",
                                    "))) }} else {{ Box::new(std::iter::empty()) }} }}) }}",
                                ),
                                s = s,
                                e = e,
                                step_str = step_str
                            )
                        }
                    } else {
                        range
                    };
                    use std::fmt::Write;
                    writeln!(result, "for {} in {} {{", variable, iterator)
                        .map_err(|e| e.to_string())?;
                    if step.is_none() {
                        if let Some(facts) =
                            self.loop_range_bounds_facts(variable, start, end, body)
                        {
                            self.active_loop_facts.borrow_mut().push(facts);
                            loop_facts_pushed = true;
                        }
                    }
                }
                LoopRangePart::Value(value) => {
                    // Collection loops iterate by value (`iter().cloned()`) so
                    // the loop variable has the element type `T` (matching the
                    // checker) while the collection stays usable afterwards:
                    // `loop: item in items` lowers to
                    // `for item in items.iter().cloned()`, and
                    // `loop: (a, b) in items.enumerate()` borrows the receiver
                    // too. Strings iterate via `.chars()`, and temporaries
                    // (array literals, method results such as
                    // `map`/`filter`/`split`) can be consumed directly.
                    let iterator = if self.is_string_expr(value) {
                        format!("{}.chars()", self.gen_expr(value)?)
                    } else if let Expr::MethodCall {
                        object,
                        method,
                        args,
                        ..
                    } = value.as_ref()
                    {
                        let object_str = self.gen_expr(object)?;
                        if method == "enumerate" && args.is_empty() {
                            if self.is_string_expr(object) {
                                format!("{}.chars().enumerate()", object_str)
                            } else if self.is_iterator_expr(object) {
                                format!("{}.enumerate()", object_str)
                            } else {
                                format!("{}.iter().cloned().enumerate()", object_str)
                            }
                        } else {
                            self.gen_expr(value)?
                        }
                    } else if matches!(value.as_ref(), Expr::Identifier(_)) {
                        format!("{}.iter().cloned()", self.gen_expr(value)?)
                    } else if matches!(value.as_ref(), Expr::Array(_)) {
                        self.gen_expr(value)?
                    } else {
                        format!("[{}]", self.gen_expr(value)?)
                    };
                    use std::fmt::Write;
                    writeln!(result, "for {} in {} {{", variable, iterator)
                        .map_err(|e| e.to_string())?;
                }
            }
        } else {
            let mut iterators = Vec::new();
            for part in ranges {
                match part {
                    LoopRangePart::Range {
                        start,
                        end,
                        inclusive: _,
                        step,
                    } => {
                        let s = self.gen_expr(start)?;
                        let e = self.gen_expr(end)?;
                        // Poly loop ranges include both endpoints.
                        let range = format!("{}..={}", s, e);
                        let iterator = if let Some(step) = step {
                            let is_negative = matches!(
                                step,
                                Expr::UnaryOp {
                                    op: UnaryOp::Neg,
                                    ..
                                }
                            ) || matches!(
                                step,
                                Expr::Literal(Literal::Int(value)) if value.starts_with('-')
                            );
                            let is_literal = matches!(step, Expr::Literal(Literal::Int(_)))
                                || matches!(
                                    step,
                                    Expr::UnaryOp {
                                        op: UnaryOp::Neg,
                                        expr,
                                    } if matches!(expr.as_ref(), Expr::Literal(Literal::Int(_)))
                                );
                            if is_negative && is_literal {
                                format!(
                                    "({}..={}).rev().step_by({} as usize)",
                                    e,
                                    s,
                                    self.gen_step_magnitude(step)?
                                )
                            } else if is_literal {
                                format!("({}).step_by({} as usize)", range, self.gen_expr(step)?)
                            } else {
                                // Same runtime-sign dispatch as the single-range
                                // branch above; the step is snapshotted once.
                                let step_str = self.gen_expr(step)?;
                                format!(
                                    concat!(
                                        "{{ let __poly_st = ({step_str}); std::iter::once({s}).flat_map(move |__poly_sv| ->",
                                        " Box<dyn Iterator<Item = _>> {{ if __poly_st > 0 && __poly_sv <= {e} {{ Box::new((",
                                        "{s}..={e}).step_by(__poly_st as usize).skip(((__poly_sv - {s}) as usize) / (__poly",
                                        "_st as usize))) }} else if __poly_st < 0 && __poly_sv >= {e} {{ Box::new(({e}..={s",
                                        "}).rev().step_by((-(__poly_st)) as usize).skip((({s} - __poly_sv) as usize) / ((-(",
                                        "__poly_st)) as usize))) }} else {{ Box::new(std::iter::empty()) }} }}) }}",
                                    ),
                                    s = s,
                                    e = e,
                                    step_str = step_str
                                )
                            }
                        } else {
                            format!("({})", range)
                        };
                        iterators.push(iterator);
                    }
                    LoopRangePart::Value(value) => {
                        iterators.push(format!("std::iter::once({})", self.gen_expr(value)?));
                    }
                }
            }
            let chained = iterators
                .into_iter()
                .reduce(|left, right| format!("{}.chain({})", left, right))
                .unwrap_or_else(|| "std::iter::empty()".to_string());
            use std::fmt::Write;
            writeln!(result, "for {} in {} {{", variable, chained).map_err(|e| e.to_string())?;
        }
        self.enter_scope();
        for statement in body {
            use std::fmt::Write;
            writeln!(result, "    {}", self.gen_statement_str(statement)?)
                .map_err(|e| e.to_string())?;
        }
        self.exit_scope();
        if loop_facts_pushed {
            self.active_loop_facts.borrow_mut().pop();
        }
        result.push('}');
        Ok(result)
    }

    /// Apply a `--as <type>` conversion to the input variable, or return the
    /// trimmed input unchanged when no conversion was requested.
    ///
    /// `read_line` keeps the trailing newline; `str::parse` rejects
    /// surrounding whitespace, so the input is always trimmed first.
    fn gen_get_as(&self, input_var: &str, as_type: Option<&Type>) -> Result<String, String> {
        let trimmed = format!("{input_var}.trim()");
        let Some(ty) = as_type else {
            return Ok(format!("{trimmed}.to_string()"));
        };
        Ok(
            if matches!(ty, Type::Named(name) if matches!(name.as_str(), "string" | "ustring" | "String"))
            {
                format!("{trimmed}.to_string()")
            } else {
                let rust_ty = self.gen_type(ty)?;
                format!("{trimmed}.parse::<{rust_ty}>().unwrap_or_default()")
            },
        )
    }

    /// Generate a real HTTP/1.1 GET over a tokio TCP connection.
    ///
    /// The URL is parsed into host/port/path, a raw request is written, and
    /// the body after the header/body separator is returned as
    /// `Ok(body)`. Connection, write, and read failures surface as `Err`.
    /// The whole block is an `async` block so `.await` works on the result.
    fn gen_http_get(&self, url: &str) -> String {
        format!(
            concat!(
                "async {{\n\tlet __poly_url = {};\n\tlet __poly_rest = __poly_url.strip_prefix(\"http://\").o",
                "r_else(|| __poly_url.strip_prefix(\"https://\")).unwrap_or(&__poly_url);\n\tlet (__poly_host",
                ", __poly_path) = match __poly_rest.find('/') {{\n\t\tSome(i) => (&__poly_rest[..i], &__poly_",
                "rest[i..]),\n\t\tNone => (__poly_rest, \"/\"),\n\t}};\n\tlet (__poly_hostname, __poly_port) ",
                "= match __poly_host.rsplit_once(':') {{\n\t\tSome((h, p)) if !p.is_empty() && p.chars().all(",
                "|c| c.is_ascii_digit()) => (h, p.parse::<u16>().unwrap_or(80)),\n\t\t_ => (__poly_host, 80u1",
                "6),\n\t}};\n\tlet mut __poly_stream = match tokio::net::TcpStream::connect((__poly_hostname,",
                " __poly_port)).await {{\n\t\tOk(stream) => stream,\n\t\tErr(e) => return Err::<String, Strin",
                "g>(format!(\"connection failed: {{}}\", e)),\n\t}};\n\tlet __poly_request = format!(\"GET {{",
                "}} HTTP/1.1\\r\\nHost: {{}}\\r\\nConnection: close\\r\\n\\r\\n\", __poly_path, __poly_hostna",
                "me);\n\tif let Err(e) = tokio::io::AsyncWriteExt::write_all(&mut __poly_stream, __poly_reque",
                "st.as_bytes()).await {{\n\t\treturn Err::<String, String>(format!(\"write failed: {{}}\", e)",
                ");\n\t}}\n\tlet mut __poly_response = Vec::new();\n\tif let Err(e) = tokio::io::AsyncReadExt",
                "::read_to_end(&mut __poly_stream, &mut __poly_response).await {{\n\t\treturn Err::<String, S",
                "tring>(format!(\"read failed: {{}}\", e));\n\t}}\n\tlet __poly_text = String::from_utf8_loss",
                "y(&__poly_response);\n\tmatch __poly_text.split_once(\"\\r\\n\\r\\n\") {{\n\t\tSome((_, body",
                ")) => Ok::<String, String>(body.to_string()),\n\t\tNone => Ok::<String, String>(__poly_text.",
                "to_string()),\n\t}}\n}}",
            ),
            url
        )
    }

    /// Execute a SQL query against a shared in-memory SQLite database and
    /// return each row as a `|`-joined string of its `{:?}` values.
    ///
    /// The connection lives in a module-level `OnceLock` (emitted once when
    /// the first `db_execute` is seen) so `CREATE TABLE` / `INSERT` /
    /// `SELECT` calls within one program share the same database. Failures
    /// panic with a descriptive message (like the other I/O builtins).
    /// Requires the `rusqlite` crate in the generated project.
    fn gen_db_execute(&self, query: &str) -> String {
        *self.needs_rusqlite.borrow_mut() = true;
        format!(
            concat!(
                "async {{\n\tlet __poly_conn = __POLY_DB.get_or_init(|| std::sync::Mutex::new(rusqlite::Conne",
                "ction::open_in_memory().expect(\"db_execute: failed to open in-memory database\")));\n\tlet ",
                "__poly_output: Vec<String> = {{\n\t\tlet __poly_guard = __poly_conn.lock().expect(\"db_execu",
                "te: database lock poisoned\");\n\t\tlet __poly_query = {};\n\t\tlet mut __poly_stmt = __poly",
                "_guard.prepare(__poly_query.as_str()).expect(\"db_execute: failed to prepare query\");\n\t\t",
                "let __poly_cols = __poly_stmt.column_count();\n\t\tlet __poly_result = __poly_stmt.query_map",
                "([], |row| {{ \n\t\t\tlet mut __poly_cells: Vec<String> = Vec::new();\n\t\t\tfor __poly_i in",
                " 0..__poly_cols {{ \n\t\t\t\tlet __poly_value: rusqlite::types::Value = row.get(__poly_i).un",
                "wrap_or(rusqlite::types::Value::Null);\n\t\t\t\t__poly_cells.push(format!(\"{{:?}}\", __poly",
                "_value));\n\t\t\t}}\n\t\t\tOk(__poly_cells.join(\" | \"))\n\t\t}});\n\t\tmatch __poly_result",
                " {{ \n\t\t\tOk(rows) => rows.filter_map(Result::ok).collect::<Vec<String>>(),\n\t\t\tErr(e) ",
                "=> panic!(\"db_execute: query failed: {{}}\", e),\n\t\t}}\n\t}};\n\t__poly_output\n}}",
            ),
            query
        )
    }

    /// Establish a real TCP connection to `host:port` and return the peer
    /// address on success, or an `Err` describing the failure. The whole
    /// block is an `async` block so `.await` works on the result.
    fn gen_tcp_connect(&self, address: &str) -> String {
        format!(
            concat!(
                "async {{\n\tlet __poly_address = {};\n\tmatch tokio::net::TcpStream::connect(__poly_address)",
                ".await {{\n\t\tOk(stream) => Ok::<String, String>(stream.peer_addr().map(|a| a.to_string()).",
                "unwrap_or_default()),\n\t\tErr(e) => Err::<String, String>(format!(\"connection failed: {{}}",
                "\", e)),\n\t}}\n}}",
            ),
            address
        )
    }

    fn gen_get(&self, get: &GetExpr) -> Result<String, String> {
        // File reads and stdin reads share one intermediate representation node. Check redirection first
        // because file-specific byte flags change the generated return type.
        if let Some(source) = &get.source {
            let path_str = self.gen_expr(source)?;
            for flag in &get.flags {
                if let GetFlag::Bytes(count) = flag {
                    let count_str = self.gen_expr(count)?;
                    return Ok(format!(
                        concat!(
                            "{{ let bytes = std::fs::read({}).unwrap_or_else(|e| {{ eprintln!(\"Poly runtime error: {{e}}",
                            "\"); std::process::exit(1) }}); bytes.into_iter().take({} as usize).collect::<Vec<u8>>() }}",
                        ),
                        path_str, count_str
                    ));
                }
            }
            return Ok(format!(concat!(
                "std::fs::read_to_string({}).unwrap_or_else(|e| {{ eprintln!(\"Poly runtime error: {{e}}\"); ",
                "std::process::exit(1) }})",
            ), path_str));
        }

        // No source: optionally display the explicit Unicode prompt, then read stdin.
        let prompt = get
            .prompt
            .as_ref()
            .map(|prompt| self.gen_expr(prompt))
            .transpose()?
            .map(|target| {
                format!(
                    concat!(
                        "print!(\"{{}}\", {}); std::io::Write::flush(&mut std::io::stdout()).unwrap_or_else(|e| {{ ep",
                        "rintln!(\"Poly runtime error: {{e}}\"); std::process::exit(1) }}); ",
                    ),
                    target
                )
            })
            .unwrap_or_default();
        let timeout = get
            .flags
            .iter()
            .find_map(|flag| match flag {
                GetFlag::Timeout(value) => Some(value),
                _ => None,
            })
            .map(|value| self.gen_expr(value))
            .transpose()?;
        let default = get
            .flags
            .iter()
            .find_map(|flag| match flag {
                GetFlag::Default(value) => Some(value),
                _ => None,
            })
            .map(|value| self.gen_expr(value))
            .transpose()?;
        let bytes = get
            .flags
            .iter()
            .find_map(|flag| match flag {
                GetFlag::Bytes(value) => Some(value),
                _ => None,
            })
            .map(|value| self.gen_expr(value))
            .transpose()?;
        let as_type = get.flags.iter().find_map(|flag| match flag {
            GetFlag::As(ty) => Some(ty),
            _ => None,
        });
        let until = get
            .flags
            .iter()
            .find_map(|flag| match flag {
                GetFlag::Until(value) => Some(value),
                _ => None,
            })
            .map(|value| self.gen_expr(value))
            .transpose()?;
        let mask = get
            .flags
            .iter()
            .find_map(|flag| match flag {
                GetFlag::Mask(value) => Some(value),
                _ => None,
            })
            .map(|value| self.gen_expr(value))
            .transpose()?;

        // `get --bytes N` on stdin reads up to N raw bytes.
        if let Some(count) = bytes {
            return Ok(format!(
                concat!(
                    "{{ {}let mut __poly_bytes: Vec<u8> = Vec::new(); let _ = std::io::Read::read_to_end(&mut std",
                    "::io::Read::take(std::io::stdin(), {} as u64), &mut __poly_bytes).unwrap_or_else(|e| {{ epri",
                    "ntln!(\"Poly runtime error: {{e}}\"); std::process::exit(1) }}); __poly_bytes }}",
                ),
                prompt, count
            ));
        }

        // The stdin read expression: `--until` accumulates bytes until the
        // delimiter is seen (the delimiter is stripped from the result);
        // `--mask` suppresses terminal echo while reading (falls back to a
        // plain read on non-Unix platforms and non-terminals).
        let read_expr = self.gen_stdin_read_expr(until.as_deref(), mask.as_deref());

        // `get --timeout N` reads stdin on a background thread so a blocked
        // read can actually time out; `--default` supplies the value used on
        // timeout, otherwise the read returns `Err("timeout")` which matches
        // the documented `Timeout` arm.
        if let Some(ms) = timeout {
            let on_ok = self.gen_get_as("input", as_type)?;
            // `--default` applies to an empty submission on both paths: a
            // line that arrived before the deadline (empty input) and the
            // timeout itself.
            let ok_arm = match &default {
                Some(default_expr) => format!(
                    "Ok(input) => {{ let input = if input.trim().is_empty() {{ {} }} else {{ input }}; \
                     Ok::<String, String>({}) }}",
                    default_expr, on_ok
                ),
                None => format!("Ok(input) => Ok::<String, String>({})", on_ok),
            };
            let timeout_result = match &default {
                Some(default_expr) => {
                    format!("Ok::<String, String>({})", default_expr)
                }
                None => "Err::<String, String>(String::from(\"timeout\"))".to_string(),
            };
            return Ok(format!(
                concat!(
                    "{{ {}let (__poly_tx, __poly_rx) = std::sync::mpsc::channel(); std::thread::spawn(move || {{ ",
                    "let __poly_input = {}; let _ = __poly_tx.send(__poly_input.trim().to_string()); }}); match _",
                    "_poly_rx.recv_timeout(std::time::Duration::from_millis({} as u64)) {{ {}, Err(_) => {} }} }}",
                ),
                prompt, read_expr, ms, ok_arm, timeout_result
            ));
        }

        let finalized = self.gen_get_as("input", as_type)?;
        // `--default` means "value used when input is empty" (POLY_SPEC):
        // substitute it before finalizing, so `--as` parsing applies to the
        // default too. Previously the flag was only honored on the
        // `--timeout` path and silently ignored otherwise.
        let default_line = match &default {
            Some(default_expr) => format!(
                "let input = if input.trim().is_empty() {{ {} }} else {{ input }}; ",
                default_expr
            ),
            None => String::new(),
        };
        Ok(format!(
            "{{ {}let input = {}; {}{} }}",
            prompt, read_expr, default_line, finalized
        ))
    }

    /// Generate the stdin read expression, honoring `--until` (read until a
    /// delimiter, which is stripped from the result) and `--mask` (suppress
    /// terminal echo on Unix; plain read elsewhere).
    fn gen_stdin_read_expr(&self, until: Option<&str>, mask: Option<&str>) -> String {
        if let Some(delimiter) = until {
            format!(
                concat!(
                    "{{ let mut __poly_buf: Vec<u8> = Vec::new(); let mut __poly_byte = [0u8; 1]; let __poly_deli",
                    "m = {}; loop {{ match std::io::Read::read(&mut std::io::stdin(), &mut __poly_byte) {{ Ok(0) ",
                    "| Err(_) => break, Ok(_) => {{ __poly_buf.push(__poly_byte[0]); if String::from_utf8_lossy(&",
                    "__poly_buf).ends_with(__poly_delim.as_str()) {{ break; }} }} }} }} String::from_utf8_lossy(&",
                    "__poly_buf).trim_end_matches(__poly_delim.as_str()).to_string() }}",
                ),
                delimiter
            )
        } else if mask.is_some() {
            // Best-effort echo suppression via `stty` on Unix terminals; on
            // other platforms (or non-terminal stdin) the command fails
            // silently and the read behaves like plain input.
            concat!(
                "{{ let __poly_tty = std::io::IsTerminal::is_terminal(&std::io::stdin()); if __poly_tty {{ le",
                "t _ = std::process::Command::new(\"stty\").arg(\"-echo\").status(); }} let mut __poly_input ",
                "= String::new(); let _ = std::io::stdin().read_line(&mut __poly_input); if __poly_tty {{ let",
                " _ = std::process::Command::new(\"stty\").arg(\"echo\").status(); }} __poly_input }}",
            )
                .to_string()
        } else {
            concat!(
                "{ let mut __poly_input = String::new(); std::io::stdin().read_line(&mut __poly_input).unwrap",
                "_or_else(|e| { eprintln!(\"Poly runtime error: {e}\"); std::process::exit(1) }); __poly_inpu",
                "t }",
            )
                .to_string()
        }
    }

    /// Render a nested function declaration as a string for statement-string
    /// contexts (e.g. inside match arms and if-expression blocks).
    fn gen_function_str(&self, function: &Function) -> Result<String, String> {
        let generics = self.gen_generics(&function.generics);
        let params: Vec<String> = function
            .params
            .iter()
            .map(|p| self.gen_type(&p.ty).map(|ty| format!("{}: {}", p.name, ty)))
            .collect::<Result<Vec<String>, String>>()?;
        let ret = match &function.return_type {
            Some(Type::Function { params, ret }) => {
                let rendered: Vec<String> = params
                    .iter()
                    .map(|t| self.gen_type(t))
                    .collect::<Result<Vec<String>, String>>()?;
                format!(
                    " -> impl Fn({}) -> {}",
                    rendered.join(", "),
                    self.gen_type(ret)?
                )
            }
            Some(ty) => format!(" -> {}", self.gen_type(ty)?),
            None => String::new(),
        };
        let async_prefix = if function.is_async { "async " } else { "" };
        Ok(format!(
            "{}fn {}{}({}){} {{\n    /* nested function body */\n}}",
            async_prefix,
            function.name,
            generics,
            params.join(", "),
            ret
        ))
    }

    fn gen_statement_str(&self, statement: &Statement) -> Result<String, String> {
        Ok(match statement {
            Statement::Expression(expr) => {
                let generated = self.gen_expr(expr)?;
                match expr {
                    Expr::If { .. }
                    | Expr::LoopRange { .. }
                    | Expr::ForLoop { .. }
                    | Expr::Match { .. } => generated,
                    _ => format!("{};", generated),
                }
            }
            Statement::Return(Some(expr)) => {
                *self.closure_move.borrow_mut() = true;
                let rendered = self.gen_expr(expr)?;
                *self.closure_move.borrow_mut() = false;
                format!("return {};", rendered)
            }
            Statement::Return(None) => "return;".to_string(),
            Statement::Break => "break;".to_string(),
            Statement::Continue => "continue;".to_string(),
            Statement::Put { expr, redirect } => {
                // Legacy `put x > "file"` / `put x >> "file"` handling was
                // removed: redirects are now only `put ... to "file"` (the
                // Redirect field).
                let expr_str = self.gen_expr(expr)?;
                match redirect {
                    Some(Redirect::Write(path)) => {
                        let path_str = self.gen_expr(path)?;
                        if self.is_bytes_expr(expr) {
                            format!(concat!(
                                "std::fs::write({}, {}).unwrap_or_else(|e| {{ eprintln!(\"Poly runtime error: {{e}}\"); std",
                                "::process::exit(1) }});",
                            ), path_str, expr_str)
                        } else {
                            format!(
                                concat!(
                                    "std::fs::write({}, format!(\"{}\\n\", {})).unwrap_or_else(|e| {{ eprintln!(\"Poly runt",
                                    "ime error: {{e}}\"); std::process::exit(1) }});",
                                ),
                                path_str,
                                self.put_format_spec(expr),
                                expr_str
                            )
                        }
                    }
                    Some(Redirect::Append(path)) => {
                        let path_str = self.gen_expr(path)?;
                        *self.needs_io_write.borrow_mut() = true;
                        format!(
                            concat!(
                                "{{ let mut f = std::fs::OpenOptions::new().append(true).create(true).open({0}).unwrap_or_e",
                                "lse(|e| {{ eprintln!(\"Poly runtime error: {{e}}\"); std::process::exit(1) }}); writeln!(f",
                                ", \"{1}\", {2}).unwrap_or_else(|e| {{ eprintln!(\"Poly runtime error: {{e}}\"); std::proce",
                                "ss::exit(1) }}); }}",
                            ),
                            path_str, self.put_format_spec(expr), expr_str
                        )
                    }
                    Some(Redirect::Prepend(path)) => {
                        let path_str = self.gen_expr(path)?;
                        format!(
                            concat!(
                                "{{ let mut content = std::fs::read_to_string({0})",
                                ".unwrap_or_else(|e| if e.kind() == std::io::ErrorKind::NotFound {{ String::new() }}",
                                " else {{ eprintln!(\"Poly runtime error: {{e}}\"); std::process::exit(1) }});",
                                " content.insert_str(0, &format!(\"{1}\\n\", {2}));",
                                " std::fs::write({0}, content).unwrap_or_else(|e| {{ eprintln!(\"Poly runtime error: {{e}}\");",
                                " std::process::exit(1) }}); }}",
                            ),
                            path_str,
                            self.put_format_spec(expr),
                            expr_str
                        )
                    }
                    None => {
                        format!(
                            "println!(\"{}\", {});",
                            self.put_format_spec(expr),
                            expr_str
                        )
                    }
                }
            }
            Statement::Error(expr) => {
                format!("eprintln!(\"[ERROR] {{}}\", {});", self.gen_expr(expr)?)
            }
            Statement::Warn(expr) => {
                format!("eprintln!(\"[WARN] {{}}\", {});", self.gen_expr(expr)?)
            }
            Statement::Info(expr) => {
                format!("eprintln!(\"[INFO] {{}}\", {});", self.gen_expr(expr)?)
            }
            Statement::LetDecl { name, ty, value } => {
                let ty_str = ty
                    .as_ref()
                    .map(|ty| self.gen_type(ty))
                    .transpose()?
                    .unwrap_or_default();
                let value_str = self.gen_decl_value(name, value, ty.as_ref())?;
                if ty.is_some() {
                    format!("let {}: {} = {};", name, ty_str, value_str)
                } else {
                    format!("let {} = {};", name, value_str)
                }
            }
            Statement::VarDecl { name, ty, value } => {
                // Register the name's string/vec/type kind so later statements
                // in the same block (`+=` borrow, `{:?}` put formatting, field
                // access) lower correctly. Mirrors `gen_statement`.
                if let Some(type_name) = ty.as_ref().and_then(named_type_name) {
                    self.declare_type(name.clone(), type_name);
                } else if let Some(Expr::Struct {
                    name: type_name, ..
                }) = value
                {
                    self.declare_type(name.clone(), type_name.clone());
                }
                let value_is_string = ty.is_none()
                    && value
                        .as_ref()
                        .is_some_and(|value| self.is_string_expr(value));
                if ty
                    .as_ref()
                    .is_some_and(|ty| matches!(ty, Type::Named(n) if n == "i64" || n == "u64"))
                {
                    self.int64_variables.borrow_mut().insert(name.clone());
                }
                if ty.as_ref().is_some_and(Self::is_string_type) || value_is_string {
                    self.declare_string(name.clone());
                }
                if ty.as_ref().is_some_and(Self::is_vec_type)
                    || value.as_ref().is_some_and(|value| self.is_vec_expr(value))
                {
                    self.declare_vec(name.clone());
                }
                let element_type = ty
                    .as_ref()
                    .map(|ty| self.vec_element_type_of_type(ty))
                    .transpose()?
                    .flatten()
                    .or_else(|| {
                        value
                            .as_ref()
                            .and_then(|value| self.array_element_type(value))
                    });
                if let Some(element) = element_type {
                    self.declare_vec_element(name.clone(), element);
                }
                let ty_str = ty
                    .as_ref()
                    .map(|ty| self.gen_type(ty))
                    .transpose()?
                    .unwrap_or_default();
                match value {
                    Some(value) => {
                        let value_str = self.gen_decl_value(name, value, ty.as_ref())?;
                        if ty.is_some() {
                            format!("let mut {}: {} = {};", name, ty_str, value_str)
                        } else {
                            format!("let mut {} = {};", name, value_str)
                        }
                    }
                    None => {
                        if ty.is_some() {
                            format!("let mut {}: {};", name, ty_str)
                        } else {
                            format!("let mut {};", name)
                        }
                    }
                }
            }
            Statement::Assignment { target, value } => {
                // Mirror `gen_statement`'s string-builder lowering: inside
                // loop bodies (rendered through this string path) the
                // `s := s + suffix` pattern is the hot case, and the generic
                // `format!` assignment makes it quadratic.
                if let Expr::Identifier(name) = target {
                    if let Some(suffixes) = self.string_concat_suffix(value, name) {
                        let mut out = String::new();
                        for suffix in suffixes {
                            let suffix_str = self.gen_expr(suffix)?;
                            out.push_str(&format!("{}.push_str(&({}));", name, suffix_str));
                        }
                        return Ok(out);
                    }
                }
                if let Some(compound) = self.compound_index_assignment(target, value)? {
                    return Ok(compound);
                }
                let previous_power_i64 = self.power_i64_context.replace(self.is_int64_expr(target));
                let rendered_target = self.gen_lvalue(target);
                let rendered_value = self.gen_expr(value);
                self.power_i64_context.set(previous_power_i64);
                format!("{} = {};", rendered_target?, rendered_value?)
            }
            Statement::Mutation { target, op, value } => {
                let target_str = self.gen_lvalue(target)?;
                let amount = value
                    .as_ref()
                    .map(|value| self.gen_expr(value))
                    .transpose()?
                    .unwrap_or_else(|| "1".to_string());
                // String append borrows the amount; declared-i64 targets keep
                // exact 64-bit arithmetic; every other numeric target wraps.
                if self.is_string_expr(target) {
                    return Ok(format!("{} += ({});", target_str, amount));
                }
                if self.is_int64_expr(target) || self.is_vec_expr(target) {
                    let operator = match op {
                        MutationOp::Add | MutationOp::Inc => "+=",
                        MutationOp::Sub | MutationOp::Dec => "-=",
                    };
                    return Ok(format!("{} {} {};", target_str, operator, amount));
                }
                format!(
                    "{} = ({}).{}({});",
                    target_str,
                    target_str,
                    match op {
                        MutationOp::Add | MutationOp::Inc => "wrapping_add",
                        MutationOp::Sub | MutationOp::Dec => "wrapping_sub",
                    },
                    amount
                )
            }
            Statement::If {
                condition,
                then_block,
                else_block,
                is_while,
            } => {
                if *is_while {
                    let cond = self.gen_expr(condition)?;
                    let mut result = format!("while {} {{\n", cond);
                    self.enter_scope();
                    for statement in then_block {
                        result.push_str(&format!("    {}\n", self.gen_statement_str(statement)?));
                    }
                    self.exit_scope();
                    result.push_str("}\n");
                    return Ok(result);
                }
                let cond = self.gen_expr(condition)?;
                let mut result = format!("if {} {{\n", cond);
                self.enter_scope();
                for (index, statement) in then_block.iter().enumerate() {
                    let generated = self.gen_statement_str(statement)?;
                    let generated = if index + 1 == then_block.len()
                        && !matches!(
                            statement,
                            Statement::Expression(Expr::MethodCall { method, .. })
                                if method == "await"
                        )
                        && matches!(statement, Statement::Expression(_))
                    {
                        generated.trim_end_matches(';').to_string()
                    } else {
                        generated
                    };
                    result.push_str(&format!("    {}\n", generated));
                }
                self.exit_scope();
                match else_block {
                    Some(else_block) if !else_block.is_empty() => {
                        result.push_str("} else {\n");
                        self.enter_scope();
                        for (index, statement) in else_block.iter().enumerate() {
                            let generated = self.gen_statement_str(statement)?;
                            let generated = if index + 1 == else_block.len()
                                && !matches!(
                                    statement,
                                    Statement::Expression(Expr::MethodCall { method, .. })
                                        if method == "await"
                                )
                                && matches!(statement, Statement::Expression(_))
                            {
                                generated.trim_end_matches(';').to_string()
                            } else {
                                generated
                            };
                            result.push_str(&format!("    {}\n", generated));
                        }
                        self.exit_scope();
                        result.push_str("}\n");
                    }
                    _ => result.push_str("}\n"),
                }
                result
            }
            Statement::Match { scrutinee, arms } => {
                let scrutinee_str = self.gen_expr(scrutinee)?;
                let scrutinee_str = if self.is_string_expr(scrutinee) {
                    format!("({}).as_str()", scrutinee_str)
                } else {
                    scrutinee_str
                };
                let mut result = format!("match {} {{\n", scrutinee_str);
                self.enter_scope();
                for arm in arms {
                    self.declare_pattern_float_bindings(&arm.pattern, scrutinee);
                    let (pattern_str, pattern_guards) =
                        self.gen_pattern_with_guards(&arm.pattern)?;
                    let mut boxed_bindings = HashSet::new();
                    self.collect_boxed_pattern_bindings(&arm.pattern, &mut boxed_bindings);
                    self.boxed_bindings.borrow_mut().push(boxed_bindings);
                    let mut aliases = HashMap::new();
                    self.collect_pattern_aliases(&arm.pattern, &mut aliases);
                    self.pattern_aliases.borrow_mut().push(aliases);
                    let body_str = match &arm.body {
                        MatchArmBody::Expression(expr) => self.gen_expr(expr)?,
                        MatchArmBody::Block(statements) => {
                            let mut block = String::from("{\n");
                            self.enter_scope();
                            for (index, statement) in statements.iter().enumerate() {
                                let generated = self.gen_statement_str(statement)?;
                                let generated = if index + 1 == statements.len()
                                    && matches!(statement, Statement::Expression(_))
                                {
                                    generated.trim_end_matches(';').to_string()
                                } else {
                                    generated
                                };
                                block.push_str(&format!("        {}\n", generated));
                            }
                            self.exit_scope();
                            block.push_str("    }");
                            block
                        }
                    };
                    let body_str = body_str.trim_end_matches(';').to_string();
                    let mut guards = pattern_guards;
                    if let Some(guard) = &arm.guard {
                        guards.push(self.gen_expr(guard)?);
                    }
                    if guards.is_empty() {
                        result.push_str(&format!("    {} => {},\n", pattern_str, body_str));
                    } else {
                        result.push_str(&format!(
                            "    {} if {} => {},\n",
                            pattern_str,
                            guards.join(" && "),
                            body_str
                        ));
                    }
                    self.pattern_aliases.borrow_mut().pop();
                    self.boxed_bindings.borrow_mut().pop();
                }
                self.exit_scope();
                result.push('}');
                result
            }
            Statement::Block(statements) => {
                let mut result = String::from("{\n");
                self.enter_scope();
                for statement in statements {
                    result.push_str(&format!("    {}\n", self.gen_statement_str(statement)?));
                }
                self.exit_scope();
                result.push('}');
                result
            }
            Statement::NestedFunction(function) => self.gen_function_str(function)?,
            Statement::ForeignBlock { language, content } if language == "rust" => {
                let mut result = String::new();
                for line in content.lines() {
                    result.push_str(line);
                    result.push('\n');
                }
                result
            }
            Statement::ForeignBlock { .. } => String::new(),
        })
    }

    /// Generate a declaration initializer, forcing a closure binding to own
    /// its captures when that binding is returned from the current function.
    fn gen_decl_value(
        &self,
        name: &str,
        value: &Expr,
        declared_type: Option<&Type>,
    ) -> Result<String, String> {
        let should_move = is_closure_expr(value)
            && self
                .returned_closure_names
                .borrow()
                .last()
                .is_some_and(|names| names.contains(name));
        Ok(if should_move {
            let previous = *self.closure_move.borrow();
            *self.closure_move.borrow_mut() = true;
            let rendered = self.gen_value_expr(name, value, declared_type)?;
            *self.closure_move.borrow_mut() = previous;
            rendered
        } else {
            self.gen_value_expr(name, value, declared_type)?
        })
    }

    fn gen_value_expr(
        &self,
        name: &str,
        value: &Expr,
        declared_type: Option<&Type>,
    ) -> Result<String, String> {
        // A declared-`u64` initializer renders inside a u64 context so big
        // literals in it suffix `_u64` (E0308, e.g. tetris glyph bitmaps).
        let previous_u64 = self
            .u64_context
            .replace(declared_type.is_some_and(|ty| matches!(ty, Type::Named(n) if n == "u64")));
        let rendered = self.gen_value_expr_inner(name, value, declared_type)?;
        self.u64_context.set(previous_u64);
        Ok(rendered)
    }

    fn gen_value_expr_inner(
        &self,
        name: &str,
        value: &Expr,
        declared_type: Option<&Type>,
    ) -> Result<String, String> {
        // A declared-`i64` initializer renders inside an i64 context so a
        // power expression (`var big i64 := 2 ^ 40`) coerces its base and
        // keeps the result 64-bit instead of narrowing to i32 (E0308).
        let previous_u64_ctx = self.u64_context.get();
        let previous_power_i64 = self
            .power_i64_context
            .replace(declared_type.is_some_and(|ty| matches!(ty, Type::Named(n) if n == "i64")));
        let rendered = self.gen_value_expr_deepest(name, value, declared_type);
        self.power_i64_context.set(previous_power_i64);
        self.u64_context.set(previous_u64_ctx);
        rendered
    }

    fn gen_value_expr_deepest(
        &self,
        name: &str,
        value: &Expr,
        declared_type: Option<&Type>,
    ) -> Result<String, String> {
        // Anchor inferred-typed integer declarations (`var x := 10`) to a
        // concrete `i32` so later wrapping method calls type-check (E0689).
        // Tuples are anchored per-element (mixed tuples keep their non-int
        // elements verbatim). Skip when a declared type or string/vec
        // inference applies.
        if declared_type.is_none()
            && !self.is_string_expr(value)
            && !self.is_vec_expr(value)
            && (self.is_int_classified(value) || matches!(value, Expr::Tuple(_)))
            && !self.is_float_valued_expr(value)
        {
            // The declaration renders with `_i32` anchors, so the binding (or
            // its int elements) is concretely i32 from here on: register it
            // so later reads qualify as proven-int for the wrapping path.
            if matches!(value, Expr::Tuple(_)) {
                if let Expr::Tuple(elements) = value {
                    for (index, element) in elements.iter().enumerate() {
                        if self.is_int_classified(element) && !self.is_float_valued_expr(element) {
                            self.declare_type(format!("{name}.{index}"), "i32".to_string());
                        }
                    }
                }
            } else {
                self.declare_type(name.to_string(), "i32".to_string());
            }
            return self.render_anchored_int(value);
        }
        if let Expr::Get(get) = value {
            if let Some(Type::Named(name)) = declared_type {
                if name == "bytes" {
                    if let Some(source) = &get.source {
                        let path = self.gen_expr(source)?;
                        return Ok(format!(concat!(
                            "std::fs::read({}).unwrap_or_else(|e| {{ eprintln!(\"Poly runtime error: {{e}}\"); std::proce",
                            "ss::exit(1) }})",
                        ), path));
                    }
                }
            }
            let requested_type = get.flags.iter().find_map(|flag| match flag {
                GetFlag::As(ty) => Some(ty),
                _ => None,
            });
            // An explicit `--as` is already applied inside `gen_get`; only
            // infer a parse from the declared type when no flag was given.
            if requested_type.is_none() {
                if let Some(ty) = declared_type {
                    let rust_type = self.gen_type(ty)?;
                    if rust_type != "String" && rust_type != "Vec<u8>" {
                        return Ok(format!(
                            "({}).parse::<{}>().expect(\"invalid input\")",
                            self.gen_expr(value)?,
                            rust_type
                        ));
                    }
                }
            }
        }
        // An empty `[]` initializer for a Map/Set declaration must produce a
        // HashMap/HashSet rather than the Vec the array literal would emit.
        if let Expr::Array(elements) = value {
            if elements.is_empty() {
                if let Some(Type::Generic { name, .. }) = declared_type {
                    match name.as_str() {
                        "Map" => return Ok("std::collections::HashMap::new()".to_string()),
                        "Set" => return Ok("std::collections::HashSet::new()".to_string()),
                        _ => {}
                    }
                }
            }
        }
        // Fixed-size array declarations and unannotated array literals emit a
        // Rust array (`[T; N]`) instead of a heap `Vec`. Explicit `Vec<T>`,
        // `Map<K, V>`, and `Set<T>` declarations keep the vector/collection
        // lowering.
        if let Expr::Array(elements) = value {
            let explicit_vec = matches!(declared_type, Some(Type::Vec(_)))
                || matches!(declared_type, Some(Type::Named(name)) if name == "bytes")
                || matches!(
                    declared_type,
                    Some(Type::Generic { name, .. })
                        if matches!(name.as_str(), "Vec" | "Map" | "Set")
                );
            if !explicit_vec {
                let element_type = match declared_type {
                    Some(Type::Array(inner, _)) => Some(inner.as_ref()),
                    _ => None,
                };
                return self.gen_fixed_array(elements, element_type);
            }
        }
        self.gen_expr(value)
    }

    /// Render an array literal as a fixed-size Rust array (`[a, b, c]`) so the
    /// value lives on the stack; nested array literals stay fixed too unless
    /// the declared element type is an explicit heap collection.
    fn gen_fixed_array(
        &self,
        elements: &[Expr],
        element_type: Option<&Type>,
    ) -> Result<String, String> {
        let fixed_nested = matches!(element_type, None | Some(Type::Array(_, _)));
        let rendered: Vec<String> = elements
            .iter()
            .map(|element| {
                if fixed_nested {
                    if let Expr::Array(inner) = element {
                        let inner_type = match element_type {
                            Some(Type::Array(inner, _)) => Some(inner.as_ref()),
                            _ => None,
                        };
                        return self.gen_fixed_array(inner, inner_type);
                    }
                }
                self.gen_expr(element)
            })
            .collect::<Result<Vec<String>, String>>()?;
        Ok(format!("[{}]", rendered.join(", ")))
    }

    fn gen_pattern(&self, pattern: &Pattern) -> Result<String, String> {
        Ok(match pattern {
            Pattern::Wildcard => "_".to_string(),
            Pattern::Literal(expr) => match expr {
                Expr::Literal(Literal::String(value))
                | Expr::Literal(Literal::UnicodeString(value)) => {
                    format!("{:?}", value)
                }
                _ => self.gen_expr(expr)?,
            },
            Pattern::Identifier(name) => match name.as_str() {
                "Error" | "Timeout" => "Err(_)".to_string(),
                _ => self
                    .enum_variants
                    .get(name)
                    .cloned()
                    .unwrap_or_else(|| name.clone()),
            },
            Pattern::Tuple(patterns) => {
                let inner: Vec<String> = patterns
                    .iter()
                    .map(|p| self.gen_pattern(p))
                    .collect::<Result<Vec<String>, String>>()?;
                format!("({})", inner.join(", "))
            }
            Pattern::Enum {
                enum_name,
                variant,
                inner,
            } => {
                let qualified = if enum_name.is_empty() {
                    match self.enum_variants.get(variant) {
                        Some(qualified) => qualified.clone(),
                        None if matches!(variant.as_str(), "Error" | "Timeout") => {
                            "Err".to_string()
                        }
                        None => variant.clone(),
                    }
                } else {
                    format!("{}::{}", enum_name, variant)
                };
                match inner {
                    Some(inner) => {
                        let inner: Vec<String> = inner
                            .iter()
                            .map(|p| self.gen_pattern(p))
                            .collect::<Result<Vec<String>, String>>()?;
                        // Resolve the declaring enum for struct-field variants
                        // even when the pattern writes the variant
                        // unqualified, e.g. `Error(TooShort(min))`.
                        let resolved_enum = if enum_name.is_empty() {
                            self.enum_variants.get(variant).and_then(|qualified| {
                                qualified.split_once("::").map(|(name, _)| name.to_string())
                            })
                        } else {
                            Some(enum_name.clone())
                        };
                        if let Some(fields) = resolved_enum.as_ref().and_then(|name| {
                            self.enum_struct_fields
                                .get(&(name.clone(), variant.clone()))
                        }) {
                            let rendered = fields
                                .iter()
                                .zip(inner.iter())
                                .map(|(field, pattern)| format!("{}: {}", field, pattern))
                                .collect::<Vec<_>>();
                            format!("{} {{ {} }}", qualified, rendered.join(", "))
                        } else {
                            format!("{}({})", qualified, inner.join(", "))
                        }
                    }
                    None => qualified,
                }
            }
            Pattern::NamedFields { name, fields } => {
                let rendered: Vec<String> = fields
                    .iter()
                    .map(|(field, pattern)| {
                        self.gen_pattern(pattern)
                            .map(|rendered| format!("{}: {}", field, rendered))
                    })
                    .collect::<Result<Vec<String>, String>>()?;
                format!("{} {{ {} }}", name, rendered.join(", "))
            }
            Pattern::Range {
                start,
                end,
                inclusive,
            } => {
                let s = self.gen_expr(start)?;
                let e = self.gen_expr(end)?;
                if *inclusive {
                    format!("{}..={}", s, e)
                } else {
                    format!("{}..{}", s, e)
                }
            }
            Pattern::Binding { name, pattern } => {
                format!("{} @ {}", name, self.gen_pattern(pattern)?)
            }
        })
    }

    /// Generate a pattern, rewriting nested patterns on boxed recursive fields
    /// into fresh bindings plus `matches!` guards (Rust cannot pattern-match a
    /// `Box<Expr>` against `Expr::Num(0)` directly).
    fn gen_pattern_with_guards(&self, pattern: &Pattern) -> Result<(String, Vec<String>), String> {
        let Pattern::Enum {
            enum_name,
            variant,
            inner: Some(inner),
        } = pattern
        else {
            return Ok((self.gen_pattern(pattern)?, Vec::new()));
        };

        let qualified = if enum_name.is_empty() {
            match self.enum_variants.get(variant) {
                Some(qualified) => qualified.clone(),
                None if matches!(variant.as_str(), "Error" | "Timeout") => "Err".to_string(),
                None => variant.clone(),
            }
        } else {
            format!("{}::{}", enum_name, variant)
        };
        let resolved_enum = if enum_name.is_empty() {
            qualified.split_once("::").map(|(name, _)| name.to_string())
        } else {
            Some(enum_name.clone())
        };
        let mut patterns = Vec::new();
        let mut guards = Vec::new();
        // Struct-field variants match with `{ field: pattern }` syntax; a
        // tuple-pattern rendering there would fail rustc with E0164.
        let struct_fields = resolved_enum.as_ref().and_then(|name| {
            self.enum_struct_fields
                .get(&(name.clone(), variant.clone()))
                .cloned()
        });
        for (index, child) in inner.iter().enumerate() {
            let recursive = resolved_enum.as_ref().is_some_and(|name| {
                self.recursive_enum_fields
                    .contains(&(name.clone(), variant.clone(), index))
            });
            let rendered = if recursive
                && matches!(
                    child,
                    Pattern::Enum { .. } | Pattern::Literal(_) | Pattern::NamedFields { .. }
                ) {
                let binding = format!("__poly_box_{}", index);
                guards.push(format!(
                    "matches!(&*{}, {})",
                    binding,
                    self.gen_guard_pattern(child)?
                ));
                Some(binding)
            } else {
                None
            };
            if let Some(struct_fields) = &struct_fields {
                // Match the declared field name to this payload position.
                let field = struct_fields
                    .get(index)
                    .cloned()
                    .unwrap_or_else(|| format!("__poly_field_{}", index));
                let fallback = match rendered {
                    Some(pattern) => pattern,
                    None => self.gen_pattern(child)?,
                };
                patterns.push(format!("{}: {}", field, fallback));
            } else {
                let fallback = match rendered {
                    Some(pattern) => pattern,
                    None => self.gen_pattern(child)?,
                };
                patterns.push(fallback);
            }
        }
        Ok(if struct_fields.is_some() {
            (
                format!("{} {{ {} }}", qualified, patterns.join(", ")),
                guards,
            )
        } else {
            (format!("{}({})", qualified, patterns.join(", ")), guards)
        })
    }

    /// Render a pattern for use inside a `matches!` guard on a boxed field.
    fn gen_guard_pattern(&self, pattern: &Pattern) -> Result<String, String> {
        Ok(match pattern {
            Pattern::Identifier(_) | Pattern::Wildcard => "_".to_string(),
            Pattern::Literal(Expr::Literal(Literal::Int(value)))
                if matches!(parse_int_literal_i64(value), Some(0) | Some(1)) =>
            {
                format!("{}.0", int_literal_text(value))
            }
            Pattern::Literal(_) => self.gen_pattern(pattern)?,
            Pattern::Tuple(patterns) => format!(
                "({})",
                patterns
                    .iter()
                    .map(|pattern| self.gen_guard_pattern(pattern))
                    .collect::<Result<Vec<_>, String>>()?
                    .join(", ")
            ),
            Pattern::Enum {
                enum_name,
                variant,
                inner,
            } => {
                let qualified = if enum_name.is_empty() {
                    self.enum_variants
                        .get(variant)
                        .cloned()
                        .unwrap_or_else(|| variant.clone())
                } else {
                    format!("{}::{}", enum_name, variant)
                };
                let fields = inner
                    .as_ref()
                    .map(|patterns| {
                        patterns
                            .iter()
                            .map(|pattern| self.gen_guard_pattern(pattern))
                            .collect::<Result<Vec<_>, String>>()
                            .map(|rendered| rendered.join(", "))
                    })
                    .transpose()?
                    .unwrap_or_default();
                if inner.is_some() {
                    format!("{}({})", qualified, fields)
                } else {
                    qualified
                }
            }
            _ => self.gen_pattern(pattern)?,
        })
    }

    /// Collect names that bind to boxed recursive enum fields so references to
    /// them can be dereferenced and cloned in generated bodies.
    fn collect_boxed_pattern_bindings(&self, pattern: &Pattern, bindings: &mut HashSet<String>) {
        match pattern {
            Pattern::Enum {
                enum_name,
                variant,
                inner: Some(inner),
            } => {
                let qualified = if enum_name.is_empty() {
                    self.enum_variants.get(variant).cloned()
                } else {
                    Some(format!("{}::{}", enum_name, variant))
                };
                let resolved_enum = qualified
                    .as_deref()
                    .and_then(|name| name.split_once("::").map(|(name, _)| name.to_string()));
                for (index, child) in inner.iter().enumerate() {
                    if let Some(enum_name) = &resolved_enum {
                        if self.recursive_enum_fields.contains(&(
                            enum_name.clone(),
                            variant.clone(),
                            index,
                        )) {
                            if let Pattern::Identifier(name) = child {
                                bindings.insert(name.clone());
                            }
                        }
                    }
                    self.collect_boxed_pattern_bindings(child, bindings);
                }
            }
            Pattern::Tuple(patterns) => {
                for pattern in patterns {
                    self.collect_boxed_pattern_bindings(pattern, bindings);
                }
            }
            Pattern::Binding { pattern, .. } => {
                self.collect_boxed_pattern_bindings(pattern, bindings);
            }
            Pattern::NamedFields { fields, .. } => {
                for (_, pattern) in fields {
                    self.collect_boxed_pattern_bindings(pattern, bindings);
                }
            }
            _ => {}
        }
    }

    /// For identifiers nested inside boxed recursive patterns, build owned
    /// expressions that reach through the binding (`match &*binding { ... }`).
    fn collect_pattern_aliases(&self, pattern: &Pattern, aliases: &mut HashMap<String, String>) {
        let Pattern::Enum {
            enum_name,
            variant,
            inner: Some(inner),
        } = pattern
        else {
            return;
        };
        let qualified = if enum_name.is_empty() {
            self.enum_variants.get(variant).cloned()
        } else {
            Some(format!("{}::{}", enum_name, variant))
        };
        let Some(qualified) = qualified else { return };
        let Some((root_enum, _)) = qualified.split_once("::") else {
            return;
        };
        for (index, child) in inner.iter().enumerate() {
            if !self.recursive_enum_fields.contains(&(
                root_enum.to_string(),
                variant.clone(),
                index,
            )) {
                continue;
            }
            let Pattern::Enum {
                enum_name: nested_enum,
                variant: nested_variant,
                inner: Some(nested_inner),
            } = child
            else {
                continue;
            };
            let nested_qualified = if nested_enum.is_empty() {
                self.enum_variants
                    .get(nested_variant)
                    .cloned()
                    .unwrap_or_else(|| nested_variant.clone())
            } else {
                format!("{}::{}", nested_enum, nested_variant)
            };
            let nested_enum_name = nested_qualified
                .split_once("::")
                .map(|(name, _)| name.to_string())
                .unwrap_or_default();
            for (nested_index, nested_pattern) in nested_inner.iter().enumerate() {
                let Pattern::Identifier(name) = nested_pattern else {
                    continue;
                };
                let binding = format!("__poly_box_{}", index);
                let value = if self.recursive_enum_fields.contains(&(
                    nested_enum_name.clone(),
                    nested_variant.clone(),
                    nested_index,
                )) {
                    "(**value).clone()".to_string()
                } else {
                    "value.clone()".to_string()
                };
                aliases.insert(
                    name.clone(),
                    format!(
                        "match &*{} {{ {}(value) => {}, _ => unreachable!() }}",
                        binding, nested_qualified, value
                    ),
                );
            }
        }
    }

    fn is_boxed_binding(&self, name: &str) -> bool {
        self.boxed_bindings
            .borrow()
            .iter()
            .rev()
            .any(|scope| scope.contains(name))
    }

    fn gen_type(&self, ty: &Type) -> Result<String, String> {
        Ok(match ty {
            Type::Named(name) => match name.as_str() {
                "ustring" | "string" => "String".to_string(),
                "uchar" => "char".to_string(),
                "byte" => "u8".to_string(),
                "bytes" => "Vec<u8>".to_string(),
                _ => name.clone(),
            },
            Type::Array(inner, size) => {
                format!("[{}; {}]", self.gen_type(inner)?, self.gen_expr(size)?)
            }
            Type::Tuple(types) => {
                let rendered: Vec<String> = types
                    .iter()
                    .map(|t| self.gen_type(t))
                    .collect::<Result<Vec<String>, String>>()?;
                format!("({})", rendered.join(", "))
            }
            Type::Vec(inner) => format!("Vec<{}>", self.gen_type(inner)?),
            Type::Option(inner) => format!("Option<{}>", self.gen_type(inner)?),
            Type::Result(ok, err) => {
                format!("Result<{}, {}>", self.gen_type(ok)?, self.gen_type(err)?)
            }
            Type::Reference(mutable, inner) => {
                if *mutable {
                    format!("&mut {}", self.gen_type(inner)?)
                } else {
                    format!("&{}", self.gen_type(inner)?)
                }
            }
            Type::Pointer(inner) => format!("*const {}", self.gen_type(inner)?),
            Type::Nullable(inner) => format!("Option<{}>", self.gen_type(inner)?),
            Type::Function { params, ret } => {
                let rendered: Vec<String> = params
                    .iter()
                    .map(|t| self.gen_type(t))
                    .collect::<Result<Vec<String>, String>>()?;
                format!("fn({}) -> {}", rendered.join(", "), self.gen_type(ret)?)
            }
            Type::Generic { name, args } => {
                let inner: Vec<String> =
                    args.iter()
                        .map(|t| self.gen_type(t))
                        .collect::<Result<Vec<String>, String>>()?;
                let inner_join = inner.join(", ");
                match name.as_str() {
                    "Map" => format!("std::collections::HashMap<{}>", inner_join),
                    "Set" => format!("std::collections::HashSet<{}>", inner_join),
                    "Rc" => format!("std::rc::Rc<{}>", inner_join),
                    "Arc" => format!("std::sync::Arc<{}>", inner_join),
                    // `Box<T>` and user-defined generic types pass through.
                    _ => format!("{}<{}>", name, inner_join),
                }
            }
        })
    }

    /// Render the predicate for `filter`.
    ///
    /// `Iterator::filter` hands the closure a reference to each item, so a
    /// single-parameter closure literal is wrapped with a deref binding to
    /// keep the user's body (`|x| x % 2 == 0`) working on owned values. The
    /// parameter is left unannotated so Rust infers `&T` from the iterator.
    fn gen_filter_callback(&self, arg: &Expr) -> Result<String, String> {
        if let Expr::Closure { params, body } = arg {
            if params.len() == 1 {
                let parameter = &params[0];
                return Ok(format!(
                    "|{}| {{ let {} = *{}; {} }}",
                    parameter.name,
                    parameter.name,
                    parameter.name,
                    self.gen_expr(body)?
                ));
            }
        }
        self.gen_expr(arg)
    }

    /// Render the comparator for `sort_by`.
    ///
    /// The user's closure returns a `bool` (`|a, b| a < b`); it is wrapped so
    /// the references handed out by `sort_by` are deref'd and the boolean is
    /// translated into an `Ordering`. Parameters stay unannotated so Rust
    /// infers `&T` from the sort's signature.
    fn gen_sort_callback(&self, arg: &Expr) -> Result<String, String> {
        if let Expr::Closure { params, body } = arg {
            if params.len() == 2 {
                let first = &params[0].name;
                let second = &params[1].name;
                return Ok(format!(
                    concat!(
                        "|{}, {}| {{ let {} = *{}; let {} = *{}; if {} {{ std::cmp::Ordering::Less }} else if ({} == ",
                        "{}) {{ std::cmp::Ordering::Equal }} else {{ std::cmp::Ordering::Greater }} }}",
                    ),
                    first,
                    second,
                    first,
                    first,
                    second,
                    second,
                    self.gen_expr(body)?,
                    first,
                    second
                ));
            }
        }
        self.gen_expr(arg)
    }

    /// Render `a ^ b` (exponentiation). Floats use `powf`; integers use
    /// `wrapping_pow` so overflow wraps like the C and asm targets instead
    /// of panicking. Bare int literals are suffixed (`7_i32`) — a plain
    /// literal receiver is E0689-ambiguous in Rust (`7.wrapping_pow`), and
    /// the annotation also keeps a big exponent from re-narrowing to i32.
    /// A runtime-negative integer exponent yields 0 in every target; the
    /// guard is emitted only when the exponent is not already a
    /// non-negative literal, keeping the common `x ^ 2` shape clean.
    fn gen_power_expr(&self, left: &Expr, right: &Expr) -> Result<String, String> {
        // The checker requires the same numeric class on both sides, so a
        // float anywhere means a float power.
        if self.is_float_valued_expr(left) || self.is_float_valued_expr(right) {
            let l = self.gen_power_float_operand(left)?;
            let r = self.gen_expr(right)?;
            return Ok(format!("({}).powf({})", l, r));
        }
        // Power's result type is the base operand's type, so the i64/u64
        // classification of the whole expression follows the base alone
        // (unlike Add/Mul, where either side can widen).
        if self.is_u64_expr(left) {
            let l = self.gen_u64_operand(left)?;
            let r = self.gen_u64_operand(right)?;
            return Ok(format!("({}).wrapping_pow(({}) as u32)", l, r));
        }
        let l = self.suffix_i32_operand(left, &self.gen_expr(left)?);
        let i64_base = self.is_int64_expr(left) || self.power_i64_context.get();
        let l = if i64_base {
            // Coerce the base to i64 so the whole result is 64-bit: the
            // declaration (`var big i64 := 2 ^ 40`) has already registered
            // this shape as i64-valued (see is_int64_expr's Power arm).
            format!("(({}) as i64)", l)
        } else {
            l
        };
        let r = self.gen_expr(right)?;
        let non_negative_literal = matches!(right, Expr::Literal(Literal::Int(v))
            if parse_int_literal_i64(v).is_none_or(|value| value >= 0));
        let exponent = if i64_base {
            format!("(({}) as i64) as u32", r)
        } else {
            format!("({}) as u32", r)
        };
        if non_negative_literal || i64_base || self.is_int64_expr(right) || self.is_u64_expr(right)
        {
            Ok(format!("({}).wrapping_pow({})", l, exponent))
        } else {
            Ok(format!(
                "(if ({r}) < 0 {{ 0 }} else {{ ({}).wrapping_pow({}) }})",
                l, exponent
            ))
        }
    }

    /// A bare float-literal receiver is E0689-ambiguous in a method call
    /// (`(3.0).powf(2.0)`); anchor it with an `_f64` suffix.
    fn gen_power_float_operand(&self, expr: &Expr) -> Result<String, String> {
        Ok(match expr {
            Expr::Literal(Literal::Float(value)) => format!("{value}_f64"),
            Expr::UnaryOp {
                op: UnaryOp::Neg,
                expr: inner,
            } => match inner.as_ref() {
                Expr::Literal(Literal::Float(value)) => format!("-{value}_f64"),
                other => format!("(-{})", self.gen_expr(other)?),
            },
            Expr::Parenthesized(inner) => self.gen_power_float_operand(inner)?,
            other => self.gen_expr(other)?,
        })
    }

    fn gen_binary_op(&self, op: &BinaryOp) -> String {
        match op {
            BinaryOp::Add => "+",
            BinaryOp::Sub => "-",
            BinaryOp::Mul => "*",
            BinaryOp::Div => "/",
            BinaryOp::Mod => "%",
            // Power never reaches the infix renderer: gen_expr and
            // render_anchored_int both route it to gen_power_expr.
            BinaryOp::Power => unreachable!("power is rendered by gen_power_expr"),
            BinaryOp::Eq => "==",
            BinaryOp::NotEq => "!=",
            BinaryOp::Lt => "<",
            BinaryOp::Gt => ">",
            BinaryOp::LtEq => "<=",
            BinaryOp::GtEq => ">=",
            BinaryOp::And => "&&",
            BinaryOp::Or => "||",
            BinaryOp::BitAnd => "&",
            BinaryOp::BitOr => "|",
            BinaryOp::BitXor => "^",
            BinaryOp::Shl => "<<",
            BinaryOp::Shr => ">>",
        }
        .to_string()
    }

    fn is_string_type(ty: &Type) -> bool {
        matches!(ty, Type::Named(name) if name == "string" || name == "ustring")
    }

    fn is_string_expr(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Literal(Literal::String(_) | Literal::UnicodeString(_)) => true,
            Expr::Identifier(name) => self.is_string_name(name),
            Expr::Call { func, .. } => match func.as_ref() {
                Expr::Identifier(name) => self.string_functions.contains(name),
                _ => false,
            },
            Expr::MethodCall { object, method, .. } => {
                self.expression_type_name(object)
                    .map(|type_name| self.string_methods.contains(&(type_name, method.clone())))
                    .unwrap_or(false)
                    || matches!(method.as_str(), "get_line" | "pad_left" | "to_string")
            }
            Expr::BinaryOp {
                op: BinaryOp::Add,
                left,
                right,
            } => self.is_string_expr(left) || self.is_string_expr(right),
            Expr::Parenthesized(inner) => self.is_string_expr(inner),
            Expr::Get(get) => !get.flags.iter().any(|flag| {
                matches!(
                    flag,
                    GetFlag::Bytes(_) | GetFlag::As(_) | GetFlag::Timeout(_)
                )
            }),
            _ => false,
        }
    }

    fn is_bytes_expr(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Literal(Literal::Bytes(_)) => true,
            Expr::Identifier(_) => self
                .expression_type_name(expr)
                .is_some_and(|type_name| type_name == "bytes"),
            Expr::Get(get) => get
                .flags
                .iter()
                .any(|flag| matches!(flag, GetFlag::Bytes(_))),
            Expr::Parenthesized(inner) => self.is_bytes_expr(inner),
            _ => false,
        }
    }

    fn expr_enum_type(&self, expr: &Expr) -> Option<String> {
        match expr {
            Expr::Identifier(name) => self
                .enum_variants
                .get(name)
                .and_then(|qualified| qualified.split_once("::"))
                .map(|(enum_name, _)| enum_name.to_string()),
            Expr::Enum { enum_name, .. } if !enum_name.is_empty() => Some(enum_name.clone()),
            Expr::Call { func, .. } => match func.as_ref() {
                Expr::Identifier(name) => self
                    .enum_variants
                    .get(name)
                    .and_then(|qualified| qualified.split_once("::"))
                    .map(|(enum_name, _)| enum_name.to_string()),
                _ => None,
            },
            _ => None,
        }
    }

    fn expression_type_name(&self, expr: &Expr) -> Option<String> {
        match expr {
            Expr::Identifier(name) => self
                .type_scopes
                .borrow()
                .iter()
                .rev()
                .find_map(|scope| scope.get(name).cloned()),
            Expr::Struct { name, .. } => Some(name.clone()),
            Expr::Parenthesized(inner) => self.expression_type_name(inner),
            _ => None,
        }
    }

    fn is_string_name(&self, name: &str) -> bool {
        self.string_scopes
            .borrow()
            .iter()
            .rev()
            .any(|scope| scope.contains(name))
    }

    fn declare_string(&self, name: String) {
        if let Some(scope) = self.string_scopes.borrow_mut().last_mut() {
            scope.insert(name);
        }
    }

    fn declare_type(&self, name: String, type_name: String) {
        if let Some(scope) = self.type_scopes.borrow_mut().last_mut() {
            scope.insert(name, type_name);
        }
    }

    fn enter_scope(&self) {
        self.string_scopes.borrow_mut().push(HashSet::new());
        self.type_scopes.borrow_mut().push(HashMap::new());
        self.vec_scopes.borrow_mut().push(HashSet::new());
        self.vec_element_scopes.borrow_mut().push(HashMap::new());
    }

    fn exit_scope(&self) {
        if self.string_scopes.borrow().len() > 1 {
            self.string_scopes.borrow_mut().pop();
            self.type_scopes.borrow_mut().pop();
            self.vec_scopes.borrow_mut().pop();
            self.vec_element_scopes.borrow_mut().pop();
        }
    }

    fn is_vec_name(&self, name: &str) -> bool {
        self.vec_scopes
            .borrow()
            .iter()
            .rev()
            .any(|scope| scope.contains(name))
    }

    fn declare_vec(&self, name: String) {
        if let Some(scope) = self.vec_scopes.borrow_mut().last_mut() {
            scope.insert(name);
        }
    }

    fn declare_vec_element(&self, name: String, element: String) {
        if let Some(scope) = self.vec_element_scopes.borrow_mut().last_mut() {
            scope.insert(name, element);
        }
    }

    /// Whether a type annotation denotes a vector-like value (Vec, array,
    /// bytes, or a Map/Set collection).
    fn is_vec_type(ty: &Type) -> bool {
        matches!(ty, Type::Vec(_) | Type::Array(_, _))
            || matches!(ty, Type::Named(name) if name == "bytes")
            || matches!(
                ty,
                Type::Generic { name, .. } if matches!(name.as_str(), "Vec" | "Set" | "Map")
            )
    }

    /// Whether an expression produces a vector-like value (for `{:?}` put
    /// formatting): array literals, vector-typed names, and the methods and
    /// builtins that return vectors.
    fn is_vec_expr(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Array(_) => true,
            Expr::Identifier(name) => {
                self.is_vec_name(name)
                    || self.expression_type_name(expr).is_some_and(|type_name| {
                        type_name.starts_with("Map<") || type_name.starts_with("Set<")
                    })
            }
            Expr::Call { func, .. } => {
                matches!(func.as_ref(), Expr::Identifier(name) if name == "db_execute")
            }
            Expr::MethodCall { object, method, .. } => {
                matches!(
                    method.as_str(),
                    "map" | "filter" | "split" | "sort_by" | "collect"
                ) || (method == "await" && self.is_vec_expr(object))
            }
            Expr::Get(get) => get
                .flags
                .iter()
                .any(|flag| matches!(flag, GetFlag::Bytes(_))),
            Expr::Parenthesized(inner) => self.is_vec_expr(inner),
            _ => false,
        }
    }

    /// Element type name of a vector type annotation (`Vec<T>`/`[T; n]`).
    fn vec_element_type_of_type(&self, ty: &Type) -> Result<Option<String>, String> {
        Ok(match ty {
            Type::Vec(inner) | Type::Array(inner, _) => Some(self.gen_type(inner)?),
            Type::Generic { name, args } if name == "Vec" => {
                args.first().map(|inner| self.gen_type(inner)).transpose()?
            }
            _ => None,
        })
    }

    /// Element type name inferred from an array literal's first element.
    fn array_element_type(&self, expr: &Expr) -> Option<String> {
        match expr {
            Expr::Array(elements) => elements.first().and_then(|e| self.expr_element_type(e)),
            Expr::Parenthesized(inner) => self.array_element_type(inner),
            _ => None,
        }
    }

    fn expr_element_type(&self, expr: &Expr) -> Option<String> {
        match expr {
            Expr::Literal(Literal::Int(_)) => Some("i32".to_string()),
            Expr::Literal(Literal::Float(_)) => Some("f64".to_string()),
            Expr::Literal(Literal::String(_) | Literal::UnicodeString(_)) => {
                Some("String".to_string())
            }
            Expr::Literal(Literal::Char(_)) => Some("char".to_string()),
            Expr::Literal(Literal::Bool(_)) => Some("bool".to_string()),
            Expr::UnaryOp {
                op: UnaryOp::Neg,
                expr: inner,
            } => self.expr_element_type(inner),
            Expr::Identifier(_) => self.expression_type_name(expr),
            _ => None,
        }
    }

    /// Element type name of a vector expression, walking through `.iter()`/
    /// `.filter()`/`.map()` chains to the underlying collection (for `map`,
    /// the callback's return type).
    fn vec_element_type_of(&self, expr: &Expr) -> Option<String> {
        match expr {
            Expr::Identifier(name) => self
                .vec_element_scopes
                .borrow()
                .iter()
                .rev()
                .find_map(|scope| scope.get(name).cloned()),
            Expr::MethodCall { object, method, .. }
                if matches!(method.as_str(), "iter" | "filter") =>
            {
                self.vec_element_type_of(object)
            }
            Expr::MethodCall {
                object: _,
                method,
                args,
                ..
            } if method == "map" => args.first().and_then(|arg| self.closure_result_type(arg)),
            Expr::Array(_) => self.array_element_type(expr),
            Expr::Parenthesized(inner) => self.vec_element_type_of(inner),
            _ => None,
        }
    }

    /// Best-effort guess of a closure's return type, for `.map(f).sum()`
    /// turbofish inference. Covers literals, arithmetic with literals, and
    /// `to_string()`.
    fn closure_result_type(&self, expr: &Expr) -> Option<String> {
        let body = match expr {
            Expr::Closure { body, .. } => body.as_ref(),
            Expr::Parenthesized(inner) => match inner.as_ref() {
                Expr::Closure { body, .. } => body.as_ref(),
                other => other,
            },
            _ => return None,
        };
        match body {
            Expr::Literal(Literal::Int(_)) => Some("i32".to_string()),
            Expr::Literal(Literal::Float(_)) => Some("f64".to_string()),
            Expr::Literal(Literal::String(_) | Literal::UnicodeString(_)) => {
                Some("String".to_string())
            }
            Expr::Literal(Literal::Bool(_)) => Some("bool".to_string()),
            Expr::BinaryOp {
                op:
                    BinaryOp::Add
                    | BinaryOp::Sub
                    | BinaryOp::Mul
                    | BinaryOp::Div
                    | BinaryOp::Mod
                    | BinaryOp::BitAnd
                    | BinaryOp::BitOr
                    | BinaryOp::BitXor,
                left,
                right,
            } => self
                .expr_element_type(left)
                .or_else(|| self.expr_element_type(right)),
            Expr::MethodCall { method, .. } if method == "to_string" => Some("String".to_string()),
            Expr::Identifier(name) => self
                .string_scopes
                .borrow()
                .iter()
                .rev()
                .any(|scope| scope.contains(name))
                .then(|| "String".to_string()),
            _ => None,
        }
    }

    /// Whether an expression is (or chains from) `xs.iter()` — i.e. it is
    /// already an owned-element iterator, so higher-order methods must not
    /// re-add `.iter().cloned()` or eagerly `.collect()`.
    fn is_iterator_expr(&self, expr: &Expr) -> bool {
        match expr {
            Expr::MethodCall { method, .. } if method == "iter" => true,
            Expr::MethodCall { object, method, .. }
                if matches!(method.as_str(), "map" | "filter") =>
            {
                self.is_iterator_expr(object)
            }
            Expr::Parenthesized(inner) => self.is_iterator_expr(inner),
            _ => false,
        }
    }

    /// Whether an expression has a `Map<...>` type (for `get`/`insert`
    /// lowering that needs to borrow keys).
    fn is_map_expr(&self, expr: &Expr) -> bool {
        self.expression_type_name(expr)
            .is_some_and(|name| name.starts_with("Map<"))
    }

    /// Whether an expression has a `Set<...>` type (for `contains`/`remove`
    /// which borrow their element).
    fn is_set_expr(&self, expr: &Expr) -> bool {
        self.expression_type_name(expr)
            .is_some_and(|name| name.starts_with("Set<"))
    }

    /// Write a line with indent. Writes indent characters directly to avoid
    /// allocating a String via `repeat()` on every line.
    fn writeln(&mut self, s: &str) {
        // Record the exact target line for the statement being emitted, if
        // the emit loop knows its source offset.  The offset is consumed
        // once so nested statements inside a multi-line construct record at
        // their own (later) lines.
        if let Some(offset) = self.active_statement_offset.take() {
            self.statement_locations.push((self.current_line, offset));
        }
        for _ in 0..self.indent {
            self.output.push_str("    ");
        }
        self.output.push_str(s);
        self.output.push('\n');
        self.current_line += 1;
    }

    /// Write a formatted line directly to the output buffer, avoiding the
    /// intermediate String allocation from `format!`.
    fn writeln_fmt(&mut self, args: std::fmt::Arguments<'_>) -> Result<(), String> {
        if let Some(offset) = self.active_statement_offset.take() {
            self.statement_locations.push((self.current_line, offset));
        }
        for _ in 0..self.indent {
            self.output.push_str("    ");
        }
        use std::fmt::Write;
        self.output.write_fmt(args).map_err(|e| e.to_string())?;
        self.output.push('\n');
        self.current_line += 1;
        Ok(())
    }

    /// Exact (target line, source byte offset) mappings recorded while
    /// generating.  The source-map layer converts offsets to source lines.
    pub fn statement_locations(&self) -> &[(usize, usize)] {
        &self.statement_locations
    }
}

impl Default for IntermediateRepresentationCodeGen {
    fn default() -> Self {
        Self::new()
    }
}

fn named_type_name(ty: &Type) -> Option<String> {
    match ty {
        Type::Named(name) if name != "string" && name != "ustring" && name != "Self" => {
            Some(name.clone())
        }
        // Structured containers register under their rendered name so
        // `expression_type_name` can detect `Map<...>` receivers.
        Type::Generic { name, args } if matches!(name.as_str(), "Map" | "Set" | "Vec") => {
            let rendered: Vec<String> = args
                .iter()
                .map(|arg| match arg {
                    Type::Named(n) if matches!(n.as_str(), "string" | "ustring" | "String") => {
                        "String".to_string()
                    }
                    Type::Named(n) if n == "uchar" => "char".to_string(),
                    Type::Named(n) if n == "byte" => "u8".to_string(),
                    Type::Named(n) => n.clone(),
                    other => format!("{other:?}"),
                })
                .collect();
            Some(format!("{}<{}>", name, rendered.join(", ")))
        }
        _ => None,
    }
}

fn is_closure_expr(expr: &Expr) -> bool {
    match expr {
        Expr::Closure { .. } => true,
        Expr::Parenthesized(inner) => is_closure_expr(inner),
        _ => false,
    }
}

fn collect_returned_binding_names(statements: &[Statement]) -> HashSet<String> {
    let mut names = HashSet::new();
    collect_returned_binding_names_from_statements(statements, &mut names);
    names
}

fn collect_returned_binding_names_from_statements(
    statements: &[Statement],
    names: &mut HashSet<String>,
) {
    for statement in statements {
        match statement {
            Statement::Return(Some(expr)) => {
                if let Some(name) = returned_binding_name(expr) {
                    names.insert(name.to_string());
                }
                collect_returned_binding_names_from_expr(expr, names);
            }
            Statement::If {
                then_block,
                else_block,
                ..
            } => {
                collect_returned_binding_names_from_statements(then_block, names);
                if let Some(else_block) = else_block {
                    collect_returned_binding_names_from_statements(else_block, names);
                }
            }
            Statement::Block(statements) => {
                collect_returned_binding_names_from_statements(statements, names);
            }
            Statement::Match { arms, .. } => {
                for arm in arms {
                    match &arm.body {
                        MatchArmBody::Expression(expr) => {
                            collect_returned_binding_names_from_expr(expr, names);
                        }
                        MatchArmBody::Block(statements) => {
                            collect_returned_binding_names_from_statements(statements, names);
                        }
                    }
                }
            }
            Statement::Expression(expr) => {
                collect_returned_binding_names_from_expr(expr, names);
            }
            // Nested functions have their own return-binding scope.
            Statement::NestedFunction(_)
            | Statement::ForeignBlock { .. }
            | Statement::Return(None)
            | Statement::Break
            | Statement::Continue
            | Statement::VarDecl { .. }
            | Statement::LetDecl { .. }
            | Statement::Assignment { .. }
            | Statement::Mutation { .. }
            | Statement::Put { .. }
            | Statement::Error(_)
            | Statement::Warn(_)
            | Statement::Info(_) => {}
        }
    }
}

fn collect_returned_binding_names_from_expr(expr: &Expr, names: &mut HashSet<String>) {
    match expr {
        // Do not inspect closure bodies: returns inside a closure are not
        // returns from the enclosing function.
        Expr::Closure { .. } => {}
        Expr::If {
            then_block,
            else_block,
            ..
        } => {
            collect_returned_binding_names_from_statements(then_block, names);
            if let Some(else_block) = else_block {
                collect_returned_binding_names_from_statements(else_block, names);
            }
        }
        Expr::Match { arms, .. } => {
            for arm in arms {
                match &arm.body {
                    MatchArmBody::Expression(expr) => {
                        collect_returned_binding_names_from_expr(expr, names);
                    }
                    MatchArmBody::Block(statements) => {
                        collect_returned_binding_names_from_statements(statements, names);
                    }
                }
            }
        }
        Expr::LoopRange { body, .. }
        | Expr::ForLoop { body, .. }
        | Expr::InfiniteLoop(body)
        | Expr::UnsafeBlock(body) => {
            collect_returned_binding_names_from_statements(body, names);
        }
        _ => {}
    }
}

fn returned_binding_name(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Identifier(name) => Some(name),
        Expr::Parenthesized(inner) => returned_binding_name(inner),
        _ => None,
    }
}

fn statement_contains_await(statement: &Statement) -> bool {
    match statement {
        Statement::Expression(expr) => expr_contains_await(expr),
        Statement::Return(Some(expr)) => expr_contains_await(expr),
        Statement::Put { expr, .. } => expr_contains_await(expr),
        Statement::If {
            then_block,
            else_block,
            ..
        } => {
            then_block.iter().any(statement_contains_await)
                || else_block
                    .as_ref()
                    .is_some_and(|block| block.iter().any(statement_contains_await))
        }
        Statement::Block(statements) => statements.iter().any(statement_contains_await),
        Statement::Match { scrutinee, arms } => {
            expr_contains_await(scrutinee)
                || arms.iter().any(|arm| match &arm.body {
                    MatchArmBody::Expression(expr) => expr_contains_await(expr),
                    MatchArmBody::Block(statements) => {
                        statements.iter().any(statement_contains_await)
                    }
                })
        }
        _ => false,
    }
}

fn expr_contains_await(expr: &Expr) -> bool {
    match expr {
        Expr::MethodCall { method, .. } if method == "await" => true,
        Expr::Call { func, args } => {
            expr_contains_await(func) || args.iter().any(expr_contains_await)
        }
        Expr::MethodCall { object, args, .. } => {
            expr_contains_await(object) || args.iter().any(expr_contains_await)
        }
        Expr::BinaryOp { left, right, .. } => {
            expr_contains_await(left) || expr_contains_await(right)
        }
        Expr::UnaryOp { expr, .. } => expr_contains_await(expr),
        Expr::Index { object, index } => {
            expr_contains_await(object) || expr_contains_await(index)
        }
        Expr::Parenthesized(inner) => expr_contains_await(inner),
        Expr::If { condition, .. } => expr_contains_await(condition),
        Expr::Match { scrutinee, arms } => {
            expr_contains_await(scrutinee)
                || arms.iter().any(|arm| {
                    matches!(&arm.body, MatchArmBody::Expression(expr) if expr_contains_await(expr))
                })
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    /// Transpile Poly source through the full intermediate representation pipeline.
    fn transpile(source: &str) -> String {
        crate::transpile(source).unwrap_or_else(|e| panic!("transpile should succeed: {e}"))
    }

    #[test]
    fn while_nested_inside_if_emits_real_loop() -> Result<(), Box<dyn std::error::Error>> {
        // The parser encodes `while` as an if-expression without an else
        // block. When such a loop sits inside another conditional (or any
        // block rendered by the inline expression path), it must still be
        // emitted as a `while` — not as a one-shot `if`.
        let rust = transpile(
            concat!(
                "fn main()\n    var n i32 := 0\n    var total i32 := 0\n    if true\n        while n < 4\n   ",
                "         total := total + 3\n            n := n + 1\n        end while\n    end if\n    put ",
                "total\nend fn",
            ),
        );
        assert!(
            rust.contains("while (n < 4) {"),
            "nested while must emit a real loop: {rust}"
        );
        Ok(())
    }

    #[test]
    fn while_nested_inside_match_arm_emits_real_loop() -> Result<(), Box<dyn std::error::Error>> {
        let rust = transpile(
            concat!(
                "fn main()\n    var total i32 := 0\n    var n i32 := 0\n    var mode i32 := 1\n    match mode",
                "\n        1,\n            while n < 4\n                total := total + 3\n                n",
                " := n + 1\n            end while\n        _,\n            put 0\n    end match\n    put tota",
                "l\nend fn",
            ),
        );
        assert!(
            rust.contains("while (n < 4) {"),
            "while in match arm must emit a real loop: {rust}"
        );
        Ok(())
    }

    #[test]
    fn append_redirect_inside_loop_emits_io_write_import() -> Result<(), Box<dyn std::error::Error>>
    {
        // Append redirects inside a loop body go through the inline
        // statement generator, which must still request the `io::Write`
        // import that `writeln!` needs.
        let rust = transpile(
            "fn main()\n    loop i 0..3\n        put \"Line \" + i.to_string() to \"out.txt\" -append\n    end loop\nend fn",
        );
        assert!(
            rust.contains("use std::io::Write;"),
            "missing io::Write import: {rust}"
        );
        Ok(())
    }

    #[test]
    fn prepend_redirect_reads_then_writes_front() -> Result<(), Box<dyn std::error::Error>> {
        // `-prepend` must read the existing file (missing file -> empty),
        // insert the new line at the front, then write the whole thing back.
        let rust = transpile("fn main()\n    put \"Hello\" to \"Hi.txt\" -prepend\nend fn");
        assert!(
            rust.contains("std::fs::read_to_string"),
            "prepend must read existing file contents: {rust}"
        );
        assert!(
            rust.contains("content.insert_str(0,"),
            "prepend must insert the new content at the front: {rust}"
        );
        assert!(
            rust.contains("std::fs::write("),
            "prepend must write the file back: {rust}"
        );
        Ok(())
    }

    #[test]
    fn prepend_redirect_inside_loop_uses_inline_generator() -> Result<(), Box<dyn std::error::Error>>
    {
        // The same statement inside a loop body goes through the inline
        // statement generator instead of `gen_put`; it must lower identically.
        let rust = transpile(
            "fn main()\n    loop i 0..3\n        put \"Line \" + i.to_string() to \"out.txt\" -prepend\n    end loop\nend fn",
        );
        assert!(
            rust.contains("std::fs::read_to_string"),
            "prepend in a loop must read existing file contents: {rust}"
        );
        assert!(
            rust.contains("content.insert_str(0,"),
            "prepend in a loop must insert the new content at the front: {rust}"
        );
        Ok(())
    }

    #[test]
    fn string_append_emits_in_place_push_str() -> Result<(), Box<dyn std::error::Error>> {
        // `s := s + <string>` on a string variable lowers to in-place
        // `push_str` so repeated appends stay amortized-O(1) instead of
        // allocating a fresh `format!` String per assignment.
        let rust = transpile(concat!(
            "fn main()\n    var output ustring := \"\"\n",
            "    output := output + \"abc\"\n",
            "    output := output + \"def\"\nend fn"
        ));
        assert!(
            rust.contains("output.push_str(&(String::from(\"abc\")));"),
            "expected push_str lowering: {rust}"
        );
        assert!(
            rust.contains("output.push_str(&(String::from(\"def\")));"),
            "expected push_str lowering: {rust}"
        );
        Ok(())
    }

    #[test]
    fn string_append_chain_keeps_every_operand() -> Result<(), Box<dyn std::error::Error>> {
        // Regression: `s := s + "b" + "c"` parses as `(s + "b") + "c"`; the
        // suffix collector used to return only the outermost operand,
        // silently dropping `"b"` and printing `ac` instead of `abc`.
        let rust =
            transpile("fn main()\n    var s ustring := \"a\"\n    s := s + \"b\" + \"c\"\nend fn");
        assert!(
            rust.contains("s.push_str(&(String::from(\"b\")));"),
            "inner operand lost: {rust}"
        );
        assert!(
            rust.contains("s.push_str(&(String::from(\"c\")));"),
            "outer operand lost: {rust}"
        );
        Ok(())
    }

    #[test]
    fn string_repeat_and_vec_join_codegen() -> Result<(), Box<dyn std::error::Error>> {
        let rust = transpile(
            concat!(
                "fn main()\n    put \"#\".repeat(5)\n    var parts Vec<ustring> := [unicode \"a\"]\n    put p",
                "arts.join(\", \")\nend fn",
            ),
        );
        assert!(rust.contains("String::from(\"#\").repeat(5 as usize)"));
        assert!(rust.contains("parts.join(String::from(\", \").as_str())"));
        Ok(())
    }

    #[test]
    fn empty_array_initializers_for_map_and_set_emit_collections(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let rust = transpile(
            "fn main()\n    var m Map<string, i32> := []\n    var s Set<i32> := []\n    var v Vec<i32> := []\nend fn",
        );
        assert!(
            rust.contains("std::collections::HashMap::new()"),
            "missing HashMap::new(): {rust}"
        );
        assert!(
            rust.contains("std::collections::HashSet::new()"),
            "missing HashSet::new(): {rust}"
        );
        assert!(
            rust.contains("let mut v: Vec<i32> = vec![];"),
            "missing vec![]: {rust}"
        );
        Ok(())
    }

    #[test]
    fn non_empty_arrays_are_unchanged() -> Result<(), Box<dyn std::error::Error>> {
        let rust = transpile("fn main()\n    var v Vec<i32> := [1, 2, 3]\nend fn");
        assert!(rust.contains("vec![1, 2, 3]"), "{rust}");
        Ok(())
    }

    #[test]
    fn string_append_inside_loop_body_pushes_in_place() -> Result<(), Box<dyn std::error::Error>> {
        // `row := row + ...` on a string declared inside a loop body (rendered
        // by `gen_statement_str`) lowers to in-place `push_str`, keeping the
        // append amortized-O(1) inside loops.
        let rust = transpile(
            concat!(
                "fn main()\n    loop i 1..2\n        var row ustring := \"\"\n        row := row + i.to_strin",
                "g()\n        put row\n    end loop\nend fn",
            ),
        );
        assert!(
            rust.contains("row.push_str(&(format!(\"{:?}\", i)));"),
            "string append in loop body must push in place: {rust}"
        );
        Ok(())
    }

    #[test]
    fn put_vec_declared_in_loop_body_uses_debug_formatting(
    ) -> Result<(), Box<dyn std::error::Error>> {
        // A vector declared inside a loop body must register as a vector so
        // `put buf` lowers to `println!(\"{:?}\", buf)` instead of `{}`.
        let rust = transpile(
            "fn main()\n    loop i 1..2\n        var buf Vec<i32> := []\n        put buf\n    end loop\nend fn",
        );
        assert!(
            rust.contains("println!(\"{:?}\", buf);"),
            "vector put in loop body must use debug formatting: {rust}"
        );
        Ok(())
    }

    #[test]
    fn function_returning_closure_emits_impl_fn_and_move() -> Result<(), Box<dyn std::error::Error>>
    {
        let rust = transpile("fn make_adder(n: i32): |x: i32| i32\n    return |x| x + n\nend fn");
        assert!(
            rust.contains("fn make_adder(n: i32) -> impl Fn(i32) -> i32 {"),
            "missing impl Fn return: {rust}"
        );
        assert!(
            rust.contains("return move |x| (x + n);"),
            "missing move closure: {rust}"
        );
        Ok(())
    }

    #[test]
    fn closure_binding_returned_from_function_emits_move() -> Result<(), Box<dyn std::error::Error>>
    {
        let rust = transpile(
            "fn make_adder(n: i32): |x: i32| i32\n    var f := |x| x + n\n    return f\nend fn",
        );
        assert!(
            rust.contains("let mut f = move |x| (x + n);"),
            "returned closure binding must move captures: {rust}"
        );
        Ok(())
    }

    #[test]
    fn infinite_loop_emits_rust_loop() -> Result<(), Box<dyn std::error::Error>> {
        let rust = transpile(
            concat!(
                "fn main()\n    var count i32 := 0\n    loop\n        count := count + 1\n        if count = ",
                "3,\n            break\n        end if\n    end loop\nend fn",
            ),
        );
        assert!(rust.contains("loop {"), "missing loop block: {rust}");
        assert!(
            rust.contains("count = (count).wrapping_add(1_i32);"),
            "missing body: {rust}"
        );
        assert!(rust.contains("break;"), "missing break: {rust}");
        Ok(())
    }

    #[test]
    fn multiple_get_flags_parse_and_lower() -> Result<(), Box<dyn std::error::Error>> {
        let rust = transpile(
            concat!(
                "fn main()\n    match get --timeout 5000 --default unicode \"0\"\n        Ok(input), put inpu",
                "t\n        Error(e), error e\n    end match\nend fn",
            ),
        );
        assert!(
            rust.contains("Ok::<String, String>"),
            "missing Result-returning get: {rust}"
        );
        Ok(())
    }

    #[test]
    fn collection_loops_borrow_and_destructure_enumerate() -> Result<(), Box<dyn std::error::Error>>
    {
        let rust = transpile(
            concat!(
                "fn main()\n    var fruits Vec<ustring> := []\n    loop fruit in fruits\n        put fruit\n ",
                "   end loop\n    loop (index, fruit) in fruits.enumerate()\n        put index\n        put f",
                "ruit\n    end loop\nend fn",
            ),
        );
        assert!(
            rust.contains("for fruit in fruits.iter().cloned() {"),
            "collection loop must borrow (not move) and bind owned values: {rust}"
        );
        assert!(
            rust.contains("for (index, fruit) in fruits.iter().cloned().enumerate() {"),
            "enumerate loop must destructure and borrow: {rust}"
        );
        Ok(())
    }

    #[test]
    fn for_loop_enumerate_borrows_receiver() -> Result<(), Box<dyn std::error::Error>> {
        // `for (idx, val) in items.enumerate()` must lower to
        // `items.iter().enumerate()` (borrowing the receiver) rather than the
        // broken `items.enumerate().iter()`.
        let rust = transpile(
            concat!(
                "fn main()\n    var items := [5, 6]\n    for (idx, val) in items.enumerate()\n        put idx",
                "\n        put val\n    end for\nend fn",
            ),
        );
        assert!(
            rust.contains("for (idx, val) in items.iter().cloned().enumerate() {"),
            "for-loop enumerate must borrow the receiver: {rust}"
        );
        assert!(
            !rust.contains("enumerate().iter()"),
            "must not call .iter() on the enumerate result: {rust}"
        );
        Ok(())
    }

    #[test]
    fn indexed_bitwise_update_uses_compound_assignment() -> Result<(), Box<dyn std::error::Error>> {
        // `xs[i / 2] := xs[i / 2] bitor bit` must evaluate the index once and
        // use `|=`, not load/store the same slot twice with two bounds checks.
        let rust = transpile(concat!(
            "fn main()\n    var xs Vec<u64> := [0, 0]\n    var i i32 := 0\n",
            "    var bit u64 := 1\n    xs[i / 2] := xs[i / 2] bitor bit\n",
            "    xs[0] := xs[0] bitand bit\n    xs[1] := xs[1] xor bit\nend fn"
        ));
        assert!(
            rust.contains("xs[(((i).wrapping_div(2_i32))) as usize] |= (bit) as u64;"),
            "expected compound |= for side-effect-free index: {rust}"
        );
        assert!(
            rust.contains("xs[(0) as usize] &= (bit) as u64;"),
            "expected compound &=: {rust}"
        );
        assert!(
            rust.contains("xs[(1) as usize] ^= (bit) as u64;"),
            "expected compound ^=: {rust}"
        );
        Ok(())
    }

    #[test]
    fn indexed_bitwise_update_with_side_effect_index_is_not_merged(
    ) -> Result<(), Box<dyn std::error::Error>> {
        // A side-effecting index must still be evaluated for both reads and
        // writes, so it cannot become a compound assignment.
        let rust = transpile(concat!(
            "fn main()\n    var xs Vec<u64> := [0]\n    var stack Vec<i32> := [0]\n",
            "    var bit u64 := 1\n    xs[stack.pop()] := xs[stack.pop()] bitor bit\nend fn"
        ));
        assert!(
            !rust.contains("|="),
            "side-effecting index must not be lowered to compound assignment: {rust}"
        );
        Ok(())
    }

    #[test]
    fn tuple_element_assignment_emits_rust_assignment() -> Result<(), Box<dyn std::error::Error>> {
        let rust = transpile(
            "fn main()\n    var pair := (10, true)\n    pair.0 := 99\n    pair.1 := false\nend fn",
        );
        assert!(rust.contains("pair.0 = 99;"), "{rust}");
        assert!(rust.contains("pair.1 = false;"), "{rust}");
        Ok(())
    }

    #[test]
    fn assigned_parameters_lower_to_mut_bindings() -> Result<(), Box<dyn std::error::Error>> {
        // Regression: Poly parameters have value semantics — assigning to
        // one rebinds the local copy (C/JS/asm all did). The Rust signature
        // must mark assigned parameters `mut`, or valid Poly fails with
        // rustc E0384.
        let rust = transpile(
            "fn f(x: i32): i32\n    x := x + 1\n    return x\nend fn\n\nfn main()\n    put f(5)\nend fn",
        );
        assert!(
            rust.contains("fn f(mut x: i32) -> i32"),
            "assigned parameter must be `mut`: {rust}"
        );
        let unassigned =
            transpile("fn g(x: i32): i32\n    return x\nend fn\n\nfn main()\n    put g(1)\nend fn");
        assert!(
            unassigned.contains("fn g(x: i32) -> i32"),
            "unassigned parameters must stay immutable: {unassigned}"
        );
        Ok(())
    }

    #[test]
    fn loop_range_uses_declared_variable() -> Result<(), Box<dyn std::error::Error>> {
        let rust = transpile(
            "fn main()\n    loop value 1..3, 7, 19..20\n        put value\n    end loop\nend fn",
        );
        assert!(
            rust.contains("for value in (1..=3).chain(std::iter::once(7)).chain((19..=20))"),
            "{rust}"
        );
        assert!(rust.contains("println!(\"{}\", value);"), "{rust}");
        assert!(
            !rust.contains("for i in"),
            "implicit loop variable leaked: {rust}"
        );
        Ok(())
    }

    #[test]
    fn vec_hof_methods_emit_iterator_chains() -> Result<(), Box<dyn std::error::Error>> {
        let rust = transpile(
            concat!(
                "fn main()\n    var xs := [1, 2, 3]\n    put xs.map(|x| x * 2)[0]\n    put xs.filter(|x| x mo",
                "d 2 = 0)\n    put xs.reduce(0, |acc, x| acc + x)\nend fn",
            ),
        );
        assert!(
            rust.contains("xs.iter().cloned().map(|x| (x * 2)).collect::<Vec<_>>()[(0) as usize]"),
            "missing map lowering: {rust}"
        );
        assert!(
            rust.contains("let x = *x;"),
            "missing filter deref binding: {rust}"
        );
        assert!(
            rust.contains("xs.iter().cloned().fold(0, |acc, x| (acc + x))"),
            "missing reduce lowering: {rust}"
        );
        Ok(())
    }

    #[test]
    fn put_of_vectors_uses_debug_formatting() -> Result<(), Box<dyn std::error::Error>> {
        let rust = transpile(
            concat!(
                "fn main()\n    var xs := [1, 2, 3]\n    var typed Vec<i32> := [4, 5]\n    put xs\n    put ty",
                "ped\n    put [9, 8]\n    put xs.map(|x| x * 2)\nend fn",
            ),
        );
        assert!(
            rust.contains("println!(\"{:?}\", xs);"),
            "missing {{:?}}: {rust}"
        );
        assert!(
            rust.contains("println!(\"{:?}\", typed);"),
            "missing {{:?}}: {rust}"
        );
        assert!(
            rust.contains("println!(\"{:?}\", vec![9, 8]);"),
            "missing {{:?}}: {rust}"
        );
        assert!(
            rust.contains(
                "println!(\"{:?}\", xs.iter().cloned().map(|x| (x * 2)).collect::<Vec<_>>());"
            ),
            "missing {{:?}} on map result: {rust}"
        );
        Ok(())
    }

    #[test]
    fn string_hof_methods_emit_chars() -> Result<(), Box<dyn std::error::Error>> {
        let rust = transpile(
            concat!(
                "fn main()\n    put \"hello\".map(|c| c)\n    put \"hello\".filter(|c| c != unicode 'l')\n   ",
                " put \"hello\".reduce(0, |acc, c| acc + (c as i32))\nend fn",
            ),
        );
        assert!(
            rust.contains("String::from(\"hello\").chars().map(|c| c).collect::<Vec<_>>()"),
            "missing string map: {rust}"
        );
        assert!(
            rust.contains("String::from(\"hello\").chars().filter(|c| { let c = *c; (c != 'l') }).collect::<Vec<_>>()"),
            "missing string filter: {rust}"
        );
        assert!(
            rust.contains("String::from(\"hello\").chars().fold(0, |acc, c| (acc + (c as i32)))"),
            "missing string reduce: {rust}"
        );
        Ok(())
    }

    #[test]
    fn sort_by_emits_ordering_wrapper() -> Result<(), Box<dyn std::error::Error>> {
        let rust = transpile(
            "fn main()\n    var xs := [3, 1, 2]\n    put xs.sort_by(|a, b| a > b)\nend fn",
        );
        assert!(
            rust.contains(concat!(
                "v.sort_by(|a, b| { let a = *a; let b = *b; if (a > b) { std::cmp::Ordering::Less } else if (",
                "a == b) { std::cmp::Ordering::Equal } else { std::cmp::Ordering::Greater } })",
            )),
            "missing sort wrapper: {rust}"
        );
        assert!(
            rust.contains("let mut v = xs.clone();"),
            "missing clone: {rust}"
        );
        Ok(())
    }

    #[test]
    fn map_methods_borrow_keys() -> Result<(), Box<dyn std::error::Error>> {
        let rust = transpile(
            concat!(
                "fn main()\n    var m Map<ustring, i32> := []\n    m.insert(unicode \"key\", 42)\n    put m.g",
                "et(unicode \"key\")\n    put m.contains_key(unicode \"key\")\n    m.remove(unicode \"key\")",
                "\n    m[unicode \"other\"] := 7\n    var v := m[unicode \"other\"]\n    put v\nend fn",
            ),
        );
        assert!(
            rust.contains("m.insert(String::from(\"key\"), 42);"),
            "missing insert: {rust}"
        );
        assert!(
            rust.contains("m.get(&String::from(\"key\"))"),
            "get must borrow the key: {rust}"
        );
        assert!(
            rust.contains("m.contains_key(&String::from(\"key\"))"),
            "contains_key must borrow the key: {rust}"
        );
        assert!(
            rust.contains("m.remove(&String::from(\"key\"))"),
            "remove must borrow the key: {rust}"
        );
        assert!(
            rust.contains("m.insert(String::from(\"other\"), 7);"),
            "map index assignment must lower to insert: {rust}"
        );
        assert!(
            rust.contains("m.get(&String::from(\"other\")).map(|v| v.clone()).unwrap_or_default()"),
            "map index read must lower to get: {rust}"
        );
        Ok(())
    }

    #[test]
    fn set_methods_borrow_elements() -> Result<(), Box<dyn std::error::Error>> {
        let rust = transpile(
            "fn main()\n    var s Set<i32> := []\n    s.insert(1)\n    put s.contains(1)\n    s.remove(1)\nend fn",
        );
        assert!(
            rust.contains("s.contains(&1)"),
            "set contains must borrow: {rust}"
        );
        assert!(
            rust.contains("s.remove(&1)"),
            "set remove must borrow: {rust}"
        );
        Ok(())
    }

    #[test]
    fn negative_loop_steps_keep_magnitude() -> Result<(), Box<dyn std::error::Error>> {
        let rust = transpile(
            concat!(
                "fn main()\n    loop i 10..1 step -2\n        put i\n    end loop\n    loop j 10..1 step 2\n ",
                "       put j\n    end loop\nend fn",
            ),
        );
        assert!(
            rust.contains("for i in (1..=10).rev().step_by(2 as usize)"),
            "negative step magnitude dropped: {rust}"
        );
        assert!(
            rust.contains("for j in (10..=1).step_by(2 as usize)"),
            "descending positive step should be empty: {rust}"
        );
        Ok(())
    }

    #[test]
    fn runtime_loop_step_dispatches_on_sign() -> Result<(), Box<dyn std::error::Error>> {
        // Regression: a variable step lowered to `.step_by(s)` with a fixed
        // ascending sequence, so a runtime-negative `s` silently produced
        // zero iterations. Non-literal steps must lower to the sign-dispatch
        // iterator that picks the terminating bound per iteration.
        let rust = transpile(
            "fn main()\n    var s i32 := -1\n    loop i 10..1 step s\n        put i\n    end loop\nend fn",
        );
        assert!(
            rust.contains("flat_map(move |__poly_sv| -> Box<dyn Iterator<Item = _>>"),
            "runtime step must use the sign-dispatch iterator: {rust}"
        );
        assert!(rust.contains("std::iter::empty()"), "{rust}");
        Ok(())
    }

    #[test]
    fn literal_loop_steps_avoid_runtime_dispatch() -> Result<(), Box<dyn std::error::Error>> {
        let rust =
            transpile("fn main()\n    loop i 10..1 step -2\n        put i\n    end loop\nend fn");
        assert!(!rust.contains("flat_map"), "{rust}");
        assert!(
            rust.contains("(1..=10).rev().step_by(2 as usize)"),
            "{rust}"
        );
        Ok(())
    }

    #[test]
    fn get_timeout_emits_real_timeout() -> Result<(), Box<dyn std::error::Error>> {
        let rust = transpile(
            concat!(
                "fn main()\n    match get --timeout 2000 --default unicode \"fallback\"\n        Ok(input), p",
                "ut input\n        Timeout, put unicode \"too slow\"\n    end match\nend fn",
            ),
        );
        assert!(
            rust.contains("std::sync::mpsc::channel()"),
            "timeout must use a channel: {rust}"
        );
        assert!(
            rust.contains("recv_timeout(std::time::Duration::from_millis(2000 as u64))"),
            "missing recv_timeout: {rust}"
        );
        assert!(
            rust.contains("Ok::<String, String>(String::from(\"fallback\"))"),
            "missing default on timeout: {rust}"
        );
        Ok(())
    }

    #[test]
    fn file_read_methods_use_buffered_reader() -> Result<(), Box<dyn std::error::Error>> {
        let rust = transpile(
            concat!(
                "fn main()\n    var f := open(unicode \"data.txt\")\n    while not f.eof()\n        var line ",
                ":= f.get_line()\n        put line\n    end while\nend fn",
            ),
        );
        assert!(
            rust.contains(
                "std::io::BufReader::new(std::fs::File::open(String::from(\"data.txt\")).unwrap_or_else("
            ),
            "open must lower to a BufReader: {rust}"
        );
        assert!(
            rust.contains("f.fill_buf().map(|buffer| buffer.is_empty()).unwrap_or(true)"),
            "eof must use fill_buf: {rust}"
        );
        assert!(
            rust.contains("f.read_line(&mut __poly_line).unwrap_or_else("),
            "get_line must use read_line: {rust}"
        );
        assert!(
            rust.contains("use std::io::BufRead;"),
            "missing BufRead import: {rust}"
        );
        Ok(())
    }

    #[test]
    fn sleep_delay_and_exit_lower_to_real_calls() -> Result<(), Box<dyn std::error::Error>> {
        let rust = transpile("fn main()\n    sleep(50)\n    exit(0)\nend fn");
        assert!(
            rust.contains("std::thread::sleep(std::time::Duration::from_millis(50 as u64))"),
            "missing thread sleep: {rust}"
        );
        assert!(
            rust.contains("std::process::exit(0)"),
            "missing exit: {rust}"
        );

        let async_rust = transpile("async fn main()\n    delay(50).await\nend fn");
        assert!(
            async_rust.contains("tokio::time::sleep(std::time::Duration::from_millis(50 as u64))"),
            "missing tokio sleep: {async_rust}"
        );
        Ok(())
    }

    #[test]
    fn const_declarations_infer_literal_types() -> Result<(), Box<dyn std::error::Error>> {
        // `const PI := 3.14159` must not emit `const PI: _ = ...` (Rust rejects
        // placeholders on item signatures); literals get an explicit type.
        let rust = transpile(
            "const PI := 3.14159\nconst MAX_SIZE := 1024\nconst ENABLED := true\nfn main()\n    put PI\nend fn",
        );
        assert!(rust.contains("const PI: f64 = 3.14159;"), "{rust}");
        assert!(rust.contains("const MAX_SIZE: i32 = 1024;"), "{rust}");
        assert!(rust.contains("const ENABLED: bool = true;"), "{rust}");
        assert!(
            !rust.contains(": _ ="),
            "placeholder const type leaked: {rust}"
        );
        Ok(())
    }

    #[test]
    fn numeric_builtins_annotate_literal_arguments() -> Result<(), Box<dyn std::error::Error>> {
        // `abs(-42)` / `pow(3, 2)` must lower to type-annotated literals so
        // Rust can resolve the method instead of E0689, and float `pow` uses
        // `powf` (i32::pow takes u32, f64 uses powf).
        let rust = transpile(
            concat!(
                "fn main()\n    var magnitude i32 := abs(-42)\n    var squared i32 := pow(3, 2)\n    var cube",
                "d f64 := pow(2.0, 3.0)\nend fn",
            ),
        );
        assert!(rust.contains("(-42_i32).abs()"), "{rust}");
        assert!(rust.contains("(3_i32).pow(2_i32 as u32)"), "{rust}");
        assert!(rust.contains("(2.0_f64).powf(3.0_f64)"), "{rust}");
        Ok(())
    }

    #[test]
    fn unqualified_struct_variant_pattern_renders_named_fields(
    ) -> Result<(), Box<dyn std::error::Error>> {
        // `Error(TooShort(min))` on an enum whose variant has named fields must
        // render `ValidationError::TooShort { min: min }`, not the tuple form
        // `TooShort(min)` (E0164).
        let rust = transpile(
            concat!(
                "enum ValidationError\n    EmptyInput\n    TooShort(min: i32)\nend enum\n\nfn main()\n    var",
                " result Result<ustring, ValidationError> := Error(ValidationError::TooShort(2))\n    match r",
                "esult\n        Error(TooShort(min)), put min\n        Error(_), put 0\n    end match\nend fn",
            ),
        );
        assert!(
            rust.contains("ValidationError::TooShort { min: min }"),
            "struct-variant pattern must render named fields: {rust}"
        );
        Ok(())
    }

    #[test]
    fn float_to_string_uses_display_not_debug() -> Result<(), Box<dyn std::error::Error>> {
        // Rust's own `12.0_f64.to_string()` is "12", and the C
        // (`poly_float_to_string`) and JS (`String(..)`) backends print
        // "12" too; Debug formatting would print "12.0" and diverge.
        let rust = transpile("fn main()\n    put 12.0.to_string()\nend fn");
        assert!(rust.contains(".to_string()"), "{rust}");
        assert!(!rust.contains("{:?}"), "floats must not use Debug: {rust}");
        Ok(())
    }

    #[test]
    fn match_bound_float_to_string_uses_display() -> Result<(), Box<dyn std::error::Error>> {
        // Enum payload bindings (`Rect(w, h)`) and Result bindings
        // (`Ok(answer)`) are typed from the declaration/return annotation so
        // their `.to_string()` takes Display as well.
        let rust = transpile(concat!(
            "enum Shape\n    Rect(f64, f64)\nend enum\n\n",
            "fn divide(a: f64, b: f64): Result<f64, ustring>\n",
            "    return Ok(a / b)\nend fn\n\n",
            "fn main()\n    var s := Shape::Rect(3.0, 4.0)\n",
            "    match s\n        Rect(w, h), put (w * h).to_string()\n    end match\n",
            "    match divide(10.0, 2.0)\n",
            "        Ok(answer), put answer.to_string()\n",
            "        Error(message), error message\n    end match\nend fn",
        ));
        assert!(rust.contains("answer.to_string()"), "{rust}");
        assert!(
            !rust.contains("format!(\"{:?}\""),
            "match-bound float must not use Debug: {rust}"
        );
        Ok(())
    }

    #[test]
    fn int_literals_are_emitted_as_canonical_decimal() -> Result<(), Box<dyn std::error::Error>> {
        // Regression: the Rust emitter normalised nothing, so `010` and the
        // radix spellings reached the generated program verbatim. Rust
        // happens to read `010` as ten, but the emitted form must be one
        // canonical decimal string so every target agrees byte-for-byte on
        // the same number and width decisions see the parsed value.
        let rust = transpile(
            "fn main()\n    var a i32 := 010\n    var b i32 := 0xFF\n    var c i32 := 0o755\n    var d i32 := 0b1010\nend fn",
        );
        assert!(rust.contains("= 10;"), "got: {rust}");
        assert!(rust.contains("= 255;"), "got: {rust}");
        assert!(rust.contains("= 493;"), "got: {rust}");
        for raw in ["010", "0o755", "0b1010", "0xFF"] {
            assert!(!rust.contains(raw), "{raw} survived into Rust: {rust}");
        }
        Ok(())
    }

    #[test]
    fn big_radix_literals_get_the_i64_suffix() -> Result<(), Box<dyn std::error::Error>> {
        // Width classification must use the parsed value: a hex literal
        // above i32 range is as 64-bit as its decimal spelling (E3028).
        let rust = transpile("fn main()\n    var big i64 := 0x100000000\nend fn");
        assert!(rust.contains("= 4294967296_i64;"), "got: {rust}");
        Ok(())
    }

    #[test]
    fn loop_range_proves_index_in_bounds() -> Result<(), Box<dyn std::error::Error>> {
        let rust = transpile(concat!(
            "fn main()\n",
            "    var arr Vec<i32> := [1, 2, 3]\n",
            "    var sum i32 := 0\n",
            "    loop i 0..arr.len() - 1\n",
            "        sum := sum + arr[i]\n",
            "    end loop\n",
            "    put sum\n",
            "end fn",
        ));
        assert!(
            rust.contains("get_unchecked"),
            "missing unchecked read: {rust}"
        );
        assert!(
            !rust.contains("arr[(i) as usize]"),
            "bounds check survived: {rust}"
        );
        Ok(())
    }

    #[test]
    fn loop_range_mutated_index_keeps_bounds_check() -> Result<(), Box<dyn std::error::Error>> {
        let rust = transpile(concat!(
            "fn main()\n",
            "    var arr Vec<i32> := [1, 2, 3]\n",
            "    var sum i32 := 0\n",
            "    loop i 0..arr.len() - 1\n",
            "        i := i + 1\n",
            "        sum := sum + arr[i]\n",
            "    end loop\n",
            "    put sum\n",
            "end fn",
        ));
        assert!(
            !rust.contains("get_unchecked"),
            "mutated loop variable must keep bounds check: {rust}"
        );
        Ok(())
    }

    #[test]
    fn loop_range_mutated_object_keeps_bounds_check() -> Result<(), Box<dyn std::error::Error>> {
        let rust = transpile(concat!(
            "fn main()\n",
            "    var arr Vec<i32> := [1, 2, 3]\n",
            "    var sum i32 := 0\n",
            "    loop i 0..arr.len() - 1\n",
            "        arr.push(4)\n",
            "        sum := sum + arr[i]\n",
            "    end loop\n",
            "    put sum\n",
            "end fn",
        ));
        assert!(
            !rust.contains("get_unchecked"),
            "mutated object must keep bounds check: {rust}"
        );
        Ok(())
    }

    #[test]
    fn loop_range_shadowed_object_keeps_bounds_check() -> Result<(), Box<dyn std::error::Error>> {
        let rust = transpile(concat!(
            "fn main()\n",
            "    var arr Vec<i32> := [1, 2, 3]\n",
            "    loop i 0..arr.len() - 1\n",
            "        var arr Vec<i32> := [1]\n",
            "        put arr[i]\n",
            "    end loop\n",
            "end fn",
        ));
        assert!(
            !rust.contains("get_unchecked"),
            "shadowed object must keep bounds check: {rust}"
        );
        Ok(())
    }
}
