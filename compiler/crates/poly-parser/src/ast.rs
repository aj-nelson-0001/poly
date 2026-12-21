//! Abstract Syntax Tree definitions for the Poly language.

use poly_lexer::token::Span;

/// A node in the AST with source location information.
#[derive(Debug, Clone)]
pub struct Spanned<T> {
    pub node: T,
    pub span: Span,
}

impl<T> Spanned<T> {
    /// Attach one source range to a parsed node so diagnostics do not need to
    /// rediscover the node by scanning the original source text.
    pub fn new(node: T, span: Span) -> Self {
        Self { node, span }
    }
}

/// The root of a Poly program.
///
/// The parser keeps declarations and executable statements in source order;
/// later phases decide which declarations belong at Rust module scope.  Every
/// statement — at the top level and inside every block — carries the exact
/// source span that produced it so source maps and editor diagnostics can
/// point at precise columns.
#[derive(Debug, Clone)]
pub struct Program {
    /// Source order is preserved because declarations and executable items can
    /// affect target filtering, diagnostics, and generated ordering differently.
    pub statements: Block,
}

/// A block of statements, each with the source span that produced it.
///
/// Function bodies, if/match/loop bodies, modules, unsafe blocks, and macro
/// bodies all use this type so diagnostics can locate nested statements with
/// the same precision as top-level ones.
pub type Block = Vec<Spanned<Statement>>;

/// A statement in Poly.
///
/// Statements carry semantic structure plus the source span that produced
/// them (see [`Spanned`] and [`Program`]).
#[derive(Debug, Clone)]
pub enum Statement {
    /// Variable declaration: `var x i32 := 0` or inferred `var x := 0`
    VarDeclaration {
        name: String,
        ty: Option<TypeAnnotation>,
        value: Option<Expression>,
    },
    /// Let declaration: `let x: i32 := 0` (the type annotation is optional).
    LetDeclaration {
        name: String,
        ty: Option<TypeAnnotation>,
        value: Expression,
    },
    /// Constant declaration: `const MAX := 100`
    ConstDeclaration { name: String, value: Expression },
    /// Assignment: `x := expr`; `=` is reserved for equality comparisons.
    Assignment {
        target: Expression,
        value: Expression,
    },
    /// Function declaration
    FunctionDeclaration(FunctionDecl),
    /// Struct declaration
    StructDeclaration(StructDecl),
    /// Enum declaration
    EnumDeclaration(EnumDecl),
    /// Trait declaration
    TraitDeclaration(TraitDecl),
    /// Impl declaration
    ImplDeclaration(ImplDecl),
    /// Module declaration
    ModuleDeclaration(ModuleDecl),
    /// Use declaration
    UseDeclaration(UseDecl),
    /// External crate dependency declaration (program scope only)
    DependencyDeclaration(DependencyDecl),
    /// Type alias
    TypeDeclaration(TypeDecl),
    /// Expression statement
    ExpressionStatement(Expression),
    /// Return statement
    ReturnStatement(Option<Expression>),
    /// Break statement
    BreakStatement,
    /// Continue statement
    ContinueStatement,
    /// Put statement (output)
    PutStatement {
        expr: Expression,
        redirect: Option<Redirect>,
    },
    /// Error statement
    ErrorStatement(Expression),
    /// Warn statement
    WarnStatement(Expression),
    /// Info statement
    InfoStatement(Expression),
    /// Block of statements (produced by macro expansion and explicit blocks).
    Block(Block),
    /// Raw foreign-language block (`#rust`, `#c`, etc.), emitted verbatim by
    /// the selected backend.
    ForeignBlock { language: String, content: String },
    /// Target-aware signature for an opaque function supplied by a foreign
    /// block, such as `extern rust fn parse(value: ustring): i32`.
    ExternFunctionDeclaration(ExternFunctionDecl),
}

/// A target-aware foreign function signature. The declaration is consumed by
/// Poly's checker and never emitted; the native target compiler still validates
/// the actual foreign definition and call ABI.
#[derive(Debug, Clone)]
pub struct ExternFunctionDecl {
    pub target: String,
    pub name: String,
    pub params: Vec<Parameter>,
    pub return_type: Option<TypeAnnotation>,
}

