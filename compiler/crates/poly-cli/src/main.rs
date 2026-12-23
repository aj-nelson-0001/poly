//! Poly Language CLI
//!
//! Command-line interface for the Poly compiler/transpiler.
//!
//! This is the `poly` binary. It parses the command line, then dispatches to
//! one of several modes: a default build, token/AST dumps, type checking,
//! emitting a target language, IR inspection, formatting, watching a file, or
//! generating a full project. The REPL lives in the sibling [`repl`] module.

mod repl;

use std::io;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process;

use anyhow::{bail, Context, Result};

/// Supported compilation targets (the languages Poly can emit).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Rust,
    C,
    Asm,
    Js,
    Goose,
    Rattle,
    Subleq,
}

impl Target {
    /// Recognise a target from its CLI spelling, accepting short aliases
    /// (`rs`, `s`, `S`, `mjs`) as well as the canonical names.
    fn from_str(s: &str) -> Result<Self> {
        match s {
            "rust" | "rs" => Ok(Target::Rust),
            "c" => Ok(Target::C),
            "asm" | "s" | "S" => Ok(Target::Asm),
            "js" | "mjs" => Ok(Target::Js),
            "goose" => Ok(Target::Goose),
            "rattle" => Ok(Target::Rattle),
            "subleq" => Ok(Target::Subleq),
            other => bail!(
                "Unknown target '{}'. Supported targets: rust, c, asm, js, goose, rattle, subleq",
                other
            ),
        }
    }

    /// The conventional file extension for generated output of this target.
    fn extension(&self) -> &str {
        match self {
            Target::Rust => "rs",
            Target::C => "c",
            Target::Asm => "S",
            Target::Js => "js",
            // Goose emits Goose source, which uses the `.goose` extension
            // (see github.com/aardappel/goose).
            Target::Goose => "goose",
            // Rattle emits Rust-dialect source, which uses the `.rt` extension.
            Target::Rattle => "rt",
            Target::Subleq => "subleq",
        }
    }

    /// The canonical language name, used in diagnostics and `#lang` markers.
    fn language_name(&self) -> &str {
        match self {
            Target::Rust => "rust",
            Target::C => "c",
            Target::Asm => "asm",
            Target::Js => "js",
            Target::Goose => "goose",
            Target::Rattle => "rattle",
            Target::Subleq => "subleq",
        }
    }
}

/// High-level command requested by mode flags. Mode flags and the file
/// argument may appear in any relative order on the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    DefaultBuild,
    Tokens,
    Ast,
    Check,
    Emit,
    IntermediateRepresentation,
    SourceMap,
    Format,
    Diff,
    Watch,
    Project,
    Repl,
    Help,
    Version,
}

/// Parsed command line: the requested command plus position-independent
/// options, with all remaining operands in the order they appeared.
struct ParsedArgs {
    command: Command,
    target: Target,
    /// True when the user named a backend with `--target` (or `--emit-*`).
    target_explicit: bool,
    output_path: Option<PathBuf>,
    strict: bool,
    /// Print the executed instruction count after a SUBLEQ run.
    steps: bool,
    /// Print the transpile/assemble/interpret split after a SUBLEQ run.
    timing: bool,
    positionals: Vec<String>,
}

/// Parse raw command-line arguments (including argv[0]).
///
/// `--target <lang>`, `-o <path>`, and `--strict` are handled here (before
/// command dispatch) so every CLI mode, including `--check`, `--emit-*`, and
/// project generation, selects the same backend. Mode flags (`--check`,
/// `--emit-*`, ...) may appear in any position relative to the file argument:
/// `poly file.poly --emit-rust` and `poly --emit-rust file.poly` are
/// equivalent, and unknown flags are rejected wherever they appear instead of
/// being silently dropped.
fn parse_args(raw_args: &[String]) -> Result<ParsedArgs> {
    let mut command: Option<Command> = None;
    // `--emit-<lang>` pins the target to that language; a conflicting
    // explicit `--target` is an error instead of a silent override.
    let mut emit_target: Option<Target> = None;
    let mut explicit_target: Option<Target> = None;
    let mut target = Target::Rust;
    // `-o <path>` overrides the default output location for the c/asm/js
    // targets (the rust target builds a Cargo project and has no single
    // output file).
    let mut output_path: Option<PathBuf> = None;
    // `--strict` rejects calls to foreign functions that have no explicit
    // `extern <target> fn ...` declaration (audit risk 1 mitigation).
    let mut strict = false;
    let mut steps = false;
    let mut timing = false;
    let mut positionals = Vec::new();

    let mut i = 1; // skip argv[0]
    while i < raw_args.len() {
        let arg = raw_args[i].as_str();
        match arg {
            "--help" | "-h" => command = Some(Command::Help),
            "--version" | "-v" => command = Some(Command::Version),
            "--tokens" => command = Some(Command::Tokens),
            "--ast" => command = Some(Command::Ast),
            "--check" => command = Some(Command::Check),
            "--emit-rust" => emit_target = Some(Target::Rust),
            "--emit-c" => emit_target = Some(Target::C),
            "--emit-asm" => emit_target = Some(Target::Asm),
            "--emit-js" => emit_target = Some(Target::Js),
            "--emit-goose" => emit_target = Some(Target::Goose),
            "--emit-rattle" => emit_target = Some(Target::Rattle),
            "--emit-subleq" => emit_target = Some(Target::Subleq),
            "--intermediate-representation" | "--ir" => {
                command = Some(Command::IntermediateRepresentation)
            }
            "--source-map" => command = Some(Command::SourceMap),
            "--format" => command = Some(Command::Format),
            "--diff" => command = Some(Command::Diff),
            "--watch" => command = Some(Command::Watch),
            "--project" => command = Some(Command::Project),
            "--repl" => command = Some(Command::Repl),
            "--target" => {
                i += 1;
                let language = raw_args.get(i).ok_or_else(|| {
                    anyhow::anyhow!("--target requires a language argument (e.g. --target rust)")
                })?;
                target = Target::from_str(language)?;
                explicit_target = Some(target);
            }
            "-o" => {
                i += 1;
                let path = raw_args.get(i).ok_or_else(|| {
                    anyhow::anyhow!("-o requires an output path argument (e.g. -o out.S)")
                })?;
                output_path = Some(PathBuf::from(path));
            }
            "--strict" => strict = true,
            "--steps" => steps = true,
            "--timing" => timing = true,
            other if other.starts_with("--") => {
                bail!(
                    "Unknown option '{}'. Run 'poly --help' for usage information.",
                    other
                );
            }
            other => positionals.push(other.to_string()),
        }
        i += 1;
    }

    if let Some(emit) = emit_target {
        if !matches!(command, None | Some(Command::Help) | Some(Command::Version)) {
            bail!("--emit-<lang> cannot be combined with another command");
        }
        if let Some(explicit) = explicit_target {
            if explicit != emit {
                bail!(
                    "--target {} conflicts with --emit-{}; the emit flag already selects its target",
                    explicit.language_name(),
                    emit.language_name()
                );
            }
        }
        target = emit;
        command = Some(Command::Emit);
    }

    let command = command.unwrap_or(Command::DefaultBuild);

    Ok(ParsedArgs {
        command,
        target,
        target_explicit: explicit_target.is_some(),
        output_path,
        strict,
        steps,
        timing,
        positionals,
    })
}

/// Require exactly one file operand for single-file commands, mirroring the
/// historical per-command argument errors.
fn require_file_operand(command: &str, positionals: &[String]) -> Result<PathBuf> {
    if positionals.is_empty() {
        eprintln!("Error: {command} requires a file argument");
        process::exit(1);
    }
    if positionals.len() > 1 {
        eprintln!("Error: {command} accepts at most one file argument");
        process::exit(1);
    }
    Ok(PathBuf::from(&positionals[0]))
}

