//! End-to-end CLI coverage for the SUBLEQ target: the default build emits
//! assembly, assembles it, and runs it in the embedded VM; `--emit-subleq`
//! prints only assembly; `--check` validates; `--project` writes a runnable
//! project; unsupported Poly features fail with a nonzero exit.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn poly() -> Command {
    Command::new(env!("CARGO_BIN_EXE_poly"))
}

fn unique_temp_dir(label: &str) -> Result<PathBuf, String> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    Ok(std::env::temp_dir().join(format!(
        "poly-cli-subleq-{}-{}-{}",
        label,
        std::process::id(),
        timestamp
    )))
}

const PROGRAM: &str = "fn main()\n    put 6 * 7\nend fn\n";

#[test]
fn default_build_assembles_and_runs_the_program() -> Result<(), Box<dyn std::error::Error>> {
    let dir = unique_temp_dir("run")?;
    fs::create_dir_all(&dir)?;
    let source = dir.join("prog.poly");
    fs::write(&source, PROGRAM)?;

    let output = poly().arg("--target").arg("subleq").arg(&source).output()?;
    assert!(
        output.status.success(),
        "subleq run failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("42"),
        "expected the program's output, got: {stdout}"
    );
    assert!(
        dir.join("prog.subleq").is_file(),
        "the assembly artifact should be written next to the source"
    );

    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn emit_subleq_prints_assembly_only() -> Result<(), Box<dyn std::error::Error>> {
    let dir = unique_temp_dir("emit")?;
    fs::create_dir_all(&dir)?;
    let source = dir.join("prog.poly");
    fs::write(&source, PROGRAM)?;

    let output = poly().arg("--emit-subleq").arg(&source).output()?;
    assert!(
        output.status.success(),
        "emit failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.lines().any(|line| line.starts_with("subleq ")),
        "expected SUBLEQ assembly on stdout, got: {stdout}"
    );
    // `42` may appear as a data word, so look for it as the program's own
    // output line rather than anywhere in the assembly.
    assert!(
        stdout.lines().all(|line| line.trim() != "42"),
        "emit must not execute the program: {stdout}"
    );

    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn check_validates_without_running() -> Result<(), Box<dyn std::error::Error>> {
    let dir = unique_temp_dir("check")?;
    fs::create_dir_all(&dir)?;
    let source = dir.join("prog.poly");
    fs::write(&source, PROGRAM)?;

    let output = poly()
        .arg("--target")
        .arg("subleq")
        .arg("--check")
        .arg(&source)
        .output()?;
    assert!(
        output.status.success(),
        "check failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("OK"), "expected an OK line, got: {stdout}");

    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn project_mode_writes_a_runnable_project() -> Result<(), Box<dyn std::error::Error>> {
    let dir = unique_temp_dir("project")?;
    fs::create_dir_all(&dir)?;
    let source = dir.join("prog.poly");
    fs::write(&source, PROGRAM)?;
    let project = dir.join("out");

    let output = poly()
        .arg("--target")
        .arg("subleq")
        .arg("--project")
        .arg(&project)
        .arg(&source)
        .output()?;
    assert!(
        output.status.success(),
        "project failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    for expected in ["main.poly", "main.subleq", "README.md"] {
        assert!(
            project.join(expected).is_file(),
            "missing {expected} in the generated project"
        );
    }
    let assembly = fs::read_to_string(project.join("main.subleq"))?;
    assert!(
        assembly.lines().any(|line| line.starts_with("subleq ")),
        "generated assembly looks wrong"
    );

    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn unsupported_features_are_rejected() -> Result<(), Box<dyn std::error::Error>> {
    let dir = unique_temp_dir("reject")?;
    fs::create_dir_all(&dir)?;
    let source = dir.join("prog.poly");
    fs::write(&source, "fn main()\n    put 1.5\nend fn\n")?;

    let output = poly().arg("--target").arg("subleq").arg(&source).output()?;
    assert!(
        !output.status.success(),
        "floating point should be rejected by the SUBLEQ target"
    );
    let stderr = String::from_utf8_lossy(&output.stderr).to_lowercase();
    assert!(
        stderr.contains("float") || stderr.contains("unsupported"),
        "expected an explanatory error, got: {stderr}"
    );

    fs::remove_dir_all(&dir)?;
    Ok(())
}
