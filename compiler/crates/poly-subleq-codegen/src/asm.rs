//! Two-pass assembler for SUBLEQ assembly.
//!
//! ## Syntax
//!
//! ```text
//! # comment (also ';')
//! label:
//!     subleq A, B, C
//!     subleq A, B          # C defaults to the next instruction
//!     .word 1, 2, label
//!     .string "hello\n"
//!     .zero 8
//! ```
//!
//! Operands are decimal or `0x` hexadecimal integers, or labels. Assembly
//! starts at address 0. An `A`/`B` operand of `-1` selects the input/output
//! pseudo-device; a `C` operand of `-1` halts the machine.

use std::collections::BTreeMap;
use std::fmt;

/// Upper bound on assembled memory, mostly to catch accidental `.zero`
/// catastrophes before allocating gigabytes.
pub const MAX_WORDS: usize = 1 << 24;

/// A parsed and resolved SUBLEQ instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Instruction {
    /// Address of the instruction's first word.
    pub address: i64,
    pub a: i64,
    pub b: i64,
    pub c: i64,
    /// One-based source line the instruction came from.
    pub line: usize,
}

/// A fully assembled memory image.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Image {
    pub words: Vec<i64>,
    pub labels: BTreeMap<String, i64>,
    pub instructions: Vec<Instruction>,
}

impl Image {
    /// Build an image from a raw word list, with no labels or instructions.
    pub fn from_words(words: Vec<i64>) -> Self {
        Self {
            words,
            labels: BTreeMap::new(),
            instructions: Vec::new(),
        }
    }

    /// SUBLEQ always starts executing at address 0.
    pub fn entry(&self) -> i64 {
        0
    }

    pub fn len(&self) -> usize {
        self.words.len()
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    pub fn label(&self, name: &str) -> Option<i64> {
        self.labels.get(name).copied()
    }
}

/// An assembly diagnostic, tied to a one-based source line when available.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsmError {
    pub line: usize,
    pub message: String,
}

impl AsmError {
    fn new(line: usize, message: impl Into<String>) -> Self {
        Self {
            line,
            message: message.into(),
        }
    }
}

impl fmt::Display for AsmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line == 0 {
            f.write_str(&self.message)
        } else {
            write!(f, "line {}: {}", self.line, self.message)
        }
    }
}

impl std::error::Error for AsmError {}

/// One source operand: either a literal or a label reference.
#[derive(Debug, Clone)]
enum Operand {
    Int(i64),
    Label(String),
}

#[derive(Debug, Clone)]
enum Piece {
    Nothing,
    Instruction {
        a: Operand,
        b: Operand,
        c: Option<Operand>,
    },
    Words(Vec<Operand>),
    Bytes(Vec<u8>),
    Zero(usize),
}

#[derive(Debug, Clone)]
struct Statement {
    label: Option<String>,
    piece: Piece,
    line: usize,
}

impl Piece {
    fn word_len(&self) -> usize {
        match self {
            Piece::Nothing => 0,
            Piece::Instruction { .. } => 3,
            Piece::Words(words) => words.len(),
            Piece::Bytes(bytes) => bytes.len(),
            Piece::Zero(count) => *count,
        }
    }
}