fn main() -> Result<()> {
    // Keep argument parsing dependency-free: the CLI is also used as a small
    // standalone binary in generated-project and integration-test workflows.
    let raw_args: Vec<String> = std::env::args().collect();

    if raw_args.len() == 1 {
        eprintln!("Poly Language Compiler v{}", env!("CARGO_PKG_VERSION"));
        eprintln!();
        eprintln!("Usage: poly [options] <file.poly>");
        eprintln!("Mode flags and the file argument may appear in any order.");
        eprintln!();
        eprintln!("Options:");
        eprintln!(
            "  --target <lang>   Target language (default: rust; options: rust, c, asm, js, goose, rattle, subleq)"
        );
        eprintln!("  --strict          Reject foreign calls without an explicit `extern <target> fn` declaration");
        eprintln!("  --tokens          Print tokens and exit");
        eprintln!("  --ast             Print AST and exit");
        eprintln!("  --check           Validate code for --target and verify compilation");
        eprintln!("  --emit-rust       Print transpiled Rust instead of compiling");
        eprintln!("  --emit-c          Print transpiled C instead of compiling");
        eprintln!("  --emit-asm        Print transpiled x86-64 assembly instead of compiling");
        eprintln!("  --emit-js         Print transpiled JavaScript instead of compiling");
        eprintln!("  --emit-goose      Print transpiled Goose instead of compiling");
        eprintln!("  --emit-rattle     Print transpiled Rattle instead of compiling");
        eprintln!("  --emit-subleq     Print transpiled SUBLEQ assembly instead of compiling");
        eprintln!(
            "  --steps           Print the executed SUBLEQ instruction count (subleq target)"
        );
        eprintln!("  --timing          Print transpile/assemble/interpret times (subleq target)");
        eprintln!(
            "  --intermediate-representation  Print the IR pipeline output (rust target only)"
        );
        eprintln!("  --ir                           Alias for --intermediate-representation");
        eprintln!("  --source-map      Print the generated source map (rust target only)");
        eprintln!("  --format          Format output with rustfmt (rust target only)");
        eprintln!(
            "  --diff            Show diff between unformatted and formatted (rust target only)"
        );
        eprintln!("  --watch           Watch file and re-transpile on changes (rust target only)");
        eprintln!(
            "  --project         Generate a Cargo project (usage: --project <dir> <file.poly>)"
        );
        eprintln!("  --repl            Start interactive REPL");
        eprintln!("  --help            Show this help message");
        eprintln!("  --version         Show version information");
        process::exit(1);
    }

    let parsed = parse_args(&raw_args)?;
    let target = parsed.target;
    let custom_output = parsed.output_path;
    let strict = parsed.strict;
    let print_steps = parsed.steps;
    let print_timing = parsed.timing;

    match parsed.command {
        Command::Help => {
            println!("Poly Language Compiler v{}", env!("CARGO_PKG_VERSION"));
            println!();
            println!("Usage: poly [options] <file.poly>");
            println!("Mode flags and the file argument may appear in any order.");
            println!();
            println!("Options:");
            println!(
                "  --target <lang>   Target language (default: rust; options: rust, c, asm, js, goose, rattle, subleq)"
            );
            println!("  --strict          Reject foreign calls without an explicit `extern <target> fn` declaration");
            println!("  --tokens          Print tokens and exit");
            println!("  --ast             Print AST and exit");
            println!("  --check           Validate code for --target and verify compilation");
            println!("  --emit-rust       Print transpiled Rust instead of compiling");
            println!("  --emit-c          Print transpiled C instead of compiling");
            println!("  --emit-asm        Print transpiled x86-64 assembly instead of compiling");
            println!("  --emit-js         Print transpiled JavaScript instead of compiling");
            println!("  --emit-goose      Print transpiled Goose instead of compiling");
            println!("  --emit-rattle     Print transpiled Rattle instead of compiling");
            println!("  --emit-subleq     Print transpiled SUBLEQ assembly instead of compiling");
            println!(
                "  --steps           Print the executed SUBLEQ instruction count (subleq target)"
            );
            println!(
                "  --timing          Print transpile/assemble/interpret times (subleq target)"
            );
            println!(
                "  --intermediate-representation  Print the IR pipeline output (rust target only)"
            );
            println!("  --ir                           Alias for --intermediate-representation");
            println!("  --source-map      Print the generated source map (rust target only)");
            println!("  --format          Format output with rustfmt (rust target only)");
            println!("  --diff            Show diff between unformatted and formatted (rust target only)");
            println!(
                "  --watch           Watch file and re-transpile on changes (rust target only)"
            );
            println!(
                "  --project         Generate a Cargo project (usage: --project <dir> <file.poly>)"
            );
            println!("  --repl            Start interactive REPL");
            println!("  --help            Show this help message");
            println!("  --version         Show version information");
            println!();
            println!("Targets:");
            println!("  rust              Transpile to Rust (default)");
            println!("  c                 Transpile to C (C11 subset)");
            println!("  asm               Transpile to x86-64 assembly (Linux syscalls)");
            println!("  js                Transpile to JavaScript (Node / browser)");
            println!("  goose             Transpile to Goose (github.com/aardappel/goose)");
            println!("  rattle            Transpile to Rattle (Rust dialect)");
            println!(
                "  subleq            Transpile to SUBLEQ assembly and run it in the embedded VM"
            );
            Ok(())
        }
        Command::Version => {
            println!("poly {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Command::Tokens => {
            let path = require_file_operand("--tokens", &parsed.positionals)?;
            let source = std::fs::read_to_string(&path)
                .with_context(|| format!("Failed to read file: {}", path.display()))?;

            let (tokens, errors) = poly_lexer::Lexer::lex(&source);

            if !errors.is_empty() {
                eprintln!("Lexer errors:");
                let label = path.display().to_string();
                for error in &errors {
                    eprintln!(
                        "{}",
                        poly_lexer::render_error(&source, error.span, &label, &error.message)
                    );
                    eprintln!();
                }
                process::exit(1);
            }

            for token in &tokens {
                println!("{:?}", token);
            }
            Ok(())
        }
        Command::Ast => {
            let path = require_file_operand("--ast", &parsed.positionals)?;
            let source = std::fs::read_to_string(&path)
                .with_context(|| format!("Failed to read file: {}", path.display()))?;
            let label = path.display().to_string();

            let (tokens, errors) = poly_lexer::Lexer::lex(&source);

            if !errors.is_empty() {
                eprintln!("Lexer errors:");
                for error in &errors {
                    eprintln!(
                        "{}",
                        poly_lexer::render_error(&source, error.span, &label, &error.message)
                    );
                    eprintln!();
                }
                process::exit(1);
            }

            let mut parser = poly_parser::Parser::new(&tokens);
            match parser.parse() {
                Ok(program) => {
                    // Streamed with a linear-cost printer rather than
                    // `println!("{:#?}", ...)`: alternate `Debug` indents every
                    // line by node depth, which made both the output size and
                    // the formatting time quadratic on nested expressions.
                    let stdout = io::stdout();
                    let mut handle = stdout.lock();
                    if let Err(error) = poly_parser::write_program(&program, &mut handle) {
                        // A closed pipe (`poly --ast f.poly | head`) is normal.
                        if error.kind() != io::ErrorKind::BrokenPipe {
                            eprintln!("Error writing AST: {error}");
                            process::exit(1);
                        }
                    }
                }
                Err(e) => {
                    let rendered = poly_lexer::render_error(&source, e.span, &label, &e.message);
                    eprintln!("{}", rendered);
                    if let Some(suggestion) = &e.suggestion {
                        eprintln!("  note: {}", suggestion);
                    }
                    process::exit(1);
                }
            }
            Ok(())
        }
        Command::Check => {
            // `--check` runs every compiler phase and the selected native
            // compiler, so success means the target output is buildable.
            if !parsed.target_explicit {
                eprintln!(
                    "Error: --check needs an explicit --target <language> so it verifies the backend you mean; try 'poly --check --target rust file.poly'"
                );
                process::exit(1);
            }
            let path = require_file_operand("--check", &parsed.positionals)?;
            let source = std::fs::read_to_string(&path)
                .with_context(|| format!("Failed to read file: {}", path.display()))?;
            let label = path.display().to_string();

            // The CLI keeps phase boundaries visible in its diagnostics: lexer
            // errors stop meaningful parsing, while parser recovery can expose
            // several independent syntax errors in one invocation.
            let (tokens, lexer_errors) = poly_lexer::Lexer::lex(&source);
            let mut has_errors = false;

            if !lexer_errors.is_empty() {
                eprintln!("Lexer errors:");
                for error in &lexer_errors {
                    eprintln!(
                        "{}",
                        poly_lexer::render_error(&source, error.span, &label, &error.message)
                    );
                    eprintln!();
                }
                has_errors = true;
            }

            // Run parser with error recovery
            if !has_errors || lexer_errors.is_empty() {
                let mut parser = poly_parser::Parser::new(&tokens);
                let (program, parse_errors) = parser.parse_with_recovery();

                if !parse_errors.is_empty() {
                    eprintln!("Parse errors:");
                    for error in &parse_errors {
                        eprintln!(
                            "{}",
                            poly_lexer::render_error(&source, error.span, &label, &error.message)
                        );
                        if let Some(suggestion) = &error.suggestion {
                            eprintln!("  note: {}", suggestion);
                        }
                        eprintln!();
                    }
                    has_errors = true;
                }

                let selected_program = match poly_transpiler::Transpiler::parse_target(
                    &source,
                    target.language_name(),
                ) {
                    Ok(program) => program,
                    Err(error) => {
                        eprintln!("Target parse error: {}", error);
                        has_errors = true;
                        program.clone()
                    }
                };

                // Run semantic type checking before transpilation. In strict
                // mode, foreign calls without an explicit `extern <target> fn`
                // declaration are rejected (audit risk 1 mitigation).
                if !has_errors {
                    let (check_result, warnings) = if strict {
                        poly_transpiler::check_program_strict_foreign_with_warnings(
                            &selected_program,
                        )
                    } else {
                        poly_transpiler::check_program_with_warnings(&selected_program)
                    };
                    for warning in warnings {
                        eprintln!("Warning: {}", warning);
                    }
                    if let Err(type_errors) = check_result {
                        eprintln!("Type errors:");
                        for error in type_errors {
                            eprintln!("  {}", error);
                        }
                        has_errors = true;
                    }
                }

                if target != Target::Rust {
                    warn_dependencies_ignored(&source, &target);
                }

                // Run transpiler to check for transpilation errors
                if !has_errors {
                    let transpiler = poly_transpiler::Transpiler::new();
                    let dependencies = source_dependencies(&source);
                    match transpiler.transpile_target(&source, target.language_name()) {
                        Ok(code) => {
                            let compile_result = match target {
                                Target::Rust => {
                                    verify_rust_compiles_with_dependencies(&code, &dependencies)
                                }
                                Target::C => verify_c_compiles(&code),
                                Target::Asm => verify_asm_compiles(&code),
                                Target::Js => verify_js_compiles(&code),
                                // Goose emits Goose source, validated by the
                                // `goose` compiler's typechecker.
                                Target::Goose => verify_goose_compiles(&code),
                                // Rattle is Rust syntax with a dialect marker,
                                // validated by the `rattle` compiler.
                                Target::Rattle => verify_rattle_compiles(&code),
                                Target::Subleq => verify_subleq_compiles(&code),
                            };
                            match compile_result {
                                Ok(_) => println!(
                                    "OK: {} statements parsed, {} code compiles",
                                    selected_program.statements.len(),
                                    target.language_name()
                                ),
                                Err(e) => {
                                    eprintln!(
                                        "{} compilation error: {}",
                                        target.language_name(),
                                        e
                                    );
                                    has_errors = true;
                                }
                            }
                        }
                        Err(e) => {
                            eprintln!("Transpile error: {}", e);
                            has_errors = true;
                        }
                    }
                }
            }

            if has_errors {
                process::exit(1);
            }

            Ok(())
        }
        Command::Emit => {
            let path = require_file_operand("--emit-<lang>", &parsed.positionals)?;
            let source = std::fs::read_to_string(&path)
                .with_context(|| format!("Failed to read file: {}", path.display()))?;

            let transpiler = poly_transpiler::Transpiler::new();
            let code = transpiler
                .transpile_target(&source, target.language_name())
                .map_err(|e| anyhow::anyhow!(e))?;
            if target == Target::Rust {
                let formatted = format_with_rustfmt(&code).unwrap_or(code);
                println!("{}", formatted);
            } else {
                println!("{}", code);
            }
            Ok(())
        }
        Command::IntermediateRepresentation => {
            let path = require_file_operand("--intermediate-representation", &parsed.positionals)?;
            let source = std::fs::read_to_string(&path)
                .with_context(|| format!("Failed to read file: {}", path.display()))?;

            let transpiler = poly_transpiler::Transpiler::new();
            let rust_code = transpiler
                .transpile_with_intermediate_representation(&source)
                .map_err(|e| anyhow::anyhow!(e))?;
            // The optimizer can rewrite programs in ways the checker never
            // sees, so verify the optimized output actually compiles instead
            // of printing invalid Rust silently.
            if let Err(e) = verify_rust_compiles(&rust_code) {
                eprintln!("Optimized Rust compilation error: {}", e);
                process::exit(1);
            }
            let formatted = format_with_rustfmt(&rust_code).unwrap_or(rust_code);
            println!("{}", formatted);
            Ok(())
        }
        Command::SourceMap => {
            let path = require_file_operand("--source-map", &parsed.positionals)?;
            let source = std::fs::read_to_string(&path)
                .with_context(|| format!("Failed to read file: {}", path.display()))?;

            let mut transpiler = poly_transpiler::Transpiler::with_source_map();
            let (_rust_code, source_map) = transpiler
                .transpile_with_source_map(&source)
                .map_err(|e| anyhow::anyhow!(e))?;
            println!("{}", source_map.summary());
            Ok(())
        }
        Command::Watch => {
            let path = require_file_operand("--watch", &parsed.positionals)?;
            watch_file(&path)?;
            Ok(())
        }
        Command::Project => {
            if parsed.positionals.len() != 2 {
                eprintln!("Error: --project requires an output directory and a .poly file");
                eprintln!("Usage: poly --project <dir> <file.poly>");
                process::exit(1);
            }

            let output_dir = PathBuf::from(&parsed.positionals[0]);
            let source_path = PathBuf::from(&parsed.positionals[1]);
            match target {
                Target::Rust => {
                    generate_cargo_project(&source_path, &output_dir)?;
                    println!(
                        "Generated Cargo project at {} (source: {})",
                        output_dir.display(),
                        source_path.display()
                    );
                }
                Target::C => {
                    generate_c_project(&source_path, &output_dir)?;
                    println!(
                        "Generated C project at {} (source: {})",
                        output_dir.display(),
                        source_path.display()
                    );
                }
                Target::Asm => {
                    generate_asm_project(&source_path, &output_dir)?;
                    println!(
                        "Generated assembly project at {} (source: {})",
                        output_dir.display(),
                        source_path.display()
                    );
                }
                Target::Js => {
                    // A JS "project" is the emitted artifact next to a copy of
                    // the source; there is no build system to generate.
                    generate_js_project(&source_path, &output_dir)?;
                    println!(
                        "Generated JavaScript project at {} (source: {})",
                        output_dir.display(),
                        source_path.display()
                    );
                }
                Target::Goose => {
                    // Like JS, a Goose "project" is the emitted artifact next
                    // to a copy of the source; `goose run main.goose` runs it.
                    generate_goose_project(&source_path, &output_dir)?;
                    println!(
                        "Generated Goose project at {} (source: {})",
                        output_dir.display(),
                        source_path.display()
                    );
                }
                Target::Rattle => {
                    generate_rattle_project(&source_path, &output_dir)?;
                    println!(
                        "Generated Rattle project at {} (source: {})",
                        output_dir.display(),
                        source_path.display()
                    );
                }
                Target::Subleq => {
                    generate_subleq_project(&source_path, &output_dir)?;
                    println!(
                        "Generated SUBLEQ project at {} (source: {})",
                        output_dir.display(),
                        source_path.display()
                    );
                }
            }
            Ok(())
        }
        Command::Diff => {
            let path = require_file_operand("--diff", &parsed.positionals)?;
            let source = std::fs::read_to_string(&path)
                .with_context(|| format!("Failed to read file: {}", path.display()))?;

            let transpiler = poly_transpiler::Transpiler::new();
            let rust_code = transpiler
                .transpile(&source)
                .map_err(|e| anyhow::anyhow!(e))?;

            // Get formatted version
            match format_with_rustfmt(&rust_code) {
                Some(formatted) => {
                    println!("--- Original");
                    println!("+++ Formatted");
                    show_diff(&rust_code, &formatted);
                }
                None => {
                    eprintln!("Warning: rustfmt not available");
                    println!("{}", rust_code);
                }
            }
            Ok(())
        }
        Command::Format => {
            let path = require_file_operand("--format", &parsed.positionals)?;
            let source = std::fs::read_to_string(&path)
                .with_context(|| format!("Failed to read file: {}", path.display()))?;

            let transpiler = poly_transpiler::Transpiler::new();
            let rust_code = transpiler
                .transpile(&source)
                .map_err(|e| anyhow::anyhow!(e))?;

            // Format with rustfmt
            match format_with_rustfmt(&rust_code) {
                Some(formatted) => println!("{}", formatted),
                None => {
                    eprintln!("Warning: rustfmt not available, outputting unformatted code");
                    println!("{}", rust_code);
                }
            }
            Ok(())
        }
        Command::Repl => {
            repl::run()?;
            Ok(())
        }
        Command::DefaultBuild => {
            if parsed.positionals.len() != 1 {
                eprintln!("Usage: poly [options] <file.poly>");
                eprintln!("Run 'poly --help' for the full option list.");
                process::exit(1);
            }
            let file = &parsed.positionals[0];
            if !file.ends_with(".poly") {
                eprintln!("Error: Unknown option '{}'", file);
                eprintln!("Run 'poly --help' for usage information.");
                process::exit(1);
            }
            let path = PathBuf::from(file);
            match target {
                Target::Rust => {
                    let output_dir = default_cargo_output_dir(&path);
                    generate_cargo_project_inner(&path, &output_dir, false)?;
                    build_cargo_project(&output_dir)?;
                    let binary_path = cargo_binary_path(&output_dir, &path);
                    println!(
                        "Generated and built {} -> {}",
                        path.display(),
                        binary_path.display()
                    );
                }
                Target::C => {
                    // Honor `-o` for the emitted C source; the executable is
                    // then derived from the actual source location so a custom
                    // output path keeps source and binary together.
                    let output_path = custom_output
                        .clone()
                        .unwrap_or_else(|| default_c_output_path(&path));
                    let binary_path = c_binary_path(&output_path);
                    let source = std::fs::read_to_string(&path)
                        .with_context(|| format!("Failed to read file: {}", path.display()))?;
                    warn_dependencies_ignored(&source, &target);
                    let code = poly_transpiler::Transpiler::new()
                        .transpile_c_checked(&source)
                        .map_err(|e| anyhow::anyhow!(e))?;
                    std::fs::write(&output_path, &code)
                        .with_context(|| format!("Failed to write {}", output_path.display()))?;
                    compile_c_binary(&output_path, &binary_path)?;
                    println!(
                        "Generated and built {} -> {}",
                        path.display(),
                        binary_path.display()
                    );
                }
                Target::Asm => {
                    let output_path = custom_output
                        .clone()
                        .unwrap_or_else(|| default_asm_output_path(&path));
                    let source = std::fs::read_to_string(&path)
                        .with_context(|| format!("Failed to read file: {}", path.display()))?;
                    warn_dependencies_ignored(&source, &target);
                    let code = poly_transpiler::Transpiler::new()
                        .transpile_asm_checked(&source)
                        .map_err(|e| anyhow::anyhow!(e))?;
                    std::fs::write(&output_path, &code)
                        .with_context(|| format!("Failed to write {}", output_path.display()))?;
                    println!("Generated {} -> {}", path.display(), output_path.display());
                }
                Target::Js => {
                    // The JS artifact needs no compile step: writing the file
                    // and syntax-checking it with `node --check` (best effort,
                    // matching the C target's missing-compiler fallback) is
                    // the whole build. The file is then run with Node, as the
                    // README documents for `--target js`.
                    let output_path = custom_output
                        .clone()
                        .unwrap_or_else(|| path.with_extension("js"));
                    let source = std::fs::read_to_string(&path)
                        .with_context(|| format!("Failed to read file: {}", path.display()))?;
                    warn_dependencies_ignored(&source, &target);
                    let code = poly_transpiler::Transpiler::new()
                        .transpile_js_checked(&source)
                        .map_err(|e| anyhow::anyhow!(e))?;
                    std::fs::write(&output_path, &code)
                        .with_context(|| format!("Failed to write {}", output_path.display()))?;
                    match verify_js_compiles(&code) {
                        Ok(()) => {}
                        Err(error) => eprintln!("Warning: JS syntax check unavailable: {error}"),
                    }
                    println!("Generated {} -> {}", path.display(), output_path.display());
                    // Execute the generated artifact, streaming the program's
                    // output. A missing Node degrades to a warning (mirroring
                    // the other targets' missing-compiler fallbacks); a
                    // failing program propagates its exit status.
                    let node = std::env::var("POLY_NODE").unwrap_or_else(|_| "node".to_string());
                    match std::process::Command::new(&node).arg(&output_path).status() {
                        Ok(status) if status.success() => {}
                        Ok(status) => process::exit(status.code().unwrap_or(1)),
                        Err(error) => eprintln!(
                            "Warning: could not run {node} (set POLY_NODE to override): {error}"
                        ),
                    }
                }
                Target::Goose => {
                    // The Goose backend emits Goose source (`.goose`); the
                    // `goose` compiler typechecks it with `goose check` and
                    // runs it with `goose run` (github.com/aardappel/goose).
                    let output_path = custom_output
                        .clone()
                        .unwrap_or_else(|| path.with_extension("goose"));
                    let source = std::fs::read_to_string(&path)
                        .with_context(|| format!("Failed to read file: {}", path.display()))?;
                    warn_dependencies_ignored(&source, &target);
                    let code = poly_transpiler::Transpiler::new()
                        .transpile_goose_checked(&source)
                        .map_err(|e| anyhow::anyhow!(e))?;
                    std::fs::write(&output_path, &code)
                        .with_context(|| format!("Failed to write {}", output_path.display()))?;
                    match verify_goose_compiles(&code) {
                        Ok(()) => {}
                        Err(error) => {
                            eprintln!("Warning: Goose typecheck unavailable: {error}")
                        }
                    }
                    println!("Generated {} -> {}", path.display(), output_path.display());
                    // Execute the generated artifact with `goose run`,
                    // streaming the program's output. A missing goose
                    // compiler degrades to a warning (mirroring the other
                    // targets' missing-compiler fallbacks); a failing
                    // program propagates its exit status.
                    let goose = std::env::var("POLY_GOOSE").unwrap_or_else(|_| "goose".to_string());
                    match std::process::Command::new(&goose)
                        .arg("run")
                        .arg(&output_path)
                        .status()
                    {
                        Ok(status) if status.success() => {}
                        Ok(status) => process::exit(status.code().unwrap_or(1)),
                        Err(error) => eprintln!(
                            "Warning: could not run {goose} (set POLY_GOOSE to override): {error}"
                        ),
                    }
                }
                Target::Rattle => {
                    // Rattle is a Rust dialect; the `.rt` artifact is checked
                    // with `rattle check` and run with `rattle run`.
                    let output_path = custom_output
                        .clone()
                        .unwrap_or_else(|| path.with_extension("rt"));
                    let source = std::fs::read_to_string(&path)
                        .with_context(|| format!("Failed to read file: {}", path.display()))?;
                    warn_dependencies_ignored(&source, &target);
                    let code = poly_transpiler::Transpiler::new()
                        .transpile_rattle_checked(&source)
                        .map_err(|e| anyhow::anyhow!(e))?;
                    std::fs::write(&output_path, &code)
                        .with_context(|| format!("Failed to write {}", output_path.display()))?;
                    match verify_rattle_compiles(&code) {
                        Ok(()) => {}
                        Err(error) => {
                            eprintln!("Warning: Rattle typecheck unavailable: {error}")
                        }
                    }
                    println!("Generated {} -> {}", path.display(), output_path.display());
                    // A missing rattle compiler degrades to a warning; a
                    // failing program propagates its exit status.
                    let rattle =
                        std::env::var("POLY_RATTLE").unwrap_or_else(|_| "rattle".to_string());
                    match std::process::Command::new(&rattle)
                        .arg("run")
                        .arg(&output_path)
                        .status()
                    {
                        Ok(status) if status.success() => {}
                        Ok(status) => process::exit(status.code().unwrap_or(1)),
                        Err(error) => eprintln!(
                            "Warning: could not run {rattle} (set POLY_RATTLE to override): {error}"
                        ),
                    }
                }
                Target::Subleq => {
                    let output_path = custom_output
                        .clone()
                        .unwrap_or_else(|| default_subleq_output_path(&path));
                    let source = std::fs::read_to_string(&path)
                        .with_context(|| format!("Failed to read file: {}", path.display()))?;
                    warn_dependencies_ignored(&source, &target);
                    let started = std::time::Instant::now();
                    let code = poly_transpiler::Transpiler::new()
                        .transpile_subleq_checked(&source)
                        .map_err(|e| anyhow::anyhow!(e))?;
                    let transpile_ms = started.elapsed().as_secs_f64() * 1000.0;
                    std::fs::write(&output_path, &code)
                        .with_context(|| format!("Failed to write {}", output_path.display()))?;
                    let started = std::time::Instant::now();
                    let image = assemble_subleq(&code)?;
                    let assemble_ms = started.elapsed().as_secs_f64() * 1000.0;
                    println!(
                        "Generated {} -> {} ({} words)",
                        path.display(),
                        output_path.display(),
                        image.len()
                    );
                    let started = std::time::Instant::now();
                    let steps = run_subleq_image(&image)?;
                    let interpret_ms = started.elapsed().as_secs_f64() * 1000.0;
                    if print_timing {
                        eprintln!(
                            "timing: transpile_ms={transpile_ms:.1} assemble_ms={assemble_ms:.1} interpret_ms={interpret_ms:.1}"
                        );
                    }
                    if print_steps {
                        eprintln!("steps: {steps}");
                    }
                }
            }
            Ok(())
        }
    }
}

/// Generate a standalone C project from a Poly source file.
fn generate_c_project(source_path: &Path, output_dir: &Path) -> Result<()> {
    if source_path
        .extension()
        .and_then(|extension| extension.to_str())
        != Some("poly")
    {
        bail!(
            "Source file must have a .poly extension: {}",
            source_path.display()
        );
    }
    let source = std::fs::read_to_string(source_path)
        .with_context(|| format!("Failed to read source file: {}", source_path.display()))?;
    let code = poly_transpiler::Transpiler::new()
        .transpile_c_checked(&source)
        .map_err(|error| anyhow::anyhow!(error))?;
    warn_dependencies_ignored(&source, &Target::C);
    if output_dir.exists() && output_dir.read_dir()?.next().is_some() {
        bail!(
            "Refusing to overwrite existing files in {}",
            output_dir.display()
        );
    }
    std::fs::create_dir_all(output_dir).with_context(|| {
        format!(
            "Failed to create project directory: {}",
            output_dir.display()
        )
    })?;
    let source_path_out = output_dir.join("main.c");
    let binary_path = output_dir.join(format!("main{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(&source_path_out, &code)
        .with_context(|| format!("Failed to write {}", source_path_out.display()))?;
    compile_c_binary(&source_path_out, &binary_path)?;
    Ok(())
}

/// Generate a standalone Cargo project from a Poly source file.
fn generate_cargo_project(source_path: &Path, output_dir: &Path) -> Result<()> {
    generate_cargo_project_inner(source_path, output_dir, true)
}

/// Generate a Cargo project, optionally replacing files generated by Poly before.
fn generate_cargo_project_inner(
    source_path: &Path,
    output_dir: &Path,
    refuse_overwrite: bool,
) -> Result<()> {
    // Validate the source suffix before reading or creating anything so a typo
    // cannot accidentally turn an arbitrary file into a generated project.
    if source_path
        .extension()
        .and_then(|extension| extension.to_str())
        != Some("poly")
    {
        bail!(
            "Source file must have a .poly extension: {}",
            source_path.display()
        );
    }

    let source = std::fs::read_to_string(source_path)
        .with_context(|| format!("Failed to read file: {}", source_path.display()))?;

    let transpiler = poly_transpiler::Transpiler::new();
    let rust_code = transpiler
        .transpile_checked(&source)
        .map_err(|e| anyhow::anyhow!(e))?;
    let rust_code = format_with_rustfmt(&rust_code).unwrap_or(rust_code);

    let src_dir = output_dir.join("src");
    let manifest_path = output_dir.join("Cargo.toml");
    let main_rs_path = src_dir.join("main.rs");
    let generated_marker = output_dir.join(".poly-generated");
    // Explicit `--project` is conservative, while the default command may
    // refresh only directories that it previously marked as Poly-generated.
    if refuse_overwrite && (manifest_path.exists() || main_rs_path.exists()) {
        bail!(
            "Refusing to overwrite existing generated files in {}",
            output_dir.display()
        );
    }
    let source_identity = source_path
        .canonicalize()
        .unwrap_or_else(|_| source_path.to_path_buf());
    // Record the source location relative to the generated project when
    // possible so committed output is byte-identical across checkouts and
    // machines (an absolute path would embed the generating machine's
    // layout). Fall back to the absolute path for cross-filesystem or
    // non-canonical geometries where no stable relative path exists.
    std::fs::create_dir_all(output_dir).with_context(|| {
        format!(
            "Failed to create output directory: {}",
            output_dir.display()
        )
    })?;
    let recorded_source =
        relative_path(output_dir, &source_identity).unwrap_or_else(|| source_identity.clone());
    let marker_contents = format!("source={}\n", recorded_source.display());
    if !refuse_overwrite && (manifest_path.exists() || main_rs_path.exists()) {
        if !generated_marker.is_file() {
            bail!(
                "Refusing to overwrite a non-Poly Cargo project in {}",
                output_dir.display()
            );
        }
        let existing_marker = std::fs::read_to_string(&generated_marker).with_context(|| {
            format!(
                "Failed to read generated-project marker: {}",
                generated_marker.display()
            )
        })?;
        if existing_marker != marker_contents {
            // Compare by resolved location, not raw text, so refreshes from a
            // different working directory still recognize their own project
            // (and markers written by older versions with absolute paths).
            let existing_matches = resolve_marker_source(output_dir, &existing_marker)
                .map(|resolved| resolved == source_identity)
                .unwrap_or(false);
            if !existing_matches {
                bail!(
                    "Generated output directory {} belongs to a different source file",
                    output_dir.display()
                );
            }
        }
    }

    std::fs::create_dir_all(&src_dir)
        .with_context(|| format!("Failed to create project directory: {}", src_dir.display()))?;

    let package_name = cargo_package_name(output_dir, source_path);
    // `dep` declarations in the source are the source of truth for external
    // crates; the generated manifest carries them so the project builds.
    let declared_dependencies = source_dependencies(&source);
    let manifest = cargo_manifest(
        &package_name,
        rust_code.contains("#[tokio::main]") || rust_code.contains("tokio::"),
        rust_code.contains("rusqlite::"),
        &declared_dependencies,
    );

    std::fs::write(&manifest_path, manifest)
        .with_context(|| format!("Failed to write {}", manifest_path.display()))?;
    std::fs::write(&main_rs_path, rust_code)
        .with_context(|| format!("Failed to write {}", main_rs_path.display()))?;
    std::fs::write(&generated_marker, marker_contents)
        .with_context(|| format!("Failed to write {}", generated_marker.display()))?;

    Ok(())
}

/// Return the Cargo project directory used by the default compiler command.
/// Compute `path` relative to `base` using std APIs only.
///
/// Returns `None` when the paths cannot be stripped into a clean relative
/// form (different prefixes, e.g. Windows drives, or `path == base`); the
/// caller falls back to the absolute path in that case.
fn relative_path(base: &Path, path: &Path) -> Option<PathBuf> {
    let base = base.canonicalize().ok()?;
    let path = path.canonicalize().ok()?;
    let base_components: Vec<_> = base.components().collect();
    let path_components: Vec<_> = path.components().collect();
    let shared = base_components
        .iter()
        .zip(path_components.iter())
        .take_while(|(base_component, path_component)| base_component == path_component)
        .count();
    let mut relative = PathBuf::new();
    for _ in shared..base_components.len() {
        relative.push("..");
    }
    for component in &path_components[shared..] {
        relative.push(component);
    }
    if relative.as_os_str().is_empty() {
        None
    } else {
        Some(relative)
    }
}

/// Resolve the `source=...` record of a generated-project marker back to an
/// absolute path, interpreting relative records against `output_dir`.
fn resolve_marker_source(output_dir: &Path, marker_contents: &str) -> Option<PathBuf> {
    let recorded = marker_contents.strip_prefix("source=")?;
    let recorded_path = PathBuf::from(recorded.trim());
    if recorded_path.is_absolute() {
        return recorded_path.canonicalize().ok();
    }
    let mut absolute = output_dir.canonicalize().ok()?;
    for component in recorded_path.components() {
        match component {
            std::path::Component::ParentDir => {
                absolute.pop();
            }
            std::path::Component::Normal(component) => absolute.push(component),
            std::path::Component::CurDir => {}
            _ => return None,
        }
    }
    absolute.canonicalize().ok()
}

fn default_cargo_output_dir(source_path: &Path) -> PathBuf {
    let stem = source_path
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("poly-program");
    PathBuf::from("rust_output").join(sanitize_output_directory_name(stem))
}

/// Make a source stem safe and readable as a generated directory name.
fn sanitize_output_directory_name(stem: &str) -> String {
    let name: String = stem
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '_' || character == '-' {
                character
            } else {
                '-'
            }
        })
        .collect();

    if name.is_empty() {
        "poly-program".to_string()
    } else {
        name
    }
}

/// Build a generated Cargo project with its own dependency and target directory.
fn build_cargo_project(output_dir: &Path) -> Result<()> {
    use std::process::Command;

    // Build in the generated project itself so Cargo owns dependency and target
    // isolation; the user's workspace is never used as the build directory.

    let output = Command::new("cargo")
        .arg("build")
        .current_dir(output_dir)
        .output()
        .with_context(|| {
            format!(
                "Failed to run cargo in {}. Is Cargo installed?",
                output_dir.display()
            )
        })?;

    if output.status.success() {
        return Ok(());
    }

    let message = if output.stderr.is_empty() {
        String::from_utf8_lossy(&output.stdout).to_string()
    } else {
        String::from_utf8_lossy(&output.stderr).to_string()
    };
    bail!(
        "Cargo build failed in {}:\n{}",
        output_dir.display(),
        message
    )
}

/// Return the debug binary path produced by Cargo for a generated project.
fn cargo_binary_path(output_dir: &Path, source_path: &Path) -> PathBuf {
    let package_name = cargo_package_name(output_dir, source_path);
    output_dir.join("target").join("debug").join(format!(
        "{}{}",
        package_name,
        std::env::consts::EXE_SUFFIX
    ))
}

/// Derive a safe Cargo package name from the output directory.
fn cargo_package_name(output_dir: &Path, source_path: &Path) -> String {
    let candidate = output_dir
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty() && *name != "." && *name != "..")
        .or_else(|| source_path.file_stem().and_then(|name| name.to_str()))
        .unwrap_or("poly-project");

    let mut name: String = candidate
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '_' || character == '-' {
                character
            } else {
                '-'
            }
        })
        .collect();

    if name.is_empty()
        || !name
            .chars()
            .any(|character| character.is_ascii_alphanumeric())
    {
        name = "poly-project".to_string();
    }
    if name.starts_with(|character: char| character.is_ascii_digit()) {
        name.insert_str(0, "poly-");
    }

    name
}

