//! End-to-end CLI coverage for the Rattle target: `--emit-rattle` prints
//! marked source, `--project` writes a project, missing `rattle` binaries
//! degrade to warnings in the default build, and `--check` fails when the
//! compiler is unavailable.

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
        "poly-cli-rattle-{}-{}-{}",
        label,
        std::process::id(),
        timestamp
    )))
}

fn missing_rattle() -> &'static str {
    if cfg!(windows) {
        "definitely-missing-poly-rattle.exe"
    } else {
        "definitely-missing-poly-rattle"
    }
}

const PROGRAM: &str = "fn main()\n    put 6 * 7\nend fn\n";

#[test]
fn emit_rattle_prints_dialect_marker() -> Result<(), Box<dyn std::error::Error>> {
    let dir = unique_temp_dir("emit")?;
    fs::create_dir_all(&dir)?;
    let source = dir.join("prog.poly");
    fs::write(&source, PROGRAM)?;

    let output = poly().arg("--emit-rattle").arg(&source).output()?;
    assert!(
        output.status.success(),
        "emit failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.starts_with("#![dialect(Rust)]"),
        "expected the Rattle dialect marker, got: {stdout}"
    );

    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn project_mode_writes_a_rattle_project() -> Result<(), Box<dyn std::error::Error>> {
    let dir = unique_temp_dir("project")?;
    fs::create_dir_all(&dir)?;
    let source = dir.join("prog.poly");
    fs::write(&source, PROGRAM)?;
    let project = dir.join("out");

    let output = poly()
        .arg("--target")
        .arg("rattle")
        .arg("--project")
        .arg(&project)
        .arg(&source)
        .output()?;
    assert!(
        output.status.success(),
        "project failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    for expected in ["main.poly", "main.rt", "README.md"] {
        assert!(
            project.join(expected).is_file(),
            "missing {expected} in the generated project"
        );
    }
    let generated = fs::read_to_string(project.join("main.rt"))?;
    assert!(
        generated.starts_with("#![dialect(Rust)]"),
        "generated Rattle source looks wrong"
    );

    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn default_build_warns_when_rattle_is_missing() -> Result<(), Box<dyn std::error::Error>> {
    let dir = unique_temp_dir("fallback")?;
    fs::create_dir_all(&dir)?;
    let source = dir.join("prog.poly");
    fs::write(&source, PROGRAM)?;

    let output = poly()
        .arg("--target")
        .arg("rattle")
        .arg(&source)
        .env("POLY_RATTLE", missing_rattle())
        .output()?;
    assert!(
        output.status.success(),
        "missing Rattle should be a warning in a default build: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Warning: Rattle typecheck unavailable"),
        "expected a typecheck warning, got: {stderr}"
    );
    assert!(
        dir.join("prog.rt").is_file(),
        "the .rt artifact should be written next to the source"
    );

    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn check_fails_when_rattle_is_missing() -> Result<(), Box<dyn std::error::Error>> {
    let dir = unique_temp_dir("check")?;
    fs::create_dir_all(&dir)?;
    let source = dir.join("prog.poly");
    fs::write(&source, PROGRAM)?;

    let output = poly()
        .arg("--target")
        .arg("rattle")
        .arg("--check")
        .arg(&source)
        .env("POLY_RATTLE", missing_rattle())
        .output()?;
    assert!(
        !output.status.success(),
        "check must fail when the Rattle compiler is unavailable"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("POLY_RATTLE"),
        "expected guidance to set POLY_RATTLE, got: {stderr}"
    );

    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn requires_is_rejected_on_rattle() -> Result<(), Box<dyn std::error::Error>> {
    let dir = unique_temp_dir("requires")?;
    fs::create_dir_all(&dir)?;
    let source = dir.join("prog.poly");
    fs::write(&source, "requires foo 1.0\nfn main()\n    put 1\nend fn\n")?;

    let output = poly()
        .arg("--target")
        .arg("rattle")
        .arg("--check")
        .arg(&source)
        .output()?;
    assert!(!output.status.success(), "requires should be rejected");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("requires"),
        "expected the requires rejection, got: {stderr}"
    );

    fs::remove_dir_all(&dir)?;
    Ok(())
}
