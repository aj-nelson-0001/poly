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
# ok     10k subleq  70378 steps (limit 70378, 7.0 per iteration)

STEPS_LIMIT=1 POLY=./compiler/target/release/poly benches/ci-steps.sh
# FAIL   10k subleq  70378 steps (limit 1, 7.0 per iteration)
~~~

| Variable | Default | Meaning |
| --- | --- | --- |
| `POLY` | `compiler/target/debug/poly` | path to the poly binary |
| `STEPS_LIMIT` | 70378 | ceiling for the 10k program |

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
time(n) = fixed + iterations x 7 x cost(instruction)
~~~

The table below is the current profile, after [Smaller loop body](#smaller-loop-body)
cut the loop from 19 instructions to 7 and [Cheaper dispatch](#cheaper-dispatch)
tightened the VM loop. The 7 is not an estimate: `subleq run` prints the
executed step count (the CLI exposes the same number as `--steps`), and the
deltas between bounds are exact multiples of it. 1k -> 10k is 63,016 steps
over 9,000 iterations and 10k -> 100k is 630,016 over 90,000, both 7.0
instructions per iteration; only the prologue, the final iteration's exit
branch and the decimal printer vary with the bound.

Each bound was timed best-of-7 with a shell nanosecond timer against both CLI
builds (`compiler/target/release/poly` and the debug binary `run_benchmark.sh`
defaults to):

| bound | iterations | executed steps | release CLI | debug CLI |
| --- | --- | --- | --- | --- |
| 1k | 1,001 | 7,362 | 5.9 ms | 12.2 ms |
| 10k | 10,001 | 70,378 | 6.3 ms | 16.2 ms |
| 100k | 100,001 | 700,394 | 8.9 ms | 52.3 ms |
| 1M | 1,000,001 | 7,000,410 | 34.1 ms | 385 ms |

Marginal cost per iteration is flat across three orders of magnitude: 28 ns
between 100k and 1M and 31 ns between 1k and 100k on the release build, 370 ns
and 406 ns on the debug build. The interpreter has no superlinear behaviour,
so a bigger bound only buys more iterations, never more work per iteration.

That leaves the 385 ms debug run -- the number `history.tsv` records, since the
harness defaults to the debug CLI -- as two parts:

| Part | Time | Share |
| --- | --- | --- |
| startup, transpile, assemble (fixed) | ~13 ms | 3% |
| interpreting 7,000,410 instructions | ~372 ms | 97% |

which is ~53 ns per executed instruction on the debug build and ~4 ns on the
release build -- the gap is mostly the build, not the program. Inside one
iteration the 7 instructions split like this:

| Role | Instructions | Share | Time in the 385 ms debug run |
| --- | --- | --- | --- |
| loop condition: branch on remaining count | 1 | 14% | ~53 ms |
| `total := total + i` (clear temp, temp -= i, total -= temp) | 3 | 43% | ~159 ms |
| increment `i`, decrement remaining, jump back | 3 | 43% | ~159 ms |

So 57% of the time is loop bookkeeping and update and 43% is the add itself:
SUBLEQ has no add, so the in-place add still needs a cleared temporary and
two subtracts, each a full interpreter dispatch. [Cheaper dispatch](#cheaper-dispatch)
below made each dispatch cheaper; the codegen change in
[Smaller loop body](#smaller-loop-body) made the loop body smaller.

## Smaller loop body

The SUBleq code generator (`poly-subleq-codegen/src/generator.rs`) was changed
to reduce the executed instruction count without changing program behaviour:

- `x := x + e` and `x := x - e` where `e` is side-effect free (no function
  calls) update `x` in place with one temporary instead of copying it out and
  back; `x := x - x` still yields 0.
- `add` uses one temporary (5 instructions instead of 7), and `copy` from
  constant zero is a single clear; add/subtract helpers skip zero operands.
- Numeric `loop` ranges count remaining iterations down in one cell: one
  branch at the head and one update per pass (clear, add, subtract). If the
  body assigns to the loop variable, codegen falls back to re-evaluating the
  bound each pass, so mutation still steers the loop.

Measured with the release CLI on this machine:

| case | before | after |
| --- | --- | --- |
| 10k `subleq_small.poly` | 190,417 steps | 70,378 steps (7.0 per iteration) |
| 1M `subleq_small.poly` | 19,000,457 steps | 7,000,410 steps |
| sieve `count=1000` | 14,584,670 steps | 14,407,539 steps |

The sieve program prints the same 1,000 primes before and after; its step count
moves little because it spends most steps in `while` conditions, array indexing
and multiply/divide helpers, which this change does not shrink.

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

The VM change left the emitted program unchanged -- the hashes matched -- and
at that commit the 1M run still executed exactly 19,000,457 instructions, so
the gain was purely per-dispatch cost: ~8.7 -> ~8.1 ns in release and
~179 -> ~110 ns in debug. The release VM was already check-light, hence ~7%;
the debug loop is where each bounds check and index is real work, hence 39%.
The later codegen change above reduced the 1M count to 7,000,410.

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
# halted after 7000410 steps (on stderr)
~~~
