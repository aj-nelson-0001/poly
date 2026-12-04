#!/usr/bin/env bash
# Build and run Sieve-asm.poly on the x86-64 assembly target.
#
# `poly --target asm` only emits AT&T assembly, and the emitted file defines
# its own `_start`, so it links with -nostdlib (plain `cc` fails on a duplicate
# `_start`). Set POLY to use a different poly binary.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
poly=${POLY:-$HOME/Projects/Poly/compiler/target/debug/poly}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

"$poly" --target asm --emit-asm "$here/Sieve-asm.poly" > "$work/sieve.S"
cc -nostdlib -static "$work/sieve.S" -o "$work/sieve"
exec "$work/sieve"