/// Assemble SUBLEQ source into an [`Image`], reporting every diagnostic.
pub fn assemble(source: &str) -> Result<Image, Vec<AsmError>> {
    let mut errors = Vec::new();
    let mut statements = Vec::new();

    for (index, raw) in source.lines().enumerate() {
        let line = index + 1;
        let text = strip_comment(raw).trim();
        if text.is_empty() {
            continue;
        }

        let (label, rest) = match split_label(text) {
            Some((label, rest)) => (Some(label), rest.trim()),
            None => (None, text),
        };

        if rest.is_empty() {
            statements.push(Statement {
                label,
                piece: Piece::Nothing,
                line,
            });
            continue;
        }

        match parse_piece(rest, line) {
            Ok(piece) => statements.push(Statement { label, piece, line }),
            Err(error) => {
                errors.push(error);
                statements.push(Statement {
                    label,
                    piece: Piece::Nothing,
                    line,
                });
            }
        }
    }

    // Pass 1: assign an address to every label.
    let mut labels: BTreeMap<String, i64> = BTreeMap::new();
    let mut address: usize = 0;
    for statement in &statements {
        if let Some(label) = &statement.label {
            if labels.insert(label.clone(), address as i64).is_some() {
                errors.push(AsmError::new(
                    statement.line,
                    format!("duplicate label '{}'", label),
                ));
            }
        }
        address = match address.checked_add(statement.piece.word_len()) {
            Some(next) if next <= MAX_WORDS => next,
            _ => {
                errors.push(AsmError::new(
                    statement.line,
                    format!("program exceeds the {} word limit", MAX_WORDS),
                ));
                break;
            }
        };
    }
    let total = address;

    if !errors.is_empty() {
        return Err(errors);
    }

    // Pass 2: resolve operands and emit words.
    let mut image = Image {
        words: vec![0; total],
        labels,
        instructions: Vec::new(),
    };
    let mut address: usize = 0;
    for statement in &statements {
        match &statement.piece {
            Piece::Nothing => {}
            Piece::Zero(count) => address += count,
            Piece::Bytes(bytes) => {
                for byte in bytes {
                    image.words[address] = i64::from(*byte);
                    address += 1;
                }
            }
            Piece::Words(operands) => {
                for operand in operands {
                    match resolve(operand, &image.labels, statement.line) {
                        Ok(value) => {
                            image.words[address] = value;
                            address += 1;
                        }
                        Err(error) => errors.push(error),
                    }
                }
            }
            Piece::Instruction { a, b, c } => {
                let resolved_a = resolve(a, &image.labels, statement.line);
                let resolved_b = resolve(b, &image.labels, statement.line);
                let resolved_c = match c {
                    Some(operand) => resolve(operand, &image.labels, statement.line),
                    None => Ok(address as i64 + 3),
                };
                let (Ok(a), Ok(b), Ok(c)) = (resolved_a, resolved_b, resolved_c) else {
                    // Resolve again to collect each diagnostic; this branch only
                    // runs on malformed input, where losing one pass is fine.
                    for operand in [Some(a), Some(b), c.as_ref()].into_iter().flatten() {
                        if let Err(error) = resolve(operand, &image.labels, statement.line) {
                            errors.push(error);
                        }
                    }
                    continue;
                };

                check_operand(a, total, statement.line, "A", &mut errors);
                check_operand(b, total, statement.line, "B", &mut errors);
                check_operand(c, total, statement.line, "C", &mut errors);
                if a == -1 && b == -1 {
                    errors.push(AsmError::new(
                        statement.line,
                        "A and B cannot both be -1 (input needs a destination cell)",
                    ));
                }

                image.instructions.push(Instruction {
                    address: address as i64,
                    a,
                    b,
                    c,
                    line: statement.line,
                });
                image.words[address] = a;
                image.words[address + 1] = b;
                image.words[address + 2] = c;
                address += 3;
            }
        }
    }

    if errors.is_empty() {
        Ok(image)
    } else {
        errors.sort_by_key(|error| error.line);
        Err(errors)
    }
}

fn resolve(
    operand: &Operand,
    labels: &BTreeMap<String, i64>,
    line: usize,
) -> Result<i64, AsmError> {
    match operand {
        Operand::Int(value) => Ok(*value),
        Operand::Label(name) => labels
            .get(name)
            .copied()
            .ok_or_else(|| AsmError::new(line, format!("undefined label '{}'", name))),
    }
}

