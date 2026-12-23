//! Rust code generator facade for the Poly language.
//!
//! This module exposes the default Poly-to-Rust API and target-aware parsing
//! shared by the CLI and alternate backends.

use std::collections::HashMap;

use poly_lexer::Lexer;
use poly_parser::{Parser, Program};

use crate::checker::check_program;
use crate::source_map::SourceMap;

/// Target list advertised in error messages. The Goose, Rattle, and asm
/// backends are default features that size-sensitive consumers (the
/// playground wasm) disable, so the advertised set follows the compiled
/// feature set rather than being fixed -- a build without them must not
/// advertise targets it cannot reach.
const SUPPORTED_TARGETS: &str = match (
    cfg!(feature = "asm"),
    cfg!(feature = "goose"),
    cfg!(feature = "rattle"),
) {
    (true, true, true) => "rust, c, asm, js, goose, rattle, subleq",
    (true, true, false) => "rust, c, asm, js, goose, subleq",
    (true, false, true) => "rust, c, asm, js, rattle, subleq",
    (true, false, false) => "rust, c, asm, js, subleq",
    (false, true, true) => "rust, c, js, goose, rattle, subleq",
    (false, true, false) => "rust, c, js, goose, subleq",
    (false, false, true) => "rust, c, js, rattle, subleq",
    (false, false, false) => "rust, c, js, subleq",
};

const CPP_RESERVED: &str = match (
    cfg!(feature = "asm"),
    cfg!(feature = "goose"),
    cfg!(feature = "rattle"),
) {
    (true, true, true) => {
        "#cpp blocks are reserved for a future backend; supported targets are rust, c, asm, js, goose, rattle, subleq"
    }
    (true, true, false) => {
        "#cpp blocks are reserved for a future backend; supported targets are rust, c, asm, js, goose, subleq"
    }
    (true, false, true) => {
        "#cpp blocks are reserved for a future backend; supported targets are rust, c, asm, js, rattle, subleq"
    }
    (true, false, false) => {
        "#cpp blocks are reserved for a future backend; supported targets are rust, c, asm, js, subleq"
    }
    (false, true, true) => {
        "#cpp blocks are reserved for a future backend; supported targets are rust, c, js, goose, rattle, subleq"
    }
    (false, true, false) => {
        "#cpp blocks are reserved for a future backend; supported targets are rust, c, js, goose, subleq"
    }
    (false, false, true) => {
        "#cpp blocks are reserved for a future backend; supported targets are rust, c, js, rattle, subleq"
    }
    (false, false, false) => {
        "#cpp blocks are reserved for a future backend; supported targets are rust, c, js, subleq"
    }
};

/// The Poly-to-Rust transpiler.
pub struct Transpiler {
    /// Source map for debugging
    source_map: Option<SourceMap>,
}

impl Transpiler {
    /// Create a new transpiler instance.
    pub fn new() -> Self {
        Self { source_map: None }
    }

    /// Create a new transpiler with source map generation enabled.
    pub fn with_source_map() -> Self {
        Self {
            source_map: Some(SourceMap::new("", "")),
        }
    }

    /// Parse Poly source into an AST.
    pub fn parse(source: &str) -> Result<Program, String> {
        let (tokens, errors) = Lexer::lex(source);
        if !errors.is_empty() {
            return Err(format!("Lexer errors: {:?}", errors));
        }
        let mut parser = Parser::new(&tokens);
        parser.parse().map_err(|e| e.to_string())
    }

    /// Parse Poly source and keep only foreign blocks for the selected target.
    pub fn parse_target(source: &str, target: &str) -> Result<Program, String> {
        Self::select_target(Self::parse(source)?, target)
    }

    /// Transpile Poly source code to Rust code.
    ///
    /// Like the checked paths, this rejects programs without an explicit
    /// `fn main() ... end fn` entry point.
    pub fn transpile(&self, source: &str) -> Result<String, String> {
        let program = Self::parse_target(source, "rust")?;
        poly_parser::require_explicit_main(&program)?;
        self.generate_rust(&program)
    }

    /// Transpile Poly source code after running semantic type checking.
    pub fn transpile_checked(&self, source: &str) -> Result<String, String> {
        let program = Self::parse_target(source, "rust")?;
        check_program(&program).map_err(|errors| {
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        })?;
        self.generate_rust(&program)
    }