/// Redirect for file I/O. The parser keeps the path separate from the
/// output expression so backends can reject or lower file writes explicitly.
#[derive(Debug, Clone)]
pub enum Redirect {
    /// Write: `put value to "file"`
    Write(Expression),
    /// Append: `put value to "file" -append`
    Append(Expression),
    /// Prepend: `put value to "file" -prepend`
    Prepend(Expression),
}

/// Type annotation.
///
/// This is how a *type* is written in source (the thing after a `:`). Each
/// variant is one shape of type; most wrap their inner type in `Box` so the
/// structure can nest to any depth.
#[derive(Debug, Clone)]
pub enum TypeAnnotation {
    /// A named type: a built-in like `i32` or a user type like `Point`.
    Named(String),
    /// A fixed-size array `[T; N]` (element type, length expression).
    Array(Box<TypeAnnotation>, Box<Expression>),
    /// A tuple type `(i32, bool, f64)`.
    Tuple(Vec<TypeAnnotation>),
    /// A growable vector `Vec<T>`.
    Vec(Box<TypeAnnotation>),
    /// An optional value `Option<T>`.
    Option(Box<TypeAnnotation>),
    /// A fallible result `Result<T, E>` (success type, error type).
    Result(Box<TypeAnnotation>, Box<TypeAnnotation>),
    /// A reference `&T` or `&mut T` (the `bool` records mutability).
    Reference(bool, Box<TypeAnnotation>), // mutability, inner type
    /// A raw pointer `*T`.
    Pointer(Box<TypeAnnotation>),
    /// A nullable type.
    Nullable(Box<TypeAnnotation>),
    /// A function type: parameter types and a return type.
    Function {
        params: Vec<TypeAnnotation>,
        ret: Box<TypeAnnotation>,
    },
    /// Generic named type: `Map<ustring, i32>`, `Box<Expr>`, `Foo<T>`.
    Generic {
        name: String,
        args: Vec<TypeAnnotation>,
    },
}

/// An expression in Poly.
///
/// Expression variants are shared by the parser, semantic checker, and Rust
/// generator, so new syntax should normally be represented here first.
#[derive(Debug, Clone)]
pub enum Expression {
    /// Integer literal
    IntLiteral(String),
    /// Float literal
    FloatLiteral(String),
    /// String literal
    StringLiteral(String),
    /// Unicode string literal (`unicode "text"`)
    UnicodeStringLiteral(String),
    /// Unicode character literal (`unicode 'c'`)
    UnicodeCharLiteral(char),
    /// Boolean literal
    BoolLiteral(bool),
    /// Byte literal
    ByteLiteral(Vec<u8>),
    /// Identifier
    Identifier(String),
    /// Binary operation
    BinaryOp {
        op: BinaryOp,
        left: Box<Expression>,
        right: Box<Expression>,
    },
    /// Unary operation
    UnaryOp { op: UnaryOp, expr: Box<Expression> },
    /// Function call
    Call {
        func: Box<Expression>,
        args: Vec<Expression>,
    },
    /// Method call
    MethodCall {
        object: Box<Expression>,
        method: String,
        args: Vec<Expression>,
    },
    /// Index access
    Index {
        object: Box<Expression>,
        index: Box<Expression>,
    },
    /// Field access
    FieldAccess {
        object: Box<Expression>,
        field: String,
    },
    /// Tuple index access (`tuple.0`)
    TupleIndex {
        object: Box<Expression>,
        index: usize,
    },
    /// Parenthesized expression
    Parenthesized(Box<Expression>),
    /// If expression
    IfExpression {
        condition: Box<Expression>,
        then_block: Block,
        else_block: Option<Block>,
    },
    /// While loop (`while <cond> ... end while`). A dedicated node so
    /// backends never have to guess a loop from an if-without-else.
    WhileLoop {
        condition: Box<Expression>,
        body: Block,
    },
    /// Match expression
    MatchExpression {
        scrutinee: Box<Expression>,
        arms: Vec<MatchArm>,
    },
    /// Closure
    Closure {
        params: Vec<Parameter>,
        body: Box<Expression>,
    },
    /// Array literal
    ArrayLiteral(Vec<Expression>),
    /// Tuple literal
    TupleLiteral(Vec<Expression>),
    /// Struct literal
    StructLiteral {
        name: String,
        fields: Vec<(String, Expression)>,
    },
    /// Enum variant
    EnumVariant {
        enum_name: String,
        variant: String,
        data: Option<Vec<Expression>>,
    },
    /// Loop range expression (`loop: variable 1..3, 7, 19..21 step 2`).
    LoopRange {
        variable: String,
        ranges: Vec<LoopRangePart>,
        body: Block,
    },
    /// Explicit for loop: `for variable in iterable` with a block body.
    ForLoop {
        variable: String,
        iterable: Box<Expression>,
        body: Block,
    },
    /// Infinite loop: `loop` ... `end loop` with a block body.
    InfiniteLoop(Block),
    /// As expression (type cast)
    AsExpression {
        expr: Box<Expression>,
        ty: Box<TypeAnnotation>,
    },
    /// Try expression
    TryExpression(Box<Expression>),
    /// Get expression (input)
    GetExpression(Box<GetExpr>),
    /// Unsafe block
    UnsafeBlock(Block),
    /// Range expression
    Range {
        start: Box<Expression>,
        end: Box<Expression>,
        inclusive: bool,
    },
}