/// Build the manifest for a generated Cargo project.
fn cargo_manifest(
    package_name: &str,
    needs_tokio: bool,
    needs_rusqlite: bool,
    declared_dependencies: &[(String, String)],
) -> String {
    let mut dependencies = String::new();
    if needs_tokio {
        // "time" enables `tokio::time::sleep` (used by `delay`); "net" and
        // "io-util" back the `http_get`/`tcp_connect`/`spawn` builtins.
        dependencies.push_str(
            "tokio = { version = \"1\", features = [\"macros\", \"rt-multi-thread\", \"time\", \"net\", \"io-util\"] }\n",
        );
    }
    if needs_rusqlite {
        // "bundled" compiles SQLite from source so no system library is needed.
        dependencies.push_str("rusqlite = { version = \"0.31\", features = [\"bundled\"] }\n");
    }
    // Defence in depth for the manifest sink: the parser already rejects any
    // `dep` name/version that could break out of the generated TOML string
    // (see `poly_parser::is_valid_dependency_version`), but this function must
    // never be the only thing standing between a `.poly` file and an injected
    // `[build-dependencies]` table, whose build scripts run on `cargo check`.
    // Skip rather than emit a manifest Cargo would misparse.
    for (name, version) in declared_dependencies {
        if !poly_parser::is_valid_dependency_name(name)
            || !poly_parser::is_valid_dependency_version(version)
        {
            continue;
        }
        dependencies.push_str(&format!("{name} = \"{version}\"\n"));
    }

    format!(
        concat!(
            "[package]\nname = \"{}\"\nversion = \"{}\"\nedition = \"2021\"\n\n# Generated projects are built and run in the dev profile by the `poly` CLI,",
            "\n# so optimize that profile directly. Poly arithmetic wraps by definition,\n# so overflow checks are",
            " not needed.\n[profile.dev]\nopt-level = 3\noverflow-checks = false\n\n[profile.release]\n",
            "opt-level = 3\n\n[dependencies]\n{}\n[workspace]\n",
        ),
        package_name,
        env!("CARGO_PKG_VERSION"),
        dependencies
    )
}