/// Validate a resolved operand against memory. `A`/`B` may be -1 (the
/// input/output device); `C` may be -1 (halt).
fn check_operand(value: i64, total: usize, line: usize, name: &str, errors: &mut Vec<AsmError>) {
    if value == -1 {
        return;
    }
    if value < 0 || value as usize >= total {
        errors.push(AsmError::new(
            line,
            format!(
                "{} operand {} is outside memory (0..{})",
                name,
                value,
                total.saturating_sub(1)
            ),
        ));
    }
}

fn parse_piece(text: &str, line: usize) -> Result<Piece, AsmError> {
    let mut split = text.splitn(2, char::is_whitespace);
    let head = match split.next() {
        Some(head) => head.to_ascii_lowercase(),
        None => return Err(AsmError::new(line, "empty statement")),
    };
    let rest = split.next().unwrap_or("").trim();

    match head.as_str() {
        ".word" => {
            if rest.is_empty() {
                return Err(AsmError::new(line, ".word needs at least one value"));
            }
            let mut operands = Vec::new();
            for item in rest.split(',') {
                operands.push(parse_operand(item, line)?);
            }
            Ok(Piece::Words(operands))
        }
        ".string" => Ok(Piece::Bytes(parse_strings(rest, line)?)),
        ".zero" => {
            let count = rest.parse::<usize>().map_err(|_| {
                AsmError::new(line, format!(".zero expects a word count, got '{}'", rest))
            })?;
            Ok(Piece::Zero(count))
        }
        "subleq" => {
            let mut parts: Vec<&str> = rest.split(',').map(str::trim).collect();
            if parts.last().copied() == Some("") {
                parts.pop();
            }
            if !(2..=3).contains(&parts.len()) {
                return Err(AsmError::new(
                    line,
                    "subleq expects 2 or 3 operands: subleq A, B[, C]",
                ));
            }
            if parts.iter().any(|part| part.is_empty()) {
                return Err(AsmError::new(line, "empty subleq operand"));
            }
            let a = parse_operand(parts[0], line)?;
            let b = parse_operand(parts[1], line)?;
            let c = match parts.get(2) {
                Some(raw) => Some(parse_operand(raw, line)?),
                None => None,
            };
            Ok(Piece::Instruction { a, b, c })
        }
        other => Err(AsmError::new(
            line,
            format!(
                "unknown directive or mnemonic '{}'; expected subleq, .word, .string, or .zero",
                other
            ),
        )),
    }
}

fn parse_operand(text: &str, line: usize) -> Result<Operand, AsmError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(AsmError::new(line, "empty operand"));
    }
    if let Some(value) = parse_int(text) {
        return Ok(Operand::Int(value));
    }
    if is_identifier(text) {
        return Ok(Operand::Label(text.to_string()));
    }
    Err(AsmError::new(
        line,
        format!("invalid operand '{}' (expected a number or label)", text),
    ))
}

fn parse_int(text: &str) -> Option<i64> {
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    if digits.is_empty() {
        return None;
    }
    let magnitude = if let Some(hex) = digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
    {
        i64::from_str_radix(hex, 16).ok()?
    } else {
        digits.parse::<i64>().ok()?
    };
    if negative {
        magnitude.checked_neg()
    } else {
        Some(magnitude)
    }
}

fn is_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    match chars.next() {
        Some(first)
            if first.is_ascii_alphabetic() || first == '_' || first == '.' || first == '$' => {}
        _ => return false,
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' || ch == '$')
}

/// Remove an unquoted `#` or `;` comment.
fn strip_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut index = 0;
    let mut quoted = false;
    let mut escaped = false;
    while index < bytes.len() {
        let byte = bytes[index];
        if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
        } else if byte == b'"' {
            quoted = true;
        } else if byte == b'#' || byte == b';' {
            return &line[..index];
        }
        index += 1;
    }
    line
}