    /// Transpile a parsed program to C after checking Poly semantics.
    pub fn transpile_c_checked(&self, source: &str) -> Result<String, String> {
        let program = Self::parse_target(source, "c")?;
        check_program(&program).map_err(|errors| {
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        })?;
        poly_c_codegen::transpile(&program)
    }

    /// Transpile a parsed program to x86-64 assembly after checking Poly semantics.
    #[cfg(feature = "asm")]
    pub fn transpile_asm_checked(&self, source: &str) -> Result<String, String> {
        let program = Self::parse_target(source, "asm")?;
        check_program(&program).map_err(|errors| {
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        })?;
        poly_asm_codegen::transpile(&program)
    }

    /// Builds without the `asm` feature (the browser playground) reject the
    /// target explicitly instead of producing code they cannot emit.
    #[cfg(not(feature = "asm"))]
    pub fn transpile_asm_checked(&self, _source: &str) -> Result<String, String> {
        Err(format!(
            "The asm target is not part of this build. Supported targets: {SUPPORTED_TARGETS}"
        ))
    }

    /// Transpile a parsed program to JavaScript after checking Poly semantics.
    pub fn transpile_js_checked(&self, source: &str) -> Result<String, String> {
        let program = Self::parse_target(source, "js")?;
        check_program(&program).map_err(|errors| {
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        })?;
        poly_js_codegen::transpile(&program)
    }

    /// Transpile a parsed program to SUBLEQ assembly after checking Poly semantics.
    pub fn transpile_subleq_checked(&self, source: &str) -> Result<String, String> {
        let program = Self::parse_target(source, "subleq")?;
        check_program(&program).map_err(|errors| {
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        })?;
        poly_subleq_codegen::transpile(&program)
    }

    /// Transpile a parsed program to Goose after checking Poly semantics.
    #[cfg(feature = "goose")]
    pub fn transpile_goose_checked(&self, source: &str) -> Result<String, String> {
        let program = Self::parse_target(source, "goose")?;
        check_program(&program).map_err(|errors| {
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        })?;
        poly_goose_codegen::transpile(&program)
    }

    /// Transpile a parsed program to Rattle after checking Poly semantics.
    ///
    /// Rattle is a Rust dialect: selected `#rattle` blocks and `extern rattle`
    /// declarations are normalized to Rust, then the Rust IR pipeline emits
    /// source with a `#![dialect(Rust)]` marker.
    #[cfg(feature = "rattle")]
    pub fn transpile_rattle_checked(&self, source: &str) -> Result<String, String> {
        let program = Self::parse_target(source, "rattle")?;
        check_program(&program).map_err(|errors| {
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        })?;
        poly_rattle_codegen::transpile(&program)
    }

    /// Builds without the `rattle` feature (for example the browser
    /// playground) reject the target explicitly.
    #[cfg(not(feature = "rattle"))]
    pub fn transpile_rattle_checked(&self, _source: &str) -> Result<String, String> {
        Err(format!(
            "The rattle target is not part of this build. Supported targets: {SUPPORTED_TARGETS}"
        ))
    }

    /// Transpile Poly source to the selected target (`rust`, `c`, `asm`, `js`, `goose`, `rattle`, or `subleq`).
    ///
    /// `asm`, `goose`, and `rattle` are cargo features: builds that turn them
    /// off (the playground wasm) report them as unavailable rather than
    /// silently accepting a target they cannot compile.
    ///
    /// Each alias (for example `rs` for `rust`) maps onto the same checked
    /// entry point; unknown targets get a helpful error rather than a panic.
    pub fn transpile_target(&self, source: &str, target: &str) -> Result<String, String> {
        match target {
            "rust" | "rs" => self.transpile_checked(source),
            "c" => self.transpile_c_checked(source),
            "asm" | "s" | "S" => self.transpile_asm_checked(source),
            "js" | "mjs" => self.transpile_js_checked(source),
            "subleq" => self.transpile_subleq_checked(source),
            "rattle" => self.transpile_rattle_checked(source),
            #[cfg(feature = "goose")]
            "goose" => self.transpile_goose_checked(source),
            other => Err(format!(
                "Unknown target '{}'. Supported targets: {}",
                other, SUPPORTED_TARGETS
            )),
        }
    }