/// Warn when a non-Rust target carries `dep` declarations. Only the Rust
/// target has a dependency mechanism (Cargo), so the C, asm, and JS backends
/// drop `dep` statements; surface that instead of silently ignoring them.
fn warn_dependencies_ignored(source: &str, target: &Target) {
    let dependencies = source_dependencies(source);
    if !dependencies.is_empty() {
        eprintln!(
            concat!(
                "Warning: ignoring {} `dep` declaration(s): the {} target has no dependency support; `dep` on",
                "ly applies to the Rust target",
            ),
            dependencies.len(),
            target.language_name()
        );
    }
}

/// Extract `dep name = "version"` declarations from Poly source.
fn source_dependencies(source: &str) -> Vec<(String, String)> {
    let (tokens, lexer_errors) = poly_lexer::Lexer::lex(source);
    if !lexer_errors.is_empty() {
        return Vec::new();
    }
    let mut parser = poly_parser::Parser::new(&tokens);
    match parser.parse() {
        Ok(program) => program
            .statements
            .iter()
            .filter_map(|statement| match &statement.node {
                poly_parser::Statement::DependencyDeclaration(declaration) => {
                    Some((declaration.name.clone(), declaration.version.clone()))
                }
                _ => None,
            })
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// How long to wait for `rustfmt` before giving up and using the unformatted code.
///
/// rustfmt is an external process, and it is not fast on every input: on a
/// deeply nested expression it backtracks badly and stops finishing in any
/// practical time (rust-lang/rustfmt#5128 -- "prohibitively slow for
/// sufficiently nested" constructs, reproducible here at paren depth 88 in a
/// `let` binding). Generated code is fully parenthesised, so a long operator
/// chain reaches that shape on its own, with no unusual source involved.
///
/// Because formatting is explicitly best-effort -- every caller keeps the
/// unformatted output when rustfmt is missing, errors, or times out -- a stuck
/// child must not be able to hang the compiler. Well-formed output formats in
/// well under a second, so this is generous; exceeding it means falling back,
/// not waiting indefinitely.
const RUSTFMT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Format Rust code with rustfmt.
///
/// Returns `None` when rustfmt is unavailable, fails, or exceeds
/// [`RUSTFMT_TIMEOUT`]; callers keep the unformatted code in every one of those
/// cases.
fn format_with_rustfmt(code: &str) -> Option<String> {
    format_with_rustfmt_timeout(code, RUSTFMT_TIMEOUT)
}

/// [`format_with_rustfmt`] with an explicit deadline, so the timeout path is
/// testable without waiting on a genuinely pathological input.
fn format_with_rustfmt_timeout(code: &str, timeout: std::time::Duration) -> Option<String> {
    use std::io::Read;
    use std::process::Command;
    use std::sync::mpsc;
    use std::time::Instant;

    let mut child = Command::new("rustfmt")
        .arg("--edition")
        .arg("2021")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .ok()?;

    // Closing stdin is what tells rustfmt the input is complete; without this
    // it waits for EOF that never arrives. `take` hands us the handle and the
    // drop below closes the pipe.
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        if stdin.write_all(code.as_bytes()).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
    }

    // Drain both pipes on their own threads. Reading them inline would risk
    // deadlocking once rustfmt's output outgrows the pipe buffer.
    let stdout = child.stdout.take();
    let (sender, receiver) = mpsc::channel();
    let stdout_sender = sender.clone();
    let reader = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        if let Some(mut stdout) = stdout {
            let _ = stdout.read_to_end(&mut buffer);
        }
        let _ = stdout_sender.send(buffer);
    });
    let stderr = child.stderr.take();
    let stderr_reader = std::thread::spawn(move || {
        let mut sink = Vec::new();
        if let Some(mut stderr) = stderr {
            let _ = stderr.read_to_end(&mut sink);
        }
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            // Still running: keep waiting until the deadline.
            Ok(None) => {}
            Err(_) => break None,
        }
        if Instant::now() >= deadline {
            break None;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };

    let Some(status) = status else {
        // Out of time or un-waitable: stop the child so it cannot linger, then
        // fall back to the unformatted code.
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };

    // Wait for the drain thread to finish *before* taking its buffer. The
    // previous sentinel-message design (`sender.send(Vec::new())` + `recv`)
    // raced with the reader: whenever the sentinel arrived first, `recv`
    // returned an empty buffer and a successful format produced an empty
    // string, silently dropping the formatted program (`poly --format`,
    // `--emit-rust` and `--diff` all print that result). Joining first means
    // the reader has already sent its buffer, so `try_recv` can only observe
    // that buffer -- or a genuine reader failure, which correctly degrades to
    // the unformatted code.
    let _ = reader.join();
    let _ = stderr_reader.join();
    let buffer = receiver.try_recv().ok();

    if status.success() {
        String::from_utf8(buffer?).ok()
    } else {
        None // Fall back to unformatted code
    }
}

