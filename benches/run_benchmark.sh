#!/usr/bin/env bash
# Benchmark: Poly asm vs C vs Rust backends
# Measures transpile+compile time and execution time for a simple loop program.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
POLY_SRC="$SCRIPT_DIR/asm_benchmark.poly"
POLY_CLI="$(cd "$SCRIPT_DIR/.." && pwd)/compiler/target/debug/poly"
TMPDIR_BENCH="$(mktemp -d)"
trap 'rm -rf "$TMPDIR_BENCH"' EXIT

if [ ! -f "$POLY_SRC" ]; then
    echo "Error: $POLY_SRC not found" >&2
    exit 1
fi

# Build the CLI if needed
if [ ! -x "$POLY_CLI" ]; then
    echo "Building poly CLI..."
    cargo build --manifest-path "$(cd "$SCRIPT_DIR/.." && pwd)/compiler/Cargo.toml" --bin poly 2>/dev/null
fi

ITERATIONS=${ITERATIONS:-5}

# The asm backend emits Linux x86-64 (Linux syscalls, `_start`), so its section
# is only benchmarked on a host where GNU as/ld can take that source. GNU as
# wants `--64` for the width; Apple's assembler spells it `-arch x86_64`, which
# is what the CLI passes on macOS.
if [ "$(uname -s)" = "Darwin" ]; then
    AS_ARCH_FLAGS="-arch x86_64"
else
    AS_ARCH_FLAGS="--64"
fi

run_bench() {
    local label="$1"
    shift
    # Warm up
    "$@" >/dev/null 2>&1 || true
    # Time N iterations
    local total_ms=0
    for _ in $(seq 1 "$ITERATIONS"); do
        local t
        t=$( { time "$@" >/dev/null 2>&1; } 2>&1 | grep real | sed 's/[^0-9.]//g' )
        # `time` prints seconds (e.g. 0m3.690s, stripped to 03.690); convert to
        # milliseconds. awk is used instead of bc, which is not installed on
        # every host and silently turned every measurement into 0ms.
        total_ms=$(awk -v total="$total_ms" -v t="${t:-0}" \
            'BEGIN { printf "%.3f", total + t * 1000 }')
    done
    local avg
    avg=$(awk -v total="$total_ms" -v n="$ITERATIONS" \
        'BEGIN { printf "%.1f", total / n }')
    echo "$label: avg ${avg}ms over $ITERATIONS runs"
}

echo "=== Poly Backend Benchmark ==="
echo "Source: $POLY_SRC"
echo "Iterations: $ITERATIONS"
echo ""

# --- Rust backend ---
echo "--- Rust backend ---"
RUST_DIR="$TMPDIR_BENCH/rust_out"
T_START=$(date +%s%N)
"$POLY_CLI" --target rust --emit-rust "$POLY_SRC" > "$RUST_DIR.rs" 2>/dev/null
T_END=$(date +%s%N)
RUST_TRANSPILE_MS=$(( (T_END - T_START) / 1000000 ))
rustc --edition 2021 -O -o "$TMPDIR_BENCH/rust_bench" "$RUST_DIR.rs" 2>/dev/null
run_bench "  Execution" "$TMPDIR_BENCH/rust_bench"
echo "  Transpile: ${RUST_TRANSPILE_MS}ms"

# --- C backend ---
echo ""
echo "--- C backend ---"
T_START=$(date +%s%N)
"$POLY_CLI" --target c --emit-c "$POLY_SRC" > "$TMPDIR_BENCH/c_bench.c" 2>/dev/null
T_END=$(date +%s%N)
C_TRANSPILE_MS=$(( (T_END - T_START) / 1000000 ))
cc -O2 -o "$TMPDIR_BENCH/c_bench" "$TMPDIR_BENCH/c_bench.c" 2>/dev/null
run_bench "  Execution" "$TMPDIR_BENCH/c_bench"
echo "  Transpile: ${C_TRANSPILE_MS}ms"

# --- Asm backend ---
echo ""
echo "--- Asm backend ---"
if [ "$(uname -s)" != "Linux" ]; then
    echo "  skipped: the asm target emits Linux x86-64, which this host cannot assemble and link"
else
    T_START=$(date +%s%N)
    "$POLY_CLI" --target asm --emit-asm "$POLY_SRC" > "$TMPDIR_BENCH/asm_bench.S" 2>/dev/null
    T_END=$(date +%s%N)
    ASM_TRANSPILE_MS=$(( (T_END - T_START) / 1000000 ))
    as $AS_ARCH_FLAGS -o "$TMPDIR_BENCH/asm_bench.o" "$TMPDIR_BENCH/asm_bench.S" 2>/dev/null
    ld -o "$TMPDIR_BENCH/asm_bench" "$TMPDIR_BENCH/asm_bench.o" 2>/dev/null
    run_bench "  Execution" "$TMPDIR_BENCH/asm_bench"
    echo "  Transpile: ${ASM_TRANSPILE_MS}ms"
fi

# --- Subleq backend ---
echo ""
echo "--- Subleq backend ---"
# The subleq target needs no external toolchain: the CLI transpiles, assembles
# the SUBleq image and interprets it in-process, so this section runs on every
# host. `-o` keeps the image in the temp dir (the default would write
# `<source>.subleq` next to the source and dirty the tree).
T_START=$(date +%s%N)
"$POLY_CLI" --target subleq --emit-subleq "$POLY_SRC" > "$TMPDIR_BENCH/subleq_bench.subleq" 2>/dev/null
T_END=$(date +%s%N)
SUBLEQ_TRANSPILE_MS=$(( (T_END - T_START) / 1000000 ))
run_bench "  Execution" "$POLY_CLI" --target subleq "$POLY_SRC" -o "$TMPDIR_BENCH/subleq_bench.subleq"
echo "  Transpile: ${SUBLEQ_TRANSPILE_MS}ms"
echo "  Note: the run transpiles and assembles before interpreting, so it includes ~1 transpile"

echo ""
echo "=== Done ==="
