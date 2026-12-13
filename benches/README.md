# Benchmarks

Two harnesses live under `benches/`. `run_benchmark.sh` times the native
backends and the embedded SUBleq interpreter on one small loop;
`sieve100/run-benchmark.sh` compares the six sieve variants and is described in
[POLY_TARGET_EXPERIMENT_SIEVE.md](../POLY_TARGET_EXPERIMENT_SIEVE.md).
`ci-smoke.sh` is the only one CI runs, and it is a regression gate rather than a
benchmark.

## `run_benchmark.sh`

`benches/asm_benchmark.poly` sums 0..1_000_000 -- an honest comparison against
the native backends, but seconds long in the interpreted VM.
`benches/subleq_small.poly` is the same loop over 0..10000, so the interpreter
gets timed on every run without making the script slow. Both print their sum;
the 10k case must print `50005000` (the range bound is inclusive), and the
script checks that before timing the small case.

~~~bash
cd benches
./run_benchmark.sh                # 5 timed runs per backend
ITERATIONS=1 ./run_benchmark.sh   # quick pass
~~~

The script builds `compiler/target/debug/poly` if it is missing, then emits,
builds and times each section:

| Section | Source | Measured as |
| --- | --- | --- |
| `rust` | asm_benchmark.poly | `rustc --edition 2021 -O` binary |
| `c` | asm_benchmark.poly | `cc -O2` binary |
| `asm` | asm_benchmark.poly | `as` + `ld` freestanding Linux x86-64 binary (Linux only) |
| `subleq` | asm_benchmark.poly | transpile, assemble and interpret in the embedded VM |
| `subleq` | subleq_small.poly | the same 10k run, output verified first |

Each section prints `avg`, `min` and `max` over `ITERATIONS` plus a transpile
time. The SUBleq numbers include one transpile and assemble because the CLI does
both before interpreting, so they are interpreter time, not machine time.

Environment overrides:

| Variable | Default | Meaning |
| --- | --- | --- |
| `ITERATIONS` | 5 | timed runs per backend |
| `HISTORY` | `benches/history.tsv` | TSV log; use `/dev/null` to skip recording |
| `BENCH_NOTE` | empty | free text stored in the `note` column |
| `BENCH_HOST` | `uname -n` | value stored in the `host` column |

## `history.tsv`

One tab-separated row per backend per run:

| Column | Example | Meaning |
| --- | --- | --- |
| `date` | 2026-12-12T23:46:56Z | UTC timestamp for the row |
| `commit` | aad0780 | short HEAD; `+dirty` if tracked files were uncommitted |
| `host` | big-lappy | `uname -n` (or `BENCH_HOST`) that produced the row |
| `backend` | rust, c, asm, subleq | section that produced the row |
| `source` | asm_benchmark.poly | program that was timed |
| `iterations` | 5 | timed runs averaged |
| `avg_ms` | 6.8 | mean execution time |
| `min_ms` | 5.0 | fastest execution |
| `max_ms` | 9.0 | slowest execution |
| `transpile_ms` | 76 | emission/CLI phase, not execution |
| `note` | empty | `BENCH_NOTE` for that run |

`history.tsv` is excluded from the dirty-tree check, so appending rows never
makes a clean checkout read as `+dirty`.

Because `host` is recorded, rows from different machines are not one series:
compare only rows with the same `host` under similar load. Differences under
~5% are noise on a laptop; run the harness on a quiet machine when a number
matters, and append a new row rather than editing an old one.

## `ci-smoke.sh`

`benches/ci-smoke.sh` fails the build when the 10k SUBleq case regresses past a
fixed limit. It verifies the program prints `50005000` once, then times the best
of `SMOKE_RUNS` runs and compares it to `SMOKE_LIMIT_MS`. The 500 ms default is
~8x the 57 ms recorded through the debug CLI and ~30x the release binary CI
builds, so unchanged code passes on a shared CI runner while a 5-10x regression
does not.

~~~bash
POLY=./compiler/target/release/poly benches/ci-smoke.sh
# ok     10k subleq  best 54.2 ms (limit 500 ms)

SMOKE_LIMIT_MS=1 POLY=./compiler/target/release/poly benches/ci-smoke.sh
# FAIL   10k subleq  best 54.2 ms (limit 1 ms)
~~~

| Variable | Default | Meaning |
| --- | --- | --- |
| `POLY` | `compiler/target/debug/poly` | path to the poly binary |
| `SMOKE_LIMIT_MS` | 500 | ceiling for the best run |
| `SMOKE_RUNS` | 3 | timed runs; the best one counts |

CI runs it on Linux after the 1M sieve smoke check. The SUBleq target needs no
external toolchain, so the step only needs the release CLI.