/// Return the executable path produced for a Poly source file.
#[allow(dead_code)]
fn executable_path(source_path: &Path) -> PathBuf {
    let mut output_path = source_path.to_path_buf();
    output_path.set_extension(std::env::consts::EXE_EXTENSION);
    output_path
}

/// Create a private, unpredictable temporary directory under the system temp
/// dir, for scratch files handed to an external toolchain (`rustc`, `cargo`,
/// `cc`, `as`, `node`).
///
/// The name is derived from `RandomState`, whose seed the OS supplies per
/// process, so another user on the same machine cannot predict it and
/// pre-create it. `create_dir` -- not `create_dir_all` -- fails when the path
/// already exists, and on Unix the directory is created `0700`, so nothing else
/// on the box can read it or swap a file between the write and the toolchain
/// run. (Previously these paths were `<pid>-<nanos>` files written straight
/// into the shared temp dir, which a local attacker could pre-create or
/// symlink.) Callers own cleanup with `remove_dir_all`.
fn create_private_temp_dir(prefix: &str) -> Result<PathBuf> {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};

    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u32(process::id());
    let seed = hasher.finish();
    let base = std::env::temp_dir();

    let mut collision: Option<std::io::Error> = None;
    for attempt in 0..16u64 {
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(base.join(format!("{prefix}_{seed:016x}_{attempt}"))) {
            Ok(()) => return Ok(base.join(format!("{prefix}_{seed:016x}_{attempt}"))),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                collision = Some(error);
            }
            Err(error) => {
                return Err(error).context("Failed to create temporary scratch directory")
            }
        }
    }
    Err(anyhow::anyhow!(
        "Failed to create a private temporary directory for {prefix}: {}",
        collision.map(|error| error.to_string()).unwrap_or_default()
    ))
}

/// Compile generated Rust into an executable with rustc.
#[allow(dead_code)]
fn compile_rust_binary(code: &str, output_path: &Path) -> Result<()> {
    use std::process::Command;

    let scratch_dir = create_private_temp_dir("poly_rustc")?;
    let temp_source = scratch_dir.join("poly.rs");
    let output_name = output_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("poly-output");
    let temp_output = scratch_dir.join(format!("{output_name}.tmp-{}", process::id()));

    std::fs::write(&temp_source, code).context("Failed to write temporary Rust source")?;

    let rustc_result = Command::new("rustc")
        .arg("--edition")
        .arg("2021")
        .arg("--crate-name")
        .arg("poly_program")
        .arg(&temp_source)
        .arg("-o")
        .arg(&temp_output)
        .output();

    let output = match rustc_result {
        Ok(output) => output,
        Err(error) => {
            let _ = std::fs::remove_dir_all(&scratch_dir);
            return Err(anyhow::anyhow!(
                "Failed to run rustc. Is Rust installed? ({})",
                error
            ));
        }
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let message = if stderr.trim().is_empty() {
            String::from_utf8_lossy(&output.stdout).to_string()
        } else {
            stderr.to_string()
        };
        let _ = std::fs::remove_dir_all(&scratch_dir);
        return Err(anyhow::anyhow!(message));
    }

    // Install before cleaning up: the compiled binary lives in the scratch
    // directory until `install_compiled_binary` moves it into place.
    let installed = install_compiled_binary(&temp_output, output_path);
    let _ = std::fs::remove_dir_all(&scratch_dir);
    installed?;
    Ok(())
}

