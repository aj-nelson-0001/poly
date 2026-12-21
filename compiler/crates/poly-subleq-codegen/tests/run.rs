//! End-to-end tests: Poly source -> SUBLEQ assembly -> image -> VM output.

#![allow(clippy::too_many_lines)]

use poly_lexer::Lexer;
use poly_parser::Parser;
use poly_subleq_codegen::{assemble_program, execute};

fn build(source: &str) -> Result<String, String> {
    let (tokens, errors) = Lexer::lex(source);
    if !errors.is_empty() {
        return Err(format!("lexer errors: {errors:?}"));
    }
    let mut parser = Parser::new(&tokens);
    let program = parser.parse().map_err(|error| error.to_string())?;
    assemble_program(&program).map(|(assembly, _)| assembly)
}

fn run(source: &str, input: &str) -> Result<String, String> {
    let (tokens, errors) = Lexer::lex(source);
    if !errors.is_empty() {
        return Err(format!("lexer errors: {errors:?}"));
    }
    let mut parser = Parser::new(&tokens);
    let program = parser.parse().map_err(|error| error.to_string())?;
    let (_, image) = assemble_program(&program)?;
    let mut output = Vec::new();
    execute(&image, input.as_bytes(), &mut output, 200_000_000)
        .map_err(|error| error.to_string())?;
    String::from_utf8(output).map_err(|error| error.to_string())
}

fn program(body: &str) -> String {
    format!("fn main()\n{body}\nend fn")
}

#[test]
fn hello_world() -> Result<(), String> {
    let output = run(&program("put \"hello, subleq\""), "")?;
    assert_eq!(output, "hello, subleq\n");
    Ok(())
}

#[test]
fn arithmetic_precedence_and_integer_division() -> Result<(), String> {
    let output = run(
        &program(
            "put 2 + 3 * 4\nput (2 + 3) * 4\nput 10 - 3 - 2\nput 7 / 2\nput 7 mod 3\nput 0 - 5",
        ),
        "",
    )?;
    assert_eq!(output, "14\n20\n5\n3\n1\n-5\n");
    Ok(())
}

#[test]
fn large_products_stay_exact() -> Result<(), String> {
    let output = run(&program("put 1234 * 5678"), "")?;
    assert_eq!(output, "7006652\n");
    Ok(())
}

#[test]
fn comparison_and_boolean_output() -> Result<(), String> {
    let output = run(
        &program(
            "put 5 > 3\nput 2 = 2\nput 2 != 2\nput 1 < 0\nput true\nput false\nput not true\nput (1 < 2) and (3 > 2)\nput (1 > 2) or (3 > 2)",
        ),
        "",
    )?;
    assert_eq!(
        output,
        "true\ntrue\nfalse\nfalse\ntrue\nfalse\nfalse\ntrue\ntrue\n"
    );
    Ok(())
}

#[test]
fn if_else_and_while() -> Result<(), String> {
    let source = program(
        "var i int := 0\nvar sum int := 0\nwhile i < 5\nsum := sum + i\ni := i + 1\nend while\nput sum\nif sum = 10\nput \"ten\"\nelse\nput \"other\"\nend if",
    );
    let output = run(&source, "")?;
    assert_eq!(output, "10\nten\n");
    Ok(())
}

#[test]
fn range_loop_ascending_inclusive() -> Result<(), String> {
    let source =
        program("var total int := 0\nloop j 0..4\ntotal := total + j\nend loop\nput total");
    let output = run(&source, "")?;
    assert_eq!(output, "10\n");
    Ok(())
}

#[test]
fn range_loop_descending() -> Result<(), String> {
    let source =
        program("var total int := 0\nloop j 3..1 step -1\ntotal := total + j\nend loop\nput total");
    let output = run(&source, "")?;
    assert_eq!(output, "6\n");
    Ok(())
}

#[test]
fn break_and_continue() -> Result<(), String> {
    let source = program(
        "var total int := 0\nloop i 0..9\nif i = 5\nbreak\nend if\nif i mod 2 = 0\ntotal := total + i\nend if\nend loop\nput total",
    );
    let output = run(&source, "")?;
    assert_eq!(output, "6\n");
    Ok(())
}

#[test]
fn continue_skips_the_rest_of_the_body() -> Result<(), String> {
    let source = program(
        "var total int := 0\nloop i 1..5\nif i mod 2 = 0\ncontinue\nend if\ntotal := total + i\nend loop\nput total",
    );
    let output = run(&source, "")?;
    assert_eq!(output, "9\n");
    Ok(())
}