    /// Lower an already-parsed program to Rust through the intermediate
    /// representation: source AST -> IR -> Rust text.
    fn generate_rust(&self, program: &Program) -> Result<String, String> {
        let intermediate_representation =
            poly_intermediate_representation::generator::generate(program)?;
        let mut codegen =
            poly_intermediate_representation::IntermediateRepresentationCodeGen::new();
        codegen.generate(&intermediate_representation)
    }

    /// Drop foreign blocks and `extern` declarations that belong to other
    /// targets, keeping only those matching `language`.
    fn select_target(mut program: Program, language: &str) -> Result<Program, String> {
        // Filter only after parsing the complete source: this preserves useful
        // diagnostics for mixed-target files while ensuring the checker and
        // backend cannot accidentally see a helper from another language.
        if program.statements.iter().any(|statement| {
            matches!(
                &statement.node,
                poly_parser::Statement::ForeignBlock { language: block_language, .. }
                    if block_language == "cpp"
            )
        }) {
            return Err(CPP_RESERVED.to_string());
        }
        if language != "rust" && Self::program_has_requires(&program) {
            return Err("`requires` contracts are only supported by the rust target".to_string());
        }
        // Non-selected foreign blocks and extern declarations are removed
        // before semantic checking; ordinary Poly statements are retained for
        // every target.
        program
            .statements
            .retain(|statement| match &statement.node {
                poly_parser::Statement::ForeignBlock {
                    language: block_language,
                    ..
                } => block_language == language,
                poly_parser::Statement::ExternFunctionDeclaration(declaration) => {
                    declaration.target == language
                }
                _ => true,
            });
        Ok(program)
    }

    /// True when the program contains any `requires` clause, including in
    /// nested blocks, modules, or method declarations.
    fn program_has_requires(program: &Program) -> bool {
        program
            .statements
            .iter()
            .any(|statement| Self::statement_has_requires(&statement.node))
    }

    fn block_has_requires(block: &poly_parser::Block) -> bool {
        block
            .iter()
            .any(|statement| Self::statement_has_requires(&statement.node))
    }

    fn function_has_requires(function: &poly_parser::FunctionDecl) -> bool {
        !function.requires.is_empty()
            || function.body.as_ref().is_some_and(Self::block_has_requires)
    }

    fn statement_has_requires(statement: &poly_parser::Statement) -> bool {
        match statement {
            poly_parser::Statement::FunctionDeclaration(function) => {
                Self::function_has_requires(function)
            }
            poly_parser::Statement::StructDeclaration(decl) => {
                decl.methods.iter().any(Self::function_has_requires)
            }
            poly_parser::Statement::EnumDeclaration(decl) => {
                decl.methods.iter().any(Self::function_has_requires)
            }
            poly_parser::Statement::TraitDeclaration(decl) => {
                decl.methods.iter().any(Self::function_has_requires)
            }
            poly_parser::Statement::ImplDeclaration(decl) => {
                decl.methods.iter().any(Self::function_has_requires)
            }
            poly_parser::Statement::ModuleDeclaration(decl) => {
                Self::block_has_requires(&decl.statements)
            }
            poly_parser::Statement::Block(block) => Self::block_has_requires(block),
            _ => false,
        }
    }

    /// Transpile Poly source through the intermediate representation pipeline
    /// with optimization.
    pub fn transpile_with_intermediate_representation(
        &self,
        source: &str,
    ) -> Result<String, String> {
        poly_intermediate_representation::transpile_optimized(source)
    }

    /// Transpile Poly source through the intermediate representation pipeline
    /// without optimization.
    pub fn transpile_with_intermediate_representation_unoptimized(
        &self,
        source: &str,
    ) -> Result<String, String> {
        poly_intermediate_representation::transpile(source)
    }