/// Move a successfully compiled temporary binary into its final location.
#[allow(dead_code)]
fn install_compiled_binary(temp_output: &Path, output_path: &Path) -> Result<()> {
    if std::env::consts::FAMILY != "windows" || !output_path.exists() {
        return std::fs::rename(temp_output, output_path).with_context(|| {
            format!(
                "Failed to install compiled executable at {}",
                output_path.display()
            )
        });
    }

    // Windows cannot rename over an existing executable. Keep a backup until
    // the new binary has been installed so an installation error is recoverable.
    let unique_id = format!(
        "{}-{}",
        process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    let output_name = output_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("poly-output");
    let backup_path = output_path.with_file_name(format!(".{}.backup-{}", output_name, unique_id));

    std::fs::rename(output_path, &backup_path).with_context(|| {
        format!(
            "Failed to move existing executable {}",
            output_path.display()
        )
    })?;

    match std::fs::rename(temp_output, output_path) {
        Ok(()) => {
            let _ = std::fs::remove_file(backup_path);
            Ok(())
        }
        Err(error) => {
            let _ = std::fs::rename(&backup_path, output_path);
            Err(anyhow::anyhow!(
                "Failed to install compiled executable at {}: {}",
                output_path.display(),
                error
            ))
        }
    }
}

fn default_c_output_path(source_path: &Path) -> PathBuf {
    let mut output = source_path.to_path_buf();
    output.set_extension(Target::C.extension());
    output
}

fn default_asm_output_path(source_path: &Path) -> PathBuf {
    let mut output = source_path.to_path_buf();
    output.set_extension(Target::Asm.extension());
    output
}

fn default_subleq_output_path(source_path: &Path) -> PathBuf {
    let mut output = source_path.to_path_buf();
    output.set_extension(Target::Subleq.extension());
    output
}

/// Assemble generated SUBLEQ text, joining every diagnostic into one message.
fn assemble_subleq(code: &str) -> Result<poly_subleq_codegen::Image> {
    poly_subleq_codegen::assemble(code).map_err(|errors| {
        anyhow::anyhow!(errors
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n"))
    })
}

fn verify_subleq_compiles(code: &str) -> Result<()> {
    assemble_subleq(code).map(|_| ())
}

/// Write-through stdout: SUBLEQ programs can prompt before reading input, and
/// Rust's line-buffered stdout would otherwise hold a prompt without a newline.
struct FlushWriter<W: io::Write>(W);

impl<W: io::Write> io::Write for FlushWriter<W> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let written = self.0.write(buffer)?;
        self.0.flush()?;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// Run an assembled image against the process's stdin/stdout and return the
/// number of instructions it executed.
fn run_subleq_image(image: &poly_subleq_codegen::Image) -> Result<u64> {
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut output = FlushWriter(io::stdout());
    // A SUBLEQ program is unbounded, so cap the run to surface a runaway loop
    // instead of hanging the terminal forever.
    let outcome = poly_subleq_codegen::execute(image, &mut input, &mut output, 100_000_000)
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    output.flush().context("Failed to flush stdout")?;
    if !outcome.halted() {
        bail!(
            "SUBLEQ program did not halt after {} steps",
            outcome.steps()
        );
    }
    Ok(outcome.steps())
}

/// Generate a standalone assembly project from a Poly source file.
fn generate_asm_project(source_path: &Path, output_dir: &Path) -> Result<()> {
    if source_path
        .extension()
        .and_then(|extension| extension.to_str())
        != Some("poly")
    {
        bail!(
            "Source file must have a .poly extension: {}",
            source_path.display()
        );
    }
    let source = std::fs::read_to_string(source_path)
        .with_context(|| format!("Failed to read source file: {}", source_path.display()))?;
    let code = poly_transpiler::Transpiler::new()
        .transpile_asm_checked(&source)
        .map_err(|error| anyhow::anyhow!(error))?;
    warn_dependencies_ignored(&source, &Target::Asm);
    if output_dir.exists() && output_dir.read_dir()?.next().is_some() {
        bail!(
            "Refusing to overwrite existing files in {}",
            output_dir.display()
        );
    }
    std::fs::create_dir_all(output_dir).with_context(|| {
        format!(
            "Failed to create project directory: {}",
            output_dir.display()
        )
    })?;
    let source_path_out = output_dir.join("main.S");
    std::fs::write(&source_path_out, &code)
        .with_context(|| format!("Failed to write {}", source_path_out.display()))?;
    let as_flags = as_arch_flags();
    let makefile = format!(
        "# Auto-generated Makefile for Poly asm project\n\
# Source: {}\n\
\n\
.PHONY: all clean run\n\
\n\
all: main\n\
\n\
main: main.o\n\
\tld -o $@ $<\n\
\n\
main.o: main.S\n\
\tas {} -o $@ $<\n\
\n\
run: main\n\
\t./main\n\
\n\
clean:\n\
\trm -f main main.o\n",
        as_flags,
        source_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
    );
    std::fs::write(output_dir.join("Makefile"), &makefile)
        .with_context(|| format!("Failed to write Makefile in {}", output_dir.display()))?;
    let readme = format!(
        "# Poly asm project\n\
\n\
Generated from `{}`.\n\
\n\
## Build\n\
\n\
```\n\
make\n\
```\n\
\n\
## Run\n\
\n\
```\n\
make run\n\
```\n",
        source_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
    );
    std::fs::write(output_dir.join("README.md"), &readme)
        .with_context(|| format!("Failed to write README.md in {}", output_dir.display()))?;
    Ok(())
}

/// Generate a standalone JavaScript project from a Poly source file: the
/// emitted artifact, the original Poly source, and a README. There is no
/// build system to generate; `node main.js` runs the project.
fn generate_js_project(source_path: &Path, output_dir: &Path) -> Result<()> {
    if source_path
        .extension()
        .and_then(|extension| extension.to_str())
        != Some("poly")
    {
        bail!(
            "Source file must have a .poly extension: {}",
            source_path.display()
        );
    }
    let source = std::fs::read_to_string(source_path)
        .with_context(|| format!("Failed to read source file: {}", source_path.display()))?;
    let code = poly_transpiler::Transpiler::new()
        .transpile_js_checked(&source)
        .map_err(|error| anyhow::anyhow!(error))?;
    warn_dependencies_ignored(&source, &Target::Js);
    if output_dir.exists() && output_dir.read_dir()?.next().is_some() {
        bail!(
            "Refusing to overwrite existing files in {}",
            output_dir.display()
        );
    }
    std::fs::create_dir_all(output_dir).with_context(|| {
        format!(
            "Failed to create project directory: {}",
            output_dir.display()
        )
    })?;
    std::fs::write(output_dir.join("main.js"), &code)
        .with_context(|| format!("Failed to write main.js in {}", output_dir.display()))?;
    std::fs::copy(source_path, output_dir.join("main.poly"))
        .with_context(|| format!("Failed to copy source into {}", output_dir.display()))?;
    let readme = format!(
        "# Poly JS project\n\
\n\
Generated from `{}`.\n\
\n\
## Run\n\
\n\
```\n\
node main.js\n\
```\n",
        source_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
    );
    std::fs::write(output_dir.join("README.md"), &readme)
        .with_context(|| format!("Failed to write README.md in {}", output_dir.display()))?;
    Ok(())
}

/// Generate a standalone Goose project from a Poly source file: the emitted
/// Goose source artifact, the original Poly source, and a README. There is no
/// build system to generate; `goose run main.goose` runs the project
/// (github.com/aardappel/goose), mirroring the JS project layout.
fn generate_goose_project(source_path: &Path, output_dir: &Path) -> Result<()> {
    if source_path
        .extension()
        .and_then(|extension| extension.to_str())
        != Some("poly")
    {
        bail!(
            "Source file must have a .poly extension: {}",
            source_path.display()
        );
    }
    let source = std::fs::read_to_string(source_path)
        .with_context(|| format!("Failed to read source file: {}", source_path.display()))?;
    let code = poly_transpiler::Transpiler::new()
        .transpile_goose_checked(&source)
        .map_err(|error| anyhow::anyhow!(error))?;
    warn_dependencies_ignored(&source, &Target::Goose);
    if output_dir.exists() && output_dir.read_dir()?.next().is_some() {
        bail!(
            "Refusing to overwrite existing files in {}",
            output_dir.display()
        );
    }
    std::fs::create_dir_all(output_dir).with_context(|| {
        format!(
            "Failed to create project directory: {}",
            output_dir.display()
        )
    })?;
    std::fs::write(output_dir.join("main.goose"), &code)
        .with_context(|| format!("Failed to write main.goose in {}", output_dir.display()))?;
    std::fs::copy(source_path, output_dir.join("main.poly"))
        .with_context(|| format!("Failed to copy source into {}", output_dir.display()))?;
    let readme = format!(
        "# Poly Goose project\n\
\n\
Generated from `{}`.\n\
\n\
## Run\n\
\n\
```\n\
goose run main.goose\n\
```\n",
        source_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
    );
    std::fs::write(output_dir.join("README.md"), &readme)
        .with_context(|| format!("Failed to write README.md in {}", output_dir.display()))?;
    Ok(())
}

/// Generate a standalone Rattle project from a Poly source file: the emitted
/// Rattle source artifact, the original Poly source, and a README. There is no
/// build system to generate; `rattle run main.rt` runs the project.
fn generate_rattle_project(source_path: &Path, output_dir: &Path) -> Result<()> {
    if source_path
        .extension()
        .and_then(|extension| extension.to_str())
        != Some("poly")
    {
        bail!(
            "Source file must have a .poly extension: {}",
            source_path.display()
        );
    }
    let source = std::fs::read_to_string(source_path)
        .with_context(|| format!("Failed to read source file: {}", source_path.display()))?;
    let code = poly_transpiler::Transpiler::new()
        .transpile_rattle_checked(&source)
        .map_err(|error| anyhow::anyhow!(error))?;
    warn_dependencies_ignored(&source, &Target::Rattle);
    if output_dir.exists() && output_dir.read_dir()?.next().is_some() {
        bail!(
            "Refusing to overwrite existing files in {}",
            output_dir.display()
        );
    }
    std::fs::create_dir_all(output_dir).with_context(|| {
        format!(
            "Failed to create project directory: {}",
            output_dir.display()
        )
    })?;
    std::fs::write(output_dir.join("main.rt"), &code)
        .with_context(|| format!("Failed to write main.rt in {}", output_dir.display()))?;
    std::fs::copy(source_path, output_dir.join("main.poly"))
        .with_context(|| format!("Failed to copy source into {}", output_dir.display()))?;
    let readme = format!(
        "# Poly Rattle project\n\
\n\
Generated from `{}`.\n\
\n\
## Run\n\
\n\
```\n\
\nrattle run main.rt\n\
```\n",
        source_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
    );
    std::fs::write(output_dir.join("README.md"), &readme)
        .with_context(|| format!("Failed to write README.md in {}", output_dir.display()))?;
    Ok(())
}

/// Generate a standalone SUBLEQ project from a Poly source file: the emitted
/// assembly, the original Poly source, and a README. There is no external
/// toolchain to invoke; `poly main.poly` reassembles and runs it in the
/// embedded VM.
fn generate_subleq_project(source_path: &Path, output_dir: &Path) -> Result<()> {
    if source_path
        .extension()
        .and_then(|extension| extension.to_str())
        != Some("poly")
    {
        bail!(
            "Source file must have a .poly extension: {}",
            source_path.display()
        );
    }
    let source = std::fs::read_to_string(source_path)
        .with_context(|| format!("Failed to read source file: {}", source_path.display()))?;
    let code = poly_transpiler::Transpiler::new()
        .transpile_subleq_checked(&source)
        .map_err(|error| anyhow::anyhow!(error))?;
    warn_dependencies_ignored(&source, &Target::Subleq);
    if output_dir.exists() && output_dir.read_dir()?.next().is_some() {
        bail!(
            "Refusing to overwrite existing files in {}",
            output_dir.display()
        );
    }
    std::fs::create_dir_all(output_dir).with_context(|| {
        format!(
            "Failed to create project directory: {}",
            output_dir.display()
        )
    })?;
    std::fs::write(output_dir.join("main.subleq"), &code)
        .with_context(|| format!("Failed to write main.subleq in {}", output_dir.display()))?;
    std::fs::copy(source_path, output_dir.join("main.poly"))
        .with_context(|| format!("Failed to copy source into {}", output_dir.display()))?;
    let readme = format!(
        "# Poly SUBLEQ project\n\n\
Generated from `{}`.\n\n\
`main.subleq` is SUBLEQ assembly: each instruction subtracts one cell from\n\
another and branches when the result is zero or negative.\n\n\
## Run\n\n\
```\n\
poly main.poly\n\
```\n\n\
This reassembles `main.poly` and runs it in the embedded SUBLEQ VM.\n\n\
## Print the assembly\n\n\
```\n\
poly --emit-subleq main.poly\n\
```\n",
        source_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
    );
    std::fs::write(output_dir.join("README.md"), &readme)
        .with_context(|| format!("Failed to write README.md in {}", output_dir.display()))?;
    Ok(())
}

/// Architecture flag for `as`. Linux `as` is GNU binutils and wants `--64`;
/// macOS `as` is Apple clang's assembler, which rejects `--64` and instead
/// takes `-arch x86_64`.
fn as_arch_flags() -> &'static str {
    if cfg!(target_os = "macos") {
        "-arch x86_64"
    } else {
        "--64"
    }
}

/// The emitter writes GNU-style section directives, which Apple's assembler
/// rejects. macOS only syntax-checks a Mach-O spelling of the same headers;
/// the instruction stream and the emitted output are unchanged.
fn mach_o_check_source(code: &str) -> String {
    let mut translated = String::with_capacity(code.len() + 32);
    for line in code.lines() {
        match line.trim() {
            ".section .text" => translated.push_str(".section __TEXT,__text"),
            ".section .data" | ".section .bss" => translated.push_str(".section __DATA,__data"),
            _ => translated.push_str(line),
        }
        translated.push('\n');
    }
    translated
}

/// Verify generated x86-64 assembly syntax using `as`.
fn verify_asm_compiles(code: &str) -> Result<()> {
    use std::process::Command;
    let temp_dir = create_private_temp_dir("poly_asm")?;
    let source_path = temp_dir.join("check.S");
    let output_path = temp_dir.join("check.o");
    let checked_code = if cfg!(target_os = "macos") {
        mach_o_check_source(code)
    } else {
        code.to_string()
    };
    std::fs::write(&source_path, &checked_code)
        .context("Failed to write temporary assembly source")?;
    let output = Command::new("as")
        .args(as_arch_flags().split_whitespace())
        .arg("-o")
        .arg(&output_path)
        .arg(&source_path)
        .output()
        .context("Failed to run `as`. Is a system assembler installed?");
    let _ = std::fs::remove_dir_all(&temp_dir);
    let output = output?;
    if output.status.success() {
        Ok(())
    } else {
        Err(anyhow::anyhow!(
            String::from_utf8_lossy(&output.stderr).to_string()
        ))
    }
}

fn c_binary_path(source_path: &Path) -> PathBuf {
    let mut output = source_path.to_path_buf();
    output.set_extension(std::env::consts::EXE_EXTENSION);
    output
}

/// Syntax-check generated JavaScript with `node --check`. `POLY_NODE`
/// overrides the Node binary; when Node is absent the caller degrades to a
/// warning, mirroring how the C target treats a missing compiler.
fn verify_js_compiles(code: &str) -> Result<()> {
    let temp_dir = create_private_temp_dir("poly_js")?;
    let source_path = temp_dir.join("check.js");
    std::fs::write(&source_path, code).context("Failed to write temporary JS source")?;
    let node = std::env::var("POLY_NODE").unwrap_or_else(|_| "node".to_string());
    let output = std::process::Command::new(&node)
        .arg("--check")
        .arg(&source_path)
        .output();
    let _ = std::fs::remove_dir_all(&temp_dir);
    let output = output.map_err(|error| {
        anyhow::anyhow!("failed to run `{node}` (set POLY_NODE to override): {error}")
    })?;
    if output.status.success() {
        Ok(())
    } else {
        Err(anyhow::anyhow!(
            String::from_utf8_lossy(&output.stderr).to_string()
        ))
    }
}

/// Typecheck generated Goose source with the `goose` compiler's
/// `goose check` command (github.com/aardappel/goose).
fn verify_goose_compiles(code: &str) -> Result<()> {
    let temp_dir = create_private_temp_dir("poly_goose")?;
    let source_path = temp_dir.join("check.goose");
    std::fs::write(&source_path, code).context("Failed to write temporary Goose source")?;
    let goose = std::env::var("POLY_GOOSE").unwrap_or_else(|_| "goose".to_string());
    let output = std::process::Command::new(&goose)
        .arg("check")
        .arg(&source_path)
        .output();
    let _ = std::fs::remove_dir_all(&temp_dir);
    let output = output.map_err(|error| {
        anyhow::anyhow!("failed to run `{goose}` (set POLY_GOOSE to override): {error}")
    })?;
    if output.status.success() {
        Ok(())
    } else {
        Err(anyhow::anyhow!(
            String::from_utf8_lossy(&output.stderr).to_string()
        ))
    }
}

/// Typecheck generated Rattle source with the `rattle` compiler's
/// `rattle check` command. `POLY_RATTLE` overrides the binary path.
fn verify_rattle_compiles(code: &str) -> Result<()> {
    let temp_dir = create_private_temp_dir("poly_rattle")?;
    let source_path = temp_dir.join("check.rt");
    std::fs::write(&source_path, code).context("Failed to write temporary Rattle source")?;
    let rattle = std::env::var("POLY_RATTLE").unwrap_or_else(|_| "rattle".to_string());
    let output = std::process::Command::new(&rattle)
        .arg("check")
        .arg(&source_path)
        .output();
    let _ = std::fs::remove_dir_all(&temp_dir);
    let output = output.map_err(|error| {
        anyhow::anyhow!("failed to run `{rattle}` (set POLY_RATTLE to override): {error}")
    })?;
    if output.status.success() {
        Ok(())
    } else {
        Err(anyhow::anyhow!(
            String::from_utf8_lossy(&output.stderr).to_string()
        ))
    }
}

fn verify_c_compiles(code: &str) -> Result<()> {
    let temp_dir = create_private_temp_dir("poly_c")?;
    let source_path = temp_dir.join("check.c");
    std::fs::write(&source_path, code).context("Failed to write temporary C source")?;
    let mut compiler = c_compiler_command()?;
    let output = compiler
        .arg("-std=c11")
        .arg("-Wall")
        .arg("-Werror")
        .arg("-fsyntax-only")
        .arg(&source_path)
        .output()
        .context("Failed to run the configured C compiler");
    let _ = std::fs::remove_dir_all(&temp_dir);
    let output = output?;
    if output.status.success() {
        Ok(())
    } else {
        Err(anyhow::anyhow!(
            String::from_utf8_lossy(&output.stderr).to_string()
        ))
    }
}

fn c_compiler_command() -> Result<std::process::Command> {
    use std::process::Command;

    if let Ok(configured) = std::env::var("POLY_CC") {
        if configured.trim().is_empty() {
            bail!("POLY_CC is set but empty; configure it to a C11 compiler executable");
        }
        return Ok(Command::new(configured));
    }

    let candidates = if cfg!(windows) {
        ["gcc", "clang", "cc"]
    } else {
        ["cc", "clang", "gcc"]
    };
    for candidate in candidates {
        if Command::new(candidate).arg("--version").output().is_ok() {
            return Ok(Command::new(candidate));
        }
    }

    bail!("No C compiler found; install C11 cc/clang/gcc or set POLY_CC to its executable")
}

fn compile_c_binary(source_path: &Path, output_path: &Path) -> Result<()> {
    let mut compiler = c_compiler_command()?;
    let output = compiler
        .arg("-std=c11")
        // Generated C is machine-written and stable, so -O2 is safe and makes
        // `poly --target c file.poly` executables competitive with the Rust
        // target's own optimized builds.
        .arg("-O2")
        // libm: float `^` lowers to pow(). (Modern glibc merges libm into
        // libc, but the explicit flag keeps the link portable.)
        .arg("-lm")
        .arg(source_path)
        .arg("-o")
        .arg(output_path)
        .output()
        .with_context(|| {
            format!(
                "Failed to run the configured C compiler for {}",
                source_path.display()
            )
        })?;
    if output.status.success() {
        Ok(())
    } else {
        bail!(
            "C compilation failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

/// Verify generated Rust without running LLVM code generation.
///
/// Metadata emission preserves the compiler checks needed by `--check` while
/// avoiding an unnecessary object file. Scratch files live in a private,
/// unguessable temp directory, so concurrent CLI checks stay safe without
/// relying on predictable file names in the shared temp dir.
///
/// Async programs emit `#[tokio::main]`, which a bare `rustc` invocation
/// cannot resolve, so those are verified in a temporary Cargo project that
/// declares tokio as a dependency.
fn verify_rust_compiles(code: &str) -> Result<()> {
    use std::process::Command;
    use std::sync::{Mutex, OnceLock};

    static RUSTC_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    let _rustc_guard = RUSTC_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| anyhow::anyhow!("rustc verification lock was poisoned"))?;

    // A program needs the Cargo project when it emits `#[tokio::main]` or
    // references tokio directly (e.g. `delay` lowers to `tokio::time::sleep`
    // inside async functions even when main stays sync), or when `db_execute`
    // references the rusqlite crate.
    if code.contains("#[tokio::main]") || code.contains("tokio::") || code.contains("rusqlite::") {
        return verify_async_rust_compiles(code);
    }

    let temp_dir = create_private_temp_dir("poly_rust")?;
    let stem = "poly_check";
    let temp_file = temp_dir.join("poly_check.rs");
    std::fs::write(&temp_file, code).context("Failed to write temp file")?;

    let output = Command::new("rustc")
        .arg("--edition")
        .arg("2021")
        .arg("--crate-type")
        .arg("lib")
        .arg("--crate-name")
        .arg(stem)
        .arg("--emit=metadata")
        .arg("--out-dir")
        .arg(&temp_dir)
        .arg(&temp_file)
        .output()
        .context("Failed to run rustc. Is Rust installed?");

    let _ = std::fs::remove_dir_all(&temp_dir);
    let output = output?;

    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(anyhow::anyhow!(stderr.to_string()))
    }
}

/// Verify async generated Rust by running `cargo check` in a temporary Cargo
/// project that provides the tokio dependency `#[tokio::main]` requires.
fn verify_rust_compiles_with_dependencies(
    code: &str,
    dependencies: &[(String, String)],
) -> Result<()> {
    use std::process::Command;

    if dependencies.is_empty() {
        return verify_rust_compiles(code);
    }
    // External crates only resolve through Cargo, so compile the generated
    // Rust inside a temporary project whose manifest declares them. The
    // project lives in a private, unguessable directory: `cargo` executes
    // build scripts and proc macros from whatever manifest it finds there, so
    // a shared-temp-dir path another user could pre-create would be a local
    // code-execution hole.
    let project_dir = create_private_temp_dir("poly_deps")?;
    let src_dir = project_dir.join("src");
    std::fs::create_dir_all(&src_dir).context("Failed to create temp Cargo project")?;
    let manifest = cargo_manifest("poly_check_deps", false, false, dependencies);
    std::fs::write(project_dir.join("Cargo.toml"), manifest)
        .context("Failed to write temp Cargo.toml")?;
    std::fs::write(src_dir.join("main.rs"), code).context("Failed to write temp main.rs")?;

    let output = Command::new("cargo")
        .arg("check")
        .arg("--quiet")
        .current_dir(&project_dir)
        .output()
        .context("Failed to run cargo. Is Cargo installed?");

    let _ = std::fs::remove_dir_all(&project_dir);
    let output = output?;

    if output.status.success() {
        Ok(())
    } else {
        let message = if output.stderr.is_empty() {
            String::from_utf8_lossy(&output.stdout).to_string()
        } else {
            String::from_utf8_lossy(&output.stderr).to_string()
        };
        Err(anyhow::anyhow!(message))
    }
}

fn verify_async_rust_compiles(code: &str) -> Result<()> {
    use std::process::Command;

    let project_dir = create_private_temp_dir("poly_async")?;
    let src_dir = project_dir.join("src");
    std::fs::create_dir_all(&src_dir).context("Failed to create temp Cargo project")?;
    let rusqlite = if code.contains("rusqlite::") {
        // "bundled" compiles SQLite from source so no system library is needed.
        "rusqlite = { version = \"0.31\", features = [\"bundled\"] }\n"
    } else {
        ""
    };
    let manifest = format!(
        concat!(
            "[package]\nname = \"poly_check_async\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[dependen",
            "cies]\ntokio = {{ version = \"1\", features = [\"macros\", \"rt-multi-thread\", \"time\", \"",
            "net\", \"io-util\"] }}\n{rusqlite}[workspace]\n",
        ),
        rusqlite = rusqlite,
    );
    std::fs::write(project_dir.join("Cargo.toml"), manifest)
        .context("Failed to write temp Cargo.toml")?;
    std::fs::write(src_dir.join("main.rs"), code).context("Failed to write temp main.rs")?;

    let output = Command::new("cargo")
        .arg("check")
        .arg("--quiet")
        .current_dir(&project_dir)
        .output()
        .context("Failed to run cargo. Is Cargo installed?");

    let _ = std::fs::remove_dir_all(&project_dir);
    let output = output?;

    if output.status.success() {
        Ok(())
    } else {
        let message = if output.stderr.is_empty() {
            String::from_utf8_lossy(&output.stdout).to_string()
        } else {
            String::from_utf8_lossy(&output.stderr).to_string()
        };
        Err(anyhow::anyhow!(message))
    }
}

/// Show diff between original and formatted code
fn show_diff(original: &str, formatted: &str) {
    // This is a small line-oriented diff intended for readable CLI output, not
    // a replacement for a patch algorithm or machine-readable diff format.
    let original_lines: Vec<&str> = original.lines().collect();
    let formatted_lines: Vec<&str> = formatted.lines().collect();

    let mut i = 0;
    let mut j = 0;

    while i < original_lines.len() || j < formatted_lines.len() {
        if i < original_lines.len() && j < formatted_lines.len() {
            if original_lines[i] == formatted_lines[j] {
                // Lines match, show with space prefix
                println!(" {}", original_lines[i]);
                i += 1;
                j += 1;
            } else {
                // Lines differ, show removal and addition
                println!("-{}", original_lines[i]);
                println!("+{}", formatted_lines[j]);
                i += 1;
                j += 1;
            }
        } else if i < original_lines.len() {
            println!("-{}", original_lines[i]);
            i += 1;
        } else {
            println!("+{}", formatted_lines[j]);
            j += 1;
        }
    }
}

/// Watch a file for changes and re-transpile
fn watch_file(path: &std::path::Path) -> anyhow::Result<()> {
    use std::time::Duration;

    // Polling keeps watch mode portable and avoids adding a filesystem-notify
    // dependency to the compiler's small CLI binary.

    println!(
        "Watching {} for changes... (Ctrl+C to stop)",
        path.display()
    );

    let mut last_modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();

    loop {
        std::thread::sleep(Duration::from_millis(500));

        let current_modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();

        if current_modified != last_modified {
            last_modified = current_modified;

            // Read and transpile
            match std::fs::read_to_string(path) {
                Ok(source) => {
                    let transpiler = poly_transpiler::Transpiler::new();
                    match transpiler.transpile(&source) {
                        Ok(rust_code) => match format_with_rustfmt(&rust_code) {
                            Some(formatted) => {
                                println!("\n--- Transpiled at {} ---", chrono_free_timestamp());
                                println!("{}", formatted);
                            }
                            None => {
                                println!("\n--- Transpiled at {} ---", chrono_free_timestamp());
                                println!("{}", rust_code);
                            }
                        },
                        Err(e) => {
                            eprintln!("Transpile error: {}", e);
                        }
                    }
                }
                Err(e) => {
                    eprintln!("Read error: {}", e);
                }
            }
        }
    }
}

/// Get a simple timestamp without chrono
fn chrono_free_timestamp() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    format!("{}", secs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn rustfmt_timeout_falls_back_to_unformatted_code() {
        // The regression: a deeply nested *binary* expression makes rustfmt
        // backtrack for minutes (rust-lang/rustfmt#5128). Generated code is
        // emitted fully parenthesised, so a long operator chain reaches that
        // shape on its own, with no unusual source involved.
        //
        // Plain nesting is not enough to trigger it -- the operators matter --
        // so the fixture mirrors what the Rust backend actually emits.
        let mut expr = String::from("1");
        for _ in 0..200 {
            expr = format!("({expr} + 1)");
        }
        let deep = format!("fn main() {{\n    let _x = {expr};\n}}\n");
        let started = std::time::Instant::now();
        let result = format_with_rustfmt_timeout(&deep, std::time::Duration::from_millis(50));
        let elapsed = started.elapsed();
        assert!(
            elapsed < std::time::Duration::from_secs(5),
            "formatting took {elapsed:?}; the deadline is not being enforced"
        );
        // When the deadline is missed the caller must get None so it keeps the
        // unformatted code, never a truncated or partial buffer.
        if let Some(formatted) = result {
            assert!(
                formatted.contains("_x"),
                "a successful format must still contain the whole program: {formatted:?}"
            );
        }
    }

    #[test]
    fn rustfmt_still_formats_ordinary_code() {
        // The timeout must not cost us formatting on normal input: when
        // rustfmt succeeds within the deadline we still get its output back.
        let Some(formatted) = format_with_rustfmt("fn  main( ) {\nlet x=1;\n}\n") else {
            // rustfmt unavailable in this environment; nothing to assert.
            return;
        };
        assert!(
            formatted.contains("fn main()"),
            "expected rustfmt output, got {formatted:?}"
        );
    }

    fn test_directory() -> Result<PathBuf, String> {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_nanos();
        Ok(std::env::temp_dir().join(format!("poly-cli-test-{}-{}", process::id(), timestamp)))
    }

    #[test]
    fn target_parsing_supports_rust_and_c() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(Target::from_str("rust")?, Target::Rust);
        assert_eq!(Target::from_str("c")?, Target::C);
        assert_eq!(Target::from_str("rattle")?, Target::Rattle);
        assert!(Target::from_str("cpp").is_err());
        assert_eq!(Target::C.extension(), "c");
        assert_eq!(Target::Rattle.extension(), "rt");
        Ok(())
    }

    #[test]
    fn parse_args_accepts_flags_in_any_position() -> Result<(), Box<dyn std::error::Error>> {
        let raw =
            |items: &[&str]| -> Vec<String> { items.iter().map(|item| item.to_string()).collect() };

        let parsed = parse_args(&raw(&["poly", "file.poly", "--emit-rust"]))?;
        assert_eq!(parsed.command, Command::Emit);
        assert_eq!(parsed.target, Target::Rust);
        assert_eq!(parsed.positionals, vec!["file.poly".to_string()]);

        let parsed = parse_args(&raw(&["poly", "--emit-rust", "file.poly"]))?;
        assert_eq!(parsed.command, Command::Emit);

        let parsed = parse_args(&raw(&[
            "poly",
            "--target",
            "js",
            "file.poly",
            "--check",
            "--strict",
        ]))?;
        assert_eq!(parsed.command, Command::Check);
        assert_eq!(parsed.target, Target::Js);
        assert!(parsed.strict);

        let parsed = parse_args(&raw(&["poly", "out", "--project", "file.poly"]))?;
        assert_eq!(parsed.command, Command::Project);
        assert_eq!(
            parsed.positionals,
            vec!["out".to_string(), "file.poly".to_string()]
        );
        Ok(())
    }

    #[test]
    fn parse_args_defaults_to_build_for_poly_file() -> Result<(), Box<dyn std::error::Error>> {
        let raw = vec!["poly".to_string(), "file.poly".to_string()];
        let parsed = parse_args(&raw)?;
        assert_eq!(parsed.command, Command::DefaultBuild);
        Ok(())
    }

    #[test]
    fn parse_args_emit_flag_pins_target() -> Result<(), Box<dyn std::error::Error>> {
        let raw = vec![
            "poly".to_string(),
            "--emit-js".to_string(),
            "file.poly".to_string(),
        ];
        let parsed = parse_args(&raw)?;
        assert_eq!(parsed.command, Command::Emit);
        assert_eq!(parsed.target, Target::Js);

        let raw = vec![
            "poly".to_string(),
            "--emit-rattle".to_string(),
            "file.poly".to_string(),
        ];
        let parsed = parse_args(&raw)?;
        assert_eq!(parsed.command, Command::Emit);
        assert_eq!(parsed.target, Target::Rattle);
        Ok(())
    }

    #[test]
    fn parse_args_rejects_conflicting_target_and_emit() -> Result<(), Box<dyn std::error::Error>> {
        let raw = vec![
            "poly".to_string(),
            "--target".to_string(),
            "c".to_string(),
            "--emit-rust".to_string(),
            "file.poly".to_string(),
        ];
        assert!(parse_args(&raw).is_err());
        Ok(())
    }

    #[test]
    fn parse_args_rejects_unknown_flags_in_any_position() -> Result<(), Box<dyn std::error::Error>>
    {
        let raw = vec![
            "poly".to_string(),
            "file.poly".to_string(),
            "--frobnicate".to_string(),
        ];
        assert!(parse_args(&raw).is_err());
        Ok(())
    }

    #[test]
    fn cargo_manifest_adds_tokio_only_for_async_programs() -> Result<(), Box<dyn std::error::Error>>
    {
        let synchronous = cargo_manifest("demo", false, false, &[]);
        assert!(synchronous.contains("name = \"demo\""));
        assert!(!synchronous.contains("tokio"));
        assert!(!synchronous.contains("rusqlite"));
        assert!(synchronous.contains("[workspace]"));
        assert!(synchronous.contains("[profile.dev]"));
        assert!(synchronous.contains("opt-level = 3"));
        assert!(synchronous.contains("overflow-checks = false"));

        let asynchronous = cargo_manifest("demo", true, false, &[]);
        assert!(asynchronous.contains("tokio = { version = \"1\""));
        assert!(asynchronous.contains("\"time\""));
        assert!(!asynchronous.contains("rusqlite"));

        let with_db = cargo_manifest("demo", false, true, &[]);
        assert!(with_db.contains("rusqlite = { version = \"0.31\""));
        Ok(())
    }

    #[test]
    fn cargo_manifest_includes_declared_dependencies() -> Result<(), Box<dyn std::error::Error>> {
        let manifest = cargo_manifest(
            "demo",
            false,
            false,
            &[
                ("minifb".to_string(), "0.27".to_string()),
                ("alsa".to_string(), "0.9".to_string()),
            ],
        );
        assert!(manifest.contains("minifb = \"0.27\""));
        assert!(manifest.contains("alsa = \"0.9\""));
        Ok(())
    }

    #[test]
    fn cargo_manifest_never_emits_an_injectable_dependency_line(
    ) -> Result<(), Box<dyn std::error::Error>> {
        // Sink-level guard for the dep TOML injection: even if a hostile
        // (name, version) pair reaches `cargo_manifest`, nothing that could
        // close the quoted string or open a new TOML table may be written.
        let hostile = vec![
            (
                "evil".to_string(),
                r#"0.1.0\"\n[build-dependencies]\nevilbuild = { path = \"/tmp/evil\" }\n#"#
                    .to_string(),
            ),
            ("serde".to_string(), "1.0\"".to_string()),
            ("serde".to_string(), "{ version = \"1\" }".to_string()),
            ("serde".to_string(), "1.0 # comment".to_string()),
            ("ser de".to_string(), "1.0".to_string()),
        ];
        let manifest = cargo_manifest("demo", false, false, &hostile);
        for line in manifest.lines() {
            assert!(
                !line.contains("[build-dependencies]"),
                "injected table header reached the manifest: {line}"
            );
            assert!(!line.contains("path ="), "injected path reached: {line}");
            assert!(
                !line.starts_with(' ') && !line.contains(" = {"),
                "injected table entry reached the manifest: {line}"
            );
        }
        assert!(manifest.contains("[dependencies]"));
        Ok(())
    }

    #[test]
    fn cargo_package_name_is_safe_for_cargo() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(
            cargo_package_name(Path::new("my demo"), Path::new("source.poly")),
            "my-demo"
        );
        assert_eq!(
            cargo_package_name(Path::new("123"), Path::new("source.poly")),
            "poly-123"
        );
        assert_eq!(
            cargo_package_name(Path::new("---"), Path::new("source.poly")),
            "poly-project"
        );
        Ok(())
    }

    #[test]
    fn default_output_dir_is_per_program() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(
            default_cargo_output_dir(Path::new("examples/prime_numbers.poly")),
            PathBuf::from("rust_output/prime_numbers")
        );
        assert_eq!(
            default_cargo_output_dir(Path::new("examples/my program.poly")),
            PathBuf::from("rust_output/my-program")
        );
        Ok(())
    }

    // POSIX permission bits have no Windows equivalent, so the 0o700
    // assertion below can only be made where `mode()` exists. Ungated, this
    // test failed `cargo check --all-targets` on windows-latest (E0433/E0599)
    // and took the whole Test job down with it.
    #[cfg(unix)]
    #[test]
    fn private_temp_dirs_are_private_unique_and_unguessable(
    ) -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;

        let first = create_private_temp_dir("poly_test")?;
        let second = create_private_temp_dir("poly_test")?;
        // Distinct, non-guessable names: the old `<pid>-<nanos>` scheme let a
        // local attacker pre-create the directory and swap in their own
        // manifest before `cargo` ran in it.
        assert_ne!(first, second);
        assert!(first.starts_with(std::env::temp_dir()));
        assert_eq!(
            std::fs::metadata(&first)?.permissions().mode() & 0o777,
            0o700,
            "scratch dir must not be world- or group-accessible"
        );
        std::fs::write(first.join("scratch"), b"x")?;
        let _ = std::fs::remove_dir_all(&first);
        assert!(!first.exists());
        let _ = std::fs::remove_dir_all(&second);
        Ok(())
    }

    #[test]
    fn project_generation_writes_manifest_and_main_rs() -> Result<(), Box<dyn std::error::Error>> {
        let root = test_directory()?;
        let source_path = root.join("hello.poly");
        let output_dir = root.join("generated");
        std::fs::create_dir_all(&root)?;
        std::fs::write(&source_path, "fn main()\n    put \"Hello\"\nend fn")?;

        generate_cargo_project(&source_path, &output_dir)?;

        let manifest = std::fs::read_to_string(output_dir.join("Cargo.toml"))?;
        let rust_code = std::fs::read_to_string(output_dir.join("src/main.rs"))?;
        assert!(manifest.contains("[package]"));
        assert!(manifest.contains("name = \"generated\""));
        assert!(rust_code.contains("println!"));

        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn relative_path_strips_shared_prefix() -> Result<(), Box<dyn std::error::Error>> {
        let root = test_directory()?;
        std::fs::create_dir_all(root.join("a/b"))?;
        std::fs::create_dir_all(root.join("a/c"))?;
        std::fs::write(root.join("a/b/source.poly"), "x")?;

        let base = root.join("a/c/generated");
        std::fs::create_dir_all(&base)?;
        let relative =
            relative_path(&base, &root.join("a/b/source.poly")).ok_or("expected relative path")?;
        assert_eq!(relative, PathBuf::from("../../b/source.poly"));

        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn relative_path_returns_none_for_disjoint_prefixes() -> Result<(), Box<dyn std::error::Error>>
    {
        // Windows drive prefixes cannot be relativized; simulate with a
        // base whose canonical form cannot share a prefix by using a
        // nonexistent path (canonicalize fails).
        let missing = Path::new("/definitely/not/a/real/path/poly-base");
        assert_eq!(relative_path(missing, Path::new("/tmp")), None);
        Ok(())
    }

    #[test]
    fn marker_source_round_trips_through_relative_form() -> Result<(), Box<dyn std::error::Error>> {
        let root = test_directory()?;
        let output_dir = root.join("project");
        let source = root.join("src/game.poly");
        std::fs::create_dir_all(&output_dir)?;
        std::fs::create_dir_all(source.parent().ok_or("source has no parent")?)?;
        std::fs::write(&source, "x")?;

        let absolute = source.canonicalize()?;
        let recorded = relative_path(&output_dir, &absolute).ok_or("expected relative path")?;
        let marker = format!("source={}\n", recorded.display());
        assert_eq!(
            resolve_marker_source(&output_dir, &marker).ok_or("expected marker source")?,
            absolute
        );

        // Absolute records from older compiler versions still resolve.
        let legacy_marker = format!("source={}\n", absolute.display());
        assert_eq!(
            resolve_marker_source(&output_dir, &legacy_marker).ok_or("expected marker source")?,
            absolute
        );

        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn generated_marker_records_source_relative_to_project(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let root = test_directory()?;
        let source_path = root.join("hello.poly");
        let output_dir = root.join("generated");
        std::fs::create_dir_all(&root)?;
        std::fs::write(&source_path, "fn main()\n    put \"Hello\"\nend fn")?;

        generate_cargo_project(&source_path, &output_dir)?;

        let marker = std::fs::read_to_string(output_dir.join(".poly-generated"))?;
        let recorded = marker
            .strip_prefix("source=")
            .ok_or("missing source= prefix")?
            .trim_end();
        assert!(
            !recorded.contains(&root.canonicalize()?.display().to_string()),
            "marker must not embed the machine-absolute source path: {recorded}"
        );
        assert_eq!(
            resolve_marker_source(&output_dir, &marker).ok_or("expected marker source")?,
            source_path.canonicalize()?
        );

        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn project_generation_rejects_non_poly_sources() -> Result<(), Box<dyn std::error::Error>> {
        let root = test_directory()?;
        std::fs::create_dir_all(&root)?;
        let source_path = root.join("hello.txt");

        std::fs::write(&source_path, "fn main()\n    put \"Hello\"\nend fn")?;
        assert!(generate_cargo_project(&source_path, &root.join("generated")).is_err());

        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn executable_path_replaces_poly_extension() -> Result<(), Box<dyn std::error::Error>> {
        let expected = if cfg!(windows) {
            PathBuf::from("examples/hello.exe")
        } else {
            PathBuf::from("examples/hello")
        };
        assert_eq!(executable_path(Path::new("examples/hello.poly")), expected);
        Ok(())
    }

    #[test]
    fn compile_rust_binary_writes_executable() -> Result<(), Box<dyn std::error::Error>> {
        let root = test_directory()?;
        std::fs::create_dir_all(&root)?;
        let output_path = root.join("hello");

        compile_rust_binary("fn main() { println!(\"hello\"); }", &output_path)?;
        assert!(output_path.is_file());

        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn failed_compilation_preserves_existing_executable() -> Result<(), Box<dyn std::error::Error>>
    {
        let root = test_directory()?;
        std::fs::create_dir_all(&root)?;
        let output_path = root.join("hello");
        std::fs::write(&output_path, "existing binary placeholder")?;

        assert!(compile_rust_binary("fn main( {", &output_path).is_err());
        assert_eq!(
            std::fs::read_to_string(&output_path)?,
            "existing binary placeholder"
        );

        std::fs::remove_dir_all(root)?;
        Ok(())
    }
}