#[test]
fn functions_are_inlined_with_return_values() -> Result<(), String> {
    let source = "fn double(n: i32): i32\nreturn n * 2\nend fn\nfn plus(a: i32, b: i32): i32\nreturn a + b\nend fn\nfn main()\nput double(21)\nput plus(2, 3)\nend fn";
    let output = run(source, "")?;
    assert_eq!(output, "42\n5\n");
    Ok(())
}

#[test]
fn void_function_runs_side_effects() -> Result<(), String> {
    let source = "fn greet()\nput \"hi\"\nend fn\nfn main()\ngreet()\ngreet()\nend fn";
    let output = run(source, "")?;
    assert_eq!(output, "hi\nhi\n");
    Ok(())
}

#[test]
fn recursion_is_rejected() -> Result<(), String> {
    let source = "fn fact(n: i32): i32\nif n <= 1\nreturn 1\nend if\nreturn n * fact(n - 1)\nend fn\nfn main()\nput fact(5)\nend fn";
    let error = build(source).err().unwrap_or_default();
    assert!(
        error.contains("recursion") || error.contains("recursive"),
        "unexpected error: {error}"
    );
    Ok(())
}

#[test]
fn arrays_are_rejected() -> Result<(), String> {
    let error = build(&program("put [1, 2, 3]")).err().unwrap_or_default();
    assert!(error.contains("array literal"), "unexpected error: {error}");
    Ok(())
}

#[test]
fn fixed_size_arrays_store_and_load() -> Result<(), String> {
    let source = program(
        "var a [i32; 3] := [10, 20, 30]\nput a[0]\nput a[2]\na[1] := 7\nput a[1]\nput a[0] + a[2]",
    );
    let output = run(&source, "")?;
    assert_eq!(output, "10\n30\n7\n40\n");
    Ok(())
}

#[test]
fn arrays_accumulate_in_a_loop() -> Result<(), String> {
    let source = program(
        "var data Vec<i32> := [1, 2, 3, 4, 5]\nvar total int := 0\nloop i 0..4\ntotal := total + data[i]\nend loop\nput total",
    );
    let output = run(&source, "")?;
    assert_eq!(output, "15\n");
    Ok(())
}

#[test]
fn array_stores_in_a_loop() -> Result<(), String> {
    let source = program(
        "var data Vec<i32> := [5, 5, 5, 5]\nvar i i32 := 0\nwhile i < 4\ndata[i] := i\ni := i + 1\nend while\ni := 0\nwhile i < 4\nput data[i]\ni := i + 1\nend while",
    );
    let output = run(&source, "")?;
    assert_eq!(output, "0\n1\n2\n3\n");
    Ok(())
}

#[test]
fn array_size_mismatch_is_rejected() -> Result<(), String> {
    let error = build(&program("var a [i32; 2] := [1, 2, 3]"))
        .err()
        .unwrap_or_default();
    assert!(
        error.contains("initialised with"),
        "unexpected error: {error}"
    );
    Ok(())
}

#[test]
fn indexing_a_scalar_is_rejected() -> Result<(), String> {
    let error = build(&program("var x int := 1\nput x[0]"))
        .err()
        .unwrap_or_default();
    assert!(error.contains("not an array"), "unexpected error: {error}");
    Ok(())
}

#[test]
fn whole_array_values_are_rejected() -> Result<(), String> {
    let error = build(&program("var a [i32; 2] := [1, 2]\nput a"))
        .err()
        .unwrap_or_default();
    assert!(error.contains("array"), "unexpected error: {error}");
    Ok(())
}

#[test]
fn floating_point_is_rejected() -> Result<(), String> {
    let error = build(&program("put 1.5")).err().unwrap_or_default();
    assert!(
        error.contains("floating-point"),
        "unexpected error: {error}"
    );
    Ok(())
}

#[test]
fn get_reads_an_integer() -> Result<(), String> {
    let source = program("var x int := get\nput x + 5");
    let output = run(&source, "12\n")?;
    assert_eq!(output, "17\n");
    Ok(())
}

#[test]
fn string_escapes_survive_the_round_trip() -> Result<(), String> {
    let output = run(&program("put \"a\\tb\\nc\""), "")?;
    assert_eq!(output, "a\tb\nc\n");
    Ok(())
}

#[test]
fn foreign_subleq_blocks_are_appended_but_inert() -> Result<(), String> {
    let source = "#subleq\n.word 123\n#endsubleq\nfn main()\nput 7\nend fn";
    let output = run(source, "")?;
    assert_eq!(output, "7\n");
    Ok(())
}
