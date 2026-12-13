#!/usr/bin/env bash
# Benchmark: Poly asm vs C vs Rust backends, plus the SUBleq interpreter
# Measures transpile+compile time and execution time for a simple loop program.
#
# Every run appends one row per backend to benches/history.tsv, with the date,
# git commit, host, iterations and avg/min/max milliseconds. That makes a slow
# patch visible as a diff even after the console output has scrolled away, and
# the host column keeps runs from different machines from reading as one series.
#
# Environment:
#   ITERATIONS  timed runs per backend (default 5)
#   HISTORY     TSV log of every row (default: ./history.tsv; use /dev/null
#               to skip recording)
#   BENCH_NOTE  free-form note stored in the `note` column
#   BENCH_HOST  hostname stored in the `host` column (default: uname -n)
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
POLY_SRC="$SCRIPT_DIR/asm_benchmark.poly"
SMALL_SRC="$SCRIPT_DIR/subleq_small.poly"
SRC_NAME="$(basename "$POLY_SRC")"
SMALL_NAME="$(basename "$SMALL_SRC")"
POLY_CLI="$(cd "$SCRIPT_DIR/.." && pwd)/compiler/target/debug/poly"
TMPDIR_BENCH="$(mktemp -d)"
trap 'rm -rf "$TMPDIR_BENCH"' EXIT

HISTORY=${HISTORY:-$SCRIPT_DIR/history.tsv}
BENCH_NOTE=${BENCH_NOTE:-}
BENCH_HOST=${BENCH_HOST:-$(uname -n 2>/dev/null || echo unknown)}

# The commit is part of every history row; a dirty tree is called out, since an
# uncommitted experiment is otherwise indistinguishable from a release. The
# history file itself is excluded from that check, or appending rows would make
# every run look dirty.
BENCH_COMMIT=$(git -C "$SCRIPT_DIR/.." rev-parse --short HEAD 2>/dev/null || echo none)
if [ -n "$(git -C "$SCRIPT_DIR/.." status --porcelain -- . ':(exclude)benches/history.tsv' 2>/dev/null)" ]; then
    BENCH_COMMIT="$BENCH_COMMIT+dirty"
fi

for src in "$POLY_SRC" "$SMALL_SRC"; do
    if [ ! -f "$src" ]; then
        echo "Error: $src not found" >&2
        exit 1
    fi
done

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

# Results of the last run_bench call, read by record.
BENCH_AVG=""
BENCH_MIN=""
BENCH_MAX=""
BENCH_RUNS=0

run_bench() {
    local label="$1"
    shift
    # Warm up
    "$@" >/dev/null 2>&1 || true
    # Time N iterations
    local total_ms=0 min_ms="" max_ms="" t ms
    for _ in $(seq 1 "$ITERATIONS"); do
        t=$( { time "$@" >/dev/null 2>&1; } 2>&1 | grep real | sed 's/[^0-9.]//g' )
        # `time` prints seconds (e.g. 0m3.690s, stripped to 03.690); convert to
        # milliseconds. awk is used instead of bc, which is not installed on
        # every host and silently turned every measurement into 0ms.
        ms=$(awk -v t="${t:-0}" 'BEGIN { printf "%.3f", t * 1000 }')
        total_ms=$(awk -v total="$total_ms" -v ms="$ms" \
            'BEGIN { printf "%.3f", total + ms }')
        if [ -z "$min_ms" ] || awk -v a="$ms" -v b="$min_ms" 'BEGIN { exit !(a < b) }'; then
            min_ms=$ms
        fi
        if [ -z "$max_ms" ] || awk -v a="$ms" -v b="$max_ms" 'BEGIN { exit !(a > b) }'; then
            max_ms=$ms
        fi
    done
    BENCH_AVG=$(awk -v total="$total_ms" -v n="$ITERATIONS" \
        'BEGIN { printf "%.1f", total / n }')
    BENCH_MIN=$(awk -v m="$min_ms" 'BEGIN { printf "%.1f", m }')
    BENCH_MAX=$(awk -v m="$max_ms" 'BEGIN { printf "%.1f", m }')
    BENCH_RUNS=$ITERATIONS
    echo "$label: avg ${BENCH_AVG}ms over $ITERATIONS runs (min ${BENCH_MIN}ms, max ${BENCH_MAX}ms)"
}