    /// Transpile Poly source code to Rust code with source map.
    ///
    /// Runs the unoptimized IR pipeline so codegen can report the exact
    /// target line of every statement whose AST span is known; lines without
    /// a statement (headers, closing braces, generated helpers) inherit the
    /// closest previous mapping, matching how source-map consumers resolve
    /// positions between recorded points.
    pub fn transpile_with_source_map(
        &mut self,
        source: &str,
    ) -> Result<(String, SourceMap), String> {
        let program = Self::parse_target(source, "rust")?;
        let intermediate_representation =
            poly_intermediate_representation::generator::generate(&program)?;
        let mut codegen =
            poly_intermediate_representation::IntermediateRepresentationCodeGen::new();
        let rust_code = codegen.generate(&intermediate_representation)?;
        let statement_locations = codegen.statement_locations().to_vec();

        let mut source_map = SourceMap::new(source, &rust_code);
        let source_line_count = source.lines().count().max(1);
        use poly_lexer::diagnostics::line_col;
        let precise: HashMap<usize, usize> = statement_locations
            .iter()
            .map(|(target_line, byte_offset)| {
                let (line, _) = line_col(source, *byte_offset);
                (*target_line, line.min(source_line_count))
            })
            .collect();
        let mut last_source_line = 1usize;
        for (index, _) in rust_code.lines().enumerate() {
            let target_line = index + 1;
            let source_line = precise
                .get(&target_line)
                .copied()
                .unwrap_or(last_source_line)
                .min(source_line_count);
            source_map.add_mapping(target_line, source_line);
            last_source_line = source_line;
        }
        self.register_statement_symbols(&program, source, &mut source_map);
        self.source_map = Some(source_map.clone());
        Ok((rust_code, source_map))
    }

    /// Record top-level names against their parser spans for editor and CLI
    /// diagnostics; malformed programs simply produce no symbol entries.
    ///
    /// Takes the already-parsed `program`: target selection only removes
    /// foreign blocks and `extern` declarations, neither of which produces a
    /// symbol here, so the filtered program records exactly the same names as
    /// re-parsing the raw source while avoiding a second lex+parse pass.
    fn register_statement_symbols(
        &self,
        program: &Program,
        source: &str,
        source_map: &mut SourceMap,
    ) {
        use poly_lexer::diagnostics::line_col;
        for spanned in &program.statements {
            let (line, column) = line_col(source, spanned.span.start);
            match &spanned.node {
                poly_parser::Statement::FunctionDeclaration(function) => {
                    source_map.add_symbol(&function.name, line, column, function.name.len());
                }
                poly_parser::Statement::StructDeclaration(decl) => {
                    source_map.add_symbol(&decl.name, line, column, decl.name.len());
                }
                poly_parser::Statement::EnumDeclaration(decl) => {
                    source_map.add_symbol(&decl.name, line, column, decl.name.len());
                }
                poly_parser::Statement::VarDeclaration { name, .. }
                | poly_parser::Statement::LetDeclaration { name, .. }
                | poly_parser::Statement::ConstDeclaration { name, .. } => {
                    source_map.add_symbol(name, line, column, name.len());
                }
                _ => {}
            }
        }
    }

    /// Get the source map from the last transpilation with a source map.
    pub fn source_map(&self) -> Option<&SourceMap> {
        self.source_map.as_ref()
    }
}

impl Default for Transpiler {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transpile_routes_through_shared_pipeline() -> Result<(), Box<dyn std::error::Error>> {
        let t = Transpiler::new();
        let rust = t.transpile("fn main()\n    var x i32 := 42\nend fn")?;
        assert!(rust.contains("let mut x: i32 = 42"));
        Ok(())
    }

    #[test]
    fn transpile_checked_rejects_type_errors() -> Result<(), Box<dyn std::error::Error>> {
        let t = Transpiler::new();
        let result = t.transpile_checked("var x i32 := \"hello\"");
        assert!(result.is_err(), "type mismatch should fail checking");
        Ok(())
    }

    #[test]
    fn source_map_maps_lines_best_effort() -> Result<(), Box<dyn std::error::Error>> {
        let mut t = Transpiler::with_source_map();
        let (rust, map) = t.transpile_with_source_map("fn main()\n    put \"hi\"\nend fn")?;
        assert!(rust.contains("println!"));
        assert!(map.lookup_target_line(1).is_some());
        Ok(())
    }