/// Binary operators.
///
/// The parser's precedence ladder constructs these nodes from low precedence
/// (`or`) to high precedence (power, then unary expressions).
#[derive(Debug, Clone, PartialEq)]
pub enum BinaryOp {
    Add,    // +
    Sub,    // -
    Mul,    // *
    Div,    // /
    Mod,    // mod / %
    Power,  // ^ (exponentiation; binds tighter than *, right-associative)
    Eq,     // = comparison
    NotEq,  // !=
    Lt,     // <
    Gt,     // >
    LtEq,   // <=
    GtEq,   // >=
    And,    // `and`
    Or,     // `or`
    BitAnd, // `bitand`
    BitOr,  // `bitor`
    BitXor, // `xor`
    Shl,    // shift left
    Shr,    // shift right
}

/// Unary operators (operators that take a single operand).
#[derive(Debug, Clone)]
pub enum UnaryOp {
    Neg,    // arithmetic negation (-x)
    Not,    // logical negation (`not x`)
    BitNot, // bitwise complement (`bitnot x`)
    Deref,  // pointer dereference (`deref x`)
}

/// Match arm.
#[derive(Debug, Clone)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub guard: Option<Expression>,
    pub body: MatchArmBody,
}

/// The body of a match arm: either a single expression or a block of statements.
#[derive(Debug, Clone)]
pub enum MatchArmBody {
    Expression(Expression),
    Block(Block),
}

/// Patterns in match expressions.
#[derive(Debug, Clone)]
pub enum Pattern {
    /// Wildcard
    Wildcard,
    /// Literal pattern
    Literal(Expression),
    /// Identifier binding
    Identifier(String),
    /// Tuple pattern
    Tuple(Vec<Pattern>),
    /// Enum pattern (can have named fields too: Error(FileError::NotFound))
    Enum {
        enum_name: String,
        variant: String,
        inner: Option<Vec<Pattern>>,
    },
    /// Named field pattern: Foo { bar, baz }
    NamedFields {
        name: String,
        fields: Vec<(String, Pattern)>,
    },
    /// Range pattern
    Range {
        start: Box<Expression>,
        end: Box<Expression>,
        inclusive: bool,
    },
    /// @ binding
    Binding { name: String, pattern: Box<Pattern> },
}

/// A part of a loop range (either an inclusive range, a single value, or a range with step).
///
/// Keeping a single value separate from a range lets code generation support
/// both collection iteration and numeric ranges without guessing later.
#[derive(Debug, Clone)]
pub enum LoopRangePart {
    Range {
        start: Box<Expression>,
        end: Box<Expression>,
        inclusive: bool,
        step: Option<Expression>,
    },
    Value(Box<Expression>),
}

/// Get expression (input from stdin/files).
#[derive(Debug, Clone)]
pub struct GetExpr {
    /// An optional prompt is kept separate so backends can render terminal and
    /// file input with different runtime mechanisms.
    pub prompt: Option<Box<Expression>>,
    /// A source expression selects file input; `None` means stdin.
    pub source: Option<Box<Expression>>,
    /// Flags remain structured until code generation so each target can reject
    /// or lower unsupported input behavior explicitly.
    pub flags: Vec<GetFlag>,
    /// Optional validation/completion/encoding behavior for the Rust runtime.
    pub with_clause: Option<WithClause>,
}

