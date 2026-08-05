# Deterministic replay: what is actually guaranteed

This document states precisely what `axiom replay` guarantees, why, and — just as
important — where the guarantee stops. It exists because "deterministic replay" is
an easy thing to claim and a much harder thing to make true; this is the audit
trail for that claim, not just the claim itself.

Two real bugs were found and fixed while writing this document (see "Found while
building this proof" below). That is the point of writing it down formally instead
of leaving the claim as a comment in `trace.rs`: a precise claim is falsifiable, and
trying to falsify it is what found the bugs.

## Claim 1 — `receive` cannot deadlock

**Statement:** no Axiom program can deadlock through channel operations. A
stratum's `receive` never waits for another stratum, a message, or any external
event; it always completes immediately.

**Why:** `receive` (`src/runtime.rs`, `mailbox_pop`) pops from a `VecDeque` behind a
`Mutex` and returns whatever is there `Option`-wrapped. When empty, it falls back
to the channel's declared type default (`Type::Number` → `0`, etc.) — not a wait.
There is no code path in which evaluating `Stmt::Receive` blocks on anything other
than briefly acquiring that mutex (held for the duration of a `VecDeque` pop, never
across an `.await`, never nested with another stratum's mutex in a way that could
cycle). Classic deadlock requires a cycle of tasks each waiting for a resource held
by the next; with no waiting at all, no such cycle can form.

This is a structural property of the current implementation, not a runtime
invariant that could be silently violated by a specific program — there is nothing
a `.ax` program can write that introduces a wait into `receive`.

*(Scope note: this is about channel operations specifically. A `while` loop
without a yield point could still monopolize a worker thread — see CHANGELOG 0.5.0
and 0.5.1 for the real, separate problems that were and are being fixed there.)*

**Verified past `receive` itself, too.** A dedicated audit checked every one
of `runtime.rs`'s `.lock()` call sites (across ~8 distinct mutexes: `env`,
`functions`, each channel's mailbox, `metrics.last_error`, and a few
always-uniquely-owned function-local ones) for the broader deadlock class
this claim depends on — lock-order inversion, where two code paths could
acquire the same two mutexes in opposite orders. (The exact count of call
sites has never stayed still for long — it was 61 at the time this claim
was first written, not the 63 stated then, and stands at 68 as of this
sentence — so it's deliberately left uncounted here rather than restating a
number a future change will immediately make stale again; every site since
this audit was written follows the same discipline documented in
`runtime.rs`'s own module doc comment on lock-poison recovery.) It found
exactly one place in the whole file where two mutexes were held at once
(`publish_runtime_introspection`, nesting `metrics.last_error` and every
channel's mailbox lock inside a lock on `env`) — always in the same fixed
order, so it never actually deadlocked, but removed anyway rather than left
as a landmine for a future change (see CHANGELOG 0.5.8). `mailbox_pop`/
`mailbox_push` themselves were confirmed to never hold any other lock at the
same time, in any code path — the single-mutex property Claim 1 relies on.

## Claim 2 — replay reproduces the exact same run

**Statement:** given a trace recorded from a real run of program P, `axiom replay`
on that trace reproduces the same sequence of computed values and `print`s that P
actually produced, for every task (each stratum, and each `spawn`/`parfor`-created
child), independent of the real thread/task scheduling that produced the original
run.

**Why:** an Axiom program's computed values are a pure function of three things:

1. the constants and expressions written in its own source,
2. its own persistent and local state, and
3. exactly three externally-supplied inputs: what a `receive` returns, the outcome
   of a quantum `measure()`, and `now_ms()`.

If (3) is captured completely and replayed in the same order per task, (1) and (2)
are fully determined — they involve no other source of variation. This was
verified, not assumed:

- **Randomness**: the *only* call to a random number generator anywhere in the
  codebase is `rand::thread_rng()` in `QuantumSnapshot::measure`
  (`src/runtime.rs`) — exactly the one place already routed through
  `trace::measure_outcome`. (A second, standalone `rand` call used to exist in
  a disconnected `src/quantum.rs` module — a duplicate quantum simulator
  unreachable from any `.ax` program, see CHANGELOG 0.4.0/0.5.0 — removed
  entirely in 0.5.16 once found to have zero callers anywhere outside its own
  tests. One fewer thing this claim needs to reason about, not just one fewer
  exception to state.)
- **Wall-clock reads**: every other `Instant::now()`/`SystemTime::now()` in the
  codebase is either a benchmark timer (`axiom bench`, not program-observable), or
  feeds a metric already excluded below (`last_cycle_ms`), or *is* the `now_ms()`
  implementation itself (`trace::now_ms_value`), which is already routed through
  the trace.
- **Hash iteration order**: `HashMap`/`HashSet` iteration order is randomized per
  process in Rust by default, which would be a silent, real source of
  nondeterminism if the interpreter ever iterated one in a way that reached
  program-observable output. Scoped precisely: this claim is about a *running*
  `.ax` program's computed values and `print`s (what `axiom replay` promises to
  reproduce), not about `axiom check`/`axiom run`'s own compile-time diagnostic
  text — a type error's exact wording is not something a `.ax` program can
  observe or branch on, so it sits outside what Claim 2 actually promises, even
  though the two bugs below were found in files this claim's audit covers. It
  was audited (every `.iter()`/`.into_iter()` in `runtime.rs`, `compiler.rs`,
  `type_checker.rs`) and no case reaches *program*-observable output:
  variable/function/struct lookups are always by-key (order-independent);
  struct fields and function parameters are `Vec`s, not maps, so declaration
  order is preserved; the one HashMap iteration that exists
  (`RuntimeMetrics::snapshot`) is sorted by name immediately after, and only
  feeds CLI/library introspection, never a `.ax` program's own logic;
  `axiom graph`/`axiom doctor` build their channel topology into a `BTreeMap`
  (`main.rs::build_channel_graph`), not a `HashMap`, specifically so producer/
  consumer listings sort by channel name regardless of hash seed.

  That said, the first version of this claim overstated what its own audit had
  checked, and was wrong twice over — both times in `type_checker.rs`, both
  found only by running the compiled CLI repeatedly against the same file
  rather than trusting a single `cargo test` process (one process = one hash
  seed = the flaw is invisible there by construction):
  - **`check_struct_recursion`** (fixed in 0.5.39/round 20) iterated
    `self.structs.keys()` directly to walk each struct for cycles; which
    struct's name opened a reported cycle's error message varied run to run.
    Fixed by sorting the names first.
  - **`check_declared_type_references`** (added in 0.5.39/round 20 as a new
    check, but with the identical unsorted-iteration flaw already present at
    the moment it was written — found immediately after by the audit that
    produced this note) iterated `self.structs`/`self.functions` directly and
    returned on the first bad reference found; with two or more struct or
    function declarations each naming an undeclared type, which one's error
    was reported varied run to run. Confirmed empirically: 20 consecutive real
    `axiom check` invocations of a file with two bad structs split 12/8
    between the two possible messages (and the same shape for two bad
    functions) before the fix, 20/0 after. Fixed the same way, sorting both
    key lists first.

  Both are compile-time-diagnostic bugs, not violations of Claim 2 itself as
  precisely stated above — but both are exactly the class of bug this
  paragraph exists to rule out in general, so both are recorded here rather
  than only in CHANGELOG, and the audit is re-affirmed against the current
  code as of this update: as of 0.5.39, no other `HashMap`/`HashSet`
  iteration in `runtime.rs`, `compiler.rs`, `type_checker.rs`, `jit.rs`,
  `trace.rs`, or `main.rs` reaches either program-observable output or
  compile-time diagnostic text without first going through a `Vec`/`BTreeMap`/
  sorted intermediate — checked by grepping every `.keys()`/`.values()`/
  `.iter()`/`.into_iter()` site touching a `HashMap`/`HashSet` in `src/*.rs`
  and tracing each one to either a by-key lookup, an insert-only use, an
  order-independent fixed-point computation
  (`TypeChecker::compute_function_requirements`), or a sorted output.

## What replay does *not* cover

Stated precisely, not hand-waved, because an unstated boundary is worse than none:

- **Introspection builtins** — `channel_depth()`, `channel_dropped()`,
  `channel_has_data()`, `last_cycle_ms()`, `cycle_count()`, `active_spawns()`,
  `last_error()`, `has_error()`, `restart_count()`, `timeout_count()`,
  `failure_count()` — read live runtime state that depends on real concurrent
  timing. A program that branches its *logic* on one of these is outside the
  guarantee for that branch. (This was already documented before this
  exercise; restated here for completeness. `has_error()` added to this list
  by a later audit: it reads the exact same live `metrics.last_error` mutex
  as `last_error()` (`src/runtime.rs`, both fed by `__axiom_last_error` via
  `publish_runtime_introspection`) — coarsened to a boolean, but sourced from
  the identical untraced state, so it inherits the identical gap.
  `cycle_count()` added by a still later audit of STDLIB.md itself: it's fed
  by the same `metrics.cycles_started` counter as `last_cycle_ms()`, which
  was already correctly listed here, so its own omission from this list was
  a documentation gap, not a different actual guarantee. The
  remaining introspection builtins not in this list — `period_ms()`,
  `stratum_name()`, `is_supervised()`, `timeout_enabled()`, `timeout_ms()`,
  `restart_policy_name()`, `mailbox_policy_name()`, `observability_enabled()`
  — read config fixed at stratum declaration time, not live state, so they
  really do replay identically and are correctly excluded.)
- ~~**`spawn` admission near the configured limit.**~~ **Fixed.** Whether a
  `spawn` statement succeeds or fails with `"Spawn limit reached"` used to be
  decided purely by a live atomic compare-and-swap against `active_spawns`
  (`src/runtime.rs`), which reflects how many previously spawned tasks have
  actually finished by real wall-clock time — not something the trace
  recorded, so a program spawning near `RuntimeConfig::max_spawn_tasks`
  (default 256) could see a different admit/reject outcome on replay than it
  did live. A fourth traced event kind, `spawn_admit`
  (`trace::spawn_admit_outcome`), now records the boolean outcome of every
  spawn admission decision and forces the same outcome on replay regardless
  of the live counter's state. Regression tests:
  `runtime::tests::replayed_spawn_rejection_overrides_a_live_counter_that_would_admit`
  and `..._admission_overrides_a_live_counter_already_at_the_limit`.
- **Interleaving of concurrent tasks' output.** `spawn` children and `parfor`
  iterations are genuinely concurrent with their parent and with each other. Each
  one's *own* sequence of values is guaranteed faithful — but the *relative order*
  in which two different concurrent tasks' `print`s land in the shared stdout
  stream is a real-scheduling artifact, not something the trace records or
  replay reproduces. Comparing raw interleaved stdout across two replays of a
  program using `spawn`/`parfor` is not a valid way to check this guarantee; see
  `tests/determinism.rs` for how it's actually checked (per-task value sets,
  not raw byte order).