    #[test]
    fn source_map_maps_statements_precisely() -> Result<(), Box<dyn std::error::Error>> {
        // The generated Rust adds header lines, so a line-identity mapping
        // would point the `var x` statement at its own Rust line instead of
        // Poly line 2.  The span-precise map must resolve the real origin.
        let mut t = Transpiler::with_source_map();
        let source = "fn main()\n    var x i32 := 1\n    put x\nend fn\n";
        let (rust, map) = t.transpile_with_source_map(source)?;
        let target_line = rust
            .lines()
            .enumerate()
            .find(|(_, line)| line.contains("let mut x: i32 = 1;"))
            .map(|(index, _)| index + 1)
            .ok_or("generated Rust should declare x")?;
        assert_eq!(map.lookup_target_line(target_line), Some(2));
        let put_line = rust
            .lines()
            .enumerate()
            .find(|(_, line)| line.contains("println!") && line.contains(", x)"))
            .map(|(index, _)| index + 1)
            .ok_or("generated Rust should print x")?;
        assert_eq!(map.lookup_target_line(put_line), Some(3));
        Ok(())
    }

    #[test]
    fn source_map_maps_top_level_statements_precisely() -> Result<(), Box<dyn std::error::Error>> {
        // Top-level statements go through `main_body`; their offsets come
        // from the parallel location array rather than function bodies.
        let mut t = Transpiler::with_source_map();
        let source = "var a i32 := 1\nvar b i32 := 2\nput a + b\n";
        let (rust, map) = t.transpile_with_source_map(source)?;
        let a_line = rust
            .lines()
            .enumerate()
            .find(|(_, line)| line.contains("let mut a: i32 = 1;"))
            .map(|(index, _)| index + 1)
            .ok_or("generated Rust should declare a")?;
        assert_eq!(map.lookup_target_line(a_line), Some(1));
        let b_line = rust
            .lines()
            .enumerate()
            .find(|(_, line)| line.contains("let mut b: i32 = 2;"))
            .map(|(index, _)| index + 1)
            .ok_or("generated Rust should declare b")?;
        assert_eq!(map.lookup_target_line(b_line), Some(2));
        Ok(())
    }

    #[test]
    fn requires_checks_at_entry_and_drops_proven_bounds_checks(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let source = concat!(
            "fn pick(i: i32, arr: Vec<i32>): i32\n",
            "    requires { i >= 0 and i < arr.len() }\n",
            "    return arr[i]\n",
            "end fn\n",
            "fn main()\n",
            "    var arr Vec<i32> := [1, 2, 3]\n",
            "    put pick(1, arr)\n",
            "end fn",
        );
        let rust = Transpiler::new().transpile_checked(source)?;
        assert!(
            rust.contains("assert!(((i >= 0) && (i < (arr.len() as i32)))"),
            "missing entry assert: {rust}"
        );
        assert!(
            rust.contains("get_unchecked"),
            "missing unchecked read: {rust}"
        );
        Ok(())
    }

    #[test]
    fn index_without_contract_keeps_bounds_check() -> Result<(), Box<dyn std::error::Error>> {
        let source = concat!(
            "fn pick(i: i32, arr: Vec<i32>): i32\n",
            "    return arr[i]\n",
            "end fn\n",
        );
        let rust = Transpiler::new().transpile_checked(source)?;
        assert!(
            !rust.contains("get_unchecked"),
            "unexpected unchecked: {rust}"
        );
        assert!(
            rust.contains("[(i) as usize]"),
            "missing bounds check: {rust}"
        );
        Ok(())
    }

    #[test]
    fn requires_proven_index_write_uses_unchecked_mut() -> Result<(), Box<dyn std::error::Error>> {
        let source = concat!(
            "fn set(i: i32, arr: Vec<i32>)\n",
            "    requires { i >= 0 and i < arr.len() }\n",
            "    arr[i] := 7\n",
            "end fn\n",
        );
        let rust = Transpiler::new().transpile_checked(source)?;
        assert!(
            rust.contains("get_unchecked_mut"),
            "missing unchecked write: {rust}"
        );
        Ok(())
    }

    #[test]
    fn loop_range_proves_bounds_without_requires() -> Result<(), Box<dyn std::error::Error>> {
        let source = concat!(
            "fn total(arr: Vec<i32>): i32\n",
            "    var sum i32 := 0\n",
            "    loop i 0..arr.len() - 1\n",
            "        sum := sum + arr[i]\n",
            "    end loop\n",
            "    return sum\n",
            "end fn\n",
        );
        let rust = Transpiler::new().transpile_checked(source)?;
        assert!(
            rust.contains("get_unchecked"),
            "missing unchecked read in loop range: {rust}"
        );
        assert!(
            !rust.contains("arr[(i) as usize]"),
            "bounds check survived in loop range: {rust}"
        );
        Ok(())
    }

