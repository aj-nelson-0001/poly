#!/usr/bin/env bash
# ci-steps.sh — fail the build if the SUBLEQ loop body gets fatter.
#
# ci-smoke.sh guards wall-clock time, but a small codegen change can add an
# instruction per iteration and still fit inside its 500 ms ceiling on a fast
# runner. This gate reads the instruction count the embedded VM actually
# executes (the CLI's --steps flag) for the fixed 10k program and fails when it
# grows past the recorded 190,417 (19 per iteration plus the prologue).
#
# The count is a snapshot, not an estimate: an intentional codegen change that
# moves it should update STEPS_LIMIT here and the table in benches/README.md.
#
# Usage:
#   POLY=./compiler/target/release/poly benches/ci-steps.sh
#
# Environment:
#   POLY          path to the poly binary (default: compiler/target/debug/poly)
#   STEPS_LIMIT   ceiling for the 10k program (default: 190417)
set -uo pipefail

poly=${POLY:-compiler/target/debug/poly}
limit=${STEPS_LIMIT:-190417}

case $poly in
/*) ;;
*) poly=$(cd "$(dirname "$poly")" && pwd)/$(basename "$poly") ;;
esac

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)
src="$root/benches/subleq_small.poly"
iterations=10001

if [ ! -x "$poly" ]; then
    printf 'error: no poly binary at %s (set POLY)\n' "$poly" >&2
    exit 2
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

if ! "$poly" --target subleq --steps "$src" -o "$work/small.subleq" \
    >"$work/stdout" 2>"$work/stderr"; then
    printf 'error: the SUBLEQ run failed\n' >&2
    cat "$work/stderr" >&2
    exit 1
fi

out=$(tail -n 1 "$work/stdout")
if [ "$out" != "50005000" ]; then
    printf 'error: subleq_small.poly printed %s, expected 50005000\n' "${out:-nothing}" >&2
    exit 1
fi

steps=$(sed -n 's/^steps: *//p' "$work/stderr" | tail -n 1)
case $steps in
'' | *[!0-9]*)
    printf 'error: the CLI did not report a step count (--steps)\n' >&2
    exit 1
    ;;
esac

per_iteration=$(awk -v s="$steps" -v n="$iterations" 'BEGIN { printf "%.1f", s / n }')
if [ "$steps" -gt "$limit" ]; then
    printf 'FAIL   10k subleq  %s steps (limit %s, %s per iteration)\n' \
        "$steps" "$limit" "$per_iteration"
    printf '\nthe SUBLEQ loop body grew; see benches/README.md for the 19-step breakdown\n' >&2
    exit 1
fi
printf 'ok     10k subleq  %s steps (limit %s, %s per iteration)\n' \
    "$steps" "$limit" "$per_iteration"
