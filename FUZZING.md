# Continuous fuzzing: what is fuzzed, what it found, and what it doesn't cover

This document is the same kind of precise, falsifiable claim as
[DETERMINISM.md](DETERMINISM.md), applied to a different question: does
`axiom check`/`inspect`/`graph`/`run` crash on adversarial input instead of
rejecting it cleanly? Four real bugs were found and fixed while setting this
up (see "Found by fuzzing" below) — this is a record of what was actually
verified, not a claim that fuzzing was merely "added."

## What is fuzzed

Three `cargo-fuzz` targets under `fuzz/fuzz_targets/`:

- **`fuzz_parse`** — `Compiler::new(source).compile()` on arbitrary bytes
  (parsed as UTF-8 first; non-UTF-8 input is skipped, since `axiom` never
  reads a source file any other way). Must return `Result`, never panic or
  crash.
- **`fuzz_typecheck`** — the same, then `TypeChecker::check_program` on
  whatever parses. This is the exact path `axiom check`/`inspect`/`graph` use
  (see `main.rs::compile_and_check`). Both of the above are pure functions
  with no I/O and no execution of the parsed program, so they're guaranteed
  to terminate on any input: a hang can only mean unbounded recursion in the
  checker itself, never an infinite `.ax` loop.
- **`fuzz_execute`** — one step further: anything that parses *and*
  type-checks is actually run, briefly, through `Runtime::start()`. This is
  execution, which earlier versions of this document deliberately excluded:
  a generated program's own `while true { }` running forever is legitimate,
  not a bug, so naive execution fuzzing would just report false crashes on
  its own timeouts. Made safe instead of skipped: every stratum gets
  `max_cycles = 2` (the same mechanism `axiom replay` uses to terminate on
  its own), `max_loop_iterations` is capped at 10,000, `cycle_timeout_ms` at
  50ms, and the whole run happens on a background thread with a 500ms
  wall-clock deadline the harness itself enforces — if a run doesn't finish
  in time, that iteration's thread is abandoned rather than letting one
  pathological input stall the fuzzer. The goal is catching panics on
  execution, not measuring how long a run takes. Consequently much slower
  than the other two (roughly 10-100 exec/s against fuzz_parse's 13,000+ —
  real thread spawns, a real tokio runtime, real sleeps per cycle), which is
  why it gets the same wall-clock time budget as the others in CI rather
  than the same iteration count. A program declaring any `tcp://` channel is
  skipped outright before it reaches `Runtime::start()` — found to be
  necessary, not just cautious: `fuzz/seeds` (this target's own corpus, per
  `ci.yml`/`nightly-fuzz.yml`) contains two real, type-checking `tcp://`
  programs, and libFuzzer always runs a target once over every corpus entry
  before mutating, so without this skip every single invocation of this
  target — including the 120s-per-PR job — was unconditionally opening real
  `TcpListener`/`TcpStream` sockets (with a real TLS handshake) on
  `127.0.0.1:7001`/`0.0.0.0:7001`, contradicting the very claim this
  paragraph makes below. This harness never sets `trace_mode`, so no disk
  I/O either; `tcp://` is the only real-I/O surface `Runtime::start()`
  reaches under this config.

Still not fuzzed: long-running/steady-state execution (every run is capped
at 2 cycles per stratum — a bug that only manifests on cycle 50 wouldn't be
caught this way), the GPU/quantum/JIT backends beyond what parsing alone
reaches, and network I/O on `tcp://` channels — the latter now enforced by
`fuzz_execute`'s own skip above, not just documented as out of scope. Those
three remain covered by
`tests/determinism.rs` and the rest of the test suite, not by fuzzing.

## Found by fuzzing

Three parser crashes below were found by the fuzzer actually crashing on a
generated input. A fourth, in the runtime rather than the parser, wasn't —
it surfaced while designing `fuzz_execute`'s safety bounds (reasoning
through "what could make an execution run outlive its deadline" surfaced
it), not from a crash the fuzzer produced. Said plainly rather than folded
in as if it were the same kind of finding: it's a real bug either way, but
it was found by building the harness, not by running it.

All three parser crashes were genuine stack-overflow crashes in the shipped parser,
reproducible on a plain `cargo build --release` binary with a hand-crafted
`.ax` file — not fuzzer artifacts. `axiom check` on any of these before the
fix listed below terminated the process (`STATUS_STACK_OVERFLOW`) instead of
reporting a parse error. All three are recursive-descent parsing functions
with no depth limit, plus one round of retuning the fix itself:

1. **Expression nesting.** `(((((...1...)))))` — every `(` in
   `parse_primary_expr` recurses back into the full expression grammar with
   no bound. Same for list-literal nesting, `[[[[[...1...]]]]]`, through
   `parse_list_literal`.
2. **Block nesting.** `if true { if true { if true { ... } } }` — `read_block`
   and `parse_if`/`parse_while`/`parse_for`/`parse_meta` recurse into each
   other with no bound.
3. **Type nesting.** `list<list<list<...<number>...>>>` — `parse_type_name`
   recurses on its own `list<...>` case with no bound.

Fixed by adding a depth counter to `Compiler` (`expr_depth`/`block_depth`/
`type_depth`) and erroring with a clear message (`"...nested too deeply
(limit N)"`) once exceeded, at the single choke point each recursion actually
goes through (`parse_expr_with_pos`, `read_block`, `parse_type_name`) — the
same shape as `runtime.rs`'s pre-existing `MAX_CALL_DEPTH`/`CallDepthGuard`
for interpreter recursion, applied to the parser.

**The first fix was insufficient, and fuzzing is what caught that too.** The
initial depth limit (256) was verified safe on a plain release build — a
hand-crafted 100,000-deep input correctly produced the new parse error
instead of crashing. But re-running the fuzz targets (compiled with
AddressSanitizer, `cargo-fuzz`'s default) against the *same* fix still found
a crash: ASan's redzone instrumentation inflates every stack frame well past
what a plain build uses, so 256 levels of recursion — several hundred stack
frames once you count every function in each precedence/block/type level —
already overflowed the smaller effective stack *before* the counter reached
256. Bisected empirically (50/64/100/200/250/300/500/1000-deep inputs against
the ASan binary) and lowered all three limits to **64**, then re-verified
clean up to 10,000-deep nesting under both the plain and ASan builds. 64 is
still far beyond anything a real `.ax` program needs — this is a safety
margin, not a usability constraint.

Regression tests for these (three crashes plus the limit-retune) are in
`tests/tests_compiler.rs`: `deeply_nested_parentheses_are_rejected_not_stack_overflowed`,
`deeply_nested_list_literals_are_rejected_not_stack_overflowed`,
`deeply_nested_blocks_are_rejected_not_stack_overflowed`,
`deeply_nested_list_types_are_rejected_not_stack_overflowed` — these run
under plain `cargo test`, no fuzzing toolchain required, so the fix stays
pinned even for contributors who never run `cargo fuzz`.

### Runtime: an unbounded `parfor` range

`numeric_bounds` (`runtime.rs`) rejects non-finite loop bounds and anything
outside ±2^53, but a range comfortably inside that window can still be
enormous: `parfor i in 0..9_007_199_254_740_992 { }` is a legal,
type-checked program, and `execute_parallel_loop` would hand rayon that
entire range with no ceiling — unlike `while`, which already has
`max_loop_iterations` as a backstop. This is a real resource-exhaustion gap
in the shipped interpreter, not a fuzz-harness-only concern: any `.ax`
program, adversarial or just buggy, with a large enough `parfor` range could
hang or exhaust memory. Fixed with a fixed structural ceiling,
`MAX_PARFOR_RANGE = 10_000_000` — deliberately not a configurable
`RuntimeConfig` policy the way `max_loop_iterations` is, because unlike a
`while true` supervisor loop, a `parfor` has no legitimate "run forever" use
to preserve; it's inherently meant to be a finite batch. Regression tests:
`runtime::tests::parfor_range_over_the_safety_limit_is_rejected` and
`..._within_the_safety_limit_runs`.

## Current status

`fuzz_parse` and `fuzz_typecheck` ran clean (zero crashes) for 240 seconds
each after the parser fix — 1,249,514 and 1,320,439 executions respectively.
`fuzz_execute` ran clean for 180 seconds after the `parfor` fix — 4,230
executions, far fewer than the other two because it's genuinely running
programs (real threads, a real tokio runtime, real sleeps per cycle) rather
than just parsing bytes. All three seeded from every bundled `.ax` example
under `examples/` (mirrored into `fuzz/seeds/` as it's added — a stale
seed count here was itself found and fixed once, so this is deliberately
phrased not to need updating every time an example is added), plus a
handful of synthetic seeds targeting specific constructs (quantum gates,
`set_target`, string escapes, unary operators) with no example counterpart,
plus libFuzzer's own coverage-guided mutation. That
is evidence the current fixes hold under the same conditions that found the
original bugs, not a claim that no crash will ever be found again —
fuzzing finds problems, it doesn't prove their absence beyond what's been
run.

## Reproducing this yourself

Requires a nightly toolchain (`cargo-fuzz` needs `-Z` flags stable Rust
doesn't have) and `cargo install cargo-fuzz`:

```powershell
rustup toolchain install nightly
cargo install cargo-fuzz
cargo +nightly fuzz run fuzz_parse -- -max_total_time=60
cargo +nightly fuzz run fuzz_typecheck -- -max_total_time=60
cargo +nightly fuzz run fuzz_execute -- -max_total_time=60
```

Each command above auto-creates and uses its own scratch corpus at
`fuzz/corpus/<target>` (gitignored) with no bundled seeds. To fuzz starting
from the bundled `.ax` examples in `fuzz/seeds/`, pass it as a *second*
positional directory, after an explicit scratch corpus — **not** as the only
one:

```powershell
mkdir fuzz/corpus/fuzz_parse -Force
cargo +nightly fuzz run fuzz_parse -- -max_total_time=60 fuzz/corpus/fuzz_parse fuzz/seeds
```

libFuzzer treats the *first* directory argument as the writable corpus it
saves newly-discovered inputs into, and any further ones as read-only extra
seeds. Passing `fuzz/seeds` alone (as an early version of this exercise
briefly did, before the mistake was caught and reverted) makes libFuzzer
treat the committed seeds directory itself as the writable one — it will
write thousands of generated files directly into a directory `git status`
tracks. If that ever happens, `git checkout -- fuzz/seeds/ && git clean -fd
fuzz/seeds/` restores it.

**Windows-specific note**: `cargo-fuzz`'s default sanitizer (AddressSanitizer)
needs `clang_rt.asan_dynamic-x86_64.dll` on `PATH` at *run* time — the build
succeeds without it, but the binary exits immediately with
`STATUS_DLL_NOT_FOUND`. It ships with Visual Studio's "C++ AddressSanitizer"
optional component (`VC\Tools\MSVC\<version>\bin\Hostx64\x64\` under your VS
install); add that directory to `PATH` for the session, or pass
`--sanitizer none` to `cargo fuzz run`/`build` to skip ASan entirely (still
catches the crashes above — they're stack overflows, not memory-safety bugs
ASan specifically detects — just without the extra instrumentation).

A crash, if one is found, is written to `fuzz/artifacts/<target>/`. Minimize
it and turn it into a regression test the same way the ones above were
made — in `tests/tests_compiler.rs` for parser/type-checker crashes, or in
`runtime.rs`'s own `mod tests` for execution crashes — rather than just
re-running fuzzing until it happens to pass.

## Scope, stated precisely

- Covers: `Compiler::compile` and `TypeChecker::check_program` — parsing and
  static checking, on arbitrary byte input, must not panic or crash. Also, as
  of `fuzz_execute`, a bounded execution (2 cycles per stratum, capped loop
  iterations, a 50ms cycle timeout) of anything that parses and type-checks
  — must not panic or crash, though a bug that only manifests after more than
  2 cycles would not be caught this way.
- Does not cover: long-running/steady-state execution beyond 2 cycles, the
  GPU/quantum/JIT backends beyond what parsing alone reaches, network I/O on
  `tcp://` channels, or anything the type checker accepts but the
  interpreter later misuses in a way that isn't a crash (a different class
  of bug, covered by ordinary tests and [DETERMINISM.md](DETERMINISM.md),
  not this exercise).
- **This is now actually continuous, not just documented as such.**
  `.github/workflows/ci.yml` runs all three fuzz targets for 120 seconds
  each, on every push and pull request, on `ubuntu-latest` (Linux needs none
  of the Windows ASan-DLL workaround above — ASan just works there). A crash
  fails the job and uploads the reproducer as a build artifact. 120
  seconds/run is a floor, not a ceiling: it catches regressions on every
  change; it is not a substitute for the longer local soaks (minutes, not
  seconds) that found the bugs above in the first place. The same workflow
  also runs `cargo test` on every push/PR across the default and
  `quantum,jit` feature sets (`gpu` is excluded — `cust` needs a CUDA
  toolkit to link against, which hosted runners don't have; see the
  workflow file's comment).
- **A separate soak runs nightly, at the scale that actually found bugs.**
  `.github/workflows/nightly-fuzz.yml` runs all three targets for 20 minutes
  each, once a day (`workflow_dispatch` also available for an on-demand
  run), seeded from the growing corpus rather than starting cold each time.
  120 seconds/PR is a regression floor; this is the soak — the same order of
  magnitude (minutes, not seconds) as the local runs that found the four
  bugs documented above, run continuously instead of only when someone
  remembers to do it by hand.
