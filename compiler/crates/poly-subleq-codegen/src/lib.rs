//! SUBLEQ backend for Poly.
//!
//! The backend lowers the supported subset of Poly to SUBLEQ assembly, then
//! assembles that assembly into a runnable [`Image`] for the bundled virtual
//! machine. SUBLEQ is a one-instruction computer: `subleq a b c` performs
//! `mem[b] -= mem[a]` and branches to `c` when the result is less than or
//! equal to zero.

pub mod asm;
pub mod generator;
pub mod vm;

pub use asm::{assemble, AsmError, Image};
pub use generator::transpile;
pub use vm::{execute, Outcome, VmError};

use poly_parser::ast::Program;

/// Transpile `program` to SUBLEQ assembly and assemble it into an image.
///
/// The returned string is the exact assembly that produced the image, which
/// makes it convenient to show alongside generated programs.
pub fn assemble_program(program: &Program) -> Result<(String, Image), String> {
    let source = transpile(program)?;
    let image = assemble(&source).map_err(|errors| {
        let details = errors
            .iter()
            .map(std::string::ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ");
        format!("generated SUBLEQ assembly is invalid: {details}")
    })?;
    Ok((source, image))
}
