# Benchmarks

Two harnesses live under `benches/`. `run_benchmark.sh` times the native
backends and the embedded SUBleq interpreter on one small loop;
`sieve100/run-benchmark.sh` compares the six sieve variants and is described in
[POLY_TARGET_EXPERIMENT_SIEVE.md](../POLY_TARGET_EXPERIMENT_SIEVE.md).
`ci-smoke.sh` and `ci-steps.sh` are the only ones CI runs, and both are
regression gates rather than benchmarks.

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

Each SUBleq section also prints a `Phases` line from the CLI's `--timing` flag,
which splits that total into the three things it covers:

~~~
  Execution: avg 2079.0ms over 1 runs (min 2079.0ms, max 2079.0ms)
  Transpile: 14ms
  Phases (1M): transpile_ms=2.1 assemble_ms=11.6 interpret_ms=2080.1
~~~

`Transpile` is the wall clock around emitting the assembly; `transpile_ms` is the
transpile alone, `assemble_ms` is turning that text into the word image, and
`interpret_ms` is the VM. On the 1M case the split is ~1% assembly and ~99%
interpreting, which is why the interpreter, not the compiler, is the thing worth
optimising.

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

`sieve100/history.tsv` uses a narrower schema -- one row per backend per run
with `date`, `commit`, `host`, `count`, `mode`, `backend`, `mean_ms`,
`sigma_ms`, `min_ms`, `runs` and `note`. It carries the same `host` column and
the same `BENCH_HOST` default, so the two logs can be read side by side; older
rows written before the column existed were migrated with `big-lappy`.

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

## `ci-steps.sh`

Wall-clock gates have headroom: a codegen change can add an instruction to every
loop iteration and still land inside `SMOKE_LIMIT_MS` on a fast runner. This gate
counts what the VM actually executes instead. It runs the 10k program once with
`--steps`, verifies `50005000`, and fails when the reported count exceeds
`STEPS_LIMIT`:

~~~bash
POLY=./compiler/target/release/poly benches/ci-steps.sh
# ok     10k subleq  190417 steps (limit 190417, 19.0 per iteration)

STEPS_LIMIT=1 POLY=./compiler/target/release/poly benches/ci-steps.sh
# FAIL   10k subleq  190417 steps (limit 1, 19.0 per iteration)
~~~

| Variable | Default | Meaning |
| --- | --- | --- |
| `POLY` | `compiler/target/debug/poly` | path to the poly binary |
| `STEPS_LIMIT` | 190417 | ceiling for the 10k program |