- **`gpu_kernel "sum_reduce"` is not traced at all, and is not even
  deterministic against itself.** `execute_gpu_kernel` (`src/runtime.rs`) calls
  straight into `gpu.rs`/CUDA without going through `crate::trace::*` the way
  `receive`/`measure`/`now_ms`/`spawn_admit` do — so it always re-executes
  live, on both the original run and every replay. For `vector_add`/
  `vector_mul`/`saxpy` this is harmless (the GPU kernel is a pure,
  bit-reproducible function of its inputs — `saxpy`'s one real divergence
  from the CPU fallback, an `nvcc` FMA-fusion rounding difference, was found
  and fixed; see SECURITY.md). `sum_reduce` is different: its CUDA kernel
  combines per-thread partial sums via `atomicAdd`, whose combination order
  is unspecified and varies between launches. Confirmed on real hardware —
  three consecutive calls with the *same* input gave three different
  results (found by a fresh adversarial audit hunting specifically for "two
  paths that should agree, silently don't"; this is a stronger claim than
  the already-accepted GPU-vs-CPU reduction-order tolerance in
  `gpu.rs`'s own tests, since here the GPU disagrees with *itself*). A
  program branching on a `sum_reduce` result can therefore observe a
  different value on replay than it computed live. Not fixed: forcing a
  fixed reduction order would cost real GPU throughput for a correctness
  guarantee this kernel doesn't otherwise promise (float addition already
  isn't associative, so "the" correct sum is itself order-dependent) —
  stated here precisely rather than silently assumed to be covered.
- **An entangled qubit received over a channel during `--trace record` replays
  back disentangled, with no diagnostic at replay time.** `QuantumValue`'s
  `Serialize` impl (`src/runtime.rs`) deliberately refuses to serialize a qubit
  whose `register_size() > 1` (one from `bell_pair()`), since round-tripping it
  through `Deserialize` would rebuild a private `Arc` per qubit and silently
  sever it from its register partner — entanglement cannot cross a
  serialization boundary in this representation. But `trace::receive_value`
  (`src/trace.rs`) calls `serde_json::to_string(event)` on every `receive`
  unconditionally, for any channel type, including plain in-memory ones that
  never serialize on the live path at all. So receiving half of an entangled
  pair over *any* channel while recording a trace hits this refusal, and the
  failure is reported once via `report_write_failure`'s single stderr line —
  the live run itself is unaffected (it already had the real value before the
  serialize attempt). On replay, that gap in the trace file means
  `TraceReplayer::next` returns `None` for that event, `receive_value` falls
  back to `default_value_for_type(Type::Qubit, ...)` (`src/runtime.rs`), and
  the stratum silently gets a fresh, unentangled `|0⟩` instead — with zero
  diagnostic at replay time, potentially in a different process/session than
  the one that printed the original warning. Not fixed: qubit entanglement is
  fundamentally incompatible with per-value serialization as this runtime
  represents it (a `qubit` channel's whole point is passing shared quantum
  state between strata, and there is no way to serialize "shared state" without
  either flattening the whole register — a larger representation change — or
  accepting the disentanglement this note describes). Programs that route
  entangled qubits through channels should not rely on `--trace`/replay for
  them; `qubit_register_size()` can be used to detect this case at runtime if
  needed.

## Found while building this proof

Writing this document meant trying to construct a case that would break the
claim, not just restating it. Two real defects surfaced this way, both fixed as
part of this work:

1. **A top-level (persistent) `let` calling `receive`/`measure()`/`now_ms()` was
   silently untraced.** Per SPEC.md's "State model," a top-level `let` in a
   stratum body is evaluated exactly once, during bootstrap
   (`Runtime::initialize_stratum_state` → `reset_runtime_state`). That bootstrap
   call ran *before* the stratum's task — and its trace scope — existed, so
   `current_trace()` was unconditionally `None` at that point. The single
   evaluation was live-sampled but never recorded; on replay it was silently
   re-sampled live instead of reproducing the original, independently on every
   separate replay invocation (so two replays of the same trace could print
   different frozen values). Fixed by constructing the trace context before
   `initialize_stratum_state` and wrapping that call in
   `trace::with_trace_sync`. Regression test:
   `tests/determinism.rs::frozen_top_level_measurement_is_traced_and_replays_the_recorded_value`.
2. **The first version of this test suite asserted something never actually
   promised** (raw byte-identical stdout across a run using `spawn`) and failed
   intermittently as a direct result — which is what surfaced defect #1 above.
   Corrected to check per-task value sets instead, as described in "What replay
   does not cover."
3. **A `spawn` child on the final cycle of a bounded run could be silently
   dropped before it ever produced output — live or replayed.** `Runtime::start`
   only awaited each stratum's own cycle-loop task; `spawn`-created tasks are
   detached and were never tracked or awaited. With a cycle limit (`axiom
   replay`'s limit, computed from the trace, or a test's
   `RuntimeConfig::max_cycles`), the stratum loop's own `break` on the final
   cycle happens with no further `sleep_until` to give that cycle's
   freshly-spawned child any chance to be polled — so whether it ran to
   completion before the runtime was dropped (aborting it) was a genuine
   scheduling race. Confirmed by execution: replaying one fixed trace file
   twice back to back printed a *different number* of measurements each time,
   not just a different order — the strongest possible violation of Claim 2,
   since the two replays of the identical input disagreed on how much output
   even existed. Fixed by having `Runtime::start` wait (bounded, 5s) for the
   shared `active_spawns` counters to drain to zero after every stratum's own
   task finishes, before returning. Regression test (already existed, now
   reliably green instead of ~20% flaky):
   `tests/determinism.rs::concurrent_spawn_children_preserve_the_value_set_not_the_interleaving`.

## Evidence

- `src/trace.rs` unit tests: trace read/write round-tripping, per-task replay-key
  derivation (`indexed_child` is stable under concurrent, out-of-order calls;
  `child` is sequential-safe), forced quantum collapse.
- `tests/determinism.rs` integration tests, run against the real compiled binary:
  - a single task's replay is byte-identical across invocations,
  - concurrent `spawn` children preserve their value set across invocations
    (explicitly *not* raw bytes — see above),
  - the frozen-top-level-measurement regression above.

## Reproducing this yourself

```powershell
cargo test --test determinism
cargo run -- run examples/supervised_pipeline.ax --trace trace.jsonl
# Ctrl+C after a few seconds
cargo run -- replay trace.jsonl examples/supervised_pipeline.ax
```
