//! A small SUBLEQ virtual machine.
//!
//! The machine executes from address 0 with a word-addressed memory that it may
//! modify as it runs. There are no registers: everything lives in memory.
//!
//! The input device (`A == -1`) stores one input byte into `mem[B]`, or `-1`
//! once the input is exhausted. The output device (`B == -1`) writes the low
//! byte of `mem[A]` to the output.

use std::fmt;
use std::io::{self, Read, Write};

use crate::asm::Image;

/// Refuse to buffer more than this many output bytes in a single run.
pub const MAX_OUTPUT_BYTES: u64 = 64 * 1024 * 1024;

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The program executed a branch to a negative address.
    Halted { steps: u64 },
    /// The step budget ran out before the program halted.
    StepLimit { steps: u64 },
}

impl Outcome {
    pub fn steps(&self) -> u64 {
        match self {
            Outcome::Halted { steps } | Outcome::StepLimit { steps } => *steps,
        }
    }

    pub fn halted(&self) -> bool {
        matches!(self, Outcome::Halted { .. })
    }
}

/// A failed run.
#[derive(Debug)]
pub enum VmError {
    /// The program counter pointed outside memory, or the instruction there
    /// ran past the end of memory.
    BadPc(i64),
    /// An operand named a memory cell that does not exist.
    BadCell(i64),
    /// More than [`MAX_OUTPUT_BYTES`] were written.
    OutputLimit,
    /// Reading input or writing output failed.
    Io(io::Error),
}

impl fmt::Display for VmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VmError::BadPc(pc) => write!(f, "program counter {} is outside memory", pc),
            VmError::BadCell(cell) => write!(f, "memory address {} is outside memory", cell),
            VmError::OutputLimit => {
                write!(f, "output exceeded the {} byte limit", MAX_OUTPUT_BYTES)
            }
            VmError::Io(error) => write!(f, "I/O error: {}", error),
        }
    }
}

impl std::error::Error for VmError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            VmError::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for VmError {
    fn from(error: io::Error) -> Self {
        VmError::Io(error)
    }
}

/// Run `image` with the given byte streams and step budget.
///
/// The image is copied, so self-modifying programs work and the caller's
/// image is left untouched. Output is flushed before returning.
pub fn execute<R: Read, W: Write>(
    image: &Image,
    mut input: R,
    mut output: W,
    max_steps: u64,
) -> Result<Outcome, VmError> {
    let mut memory = image.words.clone();
    let mut input_bytes = Vec::new();
    input.read_to_end(&mut input_bytes)?;
    let mut out_buf: Vec<u8> = Vec::with_capacity(256);
    let result = run(
        &mut memory,
        image.entry() as usize,
        &input_bytes,
        &mut out_buf,
        max_steps,
    );
    let outcome = match result {
        Ok(outcome) => outcome,
        Err(error) => {
            let _ = output.write_all(&out_buf);
            let _ = output.flush();
            return Err(error);
        }
    };
    output.write_all(&out_buf)?;
    output.flush()?;
    Ok(outcome)
}

