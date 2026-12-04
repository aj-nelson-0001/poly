//! End-to-end CLI coverage for `--target asm --check`: the check runs the same
//! emitter as `--emit-asm`, so an assembly-only limitation fails there instead
//! of surfacing later, and a module-level `const` resolves through the whole
//! pipeline. Both cases were backend defects that shipped without a CLI guard.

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
        "poly-cli-asm-check-{}-{}-{}",
        label,
        std::process::id(),
        timestamp
    )))
}

#[test]
fn target_check_reports_assembly_only_limitations() -> Result<(), Box<dyn std::error::Error>> {
    let dir = unique_temp_dir("redirect")?;
    fs::create_dir_all(&dir)?;
    let source = dir.join("redirect.poly");
    fs::write(&source, "fn main()\n    put \"x\" to \"out.txt\"\nend fn\n")?;

    let output = poly()
        .arg("--target")
        .arg("asm")
        .arg("--check")
        .arg(&source)
        .output()?;

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "--target asm --check accepted a program the emitter rejects"
    );
    assert!(
        stderr.contains("file redirects are not implemented"),
        "unexpected diagnostic: {stderr}"
    );
    assert!(
        !stderr.contains("asm code compiles"),
        "check reported success for a program the emitter rejects: {stderr}"
    );

    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[test]
fn target_check_resolves_module_level_constants() -> Result<(), Box<dyn std::error::Error>> {
    let dir = unique_temp_dir("module-const")?;
    fs::create_dir_all(&dir)?;
    let source = dir.join("module_const.poly");
    fs::write(
        &source,
        "const COUNT := 10\n\nfn main()\n    put COUNT\nend fn\n",
    )?;

    let output = poly()
        .arg("--target")
        .arg("asm")
        .arg("--check")
        .arg(&source)
        .output()?;

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "--target asm --check rejected a module-level const: {stderr}"
    );

    fs::remove_dir_all(&dir)?;
    Ok(())
}
