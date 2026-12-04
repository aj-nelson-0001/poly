#!/usr/bin/env bash
# run-sieve-tests.sh — build and run every Sieve variant, asserting its output.
#
# Each target gets its own check because each variant takes its input
# differently: rust, c, goose and subleq read a count from stdin, the js and asm
# variants have the count baked in. Everything is built in a temporary directory
# so the source tree keeps only .poly files.
#
#   ./run-sieve-tests.sh
#   POLY=/path/to/poly ./run-sieve-tests.sh
set -uo pipefail

poly=${POLY:-$HOME/Projects/Poly/compiler/target/debug/poly}
# Resolve POLY to an absolute path first: this script `cd`s into a scratch
# directory, so a relative POLY (as CI passes) would stop resolving.
case $poly in
/*) ;;
*) poly=$(cd "$(dirname "$poly")" && pwd)/$(basename "$poly") ;;
esac
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work" || exit 1

primes_10="2 3 5 7 11 13 17 19 23 29"
primes_25="2 3 5 7 11 13 17 19 23 29 31 37 41 43 47 53 59 61 67 71 73 79 83 89 97"
bad_input="expected a positive number of primes"

pass=0
fail=0
skip=0

ok() {
    pass=$((pass + 1))
    printf 'ok   %s\n' "$1"
}

no() {
    fail=$((fail + 1))
    printf 'FAIL %s\n     %s\n' "$1" "$2"
}

skipped() {
    skip=$((skip + 1))
    printf 'skip %s (%s)\n' "$1" "$2"
}

# The last $2 integers printed by $1, space-separated.
tail_ints() {
    printf '%s\n' "$1" \
        | tr -s ' \t' '\n' \
        | grep -E '^-?[0-9]+$' \
        | tail -n "$2" \
        | tr '\n' ' ' \
        | sed 's/[[:space:]]*$//'
}

# check_primes <name> <expected sequence> <actual output>
check_primes() {
    local name=$1 want=$2 got=$3 count got_tail
    count=$(printf '%s\n' "$want" | wc -w)
    got_tail=$(tail_ints "$got" "$count")
    if [ "$got_tail" = "$want" ]; then
        ok "$name"
    else
        no "$name" "expected [$want] but the last $count numbers were [$got_tail]"
    fi
}

# check_says <name> <needle> <actual output>
check_says() {
    local name=$1 needle=$2 got=$3
    case $got in
    *"$needle"*) ok "$name" ;;
    *) no "$name" "expected output to contain [$needle]; got [$got]" ;;
    esac
}

if [ ! -x "$poly" ]; then
    printf 'error: no poly binary at %s (set POLY)\n' "$poly" >&2
    exit 2
fi

cp "$here"/*.poly "$work"/

# --- rust: the reference implementation ------------------------------------
if command -v cargo >/dev/null 2>&1; then
    out=$("$poly" --target rust Sieve.poly 2>&1)
    bin=rust_output/Sieve/target/debug/Sieve
    if [ -x "$bin" ]; then
        check_primes "rust      n=10" "$primes_10" "$(printf '10\n' | "$bin" 2>&1)"
        check_says "rust      n=0" "$bad_input" "$(printf '0\n' | "$bin" 2>&1)"
    else
        no "rust      build" "$out"
    fi
else
    skipped "rust      n=10" "cargo not installed"
fi

# --- c: build produces a binary beside the source -------------------------
out=$("$poly" --target c Sieve-c.poly 2>&1)
if [ -x ./Sieve-c ]; then
    check_primes "c         n=10" "$primes_10" "$(printf '10\n' | ./Sieve-c 2>&1)"
    check_says "c         n=0" "$bad_input" "$(printf '0\n' | ./Sieve-c 2>&1)"
else
    no "c         build" "$out"
fi

# --- js: node runs the generated .js --------------------------------------
out=$("$poly" --target js Sieve-js.poly 2>&1)
if [ -f ./Sieve-js.js ]; then
    if command -v node >/dev/null 2>&1; then
        check_primes "js        count=25" "$primes_25" "$(node ./Sieve-js.js 2>&1)"
    else
        skipped "js        count=25" "node not installed"
    fi
else
    no "js        build" "$out"
fi

# --- goose: the target shells out to the goose toolchain ------------------
if command -v "${POLY_GOOSE:-goose}" >/dev/null 2>&1; then
    check_primes "goose     n=10" "$primes_10" "$(printf '10\n' | "$poly" --target goose Sieve-goose.poly 2>&1)"
    check_says "goose     n=0" "$bad_input" "$(printf '0\n' | "$poly" --target goose Sieve-goose.poly 2>&1)"
else
    skipped "goose     n=10" "goose toolchain not installed"
fi

# --- asm: freestanding link via the sibling script ------------------------
if [ -x "$here/run-sieve-asm.sh" ]; then
    # Export POLY before the call rather than prefixing check_primes with it:
    # the $(...) in the arguments expands first, so the script would still see
    # the caller's POLY -- a relative path like ./compiler/target/debug/poly,
    # which no longer resolves now that this script has cd'd into $work.
    export POLY=$poly
    check_primes "asm       count=10" "$primes_10" "$("$here/run-sieve-asm.sh" 2>&1)"
else
    skipped "asm       count=10" "run-sieve-asm.sh missing"
fi

# --- subleq: the target builds and runs in one step ----------------------
check_primes "subleq    n=10" "$primes_10" "$(printf '10\n' | "$poly" --target subleq Sieve-subleq.poly 2>&1)"
check_says "subleq    n=0" "$bad_input" "$(printf '0\n' | "$poly" --target subleq Sieve-subleq.poly 2>&1)"

printf '\n%d passed, %d failed, %d skipped\n' "$pass" "$fail" "$skip"
[ "$fail" -eq 0 ]