fn run(
    memory: &mut [i64],
    mut pc: usize,
    input: &[u8],
    out_buf: &mut Vec<u8>,
    max_steps: u64,
) -> Result<Outcome, VmError> {
    let length = memory.len();
    // Operands are compared as unsigned words, so the same check rejects a
    // leftover negative address and one past the end of memory.
    let width = length as u64;
    let mut input_pos = 0usize;
    let mut steps: u64 = 0;

    loop {
        if steps >= max_steps {
            return Ok(Outcome::StepLimit { steps });
        }
        // Fetch all three words behind one range check; a truncated tail is a
        // bad program counter, exactly as before.
        let Some(&[a, b, c]) = memory.get(pc..pc.saturating_add(3)) else {
            return Err(VmError::BadPc(pc as i64));
        };
        steps += 1;

        // Hot path: both operands are in-range cell addresses. Unsigned
        // comparison rejects negative addresses and addresses past the end
        // in one check each, so a normal step does two compares instead of
        // four.
        if (a as u64) < width && (b as u64) < width {
            let source = a as usize;
            let target = b as usize;
            // SAFETY: both indexes passed the unsigned range checks above,
            // so they are below `length`. Both reads happen before the store,
            // so aliasing operands behave as before.
            let value = unsafe {
                let ptr = memory.as_mut_ptr();
                let value = (*ptr.add(target)).wrapping_sub(*ptr.add(source));
                *ptr.add(target) = value;
                value
            };
            if value > 0 {
                pc += 3;
                continue;
            }
            if c < 0 {
                return Ok(Outcome::Halted { steps });
            }
            pc = c as usize;
            continue;
        }

        // Cold path: devices (-1) and invalid addresses. Keep the original
        // error order: `a` is checked before `b`.
        if a >= 0 && b >= 0 {
            if (a as u64) >= width {
                return Err(VmError::BadCell(a));
            }
            return Err(VmError::BadCell(b));
        }

        if a == -1 {
            // Input device: read one byte into mem[b], -1 on end of input.
            let cell = cell_index(b, length)?;
            let value = match input.get(input_pos) {
                Some(&byte) => {
                    input_pos += 1;
                    i64::from(byte)
                }
                None => -1,
            };
            memory[cell] = value;
            pc += 3;
            continue;
        }

        if b == -1 {
            // Output device: write the low byte of mem[a].
            if (a as u64) >= width {
                return Err(VmError::BadCell(a));
            }
            if out_buf.len() as u64 >= MAX_OUTPUT_BYTES {
                return Err(VmError::OutputLimit);
            }
            out_buf.push((memory[a as usize] & 0xff) as u8);
            pc += 3;
            continue;
        }

        if a < 0 {
            return Err(VmError::BadCell(a));
        }
        return Err(VmError::BadCell(b));
    }
}

#[inline]
fn cell_index(address: i64, length: usize) -> Result<usize, VmError> {
    if (address as u64) < length as u64 {
        Ok(address as usize)
    } else {
        Err(VmError::BadCell(address))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;

    fn run(source: &str, input: &[u8], limit: u64) -> (Outcome, Vec<u8>) {
        let image = crate::assemble(source).expect("assembles");
        let mut out = Vec::new();
        let outcome = execute(&image, input, &mut out, limit).expect("runs");
        (outcome, out)
    }

    #[test]
    fn halts_on_negative_branch_target() {
        let (outcome, output) = run("subleq zero, zero, -1\nzero: .word 0\n", b"", 100);
        assert!(outcome.halted());
        assert_eq!(outcome.steps(), 1);
        assert!(output.is_empty());
    }

    #[test]
    fn falls_through_when_positive() {
        // mem[1] = 5 - 2 = 3 > 0, so fall through to the halt.
        let (outcome, _) = run(
            "subleq two, cell, -1\nsubleq zero, zero, -1\ntwo: .word 2\ncell: .word 5\nzero: .word 0\n",
            b"",
            100,
        );
        assert!(outcome.halted());
        assert_eq!(outcome.steps(), 2);
    }

    #[test]
    fn writes_bytes() {
        let source =
            "subleq h, -1\nsubleq i, -1\nsubleq z, z, -1\nh: .word 104\ni: .word 105\nz: .word 0\n";
        let (outcome, output) = run(source, b"", 100);
        assert!(outcome.halted());
        assert_eq!(output, b"hi");
    }

    #[test]
    fn reads_input_until_eof() {
        let source =
            "subleq -1, cell\nsubleq cell, -1\nsubleq end, end, -1\ncell: .word 0\nend: .word 0\n";
        let (outcome, output) = run(source, b"A", 100);
        assert!(outcome.halted());
        assert_eq!(output, b"A");
    }

    #[test]
    fn self_modifying_code_is_allowed() {
        // Rewrite the A operand of the output instruction from `b` to `a`,
        // then jump back to it. The patched instruction must see the new
        // operand on its next fetch.
        let source = "subleq one, 3, 3\nsubleq b, -1\nsubleq z, z, -1\na: .word 66\nb: .word 67\none: .word 1\nz: .word 0\n";
        let image = crate::assemble(source).expect("assembles");
        // mem[3] currently holds the address of `b`; subtracting one makes it
        // point at `a`.
        let mut out = Vec::new();
        execute(&image, &[][..], &mut out, 100).expect("runs");
        assert_eq!(out, b"B");
    }
}
