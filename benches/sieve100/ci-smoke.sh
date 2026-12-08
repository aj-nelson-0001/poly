#!/usr/bin/env bash
# ci-smoke.sh — fail the build if the 1M print sieve becomes pathologically slow.
#
# This is a *smoke* check, not a benchmark: it exists to catch a 3-4x
# regression (an accidental O(n^2), a lost -O flag, output that no longer
# streams) on a shared CI runner. It is deliberately not tuned to the numbers
# in history.tsv, which come from a quiet machine.
#
# Why the ceiling is not 120 ms: cold-cache 1M print runs on a quiet 4-core
# box measured 92-124 ms per run (dropping the page cache before each run),
# and a shared 2-core CI runner is slower and noisier than that. A 120 ms
# absolute gate would flake on unchanged code, so the default ceiling is
# 400 ms -- roughly 1.5x a slow CI run and ~4x this machine's best.
#
# Usage:
#   POLY=./compiler/target/release/poly benches/sieve100/ci-smoke.sh
#
# Environment:
#   POLY             path to the poly binary (default: compiler/target/debug/poly)
#   SMOKE_LIMIT_MS   per-backend ceiling for the best of SMOKE_RUNS (default: 400)
#   SMOKE_RUNS       timed runs per backend, best one counts (default: 3)
#   SMOKE_COUNT      primes to print (default: 1000000)
set -uo pipefail

poly=${POLY:-compiler/target/debug/poly}
limit=${SMOKE_LIMIT_MS:-400}
runs=${SMOKE_RUNS:-3}
count=${SMOKE_COUNT:-1000000}

case $poly in
/*) ;;
*) poly=$(cd "$(dirname "$poly")" && pwd)/$(basename "$poly") ;;
esac

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)

if [ ! -x "$poly" ]; then
    printf 'error: no poly binary at %s (set POLY)\n' "$poly" >&2
    exit 2
fi
if ! command -v python3 >/dev/null 2>&1; then
    printf 'error: python3 is required to summarise timings\n' >&2
    exit 2
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cp "$root/tests/sieve/Sieve.poly" "$root/tests/sieve/Sieve-c.poly" \
    "$root/tests/sieve/Sieve-goose.poly" "$work"/
cd "$work" || exit 1

# --- build the variants whose toolchain is present -------------------------
bins=()
if command -v rustc >/dev/null 2>&1; then
    if "$poly" --target rust --emit-rust Sieve.poly > Sieve.rs &&
        rustc --edition 2021 -O Sieve.rs -o sieve-rust; then
        bins+=(sieve-rust)
    else
        printf 'error: could not build the Rust variant\n' >&2
        exit 1
    fi
else
    printf 'skip rust (rustc not installed)\n'
fi

if command -v cc >/dev/null 2>&1; then
    if "$poly" --target c --emit-c Sieve-c.poly > Sieve.c &&
        cc -O2 Sieve.c -o sieve-c; then
        bins+=(sieve-c)
    else
        printf 'error: could not build the C variant\n' >&2
        exit 1
    fi
else
    printf 'skip c (cc not installed)\n'
fi

if command -v goose >/dev/null 2>&1; then
    if "$poly" --target goose --emit-goose Sieve-goose.poly > Sieve.goose &&
        goose build Sieve.goose -o sieve-goose >/dev/null; then
        bins+=(sieve-goose)
    else
        printf 'error: could not build the Goose variant\n' >&2
        exit 1
    fi
else
    printf 'skip goose (goose not installed)\n'
fi

if [ ${#bins[@]} -eq 0 ]; then
    printf 'error: no backend could be built\n' >&2
    exit 1
fi

# --- verify output once, so a fast wrong program cannot pass --------------
last=""
for bin in "${bins[@]}"; do
    printf '%s\n' "$count" | "./$bin" > "$bin.out" || {
        printf 'error: %s failed to run\n' "$bin" >&2
        exit 1
    }
    got=$(grep -cE '^-?[0-9]+$' "$bin.out" || true)
    if [ "$got" -ne "$count" ]; then
        printf 'error: %s printed %s primes, expected %s\n' "$bin" "$got" "$count" >&2
        exit 1
    fi
    this_last=$(grep -E '^-?[0-9]+$' "$bin.out" | tail -n 1)
    if [ -n "$last" ] && [ "$this_last" != "$last" ]; then
        printf 'error: %s ended at %s, expected %s\n' "$bin" "$this_last" "$last" >&2
        exit 1
    fi
    last=$this_last
done
printf 'verified: %s primes, last = %s\n\n' "$count" "$last"

# --- time the best of $runs per backend -----------------------------------
status=0
for bin in "${bins[@]}"; do
    best=""
    for _ in $(seq 1 "$runs"); do
        start=$(date +%s%N)
        printf '%s\n' "$count" | "./$bin" > /dev/null
        end=$(date +%s%N)
        us=$(( (end - start) / 1000 ))
        if [ -z "$best" ] || [ "$us" -lt "$best" ]; then
            best=$us
        fi
    done
    verdict=ok
    if [ "$best" -gt $(( limit * 1000 )) ]; then
        verdict=FAIL
        status=1
    fi
    python3 - "$bin" "$best" "$limit" "$verdict" <<'PY'
import sys
bin, us, limit, verdict = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), sys.argv[4]
print("%-6s %-12s best %7.1f ms (limit %d ms)" % (verdict, bin, us / 1000.0, limit))
PY
done

if [ "$status" -ne 0 ]; then
    printf '\nthe 1M print sieve regressed past %s ms; see benches/sieve100/history.tsv\n' "$limit" >&2
fi
exit "$status"