/// Split a leading `label:` from the rest of the line.
fn split_label(text: &str) -> Option<(String, &str)> {
    let bytes = text.as_bytes();
    let mut end = 0;
    while end < bytes.len() {
        let byte = bytes[end];
        if byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'.' || byte == b'$' {
            end += 1;
        } else {
            break;
        }
    }
    if end == 0 || end >= bytes.len() || bytes[end] != b':' {
        return None;
    }
    Some((text[..end].to_string(), &text[end + 1..]))
}

/// Parse one or more quoted strings into raw bytes, supporting `\n`, `\r`,
/// `\t`, `\0`, `\\`, `\"`, and `\xNN` escapes.
fn parse_strings(text: &str, line: usize) -> Result<Vec<u8>, AsmError> {
    let bytes = text.as_bytes();
    let mut output = Vec::new();
    let mut index = 0;
    let mut any = false;

    loop {
        while index < bytes.len() && (bytes[index].is_ascii_whitespace() || bytes[index] == b',') {
            index += 1;
        }
        if index >= bytes.len() {
            break;
        }
        if bytes[index] != b'"' {
            return Err(AsmError::new(
                line,
                format!(".string expects a quoted string, found '{}'", text),
            ));
        }
        any = true;
        index += 1;
        let mut closed = false;
        while index < bytes.len() {
            let byte = bytes[index];
            if byte == b'"' {
                index += 1;
                closed = true;
                break;
            }
            if byte != b'\\' {
                output.push(byte);
                index += 1;
                continue;
            }
            index += 1;
            let escape = match bytes.get(index) {
                Some(escape) => *escape,
                None => {
                    return Err(AsmError::new(line, "unterminated escape in string"));
                }
            };
            index += 1;
            match escape {
                b'n' => output.push(b'\n'),
                b'r' => output.push(b'\r'),
                b't' => output.push(b'\t'),
                b'0' => output.push(0),
                b'\\' => output.push(b'\\'),
                b'"' => output.push(b'"'),
                b'\'' => output.push(b'\''),
                b'x' | b'X' => {
                    let high = bytes.get(index).copied().and_then(hex_value);
                    let low = bytes.get(index + 1).copied().and_then(hex_value);
                    match (high, low) {
                        (Some(high), Some(low)) => {
                            output.push(high * 16 + low);
                            index += 2;
                        }
                        _ => {
                            return Err(AsmError::new(
                                line,
                                "\\x escape needs exactly two hex digits",
                            ));
                        }
                    }
                }
                other => {
                    return Err(AsmError::new(
                        line,
                        format!("unknown escape '\\{}'", other as char),
                    ));
                }
            }
        }
        if !closed {
            return Err(AsmError::new(line, "unterminated string literal"));
        }
    }

    if !any {
        return Err(AsmError::new(line, ".string needs a quoted string"));
    }
    Ok(output)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;

    #[test]
    fn resolves_labels_and_defaults_c() {
        let image = assemble("start: subleq zero, zero\nzero: .word 0\n").expect("assembles");
        assert_eq!(image.words, vec![3, 3, 3, 0]);
        assert_eq!(image.label("zero"), Some(3));
        assert_eq!(image.instructions.len(), 1);
        assert_eq!(image.instructions[0].c, 3);
    }

    #[test]
    fn parses_strings_and_zero() {
        let image = assemble(".string \"hi\\n\"\n.zero 2\n.word -1\n").expect("assembles");
        assert_eq!(image.words, vec![104, 105, 10, 0, 0, -1]);
    }

    #[test]
    fn reports_undefined_labels() {
        let errors = assemble("subleq missing, 0\n").expect_err("must fail");
        assert_eq!(errors[0].line, 1);
        assert!(errors[0].message.contains("undefined label"));
    }

    #[test]
    fn reports_duplicate_labels() {
        let errors = assemble("a:\na:\n").expect_err("must fail");
        assert!(errors[0].message.contains("duplicate label"));
    }

    #[test]
    fn strips_comments_but_not_inside_strings() {
        let image = assemble(".string \"#;\" # trailing\n").expect("assembles");
        assert_eq!(image.words, vec![35, 59]);
    }
}