Why a ceiling and not an equality: the count is a snapshot of codegen quality.
Making the loop smaller is an improvement and should pass; only growth is a
regression. The limit is the current exact count, so any extra instruction per
iteration (10,001 of them) fails immediately. An intentional codegen change that
moves the count must update `STEPS_LIMIT` here and the step table under
[Where the SUBleq time goes](#where-the-subleq-time-goes).

The gate runs on Linux next to `ci-smoke.sh`. It is cheap -- one 10k run -- and
does not replace the timing check, which still catches a regression that keeps
the count but makes each instruction slower.

## Where the SUBleq time goes

`perf` is not installed on every host, so the interpreter is profiled by
sweeping the loop bound and counting the SUBleq instructions that actually run.
The CLI's `-o` path transpiles, assembles and then interprets, so the total is
linear in the iteration count:

~~~
time(n) = fixed + iterations x 19 x cost(instruction)
~~~

The table below is the profile measured *before* the VM loop was tightened and
is what motivated that change; [Cheaper dispatch](#cheaper-dispatch) reports the
same 1M case after it. The 19 is not an estimate: `subleq run` prints the
executed step count (the CLI exposes the same number as `--steps`), and the
deltas between bounds are exact multiples of it. 1k -> 10k is 171,020 steps
over 9,000 iterations and 10k -> 100k is 1,710,020 over 90,000, both 19.0
instructions per iteration; only the prologue, the final iteration's exit
branch and the decimal printer vary with the bound.

Each bound was timed with `hyperfine --warmup 2 --runs 10` against both CLI
builds (`compiler/target/release/poly` and the debug binary `run_benchmark.sh`
defaults to):

| bound | iterations | executed steps | release CLI | debug CLI |
| --- | --- | --- | --- | --- |
| 1k | 1,001 | 19,397 | 7.0 ms | 25.4 ms |
| 10k | 10,001 | 190,417 | 9.0 ms | 55.0 ms |
| 100k | 100,001 | 1,900,437 | 24.3 ms | 361 ms |
| 1M | 1,000,001 | 19,000,457 | 165 ms | 3.39 s |

Marginal cost per iteration is flat across three orders of magnitude: 157 ns
between 100k and 1M and 175 ns between 1k and 100k on the release build, 3.37
and 3.39 us on the debug build. The interpreter has no superlinear behaviour,
so a bigger bound only buys more iterations, never more work per iteration.

That leaves the 3.4 s debug run -- the number `history.tsv` records, since the
harness defaults to the debug CLI -- as two parts:

| Part | Time | Share |
| --- | --- | --- |
| startup, transpile, assemble (fixed) | ~23 ms | 0.7% |
| interpreting 19,000,457 instructions | ~3.37 s | 99.3% |

which is ~177 ns per executed instruction on the debug build and ~8.3 ns on the
release build -- the whole 21x gap is the build, not the program. Inside one
iteration the 19 instructions split like this:

| Role | Instructions | Share | Time in the 3.39 s debug run |
| --- | --- | --- | --- |
| loop condition: build `bound - i`, branch | 6 | 32% | ~1.06 s |
| `total := total + i` | 11 | 58% | ~1.95 s |
| increment `i`, jump back | 2 | 11% | ~0.35 s |

So 42% of the time is loop bookkeeping and 58% is the add itself: SUBleq has no
add, so the addition is done as two negations plus a subtract across scratch
cells, and every one of those is a full interpreter dispatch. Speeding this up
means making each dispatch cheaper (a tighter VM loop), not changing how many
there are.

## Cheaper dispatch

That reading -- same instruction count, cheaper instruction -- does not need a
codegen change at all. `vm.rs` now keeps `pc` as a `usize`, fetches all three
words of an instruction behind one range check (`memory.get(pc..pc + 3)`),
rejects `a` and `b` with a single unsigned compare against `length as u64`, and
stores the computed value instead of re-reading the target cell.

Both builds were compiled from the pre-change commit (`51b6aa9`) in a separate
worktree and compared with the new build in one interleaved `hyperfine` run, so
machine load affects the two equally:

| Build | Before | After | Speedup |
| --- | --- | --- | --- |
| release | 164.5 ms +- 3.8 | 153.6 ms +- 9.0 | 1.07x |
| debug | 3.407 s +- 0.029 | 2.085 s +- 0.028 | 1.63x |

The emitted program is unchanged -- `--emit-subleq` hashes still match -- and
the 1M run still executes exactly 19,000,457 instructions, so the gain is purely
per-dispatch cost: ~8.7 -> ~8.1 ns in release and ~179 -> ~110 ns in debug. The
release VM was already check-light, hence ~7%; the debug loop is where each
bounds check and index is real work, hence 39%.

~~~bash
git worktree add --detach /tmp/poly-base 51b6aa9
(cd /tmp/poly-base/compiler && cargo build --release && cargo build)
hyperfine --warmup 2 --runs 10 \
    '/tmp/poly-base/compiler/target/release/poly --target subleq benches/asm_benchmark.poly -o /tmp/a.subleq' \
    './compiler/target/release/poly --target subleq benches/asm_benchmark.poly -o /tmp/b.subleq'
git worktree remove /tmp/poly-base
~~~

Reproduce with a bound-sized copy of `subleq_small.poly`:

~~~bash
for n in 1000 10000 100000 1000000; do
    sed "s/0\.\.10000/0..$n/" benches/subleq_small.poly > /tmp/s$n.poly
done
hyperfine -N --warmup 2 --runs 10 \
    './compiler/target/release/poly --target subleq /tmp/s1000000.poly -o /tmp/x.subleq'
../subleq/target/release/subleq run /tmp/s1000000.subleq --limit 3000000000
# halted after 19000457 steps (on stderr)
~~~