# record <backend> <source> <transpile_ms> — append this run's numbers to
# HISTORY. Rows are tab-separated, so a slower interpreter is a one-line diff.
record() {
    local backend="$1" source="$2" transpile_ms="$3"
    local stamp
    stamp=$(date -u +%Y-%m-%dT%H:%M:%SZ)
    if [ ! -s "$HISTORY" ]; then
        printf 'date\tcommit\thost\tbackend\tsource\titerations\tavg_ms\tmin_ms\tmax_ms\ttranspile_ms\tnote\n' >> "$HISTORY"
    fi
    printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' \
        "$stamp" "$BENCH_COMMIT" "$BENCH_HOST" "$backend" "$source" "$BENCH_RUNS" \
        "$BENCH_AVG" "$BENCH_MIN" "$BENCH_MAX" "$transpile_ms" "$BENCH_NOTE" >> "$HISTORY"
}

# report_phases <label> <source> — print the CLI's own transpile/assemble/
# interpret split. `--timing` writes it to stderr, so stdout (the program's
# output) is discarded.
report_phases() {
    local label="$1" src="$2" timing
    timing=$("$POLY_CLI" --target subleq --timing "$src" -o "$TMPDIR_BENCH/phases.subleq" 2>&1 >/dev/null | sed -n 's/^timing: //p' | tail -n 1)
    if [ -n "$timing" ]; then
        echo "  Phases ($label): $timing"
    fi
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
record rust "$SRC_NAME" "$RUST_TRANSPILE_MS"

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
record c "$SRC_NAME" "$C_TRANSPILE_MS"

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
    record asm "$SRC_NAME" "$ASM_TRANSPILE_MS"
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
report_phases "1M" "$POLY_SRC"
echo "  Note: the run transpiles and assembles before interpreting, so it includes ~1 transpile"
record subleq "$SRC_NAME" "$SUBLEQ_TRANSPILE_MS"

# --- Subleq backend: small case ---
echo ""
echo "--- Subleq backend (small) ---"
# Same loop, 100x fewer iterations: seconds in the interpreted VM become tens of
# milliseconds, so the interpreter is timed on every run without making the
# script itself slow. Expected output: 50005000 (the loop bound is inclusive).
# `-o` makes the CLI print a "Generated ..." line first, so only the last line
# is the program's output.
SMALL_OUT=$("$POLY_CLI" --target subleq "$SMALL_SRC" -o "$TMPDIR_BENCH/subleq_small_check.subleq" 2>/dev/null | tail -n 1)
if [ "$SMALL_OUT" != "50005000" ]; then
    echo "Error: $SMALL_NAME printed '$SMALL_OUT', expected 50005000" >&2
    exit 1
fi
T_START=$(date +%s%N)
"$POLY_CLI" --target subleq --emit-subleq "$SMALL_SRC" > "$TMPDIR_BENCH/subleq_small.subleq" 2>/dev/null
T_END=$(date +%s%N)
SMALL_TRANSPILE_MS=$(( (T_END - T_START) / 1000000 ))
run_bench "  Execution" "$POLY_CLI" --target subleq "$SMALL_SRC" -o "$TMPDIR_BENCH/subleq_small.subleq"
echo "  Transpile: ${SMALL_TRANSPILE_MS}ms"
report_phases "10k" "$SMALL_SRC"
record subleq "$SMALL_NAME" "$SMALL_TRANSPILE_MS"

echo ""
echo "=== Done ==="
