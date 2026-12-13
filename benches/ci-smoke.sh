#!/usr/bin/env bash
# ci-smoke.sh — fail the build if the small SUBleq case becomes pathologically slow.
#
# This is a *smoke* check, not a benchmark. It exists to catch a 5-10x
# regression (an accidental O(n^2) in assembly, a lost fast path in the VM,
# output that no longer streams) on a shared CI runner. It is deliberately not
# tuned to the rows in history.tsv, which come from a quiet machine.
#
# Why 500 ms: the 10k loop measured 53-61 ms through the debug CLI that
# run_benchmark.sh builds, and ~15 ms through the release CLI CI uses. A shared
# 2-core runner is slower and noisier than a quiet laptop, so the default
# ceiling is 500 ms: wide enough that unchanged code cannot flake, tight enough
# that a 5-10x regression still fails.
#
# The SUBleq target needs no external toolchain: the CLI transpiles, assembles
# and interprets in-process, so this runs wherever the CLI does. Expected
# output is 50005000 (the loop bound is inclusive), and `-o` makes the CLI
# print a "Generated ..." line first, so only the last line is checked.
#
# Usage:
#   POLY=./compiler/target/release/poly benches/ci-smoke.sh
#
# Environment:
#   POLY             path to the poly binary (default: compiler/target/debug/poly)
#   SMOKE_LIMIT_MS   ceiling for the best of SMOKE_RUNS (default: 500)
#   SMOKE_RUNS       timed runs, best one counts (default: 3)
set -uo pipefail

poly=${POLY:-compiler/target/debug/poly}
limit=${SMOKE_LIMIT_MS:-500}
runs=${SMOKE_RUNS:-3}

case $poly in
/*) ;;
*) poly=$(cd "$(dirname "$poly")" && pwd)/$(basename "$poly") ;;
esac

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)
src="$root/benches/subleq_small.poly"

if [ ! -x "$poly" ]; then
    printf 'error: no poly binary at %s (set POLY)\n' "$poly" >&2
    exit 2
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# --- verify output once, so a fast wrong program cannot pass --------------
out=$("$poly" --target subleq "$src" -o "$work/small.subleq" 2>&1 | tail -n 1)
if [ "$out" != "50005000" ]; then
    printf 'error: subleq_small.poly printed %s, expected 50005000\n' "${out:-nothing}" >&2
    exit 1
fi
printf 'verified: sum 0..10000 = %s\n\n' "$out"

# --- time the best of $runs -----------------------------------------------
best=""
for _ in $(seq 1 "$runs"); do
    start=$(date +%s%N)
    "$poly" --target subleq "$src" -o "$work/small.subleq" > /dev/null 2>&1
    end=$(date +%s%N)
    us=$(( (end - start) / 1000 ))
    if [ -z "$best" ] || [ "$us" -lt "$best" ]; then
        best=$us
    fi
done

best_ms=$(awk -v us="$best" 'BEGIN { printf "%.1f", us / 1000 }')
status=0
if [ "$best" -gt $(( limit * 1000 )) ]; then
    printf 'FAIL   10k subleq  best %s ms (limit %d ms)\n' "$best_ms" "$limit"
    status=1
else
    printf 'ok     10k subleq  best %s ms (limit %d ms)\n' "$best_ms" "$limit"
fi

if [ "$status" -ne 0 ]; then
    printf '\nthe small SUBleq case regressed past %s ms; see benches/history.tsv\n' "$limit" >&2
fi
exit "$status"
