//! Poly to Rattle code generation.
//!
//! Rattle is a Rust dialect with the same surface syntax as ordinary Rust.
//! This backend rewrites the selected `#rattle` blocks and `extern rattle`
//! declarations to their Rust equivalents, lowers the program through the
//! Rust intermediate representation, and prepends the `#![dialect(Rust)]`
//! marker that Rattle expects at the top of a source file.

use poly_parser::ast::{Program, Statement};

/// Generate a complete Rattle program from a selected Poly program.
///
/// The caller must already have selected the `rattle` target so only
/// `#rattle` foreign blocks and `extern rattle` declarations remain.
pub fn transpile(program: &Program) -> Result<String, String> {
    let mut normalized = program.clone();
    normalize_statements(&mut normalized.statements);
    let intermediate_representation =
        poly_intermediate_representation::generator::generate(&normalized)?;
    let mut codegen = poly_intermediate_representation::IntermediateRepresentationCodeGen::new();
    let rust = codegen.generate(&intermediate_representation)?;
    Ok(format!("#![dialect(Rust)]\n{rust}"))
}

fn normalize_statements(statements: &mut [poly_parser::Spanned<Statement>]) {
    for statement in statements {
        match &mut statement.node {
            Statement::ForeignBlock { language, content } if language == "rattle" => {
                *language = "rust".to_string();
                *content = content.strip_prefix('\n').unwrap_or(content).to_string();
            }
            Statement::ExternFunctionDeclaration(declaration) if declaration.target == "rattle" => {
                declaration.target = "rust".to_string();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(source: &str) -> Result<Program, String> {
        let (tokens, errors) = poly_lexer::Lexer::lex(source);
        if !errors.is_empty() {
            return Err(format!("lexer errors: {errors:?}"));
        }
        poly_parser::Parser::new(&tokens)
            .parse()
            .map_err(|error| error.to_string())
    }

    #[test]
    fn emits_dialect_marker_and_preserves_rattle_foreign_code() -> Result<(), String> {
        let program = parse(
            "extern rattle fn twice(n: i32): i32\n#rattle\nfn twice(n: i32) -> i32 { n * 2 }\n#endrattle\nfn main()\n    put twice(21)\nend fn\n",
        )?;
        let selected = poly_parser::Program {
            statements: program
                .statements
                .into_iter()
                .filter(|statement| match &statement.node {
                    Statement::ForeignBlock { language, .. } => language == "rattle",
                    Statement::ExternFunctionDeclaration(declaration) => {
                        declaration.target == "rattle"
                    }
                    _ => true,
                })
                .collect(),
        };
        let output = transpile(&selected)?;
        assert!(output.starts_with("#![dialect(Rust)]\n"));
        assert!(output.contains("fn twice(n: i32) -> i32 { n * 2 }"));
        assert!(output.contains("fn main()"));
        Ok(())
    }
}