    #[test]
    fn requires_is_rejected_for_non_rust_targets() -> Result<(), Box<dyn std::error::Error>> {
        let source = concat!(
            "fn main()\n",
            "    requires { true }\n",
            "    put 1\n",
            "end fn\n",
        );
        let Err(error) = Transpiler::new().transpile_target(source, "c") else {
            panic!("expected an Err result")
        };
        assert!(error.contains("rust target"), "unexpected error: {error}");
        Ok(())
    }

    #[test]
    fn requires_condition_must_be_bool() -> Result<(), Box<dyn std::error::Error>> {
        let source = concat!(
            "fn main()\n",
            "    requires { 1 }\n",
            "    put 1\n",
            "end fn\n",
        );
        assert!(Transpiler::new().transpile_checked(source).is_err());
        Ok(())
    }

    #[test]
    fn target_dispatch_rejects_unknown_backends() -> Result<(), Box<dyn std::error::Error>> {
        let Err(error) = Transpiler::new().transpile_target("put 1", "cpp") else {
            panic!("expected an Err result")
        };
        assert!(error.contains("Supported targets: rust, c, asm"));
        Ok(())
    }

    #[test]
    fn cpp_is_explicitly_rejected_until_a_backend_exists() -> Result<(), Box<dyn std::error::Error>>
    {
        let source = "#cpp\nint value() { return 1; }\n#endcpp\nput value()";
        let Err(error) = Transpiler::new().transpile_target(source, "c") else {
            panic!("expected an Err result")
        };
        assert!(error.contains("#cpp blocks are reserved"));
        Ok(())
    }

    #[test]
    fn target_selection_keeps_only_matching_foreign_blocks(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let source = concat!(
            "extern rust fn rust_value(): i32\nextern c fn c_value(): i32\n#rust\nfn rust_value() -> i32 ",
            "{ 1 }\n#endrust\n#c\nint c_value(void) { return 2; }\n#endc\nfn main()\n    var result i32 :",
            "= rust_value()\n    put result\nend fn",
        );
        let rust = Transpiler::new().transpile_target(source, "rust")?;
        assert!(rust.contains("rust_value"));
        assert!(!rust.contains("c_value"));

        let c_source = source.replace("rust_value()", "c_value()");
        let c = Transpiler::new().transpile_target(&c_source, "c")?;
        assert!(c.contains("c_value"));
        assert!(!c.contains("rust_value"));
        Ok(())
    }

    /// `Timer.now()` must lower to an `int64_t` (epoch milliseconds, i64,
    /// matching `epoch_ms`'s cast), not the `int32_t` default that would
    /// truncate the value, and the POSIX feature macro must precede the
    /// runtime helper that calls `clock_gettime`. Under `poly --target c`
    /// (which passes `-std=c11`), `clock_gettime`/`struct timespec`/
    /// `CLOCK_REALTIME` are hidden without `_DEFAULT_SOURCE` before the first
    /// include, and helpers are spliced in ahead of the header comment, so the
    /// macro has to be the very first line of the file or the C compiler fails
    /// on an undeclared identifier.
    #[test]
    fn timer_now_lowers_to_posix_helper_with_feature_macro_first(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let source = "fn main()\n    var t := Timer.now()\n    put t.epoch_ms() >= 0\nend fn";
        let c = Transpiler::new().transpile_target(source, "c")?;

        // The feature macro must come before the include block, which sits
        // before the spliced runtime helpers.
        let define = c.find("#define _DEFAULT_SOURCE").unwrap_or(usize::MAX);
        let helper = c.find("poly_timer_now_ms").unwrap_or(usize::MAX);
        assert!(
            define < helper,
            "_DEFAULT_SOURCE must precede the timer helper:\n{c}"
        );
        assert!(define < c.find("#include").unwrap_or(usize::MAX));

        // The helper is declared and its result is typed as 64-bit, so the
        // later `t.epoch_ms()` reads the full epoch value without truncation.
        assert!(c.contains("poly_timer_now_ms"));
        assert!(
            c.contains("int64_t t = poly_timer_now_ms()"),
            "Timer receiver should be int64_t, not the int32_t default:\n{c}"
        );
        Ok(())
    }
}