/// Flags for the get command.
#[derive(Debug, Clone)]
pub enum GetFlag {
    Timeout(Expression),
    Default(Expression),
    Mask(Expression),
    Until(Expression),
    Bytes(Expression),
    As(TypeAnnotation),
}

/// With clause for get command.
#[derive(Debug, Clone)]
pub enum WithClause {
    Validate(Expression),
    Complete(Expression),
    Encoding(Expression),
}

/// Generic parameter (`T: Bound`).
#[derive(Debug, Clone)]
pub struct GenericParam {
    pub name: String,
    pub bounds: Vec<String>,
}

/// Function declaration (`fn name(params): ret ... end fn`).
#[derive(Debug, Clone)]
pub struct FunctionDecl {
    // The function's name as written in source.
    pub name: String,
    // Parameters, in order.
    pub params: Vec<Parameter>,
    // Optional return type; `None` means the function returns nothing.
    pub return_type: Option<TypeAnnotation>,
    // The body; `None` for a signature with no body (e.g. a trait method or an
    // external declaration).
    pub body: Option<Block>,
    // `requires { <bool expr> }` preconditions, checked on entry. They also
    // let the Rust backend drop bounds checks they prove unnecessary.
    pub requires: Vec<Expression>,
    // True for `async fn`.
    pub is_async: bool,
    // Generic parameters such as `<T: Display>`.
    pub generics: Vec<GenericParam>,
}

/// Function parameter.
#[derive(Debug, Clone)]
pub struct Parameter {
    pub name: String,
    pub ty: TypeAnnotation,
    pub default: Option<Expression>,
}

/// Struct declaration (`struct Name ... end struct`).
#[derive(Debug, Clone)]
pub struct StructDecl {
    pub name: String,
    pub fields: Vec<StructField>,
    // Methods declared inside the struct body.
    pub methods: Vec<FunctionDecl>,
    pub generics: Vec<GenericParam>,
}

/// Struct field.
#[derive(Debug, Clone)]
pub struct StructField {
    pub mutable: bool,
    pub name: String,
    pub ty: TypeAnnotation,
    pub default: Option<Expression>,
}

/// Enum declaration (`enum Name ... end enum`).
#[derive(Debug, Clone)]
pub struct EnumDecl {
    pub name: String,
    pub variants: Vec<EnumVariant>,
    // Methods declared inside the enum body.
    pub methods: Vec<FunctionDecl>,
}

/// Enum variant.
#[derive(Debug, Clone)]
pub enum EnumVariant {
    Unit(String),
    Tuple(String, Vec<TypeAnnotation>),
    Struct(String, Vec<(String, TypeAnnotation)>),
}

/// Trait declaration.
#[derive(Debug, Clone)]
pub struct TraitDecl {
    pub name: String,
    pub methods: Vec<FunctionDecl>,
}

/// Impl declaration.
#[derive(Debug, Clone)]
pub struct ImplDecl {
    pub trait_name: Option<String>,
    pub type_name: String,
    pub methods: Vec<FunctionDecl>,
}

/// Module declaration.
#[derive(Debug, Clone)]
pub struct ModuleDecl {
    pub name: String,
    pub statements: Block,
}

/// Use declaration.
#[derive(Debug, Clone)]
pub struct UseDecl {
    pub path: Vec<String>,
    pub alias: Option<String>,
}

/// External crate dependency: `dep minifb = "0.27"` (program scope only).
/// Consumed by project generation and dependency-aware checking; never
/// emitted into generated Rust source, which relies on Cargo for crates.
#[derive(Debug, Clone)]
pub struct DependencyDecl {
    pub name: String,
    pub version: String,
}

/// Type declaration.
#[derive(Debug, Clone)]
pub struct TypeDecl {
    pub name: String,
    pub ty: TypeAnnotation,
}

/// A statement macro: `macro name(params) ... end macro`. Macros expand at
/// parse time, substituting parameter identifiers with the call arguments.
#[derive(Debug, Clone)]
pub struct MacroDecl {
    pub name: String,
    pub params: Vec<String>,
    pub body: Block,
}
