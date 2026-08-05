# Changelog

## 1.0.0

The first stable release, after 26 rounds of adversarial auditing (0.5.18
through 0.5.45), a hand-built real application exercise (the monitoring
pipeline in `examples/monitoring_pipeline.ax`, 0.5.44) that found a bug no
audit round had, and a dedicated final-readiness pass (0.5.45) that swept
the least recently scrutinized code and re-checked every previously
"known, accepted" limitation for whether it was still actually true.

**What 1.0.0 means here, precisely, so it isn't just a label:** the core
language and runtime — strata, typed channels, mailbox policies,
supervision (restart policies, cycle timeouts), observability, `axiom
check`/`run`/`replay`/`inspect`/`graph`/`doctor` — is the part this version
number is a commitment about. A breaking change to that surface gets a
major version bump from here on, not a silent behavior change under a 0.x
banner. What 1.0.0 is deliberately *not* claiming: the optional, explicitly
feature-gated advanced targets (`--features gpu`, `--features quantum`,
`--features jit`) keep whatever maturity label they already carried
honestly before this release — `jit` remains explicitly experimental
(PERF_GUIDE.md), quantum support remains real but marked experimental in
SPEC.md, and GPU execution remains real but slower than the CPU fallback at
every measured size (PERF_GUIDE.md). Calling those "1.0-stable" alongside
the core would be exactly the kind of overclaim this project's whole audit
history has tried not to make. Also still true and stated precisely rather
than hidden: CI (`ci.yml`/`nightly-fuzz.yml`/`release.yml`) has never
executed on real GitHub-hosted infrastructure, since this repository has no
remote yet — everything in it has been verified by the equivalent commands
run locally, not by the workflows themselves.

No code changes in this entry beyond the version number itself; see 0.5.45
directly below for the audit round that preceded this release, and every
earlier entry for the full history that led here.

## 0.5.45

Round 26, prompted by a concrete question: is this ready to call a final
release? Two things follow from taking that question seriously instead of
asserting it: sweep every area the recent audit rounds spent less time in
(jit.rs and gpu.rs got far less scrutiny than runtime.rs/type_checker.rs/
compiler.rs across rounds 10-25), and revisit every "known, accepted
limitation" already on record to ask, specifically, "is this one still
actually unfixed, or did it quietly get fixed and the docs never caught up."
Both angles found real things.

**Two real bugs, found by two parallel fresh audits of `jit.rs`/`gpu.rs`
(the least recently audited files) and `STDLIB.md` against the actual
builtin implementations:**
- **`gpu.rs`'s process-wide GPU mutex used `.lock().unwrap()`, contradicting
  the module's own documented guarantee** ("a flaky driver never crashes the
  interpreter — it just gets slower for that one call"). A panic anywhere
  inside the locked section — not just a CUDA driver error, a host-side
  allocation panic from an oversized kernel input would do it too — poisons
  the `Mutex` permanently; every subsequent `gpu_kernel` call, from any
  stratum, for the rest of the process, would then panic on this same
  `.unwrap()` instead of falling back to CPU math as promised. Fixed with
  `.unwrap_or_else(|poisoned| poisoned.into_inner())`, the same idiom every
  other `Mutex::lock()` in this codebase already uses.
- **`jit.rs`'s `compile_function` returned a raw `*const u8` into a
  `Box<CompiledFunction>` that a same-named recompile would later drop,
  silently dangling.** Checked every call site, including every test: none
  of them — not one — ever read the pointer value, only `.is_ok()`/
  `.unwrap()`'d the `Result`. Real execution always goes through
  `execute_compiled`'s bytecode interpreter, looked up by name, never
  through this pointer. Changed the return type to `Result<(), String>`,
  removing the hazard outright instead of just documenting it, with zero
  loss of real functionality.
- **`STDLIB.md`'s replay-determinism caveat listed 9 replay-safe and 10
  not-covered runtime builtins — 19 of the 20 number/string/bool builtins,
  missing `cycle_count()` from either list.** It's fed by the same
  `metrics.cycles_started` counter as `last_cycle_ms()`, already correctly
  listed as not-covered, so its omission was a classification gap, not a
  different actual guarantee. Added to both `STDLIB.md` and `DETERMINISM.md`.

**Two real documentation-vs-code mismatches, found while revisiting
`SECURITY.md`'s "known, accepted limitations" one by one instead of
assuming the list was still current:**
- **A `tcp://` listener bind-failure limitation that was already fixed in
  0.5.38 (round 19) was still listed as open.** Confirmed empirically, not
  just by re-reading: two strata in one process and two separate real
  `axiom.exe` processes both claiming the same port both now fail the whole
  `axiom run` fast with one clear error and a non-zero exit code — not the
  silent-forever-idle behavior the stale bullet described. Reworded as a
  closed item.
- **No test combined a real Rust panic with an active trace end to end** —
  reasoned about and found correct by a prior audit, but never actually
  exercised. Added `tests/determinism.rs::recording_a_real_panic_and_
  restart_cycle_replays_identically`: a stratum indexes past a fixed-size
  list every 4th cycle while `--trace` records, and replaying that trace
  twice is byte-identical, with every recorded line still parsing as JSON
  despite the panic.

**One more real gap closed while re-examining `SECURITY.md`'s remaining
items for whether "not fixed, not reachable from real `.ax` source" still
meant "not worth fixing":** `ensure_value_matches_type`'s struct check
compared only the struct's *name*, never its fields — a `Value::Struct`
with the right name but a wrong-typed or missing field sailed through
undetected. Unreachable from real `.ax` source today (the type checker
already rejects a mismatched struct literal before a `Value::Struct` can be
built), but genuine defense-in-depth for a hand-built AST fed to the runtime
directly. Deepened to check every declared field recursively, matching the
existing list-element recursion right above it. 3 new regression tests
constructing mismatched `Value::Struct`s by hand.

4 new regression tests total (`runtime.rs` x3, `tests/determinism.rs` x1;
verified via `git diff | grep -c '#\[test\]'`). Full default test suite: 141
tests (137 run, 4 ignored, +4 vs 0.5.44's baseline once the new determinism
test is counted). `--features quantum,jit`: 152 run. `--features gpu`
(library tests, run on real CUDA hardware): 141 run, including
`saxpy_gpu_and_cpu_paths_agree_bit_for_bit` and the vector-kernel suite,
confirming the mutex fix didn't disturb real GPU execution. `--features
full`: 152 run. All green. `clippy --all-targets --release -- -D warnings`
clean across default, `quantum,jit`, `gpu`, and `full`. `cargo machete` and
`cargo audit` clean (the one informational `bincode` warning, unchanged and
already accepted).

## 0.5.44

A different kind of testing this round: instead of another adversarial audit
pass over existing code, a real (if small) application — a two-service
latency monitor feeding a rolling-average health score into an alerting
stratum with hysteresis — built by hand as a genuine user would, to surface
ergonomics/usability friction that a fuzzer or a static sweep can't find
(there's nothing "wrong" to detect: the program compiles, type-checks, and
runs; it just quietly never does what its author obviously intended).

**A real bug in `axiom doctor`'s frozen-`let` detector, found because the
tool missed it on the first real program that hit it.** SPEC.md documents
that a top-level `let` in a stratum body is persistent state — evaluated
once at startup, never again — and warns that `axiom doctor` "reports this,
including transitively" whenever such a `let`'s initializer depends on data
that changes every cycle. It does, but only for one of the two ways data
changes every cycle: `collect_doctor_warnings`'s `varying` set was seeded
exclusively from `collect_received_vars` (variables written by `receive`),
with no equivalent for the *other* idiom SPEC.md itself teaches two
paragraphs earlier as the canonical accumulator pattern — `let count = 0;
count = count + 1`. A `let` deriving from an assignment-based counter like
that (`let tick = 0; tick = tick + 1; let latency = 15 + tick`) froze at its
first-cycle value exactly like the `receive`-derived case, but produced zero
warnings from `axiom doctor` — confirmed directly: a hand-built pipeline
using this exact shape reported "No structural warnings detected" from
`doctor` while printing a frozen, wrong value every cycle for the entire
run. Fixed by adding `collect_reassigned_vars` (same recursive traversal
shape as `collect_received_vars`, seeded from `Stmt::Assign` targets instead
of `Stmt::Receive` targets) and folding it into the same `varying` set
before the existing transitive-freeze check runs. 1 new regression test
(`main.rs`): a stratum with an assignment-based counter and a derived `let`
now correctly produces exactly one frozen-state warning, naming the derived
variable, matching the existing `receive`-based test's shape.

The hand-built pipeline itself (not part of this repo; a scratch exercise)
also surfaced two non-bug ergonomics findings worth recording for future
documentation work: `list<T>` has no append/growth/concatenation operation
at all — only literal construction via `[...]` — forcing any sliding-window
or accumulator pattern to use a manually-shifted set of persistent scalars
instead of a real list; and `axiom run prog.ax > log.txt 2>&1`, the natural
way to capture all output, produces a genuinely garbled file on this
platform because observability logging (stderr) and a program's own `print`
(stdout) are two independently-buffered, independently-locked streams whose
flushes can interleave at arbitrary byte boundaries once merged by shell
redirection — each stream is individually always well-formed, confirmed by
redirecting them separately.

**Also this round: the pipeline itself, pushed further and bundled.** After
the doctor fix, the exercise continued into territory none of rounds 1-24's
audits had exercised end to end at once: a `struct`-typed value sent over a
real `tcp://` connection (the one bundled `tcp://` example, `job_pipeline.ax`,
only ever sends a bare `number`), `keep_latest` under a genuine producer/
consumer rate mismatch (verified both that `axiom doctor` warns without it
and stays silent with it, and that the runtime actually keeps only the
latest value rather than growing unbounded), and `parfor` over real
threshold-dependent data rather than a bare `print i`. All three worked
correctly on the first real run — no new runtime bug. Assembling all of it
into one program surfaced the *same* frozen-let trap a second time, this
time self-inflicted while adding a wraparound cursor (`let probe_index =
cursor` where `cursor` is reassigned every cycle) — caught immediately by
this round's own `axiom doctor` fix, which is exactly the point of fixing
the tool rather than just the one program that first exposed the gap. The
finished pipeline is now `examples/monitoring_pipeline.ax`, added to
`BUNDLED_EXAMPLES` (`main.rs`) and to README's "Best demos to start with":
5 strata, a struct-typed channel, a real TCP hop, `keep_latest`, `parfor`,
and a real crash-and-restart cycle, all exercised together, `axiom doctor`
clean.

1 new regression test (`main.rs`; verified via `git diff | grep -c
'#\[test\]'`). Full default test suite: 205 tests (201 run, 4 ignored).
`--features quantum,gpu,jit`: 220 tests (216 run, 4 ignored). Both green.
`clippy --all-targets --release -- -D warnings` clean. All 12 bundled
examples (including the new one) re-verified via `axiom check`.

## 0.5.43

Twenty-fourth round, a deliberate shift in shape: after 23 rounds of ad hoc
adversarial audits (six of them in a row finding a real bug each), the
question changed from "what else can we find" to "how do we make what we've
already found stick." Concretely: one focused pass through every fix
recorded in CHANGELOG.md between round 10 (0.5.29) and round 23 (0.5.42),
asking for each one "is there a structurally similar site that never got
the same treatment?" — verifying every answer empirically (a real `.ax`
program run through the real compiled CLI, not just read) rather than by
inspection alone — plus two pieces of permanent infrastructure meant to
catch future regressions automatically instead of waiting for the next
audit round to stumble onto them by hand.

**A real bug, the exact twin of round 23's `current_target` leak, in the
same five statement bodies, for a different piece of type-checker state:
`self.vars`.** Round 23 fixed `current_target` leaking forward out of a
conditionally- or asynchronously-executed body (`if`/`while`/`meta`/`for`/
`spawn`) because such a body is not guaranteed to have actually run by the
time the statement after it executes. `self.vars` — the table backing every
variable-existence check — had the identical structural exposure and was
never touched by that fix. `Stmt::If`/`Stmt::While`/`Stmt::Meta` let a
`Stmt::Let` inside the body insert permanently into `self.vars` with no
restore afterward; `Stmt::For` restored only the loop variable's own prior
binding, explicitly leaving every other new `let` to "persist after the
loop" (a deliberate design comment, reasoned as mirroring the runtime for
the common non-empty-range case, but never re-examined for the empty-range
one); `Stmt::Spawn` had the same unconditional-insert gap as `if`/`while`.
Confirmed empirically, one program per construct, all four failing exactly
the same way: `if 0 { let x = 5 }` + `print x`, `while 0 { let y = 5 }` +
`print y`, `for i in 5..5 { let s = 1 }` + `print s`, and `spawn { let z = 5
}` + `print z` all passed `axiom check` with zero diagnostic, then crashed
every single cycle at runtime with `Runtime error: Undefined variable: <name>`
— an OnError-policy restart loop forever, the identical failure signature
`current_target`'s leak produced, just for an ordinary variable instead of
the quantum/gpu gate. Fixed the same way `ParFor` already handles `vars`
(full save/restore of the whole map around the body, not just the loop
variable) for all four constructs; a variable declared *before* the block
and only reassigned inside it is unaffected, since `Stmt::Assign` never
changes a variable's recorded type in `self.vars`, and none of the 11
bundled examples or 14 `examples/basic/` programs rely on the removed
leak-forward behavior (all re-verified via `axiom check`, still clean). 5
new regression tests (`type_checker.rs`): one per leaking construct, plus
one confirming the legitimate pre-existing-variable-reassignment pattern
still type-checks.

**Everything else checked this round came back clean, verified rather than
assumed:** `check_no_duplicate_channels_within_stratum` (round 22) does no
blocking I/O and its two `HashSet`s are membership-check-only, never
iterated for output — not a twin of either the `block_in_place` sweep or the
`HashMap`-iteration-determinism sweep. `current_target`'s own round-23 fix
introduces no new `HashMap`/`HashSet` iteration. The two text-file-reading
sites fixed for a leading BOM (`main.rs` for `.ax`, `trace.rs` for
`.jsonl`) remain the only two `fs::read_to_string`/`File::open` sites for
program- or trace-controlled text in the whole of `src/`— no third site
exists to carry the same gap. `check_declared_type_references`'s coverage
was re-examined and re-tested rather than re-read: global struct fields,
global function signatures, per-stratum channel types, and per-stratum
local function signatures are all checked, including through nested
`list<list<Undeclared>>` (confirmed rejected with the correct message by a
real `axiom check` run) — no blind spot found.

5 new regression tests (`type_checker.rs`; verified via `git diff | grep -c
'#\[test\]'`). Full default test suite: 204 tests (200 run, 4 ignored).
`--features quantum,gpu,jit`: 219 tests (215 run, 4 ignored). Both green.
`clippy --all-targets --release -- -D warnings` (both feature sets, forced
rebuild via `cargo clean -p axiom --release`), `cargo audit` (same one
informational `bincode` warning), and `cargo machete` all clean. All 11
examples, the 14 `examples/basic/` programs, and all 29 fuzz seeds
re-verified via `axiom check`.

**Also this round: two pieces of permanent infrastructure, prompted by an
explicit step back from "run one more ad hoc audit round" to "make what
these rounds keep finding stick."**

- **`tests/property_fuzz.rs`**: a deterministic random-`.ax`-program
  generator that now runs on every `cargo test`, on every platform, with no
  new dependency (built on `rand`, already an ordinary dependency of the
  crate itself). It exists because `cargo fuzz run` doesn't link reliably on
  this project's primary development platform (Windows/MSVC — see
  FUZZING.md), and because round 18's own ad hoc Python generator (1,250+
  programs, found real value in the method even though that specific run
  found nothing) stopped existing the moment that session ended — a tool
  that only runs during one audit can't catch a regression introduced
  after it. Generates ~300 syntactically-varied programs from fixed seeds
  (0..N — any failure prints the exact seed that reproduces it) through the
  real `Compiler`/`TypeChecker`, plus a smaller curated set (~40) that also
  get a bounded real `Runtime` execution (a handful of cycles, no
  `tcp://`, no unbounded loops, so this stays fast and never hangs). Adds
  about 5 seconds to `cargo test`.
- **`CONTRIBUTING.md`**: states directly the pattern this whole audit cycle
  kept finding — a comment or doc asserting a guarantee that was never
  actually tested at the time it was written (`"the type checker rejects
  them"`, `"a real, checked contract"`, `MAX_CALL_DEPTH`'s own safety
  claim) — with the three clearest examples cited by round number, and one
  concrete rule: a claim without a regression test that would fail if the
  claim became false is a guess, not a guarantee. Also documents the
  "check for an unfixed twin" method this exact round used to find its own
  bug, so it isn't only discoverable by reading CHANGELOG.md's history.

## 0.5.42

Twenty-third round, three agents: one re-verified round 22's commit with a
genuine before/after comparison (reverting the fix, reproducing the bug,
restoring the fix) and swept the entire tracked repo for stray UTF-8 BOMs;
one gave `.github/workflows/release.yml` and `nightly-fuzz.yml` their first
dedicated audit this cycle (round 14 only covered `ci.yml`); one continued
the free hunt that has now found a real bug in six rounds running. Two real
bugs found and fixed — one of them a genuine static-enforcement bypass, the
most consequential type-checker finding since round 19.

**A real bug that defeated `with target quantum`/`with target gpu`'s own
"real, checked contract" — a `set_target` inside a branch that provably
never runs could still satisfy the gate for every statement after it.**
`current_target` was tracked as effectively a single mutable variable
through `check_stmt`, but conditionally-executed bodies (`if`, `while`,
`for`, `Meta`, `spawn`) never saved and restored it around their own block —
so `with target cpu` followed by `if 0 { set_target quantum }` then
`qubit()`/`measure()` type-checked with zero diagnostic, even though the
type checker itself can see the `if 0` branch can never run. Same for a
`for` loop with a statically-empty range, and — for a different reason — a
`spawn` body, which runs as its own decoupled async task on its own
timeline, not "before the next statement" the way straight-line code
would suggest. Confirmed empirically for all four shapes before the fix;
`with target gpu` + `gpu_kernel` shares the identical exposure. Fixed by
saving and restoring `current_target` around each of these bodies (`ParFor`
was already safe — `set_target` is rejected outright in its restricted
body; `TryCatch`'s `finally` is correctly left alone since it runs
unconditionally). The legitimate pattern — a bare, unconditional
`set_target` directly in a stratum's own body, changing the target for
subsequent statements — continues to work exactly as before. 4 new
regression tests.

**A real bug in CI/supply-chain hygiene, found by the first dedicated audit
of `release.yml`/`nightly-fuzz.yml` this cycle:** `nightly-fuzz.yml` had no
`timeout-minutes` on its job — the documented 20-minute fuzzing budget only
bounded the `cargo fuzz run` step itself, leaving checkout/toolchain-setup/
`cargo install cargo-fuzz`-from-source exposed to GitHub's 360-minute
default ceiling; fixed with an explicit `timeout-minutes: 45`.
`release.yml` granted `contents:write`/`id-token:write`/`attestations:write`
at workflow scope, handing every job all three even though only `publish`
needs `contents:write` and only `provenance` needs the other two — a
straightforward least-privilege violation; scoped per-job instead, each
cross-checked against the actual action's own documented permission
requirements. `nightly-fuzz.yml` had no `permissions:` block at all,
depending on unverified repo defaults; added an explicit `contents: read`.
Every action reference in both files pinned from a mutable tag (`@v4`) to
the commit SHA it currently resolves to (fetched live from the GitHub API,
not guessed), the standard supply-chain mitigation against a tag being
retargeted after the fact — except `dtolnay/rust-toolchain@stable`/
`@nightly`, deliberately left unpinned since tracking the current
stable/nightly Rust release is that action's entire documented purpose.
PROVENANCE.md's claims were re-checked against both files and found still
accurate; no divergence, no secret-leaking commands found.

**Everything else checked this round came back clean.** Round 22's two
fixes were both verified the strong way — reverting each one in turn,
reproducing the original bug, then restoring the fix and confirming it's
gone — rather than just re-reading the diff. A same-named channel appearing
in both a stratum's `input` and `output` list (not duplicated within one
list, which round 22 already rejects) turned out to be a deliberate,
working feedback-loop pattern (both resolve to the same local mailbox), not
a bug. All 98 tracked text files (`.rs`/`.md`/`.ax`/`.toml`/`.yml`/`.json`)
checked for a stray leading BOM — none found. `rustc` itself was confirmed
to already handle a BOM at the start of a `.rs` file natively (unlike
Axiom's own `.ax` lexer before round 21's fix). The `tcp://` retry/backoff
exponential delay calculation was re-checked for overflow at high
`remote_send_retries` values — still safe (already `saturating_mul` with a
capped shift, from round 12).

4 new regression tests (`type_checker.rs`; verified via `git diff | grep -c
'#\[test\]'`). Full default test suite: 197 tests (193 run, 4 ignored).
`--features quantum,gpu,jit`: 212 tests (208 run, 4 ignored). Both green.
`clippy --all-targets --release -- -D warnings` (both feature sets, forced
rebuild), `cargo audit` (same one informational `bincode` warning), and
`cargo machete` all clean. Both edited workflow YAML files re-validated
with a real parser. All 11 examples and 29 fuzz seeds re-verified via
`axiom check`.

## 0.5.41

Twenty-second round, three agents: one re-verified round 21's commit and
extended its BOM fix into a systematic hunt across file-reading edge cases
(invalid encodings, BOM-only files, unicode/long paths); one continued the
free, unstructured hunt that has now found a real bug in every one of the
last five rounds; one re-measured every numeric claim in `PERF_GUIDE.md`,
`SECURITY.md`, `PROVENANCE.md`, and `DETERMINISM.md` against the current
codebase rather than trusting them to still be accurate. Two real bugs
found and fixed; the numeric-claims audit came back clean across the board.

**A real bug, the BOM fix's own logical sibling: a UTF-8 BOM at the start of
a `--trace` recording's `.jsonl` file silently corrupted replay, the same
failure signature already documented for the NaN/Infinity bug fixed at
round 5.** `TraceReplayer::load` fed the file's first line straight to
`serde_json` without stripping a leading BOM; a BOM there (exactly what
Notepad or PowerShell would produce if a trace file were ever touched by a
Windows editor) made the first JSON parse fail silently, desynchronizing
the per-key FIFO queues for the rest of the replay — the recorded value for
the first event vanished, every subsequent value on that key shifted one
position early, and a phantom default value appeared at the end. Confirmed
by recording a real trace, prepending a BOM the way an editor would, and
replaying it: exactly this symptom. Fixed the same way as round 21's
`main.rs` fix — strip a leading BOM before parsing, this time on the first
line of the trace file specifically. 1 new regression test.

**A second real bug, found by the free hunt: two channels with the same
name in one stratum's own `input`/`output` list — not two different strata
disagreeing, a single stratum contradicting itself — produced misleading
errors or, worst case, crashed the process with a message blaming an
unrelated cause.** A `Vec`, not a map, backs a stratum's own channel list,
so nothing rejected the same name declared twice within it. Same name, same
type: accepted silently, redundant but harmless for a local channel. Same
name, different types: rejected, but with a message quoting the *same*
stratum on both sides of the conflict as if two different strata disagreed.
Worst case, confirmed by execution: a `tcp://` channel declared twice in one
stratum made `axiom run` crash with "failed to bind ... (is another axiom
process already listening on this port?)" — blaming a phantom other
process for what was actually the program's own single process trying to
bind the same address twice, a direct and confusing echo of round 19's real
cross-process bind-conflict fix. Fixed with a new
`check_no_duplicate_channels_within_stratum` type-checker pass, run before
the existing cross-stratum consistency check, with a clear "declared more
than once in stratum '...'" message that also prevents the TCP crash from
ever being reached. 2 new regression tests.

**Every numeric claim across four docs re-measured, nothing found stale.**
GPU-vs-CPU throughput at 2M elements (still 2.3-3x slower, no crossover,
matching round 15's correction exactly); the SBOM component counts across
all four feature combinations (91/91/107/107, unchanged); the dependency
count (126, unchanged); two clean `cargo clean && cargo build --release`
runs still producing byte-identical SHA-256 hashes; the `.lock()` call-site
count in `runtime.rs` (68, unchanged since round 14); and every test count
in `DETERMINISM.md` — all confirmed exactly as documented. One measurement
was inconclusive rather than confirmed or corrected: a short sustained-load
re-run of `flagship_showcase.ax` exited early in this sandboxed environment
before producing a reliable comparison, and observed thread counts (22-23
vs. the documented 17) plausibly reflect this machine's own core count
rather than a regression — left unchanged pending a non-sandboxed
re-measurement rather than "corrected" on a guess.

3 new regression tests (`trace.rs` ×1, `type_checker.rs` ×2; verified via
`git diff | grep -c '#\[test\]'`). Full default test suite: 193 tests (189
run, 4 ignored). `--features quantum,gpu,jit`: 208 tests (204 run, 4
ignored). Both green. `clippy --all-targets --release -- -D warnings` (both
feature sets, forced rebuild), `cargo audit` (same one informational
`bincode` warning), and `cargo machete` all clean. All 11 examples and 29
fuzz seeds re-verified via `axiom check`.

## 0.5.40

Twenty-first round, three agents: one continued the free, unstructured hunt
that had found round 18's, 19's, and 20's bugs; one re-verified round 20's
commit and confirmed no regression across every prior round's `struct`/
`gpu`/`quantum`/`parfor`-related type-checker rules; one was prompted
directly by round 20's `check_struct_recursion` determinism fix — if one
HashMap iteration in `type_checker.rs` produced a non-deterministic error
message, verified only by running the real compiled CLI repeatedly (not
`cargo test`, which only ever sees one hash seed per process), what about
every other one? A systematic sweep of `src/*.rs` for every `.keys()`/
`.values()`/`.iter()`/`.into_iter()` touching a `HashMap`/`HashSet`, checking
each site empirically against the real binary rather than reasoning about it
in the abstract.

**A real bug, found by the free hunt: a UTF-8 BOM at the start of a `.ax`
file broke compilation with a misleading error, on the platform this project
develops on by default.** `compile_and_check` (`main.rs`, the single entry
point behind `check`/`inspect`/`graph`/`doctor`/`run`/`replay`) never
stripped a leading byte-order mark before handing the source to the lexer.
An otherwise perfectly valid program prefixed with a BOM failed with
`Unrecognized top-level declaration: <BOM>fn add(...` — text that looks
correct to the eye, with nothing hinting the real cause is an invisible
character. Directly relevant on Windows, the project's primary platform:
PowerShell's `Out-File`/`>`/`>>` (the very tool this session's own harness
uses) writes UTF-8-with-BOM by default, as does Notepad's "UTF-8" option.
CRLF line endings were separately confirmed already handled fine. Fixed by
stripping a leading BOM once, before the lexer ever sees the source; 1 new
regression test writing a real BOM-prefixed file to disk and compiling it
through the real `compile_and_check`.

**Everything else checked this round came back clean.** The regression audit
re-verified round 20's two fixes (undeclared-struct-type rejection,
recursive-struct rejection) against real `.ax` programs and re-checked three
specific interaction scenarios for false positives — a struct with a direct
`qubit` field, a 4-level-deep but acyclic struct nesting chain, and a
struct-typed function parameter called from both `quantum`- and
`gpu`-targeted strata — plus all 11 bundled examples, the 14 `examples/
basic/` programs, and all 29 fuzz seeds (54 files total, 0 failures): no
regression from the two round-19/20 checks anywhere. Nested `try`/`catch`/
`finally` error propagation, a `struct`/`fn` name collision
(`struct Foo`/`fn Foo`), and `parfor`-iteration-indexed recursion depth near
the `MAX_CALL_DEPTH=16` cap (confirmed the `thread_local` call-depth counter
resets correctly across rayon thread reuse, no leak between iterations) were
all confirmed correct by the free hunt.

**A second, real, confirmed instance of the exact same bug shape, in the
function `check_declared_type_references` itself — the very check round 20
added, already carrying the flaw round 20 had just fixed elsewhere in the same
file.** It iterated `self.structs`/`self.functions` (both `HashMap`s) directly
and returned on the first bad reference found; with two or more struct or
function declarations each naming an undeclared type, which one's error
message was reported depended on process-to-process hash-seed luck rather
than the program text. Confirmed empirically: 20 consecutive real `axiom
check` invocations of `struct Foo { bar: Undeclared1 } struct Baz { qux:
Undeclared2 }` split 12/8 between "Field 'bar' of struct 'Foo' ..." and "Field
'qux' of struct 'Baz' ..."; the same split shape reproduced for two functions
with bad parameter types. Fixed the same way as round 20's fix: sorting both
key lists before iterating. 2 new regression tests (`type_checker.rs`), each
pinning the now-guaranteed exact message across 10 iterations, one for the
struct case and one for the function case.

**Everything else came back clean, checked the same empirical way rather than
assumed from the file list alone.** `runtime.rs`'s `HashMap`/`HashSet` sites
are all either by-key lookups, insert-only membership checks, or feed
`RuntimeMetrics::snapshot` (already sorted by name before printing);
`compiler.rs`'s two `HashSet`s are duplicate-detection membership checks over
a `Vec`'s own declaration-order iteration, never iterated themselves;
`jit.rs`'s `HashMap`/`HashSet` fields are all by-key/by-index lookup tables;
`trace.rs`'s replay queues are looked up by key, never iterated for output;
`main.rs::build_channel_graph` (backing `axiom graph`/`axiom doctor`) already
uses a `BTreeMap`, not a `HashMap` — re-confirming, not just re-asserting,
round 15's determinism claim for those two commands.
`TypeChecker::compute_function_requirements`'s `HashMap` iteration inside its
fixed-point loop was double-checked too: order-independent by construction
(a monotonic OR-based fixed point converges to the same final map regardless
of visitation order), so not a new instance of this bug despite superficially
matching the "unsorted HashMap iteration" pattern.

`DETERMINISM.md`'s Claim 2 "Hash iteration order" bullet updated: precisely
scoped (a compile-time diagnostic's exact wording is not something a running
`.ax` program can observe, so strictly outside what Claim 2 promises, even
though both bugs were found in files its own audit claimed to cover), both
this round's and round 20's bug now recorded there directly rather than only
in CHANGELOG, and the full audit re-affirmed against the current code rather
than left as a stale claim about code that has since changed twice under it.

3 new regression tests total (`main.rs` ×1 for the BOM fix, `type_checker.rs`
×2 for the determinism fix; verified via `git diff | grep -c '#\[test\]'`).
Full default test suite: 190 tests (186 run, 4 ignored). `--features
quantum,gpu,jit`: 205 tests (201 run, 4 ignored). Both green, run three times
in a row with no flakiness. `clippy --all-targets --release -D warnings`
(both feature sets, forced rebuild), `cargo audit` (same one informational
`bincode` warning as every prior round), and `cargo machete` all clean. All
11 examples and 29 fuzz seeds re-verified via `axiom check`.

## 0.5.39

Twentieth round, three agents: one independently re-verified round 19's
commit and continued the free, unstructured hunt that found round 18's and
19's bugs (came back clean on the angles it explored itself); one did a
systematic completeness audit of `type_checker.rs`, prompted directly by
round 19's finding that a check believed to exist (struct-cycle rejection)
actually didn't — asking, for every kind of declaration in the language,
"does anything actually validate this?"; one audited CLI output
(`inspect`/`graph`/`doctor`) on edge-case programs. The second and third
converged on the same area — `type_checker.rs`'s struct-related checks —
and each found a distinct, real bug there.

**A real, confirmed completeness gap: a struct field, function parameter/
return type, or channel type could name a struct that doesn't exist
anywhere in the program, and `axiom check` accepted it silently.**
`check_expr` only ever validated a struct name at the point a *value* of
that type was actually constructed (`StructLiteral`) or a field accessed
(`FieldAccess`) — never at the point a type was merely declared. Confirmed
by execution before the fix: `struct Foo { bar: Undeclared }`, `fn f(x:
Undeclared) -> Undeclared { return x }`, `input jobs: Undeclared`, and
`struct Foo { items: list<Undeclared> }` all printed "Check successful"
with zero diagnostic — the last one also explaining why round 19's
`check_struct_recursion` alone couldn't have caught this: it only walks a
*bare* `Type::Struct` field, never one nested inside `Type::List`, so an
undeclared name wrapped in `list<...>` was invisible to it either way.
Fixed with a new `check_type_exists`/`check_declared_type_references` pass,
covering global struct fields, global function signatures, per-stratum
local function signatures, and per-stratum channel types (the last two
aren't known until each stratum is visited, so they're checked inside
`check_stratum` rather than the global pass). 6 new regression tests. Other
completeness questions from the same systematic pass — duplicate struct
names, duplicate struct fields, duplicate function parameters, a channel
declared twice within one stratum's own input/output list, struct-literal
field mismatches — were all confirmed already correctly handled, not new
gaps.

**A second real bug, found only by running the compiled CLI repeatedly
against the same file rather than trusting a single `cargo test` process:
`check_struct_recursion`'s own cycle-description error message was
non-deterministic across separate `axiom check` invocations of the
identical file.** It iterated `self.structs.keys()` — a `HashMap`, whose
iteration order is seeded fresh per process by Rust's default hasher, not
per call — so which struct name opened the reported cycle varied run to
run. Confirmed empirically: six consecutive real CLI invocations against
`struct A { b: B } struct B { a: A }` produced "Struct 'B' has infinite
size: B -> A -> B" once and "Struct 'A' has infinite size: A -> B -> A" the
other times, purely from process-to-process hash-seed luck, nothing the
user changed. A single `cargo test` binary only ever sees one seed, so this
could never have surfaced as a flaky assertion there — exactly the kind of
bug repeated real-process CLI execution is needed to catch. Fixed by
sorting struct names before the DFS walk; 1 new regression test pins the
now-guaranteed exact message across 10 iterations. Re-verified with 6
consecutive real CLI runs post-fix: identical message every time.

**Everything else checked this round came back clean:** the tcp:// bind
conflict and recursive-struct rejection from round 19 were both
independently reproduced with real processes/`axiom check` and confirmed
exactly as documented; CLI output on zero-strata programs, very long or
unicode stratum names (no string-slicing panic risk, since `inspect`/
`graph`/`doctor` never index-slice a name — only `examples`/`bench` do, an
unrelated code path), case-sensitive channel-name collisions, 80-channel
programs, and a program combining `parfor`/`spawn`/`quantum`/`gpu`/`tcp://`
all at once all produced correct, mutually consistent output across the
three commands.

7 new regression tests total (`type_checker.rs`; verified via `git diff |
grep -c '#\[test\]'`). Full default test suite: 187 tests (183 run, 4
ignored). `--features quantum,gpu,jit`: 202 tests (198 run, 4 ignored).
Both green. `clippy --all-targets --release -- -D warnings` (both feature
sets, forced rebuild), `cargo audit` (same one informational `bincode`
warning), and `cargo machete` all clean. All 11 examples and 29 fuzz seeds
re-verified via `axiom check`.

## 0.5.38

Nineteenth round, two independent angles. One was a focused, single-topic
extension of round 18's real cross-process trace-file race, deliberately
hunting for OS-process-level (not within-process) concurrency bugs in the
neighboring scenarios round 18 didn't test — two plain `axiom run` processes
on the same `.ax` file, two `axiom replay` processes on the same trace file,
two `axiom run` processes declaring the same `tcp://` port from different
programs, the self-signed TLS certificate's on-disk footprint, and
`build.rs`'s GPU PTX output under parallel `cargo build`. Every scenario
checked with real OS processes, not reasoned about abstractly. The other was
a free, unstructured hunt with no prescribed file, this time landing on the
type checker's handling of a `struct` referencing its own type — never
exercised by any of the previous eighteen rounds.

**A real, confirmed bug, the same shape as round 18's but in a different
subsystem: two `axiom run` processes both declaring an `input tcp://` on the
same port left the losing process running silently forever, not failing
cleanly.** `run_tcp_listener` bound the port from inside its own spawned
background task, after the stratum's mailbox was already live and its cycle
loop already running — so a losing second process's bind failure ("address
already in use") was swallowed into one `eprintln!` line lost among the
ordinary per-cycle observability log, and the stratum then ran forever
afterward, printing `cycle_ok` every period exactly like a healthy channel,
permanently unable to receive anything. Confirmed with two real `axiom.exe`
processes both binding `0.0.0.0:7799` (different channel paths, same
host:port). Fixed by moving the bind into `build_channels`, synchronously,
before the listener task is spawned or any stratum cycle runs — a losing
second process now fails the whole `axiom run` immediately with one clear
"failed to bind tcp:// input ... (is another axiom process already
listening on this port?)" error and a non-zero exit code, matching round
18's "fail fast, before anything is silently lost" fix philosophy. 1 new
regression test (`runtime.rs`), using a real OS socket bound first (standing
in for the other process) against a real `Runtime::start()` call on the same
port.

**Every other scenario checked this round came back clean, verified by
reading the actual code path plus real-process execution, not assumed:**
two `axiom run` processes on the same `.ax` file (no compilation cache or
temp file exists anywhere — `compile_and_check` is a pure
read-then-in-memory-compile, confirmed by running two real processes
concurrently on the same example with identical clean output); two `axiom
replay` processes on the same trace file (`TraceReplayer::load` reads the
whole file once into memory with no further disk access, confirmed by two
real concurrent replays producing identical per-stratum cycle counts); the
self-signed TLS certificate (`src/tls.rs` holds it only in an in-process
`OnceLock`, generated fresh per process, never written to disk — no shared
path exists to collide on); and `build.rs`'s GPU PTX output under two
parallel `cargo build` invocations (not an axiom-specific risk — Cargo's own
target-directory locking already serializes concurrent builds before any
build script or `rustc` invocation runs). SECURITY.md's "What a running
`.ax` program can and cannot touch" section updated with the full TCP
finding and the four clean results, in the same style as round 18's
trace-file entry.

**A real, confirmed bug in the type checker, found by asking a question none
of the previous eighteen rounds' struct-typing audits (round 18's
`list<qubit>`-nested-in-a-struct check included) had ever asked: what
happens to a `struct` whose own field references its own type?** Neither of
the two outcomes that would be "fine" — a clean compile-time rejection (the
same "recursive type has infinite size" error a Rust-like static type system
is expected to give) or a well-defined, if unusual, accepted meaning — is
what actually happened. `struct Node { value: number, next: Node }` passed
`axiom check` cleanly, with zero diagnostic, because nothing in
`type_checker.rs` ever validated a struct's field types for cycles —
`Stmt::Struct` registration (`check_program`) just inserts the name and its
field list verbatim into the struct table, and no other check walks it.
The same held for the one-level-removed mutual case, `struct A { b: B }` /
`struct B { a: A }`. Confirmed the *practical* consequence isn't just a
missing diagnostic but a real, silent violation of the language's own static
typing: since no literal of type `Node` can ever actually be constructed
(every `Node { ..., next: ... }` literal would need to nest forever), the
only way a `Node` value is ever produced is `runtime.rs`'s
`default_value_for_type` — which already carried a `visiting`-stack guard
against exactly this shape (added, per its own comment, purely as "defense
in depth" for `Runtime::new` being fed an *unchecked* program directly by an
embedder, bypassing `axiom check` entirely) that substitutes `Value::Void`
for the self-referential field and prints an `eprintln!` warning. That
comment's claim — "the type checker rejects them" — was false for any
ordinary `.ax` program compiled the normal way: running the program above
printed the "substituting void" warning on every single cycle, and the
resulting value's `next` field held `Value::Void` where the struct's own
declaration promised a `Node`, with no compile-time signal a user could have
caught in advance. Fixed with a new `check_struct_recursion` pass
(`type_checker.rs`), run once after every struct in the program is
registered: a DFS over each struct's field types, rejecting a cycle made
entirely of direct struct fields with a message naming the exact cycle
(e.g. `Node -> Node`, or `A -> B -> A`) and suggesting the fix (wrap one
field in a `list<...>`). `list<Node>`/`list<T>` fields are deliberately
exempt and still accepted unconditionally — a list is `Vec`-backed and
defaults to empty regardless of element type (confirmed against
`default_value_for_type`'s own `Type::List(_)` arm), the same indirection
that makes `Vec<Self>` fine in Rust while a bare `Self` field is not; round
18's own `Wrapper { inner: Pair, ... }` (non-recursive nesting) and every
bundled example were re-verified to still compile cleanly through the new
check. `runtime.rs`'s `default_value_for_type` guard is kept as-is,
corrected to state what it actually guards against now: `Runtime::new`
remains public API an embedder can feed an unchecked program to directly,
bypassing `TypeChecker::check_program` — the scenario the comment always
meant to describe, just not the only one it was actually live for until this
fix. 3 new regression tests (`type_checker.rs`): direct self-reference
rejected, mutual A/B recursion rejected, `list<Node>` still accepted.

**A third agent independently re-verified round 18's commit from scratch
(reproducing the trace-file race with two real processes rather than
re-reading the fix, and confirming `axiom replay` is unaffected by the
write-lock since `TraceReplayer::load` never calls `try_lock`) and did a
dedicated audit of `axiom bench`/the JIT's own measurement logic — never
audited beyond the round-11 `AssignLocal` compile-correctness fix. Came back
clean:** `JitBenchmarkReport::iterations` is exactly the same
`iterations.max(1)`-clamped value the loop actually executes, by
construction; no division anywhere in the JIT's own report path (only the
GPU-vs-CPU speedup ratio divides, already guarded against a zero
denominator); repeated runs of the same function produce bit-identical
results and instruction counts, with `elapsed_ms` varying under 3%; a file
with no bench-able function (no `fn` taking only `number` parameters) falls
back to the synthetic hot loop cleanly, never panics. One pre-existing,
intentional behavior confirmed rather than flagged as a bug: a hot-loop
function calling `max()` (outside the JIT's supported expression subset)
fails to compile and the benchmark selector silently falls back to a
simpler function instead — graceful degradation, not a regression.

4 new regression tests total this round (`runtime.rs` ×1, `type_checker.rs`
×3; verified via `git diff | grep -c '#\[test\]'`). Full default test suite:
180 tests (176 run, 4 ignored — the +4 over round 18's 176 is this round's
TCP-bind-conflict and three struct-recursion regression tests).
`--features quantum,gpu,jit`: 195 tests (191 run, 4 ignored), also +4 over
round 18. Both green, confirmed stable across 3 repeated full-suite runs.
`clippy --all-targets --release -- -D warnings` (both feature sets,
including a `clippy::type_complexity` fix — `build_channels`'s new
`Result`-wrapped return type needed a named type alias, `StratumChannels`,
to satisfy it), `cargo audit` (same one informational `bincode` warning),
and `cargo machete` all clean. All 11 examples and 29 fuzz seeds
re-verified via `axiom check`.

## 0.5.37

Eighteenth round, three agents: an unstructured, adversarial hunt with no
prescribed file or feature, explicitly looking for interactions between
rarely-combined features — mutually recursive `fn`s against the round-16
`MAX_CALL_DEPTH=16` cap, a `struct` field typed `list<qubit>` nested inside
another `struct`, and two real OS-level `axiom run --trace` processes racing
on the same file path, among others; a from-scratch random `.ax` program
generator built specifically to compensate for `cargo fuzz run` not working
reliably in this Windows environment; and a dedicated audit of concurrent
GPU usage (multiple strata calling `gpu_kernel` at once), never explicitly
tested before despite two rounds of `block_in_place` fixes around single
GPU calls.

**A real, confirmed bug: two `axiom run --trace <path>` processes pointed at
the same file silently corrupted each other's recording — an OS-process-level
race no prior round's `Runtime`-internal concurrency audits could have found,
since it isn't a race between tasks inside one process at all.** Confirmed
empirically with two real `axiom.exe` processes (not two tasks): `File::create`
truncates on open with zero cross-process coordination, and each process then
writes from its own independently-advancing file cursor, so the two processes'
writes land on overlapping byte offsets throughout the run, not just once at
the start. A ~4s run recorded roughly half of the ~500 combined events the two
processes generated; only the rare accidentally-split JSON line surfaced as
`trace.rs`'s existing "corrupt trace line skipped" warning at replay time —
the rest of the loss was silent, syntactically valid JSON for events that were
simply never there. Fixed at the root with an OS-level advisory lock
(`File::try_lock`, stable since Rust 1.89) taken *before* any truncation
happens: the file is opened without truncating first, so a losing second
process fails fast with a clear "already open for writing by another axiom
process" error, before it can destroy anything the first process already
wrote. The lock is tied to the open file handle and released by the OS on
process exit — including a crash — so a killed `axiom run --trace` doesn't
leave the path permanently wedged for the next run (confirmed by a regression
test: drop the first recorder, a fresh `create()` on the same path succeeds
again). 1 new regression test (`trace.rs`), using two real file handles on the
same path (confirmed to actually contend for the OS lock, the same mechanism
two real processes use, not a reimplementation of it) rather than reasoning
about the race abstractly. SECURITY.md's "What a running `.ax` program can and
cannot touch" section updated with the full story.

**Everything else this round targeted came back clean, checked by real
execution, not reasoning:** mutually recursive `fn`s (`is_even`/`is_odd`)
compile correctly regardless of declaration order — `check_program`'s
existing two-pass design (collect every global function's signature first,
type-check every body second) already handles forward references between
sibling functions with no special-casing needed — and run correctly at small
depths; past the cap, `is_even(20)` (needing ~21 stack frames through the
mutual pair) fails with the exact same clean `Error::Runtime` message ordinary
single-function recursion does, not a crash, confirming `MAX_CALL_DEPTH=16`'s
guard generalizes to the mutual-recursion case exactly as designed (a real,
if tight, usability constraint — two-function mutual recursion effectively
halves the usable depth per "logical" recursive step — but not a bug: it
degrades to a clean, catchable error, never a stack overflow). A `struct`
with a `list<qubit>` field, itself nested inside another `struct`
(`Wrapper { inner: Pair, count: number }` where `Pair.qubits: list<qubit>`),
compiles, type-checks, and runs cleanly through `bell_pair()`/
`qubit_register_size()`/field access/list indexing, two levels of nesting
deep; `Value`'s `#[derive(Serialize)]`-based recursive structure means a
qubit from a multi-qubit register nested inside a struct field correctly
propagates the existing "cannot serialize a qubit from a multi-qubit
register" refusal (0.5.29's fix) through the struct's own `Serialize` impl
with no special-casing needed, rather than silently bypassing it or panicking.

**A random `.ax` program generator, built to compensate for `cargo fuzz run`
not linking reliably on this Windows/MSVC setup (a pre-existing environment
limitation, unrelated to any code change), found nothing after a genuinely
substantial run.** 1,250 generated programs (combining `let`/`if`/`while`/
`for`/`parfor`/`try`-`catch`-`finally`/`send`/`receive`/`spawn`/recursive
function calls/quantum ops/`gpu_kernel`, each internally type-consistent)
through `axiom check`, 150 of the ones that passed through `axiom run` with a
timeout — 2.5-5x the requested volume. Zero Rust panics, zero crashes, zero
hangs. (An early batch of apparent silent-exit-code failures under `axiom
run` was investigated rather than reported as-is: isolated re-runs of each
one, 33 total, reproduced the failure 0 times — a Windows/Python
subprocess-harness artifact from launching hundreds of processes in one long
runner, not an `axiom.exe` defect. Every later batch, with the same
confirmation step built in from the start, came back clean even before
isolation.) A dedicated set of 8 explicit-recursion-depth programs (10
through 50) re-confirmed `MAX_CALL_DEPTH=16` behaves exactly as documented:
clean errors at and past the cap, correct values below it, no crashes.

**Concurrent GPU usage, audited for the first time this cycle, found no bug
— and surfaced a real architectural fact worth documenting.** `gpu.rs`'s
`GPU_RUNTIME` is a single global `Mutex<GpuRuntime>`, held for a whole
`gpu_kernel` call's duration (buffer allocation, kernel launch,
`stream.synchronize()`, result copy) — concurrent `gpu_kernel` calls from
different strata queue on this mutex rather than running in parallel on the
device. Confirmed by design, then verified this doesn't cause any
correctness or liveness problem: a 5-strata/15s correctness run (6,013 GPU
results, each strata's kernel producing a distinct, unambiguous expected
value) found 0 incorrect results; an 8-strata/~8-minute stress run (90,324
`gpu_kernel` calls) found 0 unexpected values, 0 panics, and — checked via
`nvidia-smi` and process RSS throughout — stable GPU memory (1893-1923 MiB,
no upward trend) and stable CPU memory (436.9 MB), no leak on either side; a
60s run combining a `gpu_kernel` reached through a function called from
*inside* a `parfor` body (so `block_in_place` runs on a rayon thread with no
tokio context at all) against two other strata hammering the same GPU mutex
from ordinary tokio tasks found no deadlock and no starvation across 128,623
nested GPU calls. The serializing design is sound by construction — it
trades real on-device parallelism for correctness, a real trade-off that
was previously undocumented. Added to SECURITY.md's "Known, accepted
limitations" with the measurements above.

1 new regression test (`trace.rs`; verified via `git diff | grep -c
'#\[test\]'`) — the other two audits this round found nothing needing a
code fix. Full default test suite: 176 tests (172 run, 4 ignored).
`--features quantum,gpu,jit`: 191 tests (187 run, 4 ignored). Both green.
`clippy --all-targets --release -- -D warnings` (both feature sets, forced
rebuild), `cargo audit` (same one informational `bincode` warning), and
`cargo machete` all clean. All 11 examples and 29 fuzz seeds re-verified via
`axiom check`.

## 0.5.36

Seventeenth round: three agents — a dedicated SECURITY.md audit (re-verifying
every claim empirically, testing the documented resource-exhaustion limits
with real `.ax` programs rather than trusting the source constants), a
re-verification of 0.5.34's commit plus a targeted re-read of `runtime.rs`'s
error/panic handling and channel construction, and a STDLIB.md audit (see
0.5.35). Two real bugs found — one of them caught only because fixing it once
wasn't enough, and the second attempt was verified before, not after, being
declared done.

**A real, serious bug, fixed twice because the first fix repeated the exact
same mistake one build profile later: `MAX_CALL_DEPTH`'s own safety
guarantee — "a missing base case becomes a recoverable error instead of a
native stack overflow" — was false, no adversarial input or ASan required.**
A minimal recursive function
(`fn recurse(n: number) -> number { if n <= 0 { return 0 } return recurse(n -
1) + 1 }`) called from an ordinary stratum cycle crashed a plain
`cargo build --release` binary with a genuine `STATUS_STACK_OVERFLOW`
(`thread 'main' has overflowed its stack`) at a real recursion depth of 223,
bisected precisely (222 clean, 223 crashes) — 33 levels below the guard's old
cap of 256. `CallDepthGuard`'s check, which only fires past 256, was
unreachable dead code for this bug on this platform. This is the exact same
"verified safe on a plain release build, but never actually far enough below
the real crash point" mistake FUZZING.md's own parser-depth section already
documented once for `MAX_EXPR_DEPTH`/`MAX_BLOCK_DEPTH`/`MAX_TYPE_DEPTH` —
there it took ASan's inflated stack frames to expose it; here a stock
release binary was enough. First fixed by lowering `MAX_CALL_DEPTH` from 256
to 64, matching that same established margin, with 2 new regression tests
running the real interpreter on a deliberately small (1 MiB) thread matching
Windows' default main-thread reservation.

**That fix was itself insufficient.** Running those same two regression
tests through `cargo test`'s own default (debug, not release) build
immediately reproduced a real `STATUS_STACK_OVERFLOW` — crashing the whole
test binary, not failing an assertion. Debug builds use substantially more
stack per call frame than release; bisecting the identical recursive
function on the same real `axiom run` main thread found the actual
debug-mode crash point at depth 40 — 24 levels *below* the "fixed" cap of
64, meaning anyone running `cargo run` or any debug build (routine during
development) could still crash the whole process on completely ordinary
recursion. `MAX_CALL_DEPTH` lowered again, to 16 — a ~2.5x margin below the
smaller (debug) of the two measured crash points, since that's the binding
constraint across both profiles a real user might actually run. Re-verified
at depths 16/20/25/35/39 (clean) and 40/45/50 (crash, pre-fix) to confirm the
exact boundary precisely, then confirmed clean at the new cap in both
release and debug. Documented in SECURITY.md's "Resource exhaustion" section
with the full two-part story and both sets of bisection numbers, including
the residual caveat that a per-call-count cap still can't bound stack usage
for a frame with unusually many local variables — the same limitation the
parser's own nesting-depth limits already carry.

**A second real bug, found by a targeted re-read of `runtime.rs`'s error
handling: `Runtime::start()` was the one place in the whole call chain that
panicked on a recoverable setup failure instead of returning a clean
error.** Every other fallible step in `main.rs::run_program`/
`replay_program` (trace file creation, compilation, type-checking) already
propagates through `?`, but `start()` itself did
`tokio::runtime::Runtime::new().expect("tokio runtime")` — no comment
explaining why this one call was assumed infallible, unlike the documented
policy for every mutex-poisoning `.unwrap_or_else` elsewhere in this file.
Fixed: `start()` now returns `Result<(), String>`; both call sites in
`main.rs` propagate it with `?`. 1 new regression test.

**`MAX_PARFOR_RANGE` (10,000,000) and `max_loop_iterations` (default
1,000,000) both re-verified empirically, not just re-read.** Real `.ax`
programs — a `parfor` over a 20,000,000-element range, a `while` loop counting
to 5,000,000 — were actually run through `axiom run`: both were rejected with
the exact documented error message on the very first cycle, neither hung nor
crashed. Both claims in SECURITY.md/FUZZING.md hold exactly as written.

**One documentation gap closed, no other code changes needed.** SECURITY.md's
"Known, accepted limitations" bullet about `with target gpu`/`with target
quantum` being enforced only statically (compile-time, not runtime) predates
0.5.31's `gpu` device-0-only restriction (`compiler.rs::parse_target_word`)
and didn't mention it. Confirmed by reading `execute_gpu_kernel`'s own
signature that the device restriction is enforced at exactly the same
compile-time-only layer as the rest of the bullet already describes —
`runtime.rs`/`gpu.rs` still take no device argument at all and are hardcoded
to device 0 — so an embedder bypassing `TypeChecker::check_program` hits the
identical silent-fallback-to-device-0 behavior for a device number as for a
target kind. Not a new gap, just made explicit so the existing bullet can't
be misread as "the device restriction is enforced at runtime." Every other
claim in SECURITY.md (the `tcp://` TLS/authentication/best-effort-delivery
section, the filesystem/process-access boundary, the `bincode`-unmaintained
paragraph, PROVENANCE.md's cross-reference, and the rest of "Known, accepted
limitations" — `print`'s missing type tag, the shallow struct-type check, the
silent `tcp://` bind-failure gap, the fixed `saxpy` ULP divergence, the
untested panic+trace combination, and the no-op outbound mailbox policy on
`output tcp://...`) was checked against the current codebase and PROVENANCE.md
and found to still hold exactly as written.

3 new regression tests (`runtime.rs` ×3, covering both `MAX_CALL_DEPTH`
fixes and `Runtime::start()`'s new `Result`; verified via `git diff | grep -c
'#\[test\]'`). Full default test suite: 175 tests (171 run, 4 ignored).
`--features quantum,gpu,jit`: 190 tests (186 run, 4 ignored). Both green,
confirmed stable across repeated runs after the second `MAX_CALL_DEPTH` fix
(no more stack-overflow crashes). `clippy --all-targets --release -- -D
warnings` (both feature sets, forced
rebuild), `cargo audit` (same one informational `bincode` warning), and
`cargo machete` all clean.

## 0.5.35

Sixteenth round: a deep STDLIB.md-vs-code audit, going past 0.5.34's
name-only check (which confirmed all 24 — actually 27, on a careful recount
of STDLIB.md's own grouped list — stdlib functions match by name across the
grammar, `compiler.rs`/`runtime.rs`, and STDLIB.md) into per-function type
signatures, documented-vs-real behavior, and the reverse direction: real
builtins implemented in code but missing from STDLIB.md.

**Signatures and behavior: all 27 builtins in `type_checker.rs::
builtin_signature` and `runtime.rs::call_builtin` match STDLIB.md exactly —
name, argument count, argument types, and return type — and no builtin exists
in `call_builtin` without a matching `builtin_signature` entry (verified by
reading both match statements arm-by-arm, not diffing name lists).** Real
`.ax` programs were written and actually run (`cargo run --features
quantum,gpu,jit -- run`) to check documented behavior against real behavior
for every function, not just types: `min`/`max`/`abs` with negative values
and zero, `clamp` with an inverted range (`clamp(5, 10, 0)` — undocumented by
STDLIB.md, but confirmed well-defined and non-panicking:
`value.max(min).min(max)` deliberately avoids Rust's own `f64::clamp`, which
panics when `min > max`), `channel_depth`/`channel_dropped`/
`channel_has_data` against a real mailbox overflow (140 sends against the
default 128-capacity `DropOldest` queue: depth caps at 128, `dropped` reads
exactly 12, `channel_has_data` flips true — all real numbers from a real run,
not asserted from reading the code), and `bell_pair`/`qubit_register_size`/
`qubit_probabilities` against a real Bell-pair register (`register_size() ==
2`, `qubit_probabilities` returns a 4-element list — `2^register_size`, as
`QuantumSnapshot::probabilities` returns one entry per full basis state, not
one per qubit — matching STDLIB.md's `List<Number>` and this round's own
first-principles check of what that length should be).

**A real, confirmed inconsistency found in DETERMINISM.md itself: `has_error()`
was missing from its own "what replay does not cover" list of live-state
introspection builtins.** `has_error()` (`runtime.rs::call_builtin`) reads
the identical `__axiom_last_error` env key — sourced from the same live
`metrics.last_error` mutex, refreshed once per cycle by
`publish_runtime_introspection` from real concurrent failure timing — that
`last_error()` reads, just coarsened to a boolean. `last_error()` was already
correctly listed as not covered by replay; `has_error()`, deriving from the
exact same untraced state, was not, with no stated reason for the asymmetry.
Fixed by adding it to DETERMINISM.md's list, with a note explaining why
(same source as `last_error()`) and confirming the remaining eight
introspection builtins not on that list (`period_ms`, `stratum_name`,
`is_supervised`, `timeout_enabled`, `timeout_ms`, `restart_policy_name`,
`mailbox_policy_name`, `observability_enabled`) are correctly excluded — they
read config fixed at stratum declaration time, not live state.

**A real documentation gap: STDLIB.md never mentioned that 10 of its 27
builtins are outside `axiom replay`'s determinism guarantee, despite
DETERMINISM.md documenting this precisely for the same functions.** A reader
of STDLIB.md alone — the file a program author would actually consult while
choosing which builtins to call — had no way to learn that branching program
logic on `channel_depth()`/`last_error()`/`has_error()`/etc. falls outside
the replay guarantee, short of separately finding and reading DETERMINISM.md.
Fixed by adding a "Replay determinism caveat" section to STDLIB.md,
cross-referencing DETERMINISM.md and listing both groups (the 10 live-state
builtins not covered, including the `has_error()` fix above; the remaining
17 — 8 static-config reads plus `now_ms()`, itself traced and replay-safe,
plus the 8 pure numeric/quantum helpers — that do replay identically).

## 0.5.34

Fifteenth round, three agents: one re-verified 0.5.33's own commit and did a
free-form sweep across `src/*.rs` for cross-file invariant mismatches; one
audited the VS Code extension and the two remaining unaudited guides
(`CLI_GUIDE.md`, `PERF_GUIDE.md`); one went hunting, again, for a way to
break `axiom replay`'s "reproduces the exact same run" guarantee — this
time coming back genuinely clean after a sincere, executed (not just read)
attempt across four concrete scenarios.

**A real, measured GPU performance regression found in `PERF_GUIDE.md`
itself, not in code.** The guide's headline claim — GPU ~1.9-2.2x faster
than the CPU fallback at 2M elements, from 0.3.10 — was re-measured on the
same real hardware this cycle's GPU fixes were verified on (RTX 5080). The
actual, reproducible result today: the GPU is ~2.3-3x **slower** than the
CPU fallback at 2M elements, and a full 10,000-to-20,000,000-element sweep
found no crossover point at all — the CPU wins everywhere tested. Likely
cause: these kernels do O(1) work per element, so fixed kernel-launch and
PCIe-transfer overhead dominates against a cheap, auto-vectorized release
CPU loop. `PERF_GUIDE.md` and README.md (which repeated the same claim)
corrected to state what's actually true today rather than a number stale
since 0.3.10 — a reminder that a hardware-dependent performance claim needs
periodic re-measurement, not just a one-time verification.

**Two more real, confirmed bugs in the VS Code extension / CLI docs:**
`quantum { ... }` (a `QuantumCircuit` block, documented in SPEC.md's "Pure
functions" section) had no TextMate grammar rule at all — the `targets`
rule only colors `quantum` when preceded by `target ` via lookbehind, so the
standalone block keyword rendered as plain text. The exact same shape of gap
as the missing unary `!` fixed earlier this cycle. Confirmed by real
tokenization (`vscode-textmate`/`vscode-oniguruma`) before and after; fixed
by adding `quantum` to `control-keywords`, verified `with target quantum`/
`set_target quantum` still tokenize correctly (TextMate rule-order
priority). And `CLI_GUIDE.md`'s documented trace JSON shape
(`"value":{"Number":7.0}`) had been stale since the round-3 (0.5.24)
NaN/Infinity fix introduced the tagged `Finite`/`NonFinite` representation —
the real shape is `{"Number":{"Finite":1.0}}`. Corrected. Every CLI command
in the guide was re-run for real and matches `main.rs`'s actual behavior;
every keyword, all 7 reserved words, and all 24 stdlib functions match
exactly between the grammar, `compiler.rs`/`runtime.rs`, and STDLIB.md.

**A sincere, executed attempt to break Claim 2 (replay fidelity) again —
clean this time, a valuable result on its own.** Four concrete scenarios
were built and actually run, not just reasoned about: `parfor` and `spawn`
combined in one cycle (including the more adversarial case of two
sequential `parfor`s over the *same* index range, since `indexed_child`'s
replay key depends only on the loop index, not call site or cycle — still
correct, because `block_in_place`'s inherent serialization guarantees the
first loop fully finishes before the second starts, preserving FIFO replay
order); two strata exchanging values over a channel while each also calls
`measure()`; and a stratum crash-looping under `RestartPolicy::OnError`
throughout an entire trace recording (byte-for-byte identical replay output
across 3 runs, including `measure()`/`now_ms()` values frozen per restart
epoch). A serious-looking false positive surfaced while testing the second
scenario — one replay reproducibly missing up to 259 of ~700 lines relative
to another of the same trace, the exact symptom of 0.5.30's worst bug —
investigated fully and ruled out as a Windows/MSYS2 artifact of merging two
independently-buffered stdout/stderr streams through git-bash's `2>&1`, not
an Axiom bug (vanished entirely under separated-stream capture or a
PowerShell-based capture, reproduced clean dozens of times after). One
scenario (spawn admission contention near `max_spawn_tasks`) was
inconclusive — real admission rejections were produced, but CPU contention
made both the live run and the replay too slow to compare within a
reasonable session budget, not a demonstrated divergence.

Below, the re-verification of 0.5.33's own commit and the free-form sweep
across all of `src/*.rs` specifically hunting for cross-file invariant
mismatches and diverged duplicated logic, the two shapes a series of
single-file-focused audits is most likely to miss.

**0.5.33 fully re-verified, nothing wrong found:** `find_assign_eq`'s
quote-aware rewrite in `compiler.rs` was re-tested against both the case it
fixed (a function's tail string literal containing an unescaped `=`) and
every case it must not regress — `x >= 100`/`<=`/`!=`/`==` comparisons, a
real assignment whose value is a string containing `=`, and a string with
an escaped `\"` immediately followed by `=` — all still compile exactly as
they should, confirmed via `axiom check` on real `.ax` files, not just by
reading the diff. `.github/workflows/ci.yml`'s new `--all-targets` clippy
flags parse as valid YAML (checked with a real YAML parser). Both SPEC.md
additions (`void` in "Types", the gpu device-0 restriction in "Advanced
targets") were checked against the actual parser code they describe and are
accurate and correctly placed. `cargo test` reproduced exactly 171 tests
(167 run, 4 ignored) by default and exactly 186 (182 run, 4 ignored) with
`--features quantum,gpu,jit`, matching the commit message precisely.
`clippy --all-targets --release -- -D warnings` (both feature sets, forced
rebuild), `cargo audit` (same one informational `bincode` warning), and
`cargo machete` all reproduced clean.

**A real bug found by the free sweep: `axiom doctor`'s "observability use"
detection was missing 6 of the real introspection builtins from its own
detection list — the same bug shape already fixed once in 0.5.27 for
`active_spawns`/`last_error`, recurring for a different subset of the same
list.** `main.rs`'s `OBSERVABILITY_BUILTINS` (used by
`program_uses_observability`, which drives the `doctor` command's
"observability use: yes/no" line) was compared line-by-line against
`type_checker.rs::builtin_signature`'s full list of real, implemented
introspection builtins — the actual source of truth for "is this a real
builtin" — rather than assumed to already be complete because 0.5.27 had
touched it before. Six were missing: `now_ms`, `period_ms`,
`stratum_name`, `is_supervised`, `timeout_enabled`, `timeout_ms`. All six
type-check, compile, and are fully implemented in `runtime.rs`'s
`call_function` dispatch (confirmed by reading the dispatch match, not
assumed) — genuine reads of runtime/config state, the same category as
`restart_policy_name`/`mailbox_policy_name`, which *were* already in the
list. Confirmed by execution: `axiom doctor` on a program whose only
statement is `let t = now_ms()` (and likewise for each of the other five,
individually) printed "observability use: no" despite the program plainly
reading runtime introspection state. Fixed by adding all six to
`OBSERVABILITY_BUILTINS`; 1 new regression test added, exercising all six
builtins in one parameterized loop rather than six near-duplicate test
functions.

**The rest of the sweep came back clean, checked rather than assumed:**
`compiler.rs`'s other quote-unaware-looking splits (`for`/`parfor`'s
`" in "` separator, `send`'s `" to "`, `receive`'s `" from "`) were each
worked through by hand for whether a string literal in the expression
portion could shift the split point — none can, since in every case the
separator is guaranteed to be the first (or, for `send`, deliberately the
last) occurrence relative to a fixed-shape operand that itself can never
contain the separator text. `jit.rs`'s `compile_stmt` still has a single
honest wildcard fallback (`other => Err(...)`) for every `Stmt` variant it
doesn't compile, so unsupported constructs fail loudly rather than silently
miscompiling. The apparent duplicate method names found while scanning for
diverged utilities (`measure`/`measure_forced`/`probabilities`/`bell_pair`/
`snapshot`, each appearing twice in `runtime.rs`) turned out to be a
public `QuantumValue` wrapper correctly delegating to the internal
`QuantumSnapshot`/register methods of the same name, not two independent
implementations that could drift — read through to confirm, not assumed
safe from the naming pattern alone.

1 new regression test (`main.rs`, verified via `git diff | grep -c
'#\[test\]'`). Full default test suite: 172 tests (168 run, 4 ignored).
`--features quantum,gpu,jit`: 187 tests (183 run, 4 ignored). Both green.
`clippy --all-targets --release -- -D warnings` (both feature sets, forced
rebuild), `cargo audit`, and `cargo machete` all clean.

## 0.5.33

Fourteenth round, three agents: one gave `build.rs`, PROVENANCE.md, and CI
configuration their first dedicated pass this cycle; one did an exhaustive
SPEC.md-vs-code sweep, testing every documented claim empirically rather than
re-reading; one independently re-verified 0.5.32's commit and did a full
fresh read of `compiler.rs`. Two doc-only gaps and one more real, seventh
instance of this project's most recurring bug shape were found.

**A seventh instance of the string-literal-confusion bug class, this time at
the most fundamental site of all.** `find_assign_eq` — used by
`parse_statement` itself to decide whether ANY otherwise-unrecognized line is
an assignment — scanned raw bytes with no notion of string literals, the
exact class of bug already fixed six times at rounds 8-9 for `if`/`while`/
`for`/`parfor`/`meta`/`try`/`gpu_kernel`'s own header-splitting, but never
propagated to this one, upstream of all of them. A function's tail expression
(promoted to an implicit `return`) that happened to be a plain string literal
containing an unescaped `=` — e.g. a function ending in the single line
`"status = ok"` — was misrouted into `parse_assign`, which took everything up
to that `=` (including the opening quote) as the assignment target and
failed with a confusing `Invalid assignment target name: '"status'` instead
of compiling. Fixed with the same quote-aware, escape-handling scan used
everywhere else this bug class was already closed; 2 regression tests added.

**Two real documentation gaps in SPEC.md, no code bugs** (every other claim
in the document was tested empirically — `let` persistence rules including
inside `spawn`/`try`/`finally`, `parfor` purity restrictions on both
executor paths, unary operator precedence, escape sequences, all 7 reserved
words, default `DropOldest` mailbox policy, cross-stratum policy-mismatch
rejection, transitive `gpu`/`quantum` target propagation, and
`RestartPolicy`'s three variants — all confirmed exactly as documented):
`void` was missing from the "Types" section despite being a real, mandatory
return-type keyword (`-> void` is not optional syntax for a function with no
useful return value); and 0.5.32's `gpu` device-0-only restriction was never
added to the "Advanced targets" section. Both added.

Below, the audit that gave `build.rs`, PROVENANCE.md, and CI configuration
their first dedicated pass this cycle. Two of PROVENANCE.md's claims were
re-verified empirically rather than re-read, and `build.rs`'s two failure
paths were actually exercised, not just inspected.

**`build.rs`: both nvcc-failure paths confirmed to behave exactly as
documented, not just as written.** Ran the `gpu` feature build with
`AXIOM_NVCC` pointed at a nonexistent binary (`Err` branch — "program not
found") and pointed at a real binary that isn't nvcc and exits non-zero
(`Ok(status)` non-success branch). Both printed the intended `cargo:warning`,
neither failed the build (exit code 0 either way), and neither set
`axiom_gpu_ptx_available` — confirming the CPU-math fallback this file's own
comments and PERF_GUIDE.md/SECURITY.md claim actually engages. No bug found.

**PROVENANCE.md Claim 2 (byte-for-byte reproducible release builds):
re-verified empirically, not assumed still true.** Two full
`cargo clean && cargo build --release` cycles on this machine produced
identical SHA-256 hashes for `target/release/axiom.exe`. Claim 1 (SBOM)
also re-run directly: `cargo cyclonedx --format json --all --describe
binaries` still produces a real CycloneDX file, 91 components, zero missing
license metadata — matching the table in PROVENANCE.md exactly. Both claims
hold.

**A real, confirmed gap between what CI actually checks and what every
audit round *believes* it checks, open since 0.5.25 and never closed until
now.** 0.5.25's own entry found and fixed 3 clippy warnings that "only
surface under `--all-targets` (a flag the project's own CI doesn't pass, so
they'd been sitting invisibly)" — and every round since has been running
`clippy --all-targets -D warnings` locally specifically to compensate for
that gap, without ever fixing `ci.yml` itself. Confirmed still true by
reading `.github/workflows/ci.yml`'s `clippy` job: `cargo clippy -- -D
warnings`, no `--all-targets`, unchanged since the job was added in 0.5.13.
This meant a warning introduced in test/bench/example code between rounds
could pass CI silently and only get caught the next time someone happened
to run the stricter flag by hand — exactly the failure mode 0.5.25 already
demonstrated once. Fixed by adding `--all-targets` to both feature-set
invocations in `ci.yml`. (Currently a latent-risk fix, not a live-bug fix:
`cargo clippy --all-targets -- -D warnings` and
`--all-targets --features quantum,jit` both re-run clean on the current
tree, so nothing was silently broken by the gap — it just could have been.)
The rest of `ci.yml`/`release.yml`/`nightly-fuzz.yml` was checked against
this cycle's established full verification suite (build+test for both
feature sets, clippy for both, `cargo audit`, `cargo machete`, SBOM
generation, signed provenance attestation, reproducible-build check on two
OSes) and matches with no other gaps found.

2 new regression tests (`compiler.rs`; verified via `git diff | grep -c
'#\[test\]'`). Full default test suite: 171 tests (167 run, 4 ignored).
`--features quantum,gpu,jit`: 186 tests (182 run, 4 ignored). Both green.
`clippy --all-targets -D warnings` (both feature sets, forced rebuild),
`cargo audit`, and `cargo machete` all clean. All 11 examples and 29 fuzz
seeds re-verified via `axiom check`.

## 0.5.32

Thirteenth round. Given the same worker-starvation bug had now been found
twice in a row (`parfor` in 0.5.30, `gpu_kernel` in 0.5.31), this round
targeted it directly: one agent did an exhaustive sweep of every synchronous
call reachable from `execute_statement`/`execute_function_stmt` asking "can
this block for a non-trivial time without ever yielding?", one re-verified
0.5.31's claims and proactively re-checked all of this cycle's tests for the
"reimplements the logic instead of calling the real code" pattern, and one
audited the CLI subcommands and fuzzing harness fresh. All three converged on
real findings, including two independent rediscoveries of the same bug.

**Two more instances of the worker-starvation bug class, closing out the
sweep:**
- **`Stmt::Receive` during trace recording.** `trace::receive_value`
  (`axiom run --trace <path>`) ends in a synchronous `serde_json::to_string`
  + file write + flush — never wrapped in `spawn_blocking`/`block_in_place`
  like the `ParFor`/`GpuKernel` arms right next to it. Confirmed by
  execution: receiving a 2,000,000-element list on a single-worker runtime
  took ~5.2s, during which a concurrent watcher task got 3 polls total —
  the longest-duration instance of this bug found yet. Fixed with
  `block_in_place`.
- **`Stmt::GpuKernel` in `execute_function_stmt` — the sync path 0.5.31
  missed.** 0.5.31 fixed the arm in `execute_statement` (async) but the
  identical arm in `execute_function_stmt` (sync — shared by real `fn`
  bodies and every `parfor` body) still called `execute_gpu_kernel` directly.
  A `gpu_kernel` inside a function called from a stratum's cycle reached
  this exact unprotected path — the same shape of gap 0.5.30 had for
  `parfor` in the same two arms. Confirmed on real CUDA hardware: 1 poll
  without the fix, hundreds with it. Fixed with `block_in_place`,
  independently found and fixed by two of this round's three agents
  (strong convergence, not a coincidence of one agent's framing).

A full sweep of the rest of `execute_statement`/`execute_function_stmt`
(quantum operations, the `tcp://` async paths, builtins) found nothing
else — both are now believed exhaustively covered for this bug class.

**A real, unrelated bug found independently by all three agents:
`type_checker.rs::check_channel_consistency` unconditionally skipped every
`tcp://` channel name, silently disabling type-mismatch detection for the
one case that matters.** The skip's original reasoning was backwards: the
consistency map is keyed by the literal address string, so a producer's
`tcp://0.0.0.0:9000/x` and a consumer's `tcp://203.0.113.5:9000/x` (typical
for a real bind-vs-connect pair) never collide in that map with or without
the skip — the skip protected against a false positive that couldn't occur.
Its only real effect: the SAME literal `tcp://` address declared with two
different types in two strata (e.g. `output tcp://127.0.0.1:9000/x: number`
against `input tcp://127.0.0.1:9000/x: string`) passed `axiom check` cleanly,
and `axiom graph` then silently showed only the producer's type
(`build_channel_graph`'s `or_insert` never updates after the first
insertion), completely hiding the mismatch. Removed the skip; 2 regression
tests added; confirmed the bundled examples using genuinely different
bind/connect addresses by design still pass.

**A real bug in the fuzzing harness itself, contradicting its own
documentation.** `FUZZING.md` states network I/O on `tcp://` channels is
"not exercised by fuzzing" — but `fuzz_execute`'s corpus (shared with the
other two fuzz targets, via `fuzz/seeds/`) contains two real, type-checked
`tcp://` programs, and libFuzzer runs every corpus entry at least once before
mutating. `runtime.rs`'s `TcpListener::bind`/`TcpStream::connect` have no
fuzz-mode guard, so every `fuzz_execute` run — including the 120s CI job on
every PR — was actually opening real TCP sockets with a TLS handshake on
`127.0.0.1`/`0.0.0.0`. Fixed with an explicit skip in `fuzz_execute.rs` for
any program declaring a `tcp://` channel, before `Runtime::start()`;
`FUZZING.md` updated to describe what's now actually true rather than
aspirational. Also closed a real seed-coverage gap: raw quantum gate calls
(`h(...)`, `cnot(...)`) and the `set_target` statement appeared in zero of
the 27 existing seeds or any bundled example — two new seeds added.

**Clean, nothing to fix:** the "test reimplements the logic" sweep across
every test added in 0.5.29/0.5.30/0.5.31 found no recurrence — everything
calls the real production function it claims to test. `axiom examples`,
`axiom bench`, `axiom inspect`/`graph` at their edge cases, `fuzz_parse`/
`fuzz_typecheck`, and the restart/mailbox/`tcp://`-retry code from a
supervision-focused pass in the previous round (0.5.31) were all re-checked
with nothing new to report.

4 new regression tests (`type_checker.rs` ×2, `runtime.rs` ×2 — 2 more
`#[ignore]`'d for the same documented reason as 0.5.30/0.5.31's, bringing the
total to 4; verified via `git diff | grep -c '#\[test\]'`), plus 2 new fuzz
seeds. Full default test suite: 169 tests (165 run, 4 ignored).
`--features quantum,gpu,jit`: 184 tests (180 run, 4 ignored). Both green,
including all 4 `#[ignore]`'d tests individually confirmed reliable in
isolation. `clippy --all-targets -D warnings` (both feature sets, re-verified
with a forced rebuild rather than trusting a suspiciously-fast cached run),
`cargo audit` (same one informational bincode warning, no vulnerability),
and `cargo machete` all clean. The `fuzz` crate itself was confirmed to still
build cleanly via `cargo +nightly fuzz build` (actually running the fuzzer
continues to fail to link on this Windows/MSVC environment specifically —
a pre-existing local-environment limitation unrelated to any code change,
already noted in an earlier round). All 11 examples and all 29 fuzz seeds
(27 existing + 2 new) re-verified via `axiom check`.

## 0.5.31

Twelfth round, three fresh agents: one re-verified every claim in 0.5.30's
commit from scratch, one did a dedicated fresh read of `gpu.rs`/`lib.rs`
(which also, once resumed after a false start, audited `tls.rs`/`ast.rs`/
`error.rs`), and one did a fresh read of `runtime.rs`'s supervision/mailbox/
`tcp://` retry code. Two real bugs found, both fixed; the third audit came
back clean.

**`gpu_kernel` written directly in a stratum body could freeze every other
stratum sharing the runtime's worker pool — the exact same bug class 0.5.30
fixed for `parfor`, in the sibling `Stmt` arm right next to it.**
`execute_gpu_kernel` ends in a real, blocking CUDA call (`gpu.rs`'s
`DeviceBuffer` copy, kernel launch, `stream.synchronize()`); `Stmt::GpuKernel`
in `execute_statement` called it directly, with no `spawn_blocking`/
`block_in_place`, unlike `Stmt::ParFor` immediately above it. Confirmed on
real hardware (RTX 5080): a direct call on a single-worker tokio runtime
starved a concurrent watcher task for the GPU call's entire ~430ms duration —
zero polls, not just fewer. Fixed with `block_in_place` (not
`spawn_blocking`: its closure has no `Send`/`'static` bound, so it borrows
`kernel`/`args`/`env`/`functions`/`structs` directly instead of cloning
everything). Regression test `#[ignore]`d for the identical reason as
0.5.30's `parfor` one (reliable in isolation, flaky under this suite's own
full parallelism) — its own comment documents a false-start at 20,000,000
elements that gave a misleading pass either way, because argument evaluation's
own `Vec<Value>` clone/convert step was large enough at that size to trigger
real page-fault activity that let the watcher run regardless of the actual
fix; 100,000 elements keeps that setup step negligible.

**`with target gpu 1` (or any device other than 0) compiled, type-checked,
and ran a `gpu_kernel` statement to completion with no error — silently
executing on device 0 the whole time.** `gpu.rs`'s own free functions
(`run_vector_add`/`run_saxpy`/`run_sum_reduce`/...) are hardcoded to
`GpuBackend::detect(0)` regardless of what device a stratum declares, and
`execute_gpu_kernel` never reads the stratum's actual target when routing a
call. `gpu::init_cuda` already refuses any device other than 0 for exactly
this reason ("claiming success for another id while silently running on 0
was a lie") — but that check only ever ran from `axiom bench`'s own
hardcoded `init_cuda(0)` call, never from a real stratum's declared target.
Found by an audit of `ast.rs`'s `Target::Gpu(u32)` field asking "is this
device number actually used anywhere" — it wasn't. Fixed in
`compiler.rs::parse_target_word`: any GPU device number other than 0 is now
rejected at compile time with an explicit message, closing the gap for real
`.ax` programs the same way `init_cuda` already closed it for `axiom bench`.

**Clean, nothing to fix:** the supervision/mailbox/`tcp://`-retry audit of
`runtime.rs` (restart policy at its limits, all three mailbox policies at
capacity 0/1, retry/backoff exhaustion, restart-vs-mailbox interaction) and
the `tls.rs`/`ast.rs`/`error.rs` audit (though `tls.rs`'s `server_name_for`
had zero direct test coverage before this round — closed with a new test
covering DNS names, IPv4, IPv6 bracketed/unbracketed, and the empty-string
fallback, no bug involved).

**Also confirmed, empirically, not just re-read:** every claim in 0.5.30's
own commit — the `active_spawns` drain's 5-second bound (tested against both
a spawn that panics and one that never terminates), `block_in_place`'s safety
when reached via a nested `parfor`-inside-`parfor` or a function call from
inside a `parfor` body, and that `jit.rs`'s `AssignLocal` is the only
compilation site for `Stmt::Assign` (so there's no duplicate path still using
the old, unsafe `StoreLocal`).

4 new regression tests (`src/tls.rs` ×1, `tests/tests_compiler.rs` ×2,
`src/runtime.rs` ×1, the last `#[ignore]`d for the reason above; verified via
`git diff | grep -c '#\[test\]'`). Full default test suite: 163 tests (161
run, 2 ignored). `--features quantum,gpu,jit`: 178 tests (176 run, 2
ignored). Both green. `clippy --all-targets -D warnings` (both feature
sets), `cargo audit` (same one informational bincode warning, no
vulnerability), and `cargo machete` all clean. All 11 examples and 27 fuzz
seeds re-verified via `axiom check`.

## 0.5.30

Eleventh round, three fresh agents again: one re-audited `jit.rs`/`gpu.rs`
(untouched by a fresh read since rounds 3-5), one re-compared the async
(`execute_statement`) and sync (`execute_function_stmt`) executors directly
against each other instead of against the type checker, and one independently
re-verified 0.5.29's own claims from scratch. All three found real, distinct
bugs; the third also surfaced a genuine replay-determinism bug that needed
its own dedicated investigation afterward.

**JIT: a variable declared only inside an untaken `if`/`while` branch could be
assigned to anyway.** `jit.rs`'s `CompileContext.declared` is populated at
*compile* time by visiting every `Stmt::Let` in program order, including ones
inside an `if`/`while` body that may never execute at runtime. `Stmt::Assign`
compiled straight to a `StoreLocal` once `declared` contained the name, so
`if flag { let x = 5 } x = 10; return x` called with `flag == 0` silently
returned `10.0` under `axiom bench`'s JIT path, while the interpreter
correctly rejects it ("Variable 'x' not declared") since it checks
`locals`/`Env` presence at the moment `Assign` actually executes, not at
compile time. Fixed with a new `AssignLocal` instruction that re-checks at
*runtime*, mirroring the interpreter's `map.contains_key` gate exactly — the
compile-time check is kept as a fast, still-valid rejection for names never
`let`-declared anywhere in the function at all.

**CLI: `axiom run --trace <path> <file.ax>` (flag before the positional file)
silently misread `--trace` itself as the file path.** `args.get(2)` was taken
unconditionally as the path; a flag written first produced a confusing
"failed to read '--trace': ... not found" instead of a usage error. Fixed
with an explicit check rejecting a path argument that starts with `--`.

**A `parfor` reached through a function call, not written directly in a
stratum body, could freeze every other stratum sharing the runtime's worker
pool.** `execute_statement`'s own `Stmt::ParFor` wraps the blocking call in
`spawn_blocking` specifically so a `parfor` never holds a shared tokio worker
hostage — but `evaluate`'s `call_function` runs entirely synchronously, so a
plain `let x = my_fn()` calling a function whose body (transitively) contains
a `parfor`, evaluated from a stratum's async cycle, reached
`execute_function_stmt`'s *own*, unprotected `Stmt::ParFor` arm instead,
blocking whatever thread was running that stratum's task directly. Confirmed
by execution: on a single-worker runtime, a stratum calling such a helper
function froze a second, otherwise-independent stratum for the parfor's
entire duration. Fixed with `tokio::task::block_in_place` around the call.
The auditing agent that found this bug declined to fix it itself, believing
`block_in_place` would panic when this code path runs during
`initialize_stratum_state` (the bootstrap thread, which has only `.enter()`ed
the runtime rather than being spawned as a genuine worker) — checked directly
against real tokio semantics with a standalone probe rather than taken on
faith: `block_in_place` only panics when the *current runtime* has the
`current_thread` flavor, never based on which specific thread within a
multi-thread runtime calls it. `Runtime::start` only ever constructs a
multi-thread runtime, so the call is safe unconditionally, confirmed empirically
across the bootstrap thread, a genuine tokio task, and a plain thread with no
tokio context at all (none of them panicked). Its regression test
(`runtime::tests::parfor_reached_through_a_function_call_does_not_starve_other_tokio_tasks`)
went through three designs before landing on one that isn't itself a lie: a
10ms-interval ticker task (flaked under cargo test's own default parallelism —
this file alone has 15+ other tests that build their own multi-thread tokio
runtime, and running ~100 of them concurrently oversubscribes this machine's
cores badly enough to blow through generous margins), then a ratio-based
version self-calibrated against observed elapsed time (same problem, just
harder to trigger), then a `yield_now`-based watcher counting total polls
instead of wall-clock ticks — closer, but under the full suite even the FIXED
case sometimes gets only 1-2 total polls, a genuine OS-level scheduling
artifact of this test binary's cumulative thread count, not a flaw in the fix
(reverting it and rerunning in isolation reliably shows a small, bounded
count either way — the fix itself was never in doubt, only whether a
wall-clock race could prove it under this much unrelated contention). Marked
`#[ignore]` with the full reasoning inline, runnable on demand via `cargo
test --lib -- --ignored parfor_reached_through_a_function_call`, where it
passes reliably — better an honestly-labeled manual check than a test that
cries wolf on most default `cargo test` runs.

**The real cause of the "flaky" replay test from 0.5.29, found by
deliberately stress-testing under CPU contention: `spawn`-created tasks are
detached and were never awaited by `Runtime::start` at all.** 0.5.29 widened
`concurrent_spawn_children_preserve_the_value_set_not_the_interleaving`'s
recording window, assuming the flake was "not enough measurements recorded
in time." An independent re-verification pass found it still failing
intermittently — same total measurement count between two replays of one
trace file, different value distribution — which doesn't match a
too-short-window theory at all. A dedicated stress-testing session (dozens of
repeated record+replay×2 cycles, including one run that showed *different
total counts*, 14 vs 13, between two replays of the identical file) traced
the real cause: `Runtime::start` awaits each stratum's own cycle-loop task
handle, but a `spawn`-created task is detached and was never tracked or
awaited anywhere. With a cycle limit (`axiom replay`'s, or a test's
`RuntimeConfig::max_cycles`), the final cycle's freshly-spawned child races
the parent loop's own `break` — there is no further `sleep_until` to give it
a chance to be polled — so whether it completed before `rt` dropped (aborting
it) was a real scheduling coin flip, on both the original run and every
replay. Fixed by having `Runtime::start` wait, bounded to 5 seconds, for the
shared `active_spawns` counters to drain to zero after every stratum's own
task finishes. Verified with 45+ consecutive stress-test runs showing zero
failures post-fix, against roughly 1-in-5 before it. Documented in
DETERMINISM.md's "Found while building this proof" section as the third real
defect surfaced that way — arguably the most serious one found this session,
since it meant two replays of the exact same trace file could disagree on
how much output even existed.

**Corrections to 0.5.29's own entry** (found by the independent
re-verification pass): the "159 tests, both feature sets" claim only held for
the default build; `--features quantum,gpu,jit` has 172 (now more, see
below). The "confirmed clean across 10 runs" claim about the flaky test was
real but incomplete — the fix reduced, not eliminated, the flake, for a
reason not yet identified at the time (see above for the actual root cause,
found this round).

**Also found while chasing the above: a second, unrelated pre-existing test
was ALSO flaky under cargo test's own default parallelism.**
`runtime::tests::configured_timeout_reports_timeout` builds its own
multi-thread tokio runtime (`Runtime::new()`) purely to race a 100ms sleep
against a 20ms configured timeout — a 5x margin that still occasionally
failed once enough *other* tests in the same binary were also constructing
their own multi-thread runtimes concurrently (confirmed reproducible even on
the pre-round-11 commit, unrelated to anything changed this round). Fixed by
switching it to a `current_thread` runtime (all it ever needed — one
executor racing one timer) and widening the margin to 10x, which stopped
contributing to and stopped being a victim of the shared-runtime
oversubscription. This is a real, if narrow, characteristic of this test
suite worth naming plainly: several unit tests each construct a full
multi-thread tokio runtime, and cargo test's default harness happily runs
dozens of them at once — usually fine, occasionally not, on a machine
without cores to spare. Not restructured wholesale this round (out of
proportion to the bugs actually found), but worth a future pass.

4 new regression tests (`jit.rs` ×2, `tests/tests_cli.rs` ×1, `src/runtime.rs`
×1, `#[ignore]`d for the reason above; verified via `git diff | grep -c
'#\[test\]'`). Full default test suite: 161 tests (160 run, 1 ignored by
design). `--features quantum,gpu,jit`: 176 tests (175 run, 1 ignored). Both
green, repeatedly, including back-to-back stress runs specifically targeting
the contention this round kept finding. `clippy --all-targets -D warnings`
(both feature sets), `cargo audit` (same one informational bincode warning as
0.5.29, no vulnerability), and `cargo machete` all clean.

## 0.5.29

Tenth round, three fresh agents again: one did an exhaustive `Stmt`-by-`Stmt`
comparison of `type_checker.rs::check_stmt` against `runtime.rs`'s executors,
one did the first full adversarial re-read of `trace.rs` this cycle, and one
re-verified documentation against code after 0.5.28's fixes.

**`return` inside a `parfor` body type-checked but was always silently
discarded at runtime.** The exhaustive comparison found a fourth instance of
the same divergence class 0.5.28 fixed three of — this time in the opposite
direction: the type checker was *too strict* in one case and *misleadingly
permissive* in another. A `parfor` written directly in a stratum body
(`restrict_side_effects = true`, `current_return_type = None`) rejected
`return` with "return is only valid inside function bodies" even though
`runtime.rs::execute_parallel_loop` discards every iteration's return value
unconditionally (`Ok(Ok(_)) => {}`) and never actually errors on it. Worse, a
`parfor` nested inside a real `fn` (`current_return_type = Some(_)`) let
`return` through, type-checked against the *enclosing function's* return
type — implying the value would propagate there, when `execute_parallel_loop`
discards it just the same regardless of nesting. Both cases are now rejected
consistently via `restrict_side_effects`, with a message explaining why
(`"return has no effect inside a parfor body: each iteration's return value
is discarded"`) instead of the misleading function-body message.

**Two real bugs in `trace.rs`, found by a full fresh read:**
- Two raw `.lock().unwrap()` calls (the trace writer and the replay queue map)
  were the only 2 lock sites in the whole codebase — besides one pre-existing
  case in `gpu.rs` — still missing the `unwrap_or_else(|poisoned|
  poisoned.into_inner())` recovery pattern every other lock uses. A single
  panic while either lock was held (e.g. `eprintln!` itself panicking on a
  closed/broken stderr, mid-`report_write_failure`) poisons it permanently;
  every subsequent `record()`/`next()` call then panics immediately, which
  `catch_panic` turns into a restart — a permanent restart loop for the whole
  `--trace` run instead of the one bad access being contained. Fixed with the
  same recovery pattern used everywhere else.
- `QuantumValue::serialize` deliberately refuses to serialize a qubit from a
  multi-qubit register (`register_size() > 1`, e.g. one half of a
  `bell_pair()`), since round-tripping it would silently sever the
  entanglement. But `trace::receive_value` calls `serde_json::to_string`
  unconditionally on every `receive`, for any channel type — including plain
  in-memory channels that never serialize on the live path at all. Receiving
  an entangled qubit over any channel while recording a trace now hits this
  refusal; the live run is unaffected, but that trace event is silently
  missing, and replay falls back to a fresh, unentangled `|0⟩` with **no
  diagnostic at replay time** (the one warning was printed during the
  original recording session, possibly a different process entirely). Not
  fixed — entanglement fundamentally cannot survive this runtime's per-value
  serialization without a larger representation change — documented instead
  in DETERMINISM.md's "what replay does not cover" section.

**Doc gap closed:** SPEC.md didn't document that a `parfor` body is checked
and executed as a pure function body, or that `QuantumCircuit` executes
unconditionally (the reason it counts toward "always returns"). Added a
bullet under "Scheduling model" and a new "Pure functions (`fn`)" section.

**Also found during this round's verification pass, unrelated to the three
audits:** `cargo audit` now flags `bincode` 1.3.3 as unmaintained
(RUSTSEC-2025-0141, published 2025-12-16) — documented in SECURITY.md
precisely, including why it isn't just an internal format detail (it
deserializes bytes read directly off `tcp://` sockets) and why migrating to
bincode 2.x wasn't rushed into this round. Separately,
`concurrent_spawn_children_preserve_the_value_set_not_the_interleaving`
(`tests/determinism.rs`) was found flaky under the CPU contention of a full
parallel `cargo test` run and its recording window was widened (600ms to
1500ms) — this reduced but, per an independent re-verification pass right
after this entry was first written, did **not** eliminate the flake, and for
a different reason than assumed here: two replays of the *same* trace file
produced the same total measurement count but a different value
distribution, which points at a real ordinal/replay-key race rather than a
too-short recording window. Correction, not left mis-stated: see the next
entry for the actual fix once found.

2 new regression tests (`type_checker.rs`, verified via `git diff | grep -c
'#\[test\]'`). Full default test suite: 159 tests. `--features
quantum,gpu,jit`: 172 tests (13 more unit tests than default, not 159 as
first written here — corrected after an independent re-verification counted
both configurations precisely). Both green. `clippy --all-targets -D
warnings` (both feature sets), `cargo audit` (one informational
"unmaintained" warning, documented above and in SECURITY.md — no
vulnerability), and `cargo machete` all clean. All 11 bundled examples and 27
fuzz seeds re-verified via `axiom check`.

## 0.5.28

Ninth round. One agent re-verified 0.5.27's diff (clean — found only that
one of its own new tests, `gpu_kernel_name_split_is_quote_aware`, didn't
actually exercise the fix it was named after; fixed now too), one did a
proactive sweep of the entire test suite for other instances of that
exact "test reimplements the logic instead of calling the real function"
pattern (167 tests read, none found), and the third did the first true
fresh, complete read of `type_checker.rs` this whole cycle. That last one
found two more real bugs — both the same shape as the very first bug this
whole exercise found (a statement kind the type checker treats as
"allowed here" when the runtime always executes it through the
restricted pure-function path).

**`parfor` written directly in a stratum body didn't block `send`/
`receive`/`set_period`/`set_target`/`spawn`.** Those five are rejected
only when `current_return_type.is_some()` — true inside a real `fn`, but
never true for a `parfor` sitting directly in a stratum body. Yet
`runtime.rs::execute_parallel_loop` always runs a `parfor`'s body through
the exact same pure-function executor a real `fn` body uses, regardless
of where the `parfor` itself is written — and that executor rejects all
five unconditionally. `parfor i in 0..4 { send i to out }` passed `axiom
check` cleanly and then crash-looped every cycle at runtime, restart after
restart. Fixed with a new `restrict_side_effects` flag, independent of
`current_return_type`, set for the duration of checking any `parfor`
body regardless of what encloses it.

**`always_returns` treated `QuantumCircuit` as conditional when it isn't.**
The exhaustive-return check (added a few releases back to close the
original `Spawn`/pure-function bug) intentionally excludes `If`/`While`/
`For`/`Spawn`/`Meta` from counting toward "guaranteed to return", since
none of them are certain to run. `QuantumCircuit` was grouped in with
them, but unlike them it has no condition or range — `runtime.rs` runs
its body unconditionally, exactly like `TryCatch`'s `finally` (already
correctly recognized). A function ending in `quantum { ... return x }`
was wrongly rejected as "not returning on every path" despite being
guaranteed to. Fixed by giving `QuantumCircuit` the same treatment as
`finally`.

3 new regression tests. Full default and `--features quantum,gpu,jit` test
suites, `clippy --all-targets -D warnings` (both feature sets), `cargo
audit`, and `cargo machete` all clean.

## 0.5.27

Eighth round. One agent was told to trust nothing from the previous
commit's message and re-verify every claim empirically from scratch
(warranted, given 0.5.25 turned out to contain a fix that was never
actually written) — this time everything held up. The other two did a
full fresh, complete read of `compiler.rs` and `main.rs`, the parser and
the CLI, neither of which had been read start-to-finish in one pass this
whole cycle despite plenty of targeted diff-based fixes landing in both.

**The string-literal-confusion bug already fixed once for `try`/`catch`
was never propagated to five sibling constructs.** `if`/`while`/`for`/
`parfor`'s ` {` split and `meta when`'s ` rewrite {` split all still used
a plain `split_once` — so a condition as ordinary as `if "a" == " { " {
... }` split inside the string literal itself instead of at the real
block-opening brace, failing with a misleading "Inline block bodies are
not supported" error that pointed nowhere near the actual cause. Same
story for `for`/`parfor`'s `..` range separator (`for i in f("a..b")..5`)
and `gpu_kernel`'s `(` split. All six sites now go through the same
quote-aware helper `try`/`catch` already used, extracted so it isn't
duplicated a seventh time.

**`axiom doctor`'s "observability use" detection had the exact same gap
its "quantum use" detection was already fixed for, sitting right next to
it.** `uses_quantum` chains in `globals.iter()` so a helper function using
a quantum builtin is detected; `uses_observability`, one function up in
the same file, didn't — so factoring `cycle_count()` (or any other
observability read) into a global `fn` made `doctor` silently report "no"
for a program that plainly reads it. Worse: this exact bug's own would-be
regression tests couldn't have caught it, because they reimplemented the
check inline *without* the `globals` chain instead of calling the real
function — so they kept passing straight through the bug's entire
lifetime. Fixed by extracting both checks into `program_uses_quantum`/
`program_uses_observability` functions that `print_doctor` and its tests
now both actually call, instead of a copy tests could silently drift
from. Also filled in two builtins (`active_spawns`, `last_error`) that
were genuine introspection reads per DETERMINISM.md's own list but never
made it into the doctor's detection set at all.

6 new regression tests. Full default and `--features quantum,gpu,jit` test
suites, `clippy --all-targets -D warnings` (both feature sets), `cargo
audit`, and `cargo machete` all clean.

## 0.5.26

Seventh round. Instead of another 3-agent split by topic, this round used
a fresh complete re-read of the single most-modified file
(`runtime.rs`, 6 rounds of cumulative changes and never re-read start to
finish in one pass), a targeted audit of 0.5.25's own diff, and a
project-wide consistency check across all 7 accumulated changelog entries.
All three found something — including, uncomfortably, that 0.5.25's own
headline fix was never actually written.

**The most serious bug this round: `keep_latest` mailboxes didn't keep the
latest value.** `mailbox_push`'s `KeepLatest` branch only cleared the
queue once it reached the channel's *capacity* (default 128, no
per-channel override) — below that, it just accumulated in FIFO order
like a plain `fifo`/`drop_oldest` mailbox, and `mailbox_pop` always
dequeues the *oldest* entry. In the exact scenario this policy exists
for — a fast producer, a slow consumer reading one value per cycle — the
consumer fell further and further behind and never actually saw "the
latest value" until the backlog happened to reach the global capacity.
The existing test happened to push exactly up to capacity, which
accidentally exercised the correct-looking path and never caught this.
Confirmed by execution: capacity 5, four pushes (1.0 → 4.0, never
reaching capacity), `mailbox_pop` returned `1.0`. This directly
contradicted a claim in this project's own README ("makes a correct
multi-rate pipeline ... actually writable"). Fixed by clearing on every
push that finds a pending value, not just at capacity — `keep_latest` now
holds at most one value regardless of configured capacity, which is what
"keep latest" always meant.

**0.5.25's `QuantumSnapshot` fix was never actually written — caught by an
audit that tried the round-trip itself instead of trusting the commit
message.** The shared sentinel helpers were added, and a comment above
them claimed `QuantumSnapshot` was "shared with... below," but no
`Serialize`/`Deserialize` impl for `QuantumSnapshot` was ever written — it
kept its plain `#[derive(...)]`, exactly as exposed to the
NaN/Infinity-through-JSON bug as before that entry. Actually implemented
now, using the helpers that were already sitting there unused. The
0.5.25 changelog entry has been corrected in place to describe what
really happened rather than silently rewritten.

**A related, lower-severity gap found and documented (not fixed) during
the same re-read of `runtime.rs`:** a declared mailbox policy is a no-op
on the *sending* side of an `output tcp://...` channel — the local
outbound buffer is a plain bounded `mpsc` channel, not a `Mailbox`, and a
full one just backpressures instead of applying `drop_oldest`/
`keep_latest`. Possibly intentional (blocking is arguably safer than
silently dropping outbound network data); stated precisely in
SECURITY.md either way.

**The consistency check found the changelog itself has been getting its
own "N new regression tests" counts wrong — repeatedly, including in the
entry that already prided itself on catching this once.** Re-counting
actual `#[test]` functions added in each of the last 7 commits found 5 of
7 entries wrong (0.5.20: claimed 8/8/6 per file, actually 10/14/8; 0.5.21:
claimed 2 in `tests_compiler.rs`, actually 1; 0.5.22: claimed 5, actually
2; 0.5.24: claimed 3, actually 4; 0.5.25: claimed 3, actually 1). Only
0.5.19 and 0.5.23 were exact. All five corrected in place with a note
pointing here, rather than silently edited.

2 new regression tests (`mailbox_keep_latest_holds_only_the_latest_value_even_well_under_capacity`,
`quantum_snapshot_amplitudes_survive_nan_and_infinity_through_json`) —
double-checked against `git diff | grep -c '#\[test\]'` before writing
this number down, given the paragraph above. Full default and
`--features quantum,gpu,jit` test suites, `clippy --all-targets -D
warnings` (both feature sets), `cargo audit`, and `cargo machete` all
clean.

## 0.5.25

Sixth round. Two of three agents were pointed at specific follow-ups from
0.5.24's fixes rather than open-ended re-reading: does the same
NaN/Infinity-through-JSON bug exist anywhere else, and is there any other
divergence left between the async (stratum) and sync (function) statement
execution paths beyond the loop caps already found. Both paid off. The
third agent re-verified 0.5.24's diff and found it fully correct — the
first genuinely clean "nothing to fix" audit-of-new-code result since this
exercise started.

**`QuantumSnapshot` had the identical NaN/Infinity-through-JSON exposure**
as the `Value::Number` bug fixed last round — its `amplitudes: Vec<f64>`
still derived `Serialize`/`Deserialize`, unprotected. Not currently
triggerable (`h()`/`cnot()`, the only two gates that exist, never divide
by anything except the constant √2, and `measure_forced` explicitly
rejects a zero-probability outcome before any division happens) — but
latent, and a real hazard the day a rotation/phase gate takes a
caller-supplied angle. **Correction (see 0.5.26): the fix described here
was incomplete.** This entry originally claimed `QuantumSnapshot` was
"fixed preventively" using two new shared helpers
(`non_finite_sentinel`/`sentinel_to_non_finite`) — the helpers were
written, but never actually wired into `QuantumSnapshot`'s own
`Serialize`/`Deserialize`, which kept its plain `#[derive(...)]` and
remained exactly as exposed as before this entry. Caught by 0.5.26's audit
actually attempting the round-trip instead of trusting this paragraph.

**A systematic statement-by-statement comparison of the async and sync
execution paths found one more real (if currently unreachable) divergence
and one cosmetic one:**
- `TryCatch`'s `finally` block resolved a `return` against a pending
  `catch`-expression error in *opposite* directions between the two paths
  — async let `finally`'s `return` silently swallow the error; sync
  already gave the error precedence. Unreachable through the compiler
  today (the type checker statically rejects `return` inside a stratum
  body), but reachable by any caller building the AST directly against the
  library, and a latent trap for any future relaxation of that rule.
  Aligned to the sync path's precedence: an error shouldn't be silently
  discarded by an unrelated `return`.
- The "variable not declared" error for `Stmt::Assign` read differently
  between the two paths ("...{use let first}" vs "...in function") for
  the exact same condition — unified to one wording.

Also cleaned up 3 pre-existing `clippy` warnings that only surface under
`--all-targets` (a flag the project's own CI doesn't pass, so they'd been
sitting invisibly): an item placed after a `#[cfg(test)] mod tests` block,
a redundant closure, and a float literal with more digits than `f32` can
hold. None were introduced by this session's work; found only because
verifying the previous round's "clippy clean" claim meant actually trying
the stricter flag instead of assuming.

1 new regression test (corrected — see 0.5.26; originally miscounted as
3). Full default and `--features quantum,gpu,jit` test suites, `clippy
--all-targets -D warnings` (both feature sets), `cargo audit`, and `cargo
machete` all clean.

## 0.5.24

Fifth round. Two of the three background agents this time were asked to
stop looking for generic bugs and instead hunt for one specific shape:
"two code paths meant to agree on the same input, silently disagreeing" —
the exact pattern behind the NaN/FMA/loop-cap bugs found in the last three
rounds. That reframing paid off: one real correctness bug (trace replay
corrupted by NaN/Infinity) and one real gap (a completely uncapped loop)
turned up in places no prior audit had looked. The third agent did a very
deep, semi-automated stress-test specifically of the JIT loop cap (fixed
three times running) — and this time it held: 12 hand-built topologies
plus 2,000 randomly generated ones, zero divergence from a reference
interpreter. That cap appears to finally be correct.

**Deterministic replay could silently lose data — the most serious find
this round.** `Value::Number(f64)` derived `Serialize`/`Deserialize`, and
serde_json silently serializes a non-finite float (NaN, Infinity,
-Infinity — all reachable from ordinary code, since float division never
errors) as JSON `null` with no error. `null` then fails to *deserialize*
back into an `f64`, and `trace.rs`'s replay silently skips whichever line
fails to parse, with only a generic warning. Since a channel's recorded
events are consumed FIFO, dropping one doesn't just lose that value — it
shifts every later value recorded for that same channel down by one
position for the rest of replay. Confirmed end-to-end: a trace with NaN on
a channel recorded 16 cycles and replayed only 2. Fixed with a hand-written
`Serialize`/`Deserialize` for `Value` that routes non-finite numbers
through a string sentinel instead of a bare JSON float — everything else
keeps its ordinary shape unchanged. (First attempt used `#[serde(untagged)]`
for the internal representation, which broke `tcp://` channel messages —
those use `bincode`, not JSON, and bincode has no support for untagged
enums at all. Fixed by using an ordinary tagged enum instead, which works
in both formats.)

**A stratum's `for` loop had no iteration cap at all.** Unlike `while` in
the same execution path (which already honors the configurable
`RuntimeConfig::max_loop_iterations`) and unlike `for` in a *function*
body (which has a hard-coded cap, deliberately non-configurable since that
path can't cooperatively yield), the async `for` — a stratum's own body —
could iterate an enormous but finite range (`numeric_bounds` only rejects
non-finite/out-of-range bounds, not merely huge ones) for an unbounded
amount of wall-clock time. Now mirrors `while`'s configurable cap.

**GPU `sum_reduce` isn't deterministic even against itself, and bypasses
trace/replay entirely** — documented in DETERMINISM.md rather than
"fixed," since forcing a specific reduction order would cost real GPU
throughput for a guarantee this kernel doesn't otherwise make (float
addition isn't associative to begin with). Confirmed on real hardware:
three consecutive calls with the same input gave three different results
(the CUDA kernel combines per-thread partial sums via `atomicAdd`, whose
order is unspecified). `execute_gpu_kernel` also never routes through
`crate::trace::*` the way `receive`/`measure`/`now_ms`/`spawn_admit` do, so
a program branching on a `sum_reduce` result can see a different value on
replay than it computed live.

Also fixed: a factual overcount in 0.5.23's own changelog entry (claimed 2
new tests in `jit.rs`; there was only 1 — the kind of stale-number mistake
this project has been actively hunting elsewhere).

4 new regression tests (corrected — see 0.5.26; originally miscounted as
3 — 3 in `runtime.rs`, 1 end-to-end in `tests/determinism.rs` reproducing
the exact NaN-over-a-channel replay scenario). Full default and
`--features quantum,gpu,jit` test suites, clippy `-D warnings`, `cargo
audit`, and `cargo machete` all clean.

## 0.5.23

Fourth round: 4 more background agents — a fresh re-read of 0.5.22's own
new code, a check of whether the VS Code grammar kept up with the two
syntax features added a few releases ago, a full doc-vs-code drift sweep
(the first one since a much earlier, narrower pass), and a check of
whether the fuzz corpus actually exercises those same two features. Found
one more real bug (the JIT again — third time this class of bug slipped
through), one real editor-tooling gap, three real doc inaccuracies, and a
confirmed-but-not-a-bug fuzz coverage hole.

**`jit.rs` — the per-iteration loop cap from 0.5.22 was itself still
wrong for nested loops (confirmed by execution, third time this exact bug
class has been found and fixed).** It used one cumulative counter for the
whole `execute_compiled` call, not one per loop. The interpreter caps each
*entry* into a `while` independently — an outer loop of 1,500 iterations
wrapping an inner loop of 1,500 iterations is 1,500 fresh entries of 1,500
each, none anywhere near the cap, and the interpreter runs it fine — but
the JIT's single shared counter saw the full 2,250,000 cumulative inner
`Jump`s and wrongly rejected it. Fixed by keying the counter per loop (its
own `Jump` target) and resetting it to zero whenever that loop is entered
any way other than its own `Jump` — i.e. a fresh entry, whether the very
first time or a repeat entry from an outer loop iterating again.

**VS Code syntax highlighting hadn't kept up with unary `!`.** The
`operators` grammar rule listed `!=` but never bare `!`, so `!flag`/
`!!flag` rendered as plain unstyled text instead of an operator — found
and the fix verified empirically (real tokenization via `vscode-textmate`)
before being applied. String escapes were already handled correctly; no
regression there.

**Three doc inaccuracies fixed, found by the first full doc-vs-code sweep
since much earlier in this project's history:**
- FUZZING.md claimed "23 bundled `.ax` examples" seed the fuzz corpus;
  actually 25 at the time of the check (now 27, see below) — the count
  drifted after `examples/basic/for_loop_demo.ax` was added without the
  doc being revisited.
- DETERMINISM.md cited "63 `.lock()` call sites" as the scope of a past
  deadlock audit; the real count was 61 when that sentence was written
  and is 68 now — a number restated as proof of exhaustiveness that was
  wrong from the start and only got more wrong. Replaced with a note
  explaining why no single number is restated here.
- SPEC.md's title carried a version number, "(0.3.8)", frozen at the
  file's very first commit and never updated across everything the crate
  version has been through since. Dropped rather than chased forever.

**Two documentation gaps closed** (not wrong, just missing — added to
SPEC.md): the seven reserved words (`true`/`false`/`qubit`/`h`/`measure`/
`try`/`cnot`) were nowhere documented, discoverable only via the parse
error; and SPEC.md's "Advanced targets" section didn't mention that
`with target gpu`/`quantum` enforcement propagates transitively through
helper functions (the featured fix two releases ago) — its wording read
as if only direct use in a stratum body counted.

**Fuzz coverage gap confirmed and closed, not a bug**: none of the 25
existing seeds used a unary operator or a string escape sequence — a real
disadvantage for a mutational fuzzer trying to discover bugs specific to
that code. A live 46-second fuzzing run (184,139 executions) seeded with
two new files targeting exactly these features found zero crashes; both
seeds (`basic_unary_ops.ax`, `basic_string_escapes.ax`) added to
`fuzz/seeds/` for the nightly fuzz job going forward.

1 new regression test in `jit.rs`, matching the nested-loop and
FMA-style "two paths silently disagree" bug pattern this project keeps
finding. Full default and `--features quantum,gpu,jit` test suites,
clippy `-D warnings`, `cargo audit`, and `cargo machete` all clean.

## 0.5.22

Third round of the same method: 3 more background agents, re-reading
0.5.21's own new code plus two angles not yet covered — a cross-cutting
audit of how the panic-safety machinery interacts with deterministic
trace/replay, and a fresh re-audit of `gpu.rs` (last reviewed long before
this session's rigor level went up). One real bug fixed, one real bug
found and fixed on real GPU hardware, one genuinely clean result, plus a
documented test-coverage gap.

**`jit.rs` — the loop-iteration cap from 0.5.21 was itself wrong (confirmed
by execution).** It counted total bytecode *steps*, not actual loop
*iterations* — each iteration costs several steps (condition, jump, body),
so a loop of only 900,000 iterations with a 6-statement body already
exceeded the 10-million-step budget, well under the interpreter's own
1-million-*iteration* `max_loop_iterations` default. The JIT was *more*
restrictive than the interpreter for any non-trivial loop, the opposite of
the intended fix. Now counts `Instruction::Jump` executions instead (the
only backward branch this bytecode ever emits — one per completed `while`
iteration), matching the interpreter's own 1,000,000 default exactly.

**`gpu.rs` — a real GPU/CPU divergence, found and confirmed on actual CUDA
hardware (RTX 5080), the same bug *class* as the JIT's NaN issue two
releases ago: two code paths meant to agree, silently disagreeing on the
same input.** `nvcc` was fusing `saxpy`'s `alpha * a[i] + b[i]` into a
single `fma.rn.f32` instruction (one rounding), while the CPU fallback does
the multiply and add as two separately-rounded operations — 44% of
elements differed by 1 ULP between the real GPU kernel and the
module-doc-commented "always-correct" CPU fallback, for the same input.
`vector_add`/`vector_mul` have no fusable multiply-add and were already
bit-identical either way; only `saxpy` was affected, and no existing test
could have caught it (the one test that exercises `saxpy` only uses
exactly-representable values). Fixed with `--fmad=false` in `build.rs`,
locked in by a new test comparing the real GPU and CPU paths bit-for-bit
on 100,000 non-exact values. Also removed `gpu::backend_name(device_id)` —
a free function with zero callers anywhere in the codebase (the same
"looks real, isn't" pattern fixed repeatedly earlier this project) whose
only flaw (silently ignoring any `device_id != 0`, unlike `init_cuda`,
which explicitly rejects it) turned out to not matter because nothing
called it at all.

**Clean results, stated precisely rather than left unrecorded:**
- The cross-cutting audit of `catch_panic`/mutex-poison-recovery against
  `trace.rs`'s deterministic record/replay found no bug: a captured panic
  takes the exact same code path as an ordinary `Err` (same cycle-counter
  increment, same `reset_runtime_state` call), and every `reset_*` function
  fully overwrites state rather than reading a possibly-torn value from it.
  It did surface a real, actionable test-coverage gap — no test combines a
  real panic with an active trace end-to-end — plus a related theoretical
  risk (replaying a trace against a `.ax` file edited since it was
  recorded could make replay diverge silently past the edit point). Both
  now stated precisely in SECURITY.md rather than left undiscovered.
- `tls.rs` came back clean in the *previous* round (0.5.21) after every
  claim was checked against the actual upstream `rustls`/`rcgen` source.
  This round's fresh audit of the 0.5.21 diff confirmed the depth-guard fix,
  the `declared`-tracking fix, and the NaN-rejection fix were all correct as
  written — only the iteration-counting bug above slipped through.
- `gpu.rs`'s `unsafe` blocks, CUDA error handling, and non-`saxpy` CPU
  fallbacks all came back clean, verified on real hardware across boundary
  sizes (0, 1, 255/256/257, 5,000,000 elements) rather than assumed.

2 new regression tests (corrected — see 0.5.26; originally miscounted as
5). Full default, `--features gpu`, and `--features quantum,gpu,jit` test
suites, clippy `-D warnings`, `cargo audit`, and `cargo machete` all
clean.

## 0.5.21

Same idea as 0.5.20, aimed at what that pass itself might have missed: 4
more background agents, this time re-reading the code *added* in 0.5.20
(never independently reviewed) plus three files not yet covered by a fresh
adversarial pass — `tls.rs`, `main.rs`, `jit.rs`. Found 6 more real bugs;
fixed all 6. `tls.rs` came back clean (every claim checked against the
actual upstream `rustls`/`rcgen` source, not assumed).

**The serious one, found in the audit of 0.5.20's own new code:** unary
operators (`-`/`!`, added in 0.5.20) recursed directly in
`parse_unary_with_pos` without ever consulting `MAX_EXPR_DEPTH` — the same
recursion-depth guard every *other* recursive parse site already uses
(nested parens, list literals, blocks, list types, all hardened in
`ccc10e6`, the day before 0.5.20). A chain of ~1000 consecutive `-`/`!` in
one expression crashed a release build with a real stack overflow,
confirmed by actually running it. This is exactly the bug class the project
went out of its way to harden and fuzz-test, reintroduced the same day by
a feature that didn't reuse the existing guard. Fixed by routing through
the shared `expr_depth` counter, same pattern as every sibling call site.

**`main.rs` (3 bugs, all confirmed empirically):**
- `contains_call` and `expr_uses_quantum` both had a `_ => false` catch-all
  that (silently, since the match wasn't forced exhaustive) swallowed the
  two new `Expr::Neg`/`Expr::Not` variants — so `!has_error()`, a
  completely natural idiom, was invisible to `axiom doctor`'s "observability
  use" detection. Reproduced: `doctor` reports "observability use: no" on a
  program that plainly calls `has_error()`, just wrapped in `!`. Same
  structural gap in the quantum-use detector, impact dampened there by an
  OR across the whole program. Both now have explicit `Neg`/`Not` arms.
- `collect_doctor_warnings`'s "Program declares N global statement(s)"
  warning fired on *any* global item, always — but `globals` can only ever
  contain `Stmt::Function`/`Stmt::Struct` (Axiom's grammar has no top-level
  `let`, no global mutable state at all), so the risk this warning claimed
  to guard against cannot exist. A systematic false positive on any program
  using a helper function or struct type, reproduced on two bundled
  examples. Removed outright rather than reworded — a warning that always
  fires on idiomatic code isn't salvageable by rephrasing.

**`jit.rs` (3 bugs — the hand-rolled bytecode VM behind the `jit` feature,
confirmed by actually compiling and running the repro programs):**
- `JumpIfFalse` tested only `value == 0.0`; since `NaN != 0.0` under
  IEEE-754, a NaN condition (e.g. from a division by zero) was silently
  treated as *true* — diverging from the interpreter's own `truthy()` in
  `runtime.rs`, which explicitly rejects NaN (fixed in 0.5.20). Now rejects
  NaN the same way.
- `Stmt::Let` and `Stmt::Assign` compiled identically (both just a
  `StoreLocal`), so reassigning a name that was never `let`-bound and isn't
  a parameter — a plain typo — silently succeeded under the JIT while the
  interpreter rejects exactly this with "Variable not declared". Fixed by
  tracking declared names during compilation and rejecting `Assign` to an
  unknown one at compile time.
- Unlike the interpreter's `while` loops (capped by
  `RuntimeConfig::max_loop_iterations`), the JIT's bytecode-execution loop
  had no bound at all — combined with the NaN bug above, a NaN condition
  that never changes would have hung forever instead of erroring. Added a
  10M-step ceiling.
- Context on all three: a fresh read of the interpreter/JIT boundary found
  the JIT is not actually wired into normal program execution at all — it's
  only invoked by the `bench` CLI command's performance report. These three
  bugs were latent time bombs, not live-exploitable via a normal `axiom run`
  today, but would have become real silent-correctness bugs the moment a
  future change connects the JIT to real execution (e.g. a hot-function
  counter, which the module's own structure suggests was the intent).

Regression tests added for all 6 (corrected — see 0.5.26; originally
miscounted as 2/2/4 — 1 new in `tests/tests_compiler.rs`, 2 in `main.rs`,
4 in `jit.rs` — one of the `main.rs`/`jit.rs` fixes needed two tests each
to also confirm the *legitimate* case still works, e.g. reassigning an
already-declared variable or parameter). Full default and
`--features quantum,gpu,jit` test suites, clippy `-D warnings`, `cargo
audit`, and `cargo machete` all clean.

## 0.5.20

Four background agents did a fresh adversarial re-read of the three
largest, most heavily-worked files (`type_checker.rs`, `compiler.rs`, and
`runtime.rs` split into evaluation-core and channels/spawn/supervision
halves) — not a dependency scan or a coverage tool this time, just careful
re-reading with instructions to trace concrete scenarios and cite
`file:line`, since manual re-review of files this size and this mature gets
harder to do fresh by hand. Found 13 real bugs across all four; fixed all
13, plus used the same pass to add two long-missing language features
(unary operators, string escapes) whose absence kept surfacing as
workarounds in the audits themselves.

**Type checker (5 fixes):**
- `spawn` inside a pure `fn` body was wrongly grouped with `QuantumCircuit`
  (which *is* legitimately allowed there) in one match arm, so it passed
  `axiom check` cleanly and then failed on every single call at runtime —
  the runtime rejects `Spawn` unconditionally in a function body, same as
  `send`/`receive`/`set_period`/`set_target`.
- A function whose only `return` lived inside an `if`/`while`/`for` body
  (never guaranteed to execute — Axiom has no `if`/`else`) passed
  type-checking, then silently returned the return type's default value on
  every call where that branch didn't run, with zero diagnostic. The
  "does a `return` appear anywhere" scan is now "is a `return` guaranteed on
  every path" (only an unconditional top-level `return`, or one inside a
  `try`'s `finally` block, counts).
- Two duplicate `struct`/`fn` definitions with the same name were silently
  accepted — `HashMap::insert` just kept the last one, discarding the first
  with no diagnostic. Now rejected outright.
- `[[], [1, 2], ["a", "b"]]` type-checked as one list: comparing every
  element against the *first* element's type let an empty nested list
  (`[]`, typed `List(Void)`) in the first slot fool every later comparison,
  since `List(Void)` is deliberately compatible with any list type. Now
  tracks a running "effective" element type, refined as concrete types are
  seen, so `Number` vs `String` two slots later is correctly caught.
- A global `fn` using `qubit()`/`h()`/`gpu_kernel` could never be *defined*
  at all, regardless of which stratum would call it — it was type-checked
  once, in isolation, with `current_target` at its ambient default (`Cpu`),
  since target enforcement only ever considered the immediately-enclosing
  stratum. Fixed with a fixpoint closure over the call graph
  (`compute_function_requirements`): each function's quantum/gpu
  requirement now propagates transitively through the functions it calls,
  the gate moved to the *call site* inside a stratum body (checked against
  that stratum's actual target), and the function's own definition-time
  check is suppressed while its body is checked.

**Parser (6 fixes, plus 2 new language features):**
- No unary operators at all: `-5` was a flat parse error (only workaround:
  `0 - 5`) and there was no boolean negation (`!x`) anywhere. Added both,
  as new `Expr::Neg`/`Expr::Not` AST nodes with their own precedence level
  (tighter than `*`/`/`, stacking: `--x`, `!!flag`), type-checked (`-`
  requires a number, `!` requires a bool) and evaluated at runtime.
- String literals had no escape mechanism — a `"` could never appear inside
  one; `"she said \"hi\""` terminated at the first embedded quote and the
  real cause surfaced later as an unrelated "unexpected trailing tokens"
  error. Added `\"`, `\\`, `\n`, `\t`, `\r`; any other escape is now a clear
  parse error instead of a silently-kept stray backslash.
- A malformed decimal like `1.2.3` silently parsed as
  `FieldAccess(Number(1.2), "3")` instead of erroring: the number scanner
  stops at the second `.`, and the field-access postfix parser accepted a
  digit-led "field name" right after it. Fixed by requiring a field name's
  first character to follow identifier rules (not just any alphanumeric).
- `try_expr catch catch_expr finally { ... }` split `try_expr` from the
  rest on the *first* ` catch `, but `try_expr` can be an arbitrary
  expression containing a string literal that itself contains ` catch ` —
  `try " catch " catch h finally { }` split inside the string, leaving
  `try_expr` a lone unterminated quote. Fixed with a quote-aware scan that
  ignores matches inside string literals.
- Function/struct names, parameters, and struct fields were never
  identifier-validated (unlike `let`/`assign`/`receive`/loop-variable names,
  which already were) — `fn my func(...)` parsed with the name `"my func"`
  (a space in it), producing a function no call site could ever reference.
  Duplicate parameter names and duplicate struct field names were also
  silently accepted. All four now validated/rejected.
- Builtin pseudo-keywords (`true`, `false`, `qubit`, `h`, `measure`, `try`,
  `cnot`) are intercepted unconditionally by the expression parser
  regardless of what's declared under that name — `fn h(x: number) -> ...`
  parsed fine, but every call site `h(x)` still parsed as the Hadamard gate
  expression, never a call to the user's function. Same for a
  `let`/`receive`/loop-variable named `h`. Now rejected as reserved words at
  the one place every identifier is already validated.

**Runtime (5 fixes):**
- `NaN != 0.0` is `true` under IEEE-754, so a condition that evaluated to
  NaN (e.g. from a division by zero) was silently treated as truthy —
  `while (0.0 / 0.0) { ... }` ran forever instead of erroring immediately,
  only ever stopping via the unrelated max-loop-iterations safety net.
  `truthy()` now rejects NaN with a diagnostic pointing at the likely cause.
- **No panic safety anywhere in the supervision path.** A genuine Rust
  panic inside a stratum's cycle body unwound straight through its
  `tokio::spawn`'d loop task, ending that task permanently — no restart,
  regardless of `RestartPolicy::Always`/`OnError` — and invisibly: the
  top-level `let _ = handle.await` silently discarded the resulting
  `JoinError`. Added `catch_panic`, a small hand-rolled `poll_fn`-based
  combinator (no new dependency), wrapping the cycle body so a panic
  becomes an ordinary `Err` that the *existing* restart machinery already
  knows how to handle. Same wrapping added to a `spawn` task's body and
  (via `std::panic::catch_unwind`, since that path runs on a rayon pool
  thread, not a tokio task) each `parfor` iteration.
- Every `Mutex::lock().unwrap()` (55 call sites) would itself panic on a
  poisoned lock, meaning `catch_panic` alone wasn't sufficient: one panic
  while a lock was held would poison it, and the *next* `.lock()` anywhere
  — this cycle's own cleanup, the next cycle, a concurrent `spawn` sharing
  the same `env` — panicked too, cascading one isolated failure into
  permanently wedging the whole stratum. All 55 now recover via
  `.unwrap_or_else(|poisoned| poisoned.into_inner())`, safe here because
  every caller that could observe torn state already has it rebuilt by
  `reset_runtime_state` on the restart that follows.
- `active_spawns`'s decrement after a `spawn` task's body only ran on a
  normal return (`Ok` or `Err`) — a panic skipped it entirely, silently and
  permanently inflating the counter by one per occurrence until
  `max_spawn_tasks` was exhausted by tasks that were long gone. Fixed by
  the same `catch_panic` wrapping above (the decrement is now unconditional
  again).
- A panicking `parfor` iteration unwound out through rayon's `.for_each()`
  and out of `execute_parallel_loop` entirely (per rayon's panic contract),
  taking down the whole parfor — and the calling stratum's cycle with it —
  instead of being recorded alongside every other iteration's outcome the
  way an ordinary `Err` already was. Now caught and pushed to the same
  `errors` collection.
- (Found *while* fixing the above.) `panic_payload_message(&payload)` at
  every one of its three call sites passed `&Box<dyn Any + Send>` where
  `&(dyn Any + Send)` was expected — `Box<dyn Any + Send>` itself
  implements `Any` (every `'static` type does), so the reference silently
  coerced to "the Box itself as the Any value" instead of dereferencing
  into the actual panic payload, and `downcast_ref` always missed
  regardless of what really panicked. A classic Rust footgun, caught by the
  new regression tests actually asserting on the *recovered message text*
  rather than just "an error occurred". Fixed with an explicit `&*payload`
  at all three sites.

**Not fixed, documented instead** (SECURITY.md's new "Known, accepted
limitations" section): `print`'s lack of a type tag means `Bool(true)` and
`String("true")` (among other pairs) print identically — a consequence of
untyped-at-output-by-design `print`, not a narrow bug; `ensure_value_matches_type`'s
struct check compares names only, not fields, with no known way to
trigger it since the type checker already prevents a mismatched
`Value::Struct` from being constructed via `.ax` source; a `tcp://`
listener that fails to bind is indistinguishable from a healthy-but-idle
channel in introspection today (needs a new signal, not a one-line fix).

Regression tests added for every fix above (corrected — see 0.5.26;
originally miscounted as 8/8/6 — type_checker.rs: 10 new tests;
compiler.rs: 14 new tests; runtime.rs: 8 new tests), all passing alongside
the full existing suite for both the default and `--features
quantum,gpu,jit` builds. `cargo clippy -D warnings`, `cargo audit`, and
`cargo machete` all clean for both feature sets (the one pre-existing
`bincode` unmaintained-advisory warning is unchanged from prior releases,
see PROVENANCE.md's Claim 5).

## 0.5.19

Digging into `cargo llvm-cov`'s output further (continuing from 0.5.18)
found a real, larger gap than the CLI one: the `for` statement (as opposed
to `parfor`) is used **nowhere** in the entire project — no bundled
example, no test, anywhere — only `parfor` ever appears in any `.ax`
source. `Stmt::For`'s two execution paths (the async stratum-cycle one and
the sync function-body one) had zero automated coverage and zero real
usage to exercise them incidentally either.

Manually verified correct against the real CLI first (three cases:
accumulator semantics across persistent-state cycles, restoring a
pre-existing variable shadowed by the loop variable after the loop ends,
and an empty range correctly running the body zero times while still
preserving a pre-existing variable) — all three already worked. Pinned with
three new regression tests in `runtime.rs` so a future change can't
silently break a feature that was otherwise completely unguarded, plus a
new bundled example, `examples/basic/for_loop_demo.ax`, since `for` had
literally no example anywhere to point to.

## 0.5.18

Ran `cargo llvm-cov` (code coverage) for the first time. Found that
`main.rs`'s actual CLI command dispatch — `check`/`inspect`/`graph`/`doctor`/
`examples`/`version`/`help`, the bare-path backward-compat fallback, and
the error paths for a missing file argument or an unknown command — had
**zero automated test coverage** (45.08% region / 57.88% line coverage for
the whole file). Every existing `#[cfg(test)]` in `main.rs` calls its
helper functions (`collect_doctor_warnings`, `build_channel_graph`, ...)
directly against an in-memory compiled AST; none of them go through
`run()`'s actual argument-dispatch `match`. That surface had only ever been
checked by hand, run after run, across this entire session — nothing would
have caught a regression in the dispatch logic itself.

Added `tests/tests_cli.rs`: 14 end-to-end tests spawning the real compiled
binary (same pattern as `tests/determinism.rs`), covering every documented
command, the no-arguments and bare-`.ax`-path forms, and the error paths
for missing arguments and unknown commands. `main.rs` coverage: 45.08% →
68.15% region, 57.88% → 79.30% line. Project-wide: 69.66% → 72.63% region,
70.75% → 73.85% line.

## 0.5.17

Ran `cargo machete` (unused-dependency detector) for the first time. Found
`log` — the facade crate, declared as a direct dependency, zero usage
anywhere in `src/` (this codebase logs via `println!`/`eprintln!`
throughout, never `log::info!`/`warn!`/etc.). Removed;
`env_logger::init()` still works unchanged, since that's `env_logger`'s own
transitive dependency on `log`, not something `axiom`'s code needs
directly. Same "declared but unused" pattern as the `cranelift` removal in
0.5.15 — this one a tool catches in seconds instead of a manual line-by-line
source read. `.github/workflows/ci.yml` now runs `cargo machete` on every
push and pull request (PROVENANCE.md's new Claim 6).

## 0.5.16

**Removed `src/quantum.rs` entirely** — a second, standalone quantum
simulator (its own `QuantumRegister`/`Qubit`, its own Hadamard/CNOT/measure/
Bell-pair logic, its own `#[allow(dead_code)]` at the top hinting the
problem was already half-known) with zero references anywhere outside its
own unit tests. The `.ax` language's real quantum support
(`qubit()`/`h()`/`cnot()`/`measure()`/`bell_pair()`, `with target quantum`
enforcement) lives entirely in `runtime.rs`'s own `QuantumValue`/
`QuantumSnapshot` and was never connected to this module at all — confirmed
by grepping for `crate::quantum::` (zero hits outside the file itself) and
by running `examples/quantum_watchdog.ax` end to end. Same "looks real,
isn't" pattern as `checker.rs` and the unused `cranelift` crates removed
earlier this cycle — found this time by reading `quantum.rs` itself line by
line. `runtime.rs` already has equivalent test coverage for the same
semantics (`quantum_hadamard_exposes_balanced_probabilities`,
`bell_pair_measurements_are_correlated`, ...), so no coverage was lost.

**A related, more surprising finding, documented rather than "fixed" by an
invasive refactor**: with `src/quantum.rs` gone, `grep -rn 'cfg(feature =
"quantum")'` now returns nothing — the `quantum` Cargo feature currently
gates **no code at compile time**. Verified directly: `examples/quantum_watchdog.ax`
produces identical output whether built with `--features quantum` or with
no features at all. The `.ax` language's quantum support has always been
unconditionally compiled; the only thing the feature flag ever gated was
the now-removed standalone module. Not removed outright — `full` and every
doc/script in this repo document `--features quantum`/`full` as the way to
get quantum support, and that command still works correctly, it just isn't
doing any conditional compilation. Making the flag actually gate the
language's quantum code paths would mean `#[cfg(...)]`-ing exhaustive match
arms across `ast.rs`/`compiler.rs`/`type_checker.rs`/`runtime.rs` — a large,
invasive change for what is, today, a purely internal inconsistency with no
user-visible effect. Documented precisely in `Cargo.toml` instead, the same
proportionate call already made for `too_many_arguments` in 0.5.13.

DETERMINISM.md's audit updated: the randomness claim no longer needs to
carve out an exception for `quantum.rs`'s own `rand` call, because that call
no longer exists — one fewer thing the claim has to reason about, not just
one fewer footnote.

## 0.5.15

A full pass over everything not yet examined this cycle — every source
file, every doc file, cross-checked against actual behavior.

- **Removed `src/checker.rs`**, a backward-compatibility re-export shim
  (`pub use crate::type_checker::*;`) with zero references anywhere in
  `src/` or `tests/`. Same "looks real, isn't" pattern as the `libp2p` and
  `distributed.rs` removals — no external consumers exist yet (this project
  isn't published), so there's nothing the compatibility shim is actually
  preserving compatibility for.
- **Removed three unused `cranelift` crates** (`cranelift`,
  `cranelift-module`, `cranelift-jit`) from the `jit` feature. Found by
  reading `src/jit.rs` line by line: it's a hand-rolled stack-based
  bytecode VM (its own `Instruction` enum, its own fetch/decode/execute
  loop) with zero relationship to cranelift — grep confirms `cranelift`
  appears nowhere in `src/`. The three unused crates pulled in ~33 further
  transitive dependencies for zero actual behavior, and were the sole
  source of two of `cargo audit`'s three remaining informational warnings
  (`anyhow`, `fxhash` — see PROVENANCE.md's updated Claim 5). Removing them
  dropped the dependency tree from 166 to 126 crates and eliminated both
  warnings outright — not documented as accepted, actually gone. SBOM
  component counts updated across all feature combinations.
- **Fixed two real errors in SPEC.md's "Advanced targets" section**, found
  by an independent doc-vs-code audit: it claimed `with target distributed`
  is "advisory only" — false since this session's `distributed` target
  enforcement (0.5.11) was never reflected back into this sentence; and it
  listed `jit` as a fourth `with target` value alongside `cpu`/`gpu`/
  `quantum`/`distributed` — also false, there is no `Target::Jit` and
  `with target jit` is a parse error (verified: `Error: Parse error:
  Invalid target: jit`). JIT is unrelated to stratum targets entirely — a
  separate, `--features jit`-gated compiler over standalone global
  functions, invoked only via `axiom bench`. Both corrected.
- STDLIB.md, CLI_GUIDE.md, and LEARNING_GUIDE.md were also checked against
  the actual implementation and found accurate — reported here since a
  clean result is a real finding too, not just the errors.

## 0.5.14

Ran `cargo audit` against the dependency tree for the first time. Found and
fixed one real vulnerability: `crossbeam-epoch` 0.9.18 (transitive, via
`rayon`, used for `parfor`), RUSTSEC-2026-0204, an invalid pointer
dereference — fixed with `cargo update -p crossbeam-epoch` (0.9.18 → 0.9.20,
a compatible semver bump, no `Cargo.toml` change). Also bumped `rand`
0.8.5 → 0.8.7 for RUSTSEC-2026-0097, an unsoundness checked against axiom's
actual usage (a custom `log` implementation calling `rand::rng()`
reentrantly — axiom uses stock `env_logger`, and `rand` only inside
`QuantumSnapshot::measure`, not any logging path) and concluded not
reachable here, patched anyway since a fix was free.

Three informational warnings remain, documented rather than fixed:
`bincode` (unmaintained, not vulnerable, axiom's own direct dependency —
migrating serialization formats is a disproportionate response to an
"unmaintained" severity), and `anyhow`/`fxhash` (both transitive through
`cranelift` 0.92, not something `axiom`'s own `Cargo.toml` controls). See
PROVENANCE.md's new Claim 5 for the full account.

`.github/workflows/ci.yml` now runs `rustsec/audit-check` on every push and
pull request, failing only on a real vulnerability advisory (informational
warnings are reported, not blocking) — continuous instead of a one-time
check that goes stale.

## 0.5.13

Ran `cargo clippy --all-features` for the first time this project has
recorded doing so. Result: 30 warnings, all style-level (derivable `Default`
impls, `chars().next() == Some(c)` instead of `starts_with`, manual modulo
checks, needless `return`, `field_reassign_with_default`, missing `Default`
for two constructors) — zero correctness lints. Fixed all of them (auto-fixed
where safe via `cargo clippy --fix`, reviewed each diff). Left
`too_many_arguments` (8 functions in the interpreter's execution path)
deliberately unfixed and explicitly silenced at the module level with a
comment explaining why: bundling env/channels/functions/structs/config into
one context struct would touch every call site in `runtime.rs` for a
cosmetic lint, with real risk of introducing a bug, and no correctness
benefit.

`.github/workflows/ci.yml` now runs `cargo clippy -- -D warnings` (default
and `quantum,jit` feature sets, `gpu` excluded for the same CUDA-toolkit
reason as the `test` job) on every push and pull request — a real gate, not
advisory, so the codebase stays clean instead of silently drifting back.

## 0.5.12

Added `editors/vscode-axiom/`: a TextMate grammar for `.ax` files (syntax
highlighting only — no language server, no inline `axiom check`
diagnostics). Keywords, types, targets, mailbox policies, quantum builtins,
and the full stdlib are drawn directly from `src/compiler.rs`'s own
`starts_with`/`strip_prefix` parsing patterns and `STDLIB.md`, not guessed.
Validated by actually tokenizing every bundled example (`examples/*.ax`,
`examples/basic/*.ax`) with `vscode-textmate` and `vscode-oniguruma` — the
real libraries VS Code itself uses, not a hand-inspection of the regex
patterns. Local install only (see the extension's own README); publishing
to the VS Code Marketplace is a separate decision, not made here.

## 0.5.11

Added `examples/job_pipeline.ax`: a dispatcher/worker-pool job pipeline over
a real TLS-wrapped `tcp://` connection, spawn-based concurrent processing
per job, `parfor` for a batch-validation stratum, and a deliberately
triggered runtime failure (indexing past the end of a 3-element list every
7th cycle via a persistent countdown — no modulo operator exists) that the
default `OnError` restart policy actually recovers from, verified in the
real logs (`[Reporter][cycle_error] ... [Reporter][restart] policy=OnError`
repeating every ~2.1s, other strata unaffected) rather than a simulated
health-check message pattern like the existing `watchdog_recovery.ax`.

Two real, separate gaps found and fixed while building it:

- **`with target distributed` was parsed but never enforced.** Declaring or
  omitting it changed nothing — `tcp://` channel detection in `runtime.rs`
  is purely by name prefix, independent of the declared target. The same
  "declaring a target enforces something real" contract already covered
  `gpu`/`quantum` (README's "with target is enforced, not decorative")
  just hadn't been extended to `distributed`. Fixed: a stratum using a
  `tcp://` channel must now declare `with target distributed`, checked in
  `type_checker.rs` the same way `gpu`/`quantum` already are.
  `examples/basic/distributed_demo.ax` updated (it used `tcp://` without
  the target). Two new regression tests.
- **`axiom doctor` flagged every correctly-wired `tcp://` channel as
  broken.** A listener binds `tcp://0.0.0.0:PORT/path` (all interfaces)
  while a sender connects to a specific reachable address on the same port
  (`tcp://127.0.0.1:PORT/path`, or a real hostname) — different literal
  strings by design, the same reason `type_checker.rs`'s
  `check_channel_consistency` already exempts `tcp://` channels from its
  own same-name check. `doctor`'s channel graph is keyed by the literal
  name, so it flagged every bundled `tcp://` example (including the
  pre-existing `distributed_demo.ax`) as "no consumer"/"no producer" — a
  false positive that predates this version, just never noticed before
  building a `tcp://` example carefully enough to run `doctor` on it. Fixed
  by exempting `tcp://` channels from those two specific checks (other
  checks — multiple producers on the same literal address, self-feedback,
  period mismatch — still apply). New regression test.

Also corrected `distributed_loopback.ax`'s bundled-examples description,
which claimed "tcp:// channels" — it uses a plain local channel with only
the `distributed` target keyword declared, no actual networking.

## 0.5.10

- **Verified sustained execution has no obvious leak.**
  `examples/flagship_showcase.ax` (4 strata, 200ms period) run for 180
  seconds straight under a resource sampler taken every 30s: thread count
  (17), working-set memory (6.16 MB), and OS handle count (108) were
  completely flat at every sample after startup — ~900 cycles per stratum,
  zero growth. 7,046 lines of consistent stdout, zero errors. See
  PERF_GUIDE.md's new "Sustained execution" section for the precise scope
  (one example, one machine, one 3-minute window).
- **Nightly deep fuzzing** (`.github/workflows/nightly-fuzz.yml`): all three
  fuzz targets for 20 minutes each, once a day, seeded from a growing
  corpus rather than starting cold — the same order of magnitude as the
  local soaks in FUZZING.md that actually found the four bugs documented
  there, now run continuously instead of only by hand. ci.yml's 120s/PR
  fuzz-smoke job is a regression floor, not a substitute for this.
- **Dependabot** (`.github/dependabot.yml`): weekly PRs for the main crate's
  dependencies, `fuzz/`'s separate `Cargo.lock`, and GitHub Actions
  versions — the mechanism that keeps PROVENANCE.md's SBOM/license audit
  from silently rotting as dependencies age (though the audit itself is
  still a manual re-check on a dependency-bump PR, not automated).

## 0.5.9

Added [SECURITY.md](SECURITY.md) and encrypted `tcp://` channels by default.

- **TLS for `tcp://` channels** (`src/tls.rs`): every connection now goes
  through a TLS 1.2/1.3 handshake using a self-signed certificate generated
  once per process (`rustls`/`tokio-rustls`, `ring` crypto backend to avoid
  a native `aws-lc-rs`/NASM toolchain requirement). Precisely scoped: the
  client does not verify the server's certificate against any trust anchor
  (no shared CA to check against in a from-scratch setup), so this is
  encryption against a passive observer, not authentication against an
  active man-in-the-middle. COMPETITIVE.md's ROS section updated to reflect
  the half-closed gap rather than restate the old, now-inaccurate "equally
  unauthenticated plaintext" claim.
- **Found and fixed a real, separate, pre-existing bug while wiring this
  up:** `tcp://` channel addresses with a path suffix
  (`tcp://host:port/path` — the documented, intended syntax, used by the
  bundled `distributed_demo.ax` example) never actually connected.
  `TcpListener::bind`/`TcpStream::connect` were being handed the raw string
  including the path, which isn't a valid socket address, so every such
  channel failed silently — logged as a non-fatal per-connection error, so
  there was nothing to make the total non-functionality obvious. Fixed with
  `tcp_socket_addr`, stripping everything from the first `/` onward before
  the address reaches `bind`/`connect`. `examples/basic/distributed_demo.ax`
  was itself missing a port on one side (`tcp://node-b/tasks`, no port at
  all) — fixed to a real, working, verified round-trip
  (`tcp://127.0.0.1:7001/tasks`).
- TLS also needed its own protocol fix: the original plaintext design's
  framing ("write everything, then close the TCP connection — EOF is the
  message delimiter") doesn't survive being wrapped in TLS as-is, since TLS
  has its own clean-shutdown signal (`close_notify`) distinct from the
  underlying TCP close — a bare stream drop was read by the peer as a
  truncated connection, not a clean end of message. Fixed with an explicit
  `stream.shutdown().await` after every send.
- New regression tests: `tcp_socket_addr_strips_the_path_suffix`,
  `tcp_send_and_receive_roundtrip_over_tls` (a real TLS handshake between
  this codebase's own client and server config, exercised end to end).
  The latter surfaced a genuine finding while being stress-tested (20+
  repeated full-suite runs to shake out flakiness): `send_via_tcp` can
  return `Ok` while the server's accept/read still gets a connection reset
  under concurrent load, because there is no application-level
  acknowledgment — `tcp://` delivery has always been best-effort, TLS
  didn't introduce this, testing under real concurrency just surfaced it.
  Documented in SECURITY.md rather than left for a production deployment
  to discover as an unexplained dropped message. The test itself was
  rewritten to retry the whole send-and-verify round trip instead of a
  single connect (which isn't enough, since the client-visible error is
  the wrong signal here) — 20/20 clean runs after the fix.
- PROVENANCE.md's SBOM component counts updated for the new dependency tree
  (51→91 default, 86→124 `quantum,jit`, 70→107 `gpu`, 103→139 `full`) — all
  still fully permissive, zero copyleft, zero missing license metadata,
  re-checked rather than assumed. Reproducible-build claim re-verified
  (two full clean rebuilds, byte-for-byte identical) specifically because
  `ring`'s native build script is exactly the kind of thing that could have
  reintroduced non-determinism.

## 0.5.8

Closes a gap DETERMINISM.md has documented since 0.5.2 and a concurrency
fragility found by a dedicated audit — both fixed at the root, not just
noted.

- **`spawn` admission is now traced.** Whether a `spawn` statement is
  admitted or hits `"Spawn limit reached"` used to be decided purely by a
  live atomic counter reflecting real wall-clock task completion — not
  something a trace recorded, so a program spawning near
  `RuntimeConfig::max_spawn_tasks` could see a different outcome on replay
  than it did live. Fixed with a fourth traced event kind, `spawn_admit`
  (`trace::spawn_admit_outcome`), recording the boolean outcome and forcing
  the same one on replay. Two new regression tests in `runtime.rs`.
- **Audited `runtime.rs` for lock-order-inversion deadlocks** (63 `.lock()`
  call sites across ~8 distinct mutexes). Found one place where two
  mutexes were held simultaneously — `publish_runtime_introspection` held
  `env`'s lock for its entire body while nesting `metrics.last_error` and
  every channel's mailbox lock inside it. No conflicting acquisition order
  exists elsewhere in the file today, so this never actually deadlocked —
  but it was a landmine for a future change (anything acquiring `env` from
  inside a channel/metrics code path). Removed at the root: every other
  lock is now acquired, read, and released *before* `env`'s lock is taken,
  so no two mutexes are ever held at once in that function anymore.
- **Audited both `unsafe` blocks in the codebase** (`gpu.rs`'s two
  `cust::launch!` kernel launches — the only `unsafe` anywhere in `src/`).
  Confirmed safe: buffer-length equality is checked before either launch
  (`runtime.rs::check_same_len`), and every CUDA kernel bounds-checks its
  own index against the passed element count (`if (i < n)` in
  `gpu_kernels.cu`) before touching device memory.

## 0.5.7

Extended fuzzing past parsing into actual execution. A new `fuzz_execute`
target runs anything that parses and type-checks through `Runtime::start()`
— previously excluded on the honest grounds that a generated program's own
`while true {}` running forever is legitimate, not a bug, so naive execution
fuzzing would just report its own timeouts as false crashes. Made safe
instead of skipped: every stratum capped at `max_cycles = 2` (the same
mechanism `axiom replay` uses), `max_loop_iterations` capped at 10,000,
`cycle_timeout_ms` at 50ms, and the whole run on a background thread with a
hard 500ms wall-clock deadline the harness itself enforces.

Building it surfaced a real bug — found by designing the harness's safety
bounds, not by an actual fuzzer crash, and said so plainly rather than
folded in as if it were the same kind of finding: `numeric_bounds` rejects
non-finite loop bounds and anything outside ±2^53, but `parfor i in
0..9_007_199_254_740_992 { }` sails through that check and is a legal,
type-checked program — `execute_parallel_loop` handed rayon that entire
range with no ceiling at all, unlike `while`'s existing
`max_loop_iterations` backstop. Fixed with a fixed structural limit,
`MAX_PARFOR_RANGE = 10_000_000` (a hard ceiling like `MAX_CALL_DEPTH`, not a
configurable policy — a `parfor` has no legitimate "run forever" use to
preserve). Two new regression tests in `runtime.rs`. `fuzz_execute` then
ran clean (zero crashes) for 180 seconds / 4,230 executions after the fix —
far fewer executions than the parser targets since it's genuinely running
programs (real threads, a real tokio runtime, real sleeps), not just
parsing bytes.

Also: a real mistake made and caught while wiring this up. An early local
run passed `fuzz/seeds` as the *only* corpus directory to libFuzzer, which
made it treat that committed, tracked directory as its writable corpus —
dumping ~950 generated files directly into it. Reverted
(`git checkout -- fuzz/seeds/ && git clean -fd fuzz/seeds/`), and both
`ci.yml` and FUZZING.md's reproduction instructions now explicitly pass a
scratch corpus directory first, with `fuzz/seeds` only as a read-only
second argument, so this can't happen again.

## 0.5.6

Added [COMPETITIVE.md](COMPETITIVE.md): a sourced technical comparison
against Erlang/OTP, Akka, ROS, and Lustre/SCADE, built the same way as this
repo's other claims documents — every fact about another project is cited
to a real, checked source; every claim about Axiom links to something
already verified elsewhere in this repo, not restated on faith.

- **Erlang/OTP**: Dialyzer is explicitly documented as unsound
  ("success typing," designed to avoid false positives at the cost of
  missing real defects) vs. `axiom check`'s exhaustive, compile-time
  cross-stratum channel type/policy agreement check. Erlang mailboxes have
  no bound or backpressure by default (a well-known operational pitfall,
  per Fred Hébert's widely-cited writing) vs. Axiom's per-channel
  `fifo`/`keep_latest`/`drop_oldest` policy declared in source.
- **Akka**: the September 2022 move from Apache-2.0 to the Business Source
  License (and the resulting Apache Pekko fork, now an ASF top-level
  project) vs. Axiom's `MIT OR Apache-2.0` licensing backed by
  PROVENANCE.md's actual dependency-tree audit (zero copyleft, checked not
  assumed). Akka Insights' paid-subscription observability vs. Axiom's free
  built-in introspection builtins.
- **ROS**: topic pub/sub type compatibility is checked at runtime connection
  time, not statically across the graph, vs. `axiom check`'s static
  cross-program verification. ROS 2's documented DDS discovery overhead at
  scale vs. Axiom's statically-declared channel endpoints (a real
  trade-off, not a pure win — no dynamic node discovery either). Also
  states plainly where Axiom has *no* advantage: `tcp://` channels are
  equally unauthenticated plaintext, the same gap ROS 1's own creators
  documented in the original SROS paper.
- **Lustre/SCADE**: not a flaws comparison — a stated reason Axiom isn't
  attempting DO-178C certification (industry-sourced cost figures: ~$100/
  line, months-to-years timelines) and what it offers instead: falsifiable,
  independently-verifiable engineering claims (DETERMINISM.md, FUZZING.md,
  PROVENANCE.md) rather than a certificate — explicitly not claimed as
  equivalent to a DAL-A safety case.
- Closes with an undisguised "what Axiom doesn't have" section: no
  production track record, no independent security audit, no certification
  in any regulated domain, and no ecosystem next to any of the four yet.

## 0.5.5

Added [PROVENANCE.md](PROVENANCE.md): SBOM, reproducible builds, and signed
build provenance, verified with the same "state the claim, then try to break
it" discipline as DETERMINISM.md and FUZZING.md.

- **SBOM**: `cargo-cyclonedx` generates a CycloneDX SBOM from `Cargo.lock`.
  Audited across every feature combination that builds without extra
  hardware (default: 51 components, `quantum,jit`: 86, `gpu`: 70, `full`:
  103) — every one is a permissive license (MIT/Apache-2.0/BSD-2-Clause/
  Unlicense/Zlib/Unicode-3.0/Apache-2.0 WITH LLVM-exception); zero copyleft,
  zero missing license metadata.
- **Reproducible builds**: found a real bug while testing this — two clean
  `cargo build --release` runs produced different binaries, because the
  MSVC linker stamps a build timestamp into the PE header by default (found
  by diffing the two binaries byte-for-byte and landing exactly on the COFF
  `TimeDateStamp` field). Fixed with `.cargo/config.toml`'s `/Brepro` linker
  flag (Windows-only; not needed for GNU/lld) and `codegen-units = 1` in
  `[profile.release]` (removes LLVM's parallel-codegen ordering as a
  possible source of variation). Verified byte-for-byte identical across
  repeated clean builds *and* from a second checkout at a different absolute
  path — the more common way "reproducible" claims break in practice.
  `.github/workflows/ci.yml` now has a `reproducible-build` job enforcing
  this continuously, on both `ubuntu-latest` and `windows-latest`.
- **Build provenance**: `.github/workflows/release.yml` now attests release
  binaries with `actions/attest-build-provenance` (signed, Sigstore-backed,
  no secrets to manage) on tagged releases — GitHub's documented path to the
  intent of SLSA v1 Build Level 2. Stated precisely in PROVENANCE.md, and
  flagged honestly as **not yet exercised**: this repository has no GitHub
  remote configured yet, so the workflow has never actually run. Wired and
  reviewed, not proven — that distinction is spelled out rather than
  implied away.

## 0.5.4

Added `.github/workflows/ci.yml`, closing the gap FUZZING.md flagged in 0.5.3
("no CI is configured in this repository yet, so this is currently a manual
practice"). Two jobs, on every push and pull request:

- `test`: `cargo test --release` across the default and `quantum,jit` feature
  sets (`gpu` excluded — `cust` needs a CUDA toolkit to link against, which
  hosted runners don't have), plus an `axiom doctor`/`check` sanity run.
- `fuzz-smoke`: both fuzz targets for 120 seconds each on `ubuntu-latest`
  (no Windows ASan-DLL workaround needed there), seeded from `fuzz/seeds/`.
  A crash fails the job and uploads the reproducer as a build artifact.

120s/run is a floor for catching regressions on every change, not a
replacement for the longer local soaks described in FUZZING.md that found
the three bugs fixed in 0.5.3.

## 0.5.3

Added [FUZZING.md](FUZZING.md): continuous, coverage-guided fuzzing
(`cargo-fuzz`/libFuzzer) of the parser and type checker, on the same
"state the precise claim, then try to break it" model as DETERMINISM.md.
Setting it up found and fixed three real crashes — all recursive-descent
parsing functions with no depth limit, all reproducible on a plain release
build with a hand-crafted `.ax` file, none requiring fuzzing to trigger once
known:

- `(((((...1...)))))` / `[[[[[...1...]]]]]` — unbounded expression/list-literal
  nesting in `parse_primary_expr`/`parse_list_literal`.
- `if true { if true { ... } }` — unbounded block nesting across
  `read_block`/`parse_if`/`parse_while`/`parse_for`/`parse_meta`.
- `list<list<list<...>>>` — unbounded type nesting in `parse_type_name`.

Each now returns a clean parse error ("...nested too deeply") instead of
`STATUS_STACK_OVERFLOW`, via the same depth-guard pattern `runtime.rs`
already used for interpreter call recursion. The fix needed one more round
of tuning that fuzzing itself caught: an initial depth limit of 256 was
verified safe on a plain release build, but the same fuzz targets — compiled
with AddressSanitizer, whose redzone instrumentation inflates every stack
frame — still crashed at that limit. Bisected empirically and lowered to 64,
re-verified crash-free up to 10,000-deep nesting under both build types. Four
regression tests pin all of this in `tests/tests_compiler.rs`, runnable under
plain `cargo test` with no fuzzing toolchain required.

## 0.5.2

Published DETERMINISM.md: a precise, falsifiable statement of what `axiom
replay` actually guarantees (non-blocking `receive` → no channel deadlock;
replay reproduces the exact same computed values and prints), backed by an
explicit audit (every source of real randomness, every wall-clock read, every
`HashMap`/`HashSet` iteration in the interpreter — checked, not assumed) and
precisely-scoped exclusions instead of an unqualified claim.

Writing it down formally — trying to construct a case that would break the
claim, not just restating it — found two real bugs, both fixed here:

- **A top-level (persistent) `let` calling `receive`/`measure()`/`now_ms()`
  was silently untraced.** Per SPEC.md's "State model," a top-level `let` runs
  exactly once, during stratum bootstrap
  (`Runtime::initialize_stratum_state`) — which used to run *before* the
  stratum's task, and its trace scope, existed. The single evaluation was
  live-sampled but never recorded; on replay it silently re-sampled live
  randomness instead of reproducing the original, independently on every
  separate replay invocation. Fixed by constructing the trace context first
  and wrapping that bootstrap call in `trace::with_trace_sync`.
- **The determinism test itself asserted something never actually promised**:
  raw byte-identical stdout across a run using `spawn`, which failed
  intermittently — and was the reproduction that surfaced the bug above.
  `spawn` children and `parfor` iterations are genuinely concurrent; each
  one's own values are guaranteed faithful, but the relative order two
  different concurrent tasks' `print`s land in shared stdout is a real
  scheduling artifact, never traced or promised. The test now checks
  per-task value sets instead of raw interleaved bytes — the same
  distinction now stated explicitly in DETERMINISM.md.

Also documented, not yet fixed: `spawn` admission near the configured
`max_spawn_tasks` limit is decided against a live atomic counter reflecting
real wall-clock task completion, which the trace does not capture — a
program spawning near that limit (default 256) could see a different
admit/reject outcome on replay. Narrow, honestly stated rather than silently
left unqualified.

`tests/determinism.rs` (new): three end-to-end tests against the real
compiled binary — single-task byte-identical replay, concurrent-spawn
value-set fidelity, and a regression test for the frozen-top-level-measurement
bug above. Run 5 times consecutively with zero flakiness after the fix (the
original, incorrectly-scoped version failed 2 of 3 runs before either bug was
understood).

Verified: 76/79/80/79/86 tests across default/gpu/quantum/jit/full; all 23
bundled examples check.

## 0.5.1

Targeted follow-up investigation of `runtime.rs` after 0.5.0 (that file changed a
lot this session — parfor's spawn_blocking wrapper, effective_policy, the
build_channels policy wiring — none of it had ever been scanned). Found two real
problems in code the 86-defect line scan was explicitly told to skip as
"known/by-design" (`parfor` using blocking `thread::scope`) — the *scheduling*
half of that was fixed in 0.5.0, but the underlying design was not re-examined
until now:

- **`parfor` spawned one raw OS thread per iteration, completely unbounded.**
  Measured: `parfor i in 1..2000` held 2020 live OS threads simultaneously. A
  large enough range would exhaust the process — the exact same failure mode as
  the pre-0.4.0 one-thread-per-stratum design, just relocated. Rewritten on
  `rayon`'s bounded, reused thread pool (sized to the CPU core count) — a
  dependency that had been declared in `Cargo.toml` since the start and never
  actually imported anywhere, the same "looks real, isn't" shape already fixed
  twice this session for `libp2p` and `src/distributed.rs`.
- **Quantum `measure()`/`now_ms()` calls inside a `parfor` body silently fell
  outside deterministic replay, with no error or documentation.** `parfor`
  iterations run through the fully synchronous function executor on non-tokio
  pool threads, where the trace context — a `tokio::task_local!` — cannot be
  read at all; a measurement made there was real-sampled but never recorded, and
  on replay would silently re-sample live instead of replaying the recorded bit.
  Fixed with `StratumTrace::indexed_child` (each iteration gets its own traced
  identity keyed by loop index, not an incrementing counter — the index is
  reproducible regardless of which pool thread concurrently processes it, unlike
  a counter under concurrent access) and `trace::with_trace_sync` (a
  `tokio::task_local::sync_scope`-based counterpart to the existing async
  `with_trace`, for code with no `.await` points to scope a future around).
  Verified end to end: a `parfor` of 6 iterations doing `measure()` on every
  cycle, recorded and replayed twice, reproduces the identical multiset of
  measured bits both times.

## 0.5.0

Closed the four known gaps left open after 0.4.2's line scan.

- **`with target` is a checked contract, not a hint.** It used to change nothing
  at runtime or compile time — the field was read exactly once, to be cloned
  into a parameter named `_target` and ignored. `axiom check` now rejects
  `gpu_kernel` statements unless the enclosing stratum declares `with target
  gpu`, and rejects the quantum expression forms (`qubit()`, `h(...)`,
  `cnot(...)`, `measure(...)`) unless it declares `with target quantum`.
  `set_target` inside a body now changes which target governs the statements
  that follow it, for the checker as well as at runtime. Plain builtin calls
  (`bell_pair()`, `qubit_probabilities()`, ...) stay ungated — they are
  ordinary functions, not this dedicated syntax. Fixed up the three bundled
  examples this newly rejects (`quantum_demo.ax`, `gpu_demo.ax`,
  `perf_vector_pipeline.ax` were using the constructs without declaring the
  matching target).
- **`parfor` no longer blocks a shared worker.** It runs `std::thread::scope`
  synchronously to completion; strata now share a small `tokio` worker pool
  (0.4.0), so calling it directly held a worker hostage for the whole loop and
  starved every other stratum sharing it. Routed through
  `tokio::task::spawn_blocking`, which runs it on tokio's separate blocking
  thread pool instead. Verified empirically: a fast-ticking stratum keeps
  ticking on schedule while a slow, CPU-heavy `parfor` runs concurrently on the
  same runtime.
- **Per-channel mailbox policy is now expressible in `.ax` source.**
  `MailboxPolicy::KeepLatest` existed in the runtime from the start but there
  was no surface syntax for it, so a correct multi-rate pipeline (slow
  consumer, only the latest value matters) could not be written — the only
  previous workaround was forcing matching periods. A channel declaration may
  now end with a policy keyword: `output ticks: number keep_latest` (also
  `fifo`, `drop_oldest`). Every stratum declaring the same channel must agree
  on its policy, exactly like they must already agree on its type. `axiom
  doctor`'s period-mismatch warning is suppressed when `keep_latest` is
  declared — that policy is the intentional answer to exactly that shape.
- **Removed `src/distributed.rs`**, a standalone `NetworkNode`/`Envelope`
  implementation with zero references anywhere in the codebase — pure dead
  code duplicating the `tcp://` channel support that already lives
  unconditionally in `runtime.rs`, no feature flag required. Removed the
  `distributed`/`p2p` Cargo features along with it: a feature that gates
  nothing is the same "looks real, isn't" problem this project already fixed
  once for `libp2p` (0.4.1) — leaving an empty no-op flag around would have
  been the same mistake in a new place. `cargo build --features distributed`
  now fails with a clear "does not contain this feature" instead of silently
  building a binary where that flag did nothing.

Verified: 71/74/75/74/81 tests green across default/gpu/quantum/jit/full; all
24 bundled examples still check and run; `--features distributed` now errors
as expected.

## 0.4.2

Full-codebase line scan: 113 agents scanned every line (15 scanners, one
adversarial verifier per finding), reporting 98 defects of which 86 survived
verification and 8 were refuted. All 86 are fixed in this release. Highlights,
by severity:

**High**
- The top-level parser silently skipped unrecognized declarations, so
  `stratm Main { ... }` (typo) compiled clean to an empty program.
- One malformed or merely segment-split TCP message permanently killed a
  `tcp://` channel listener and closed its port (single 4096-byte read with no
  framing + fatal `?` in the accept loop). Now reads to EOF and logs-and-continues.
- On Windows, `distributed.rs`'s accepted sockets inherited the listener's
  nonblocking mode, so every incoming message was silently dropped.
- Unbounded recursion: a `.ax` function without a base case overflowed the
  native stack and aborted the process (now a recoverable error at depth 256);
  recursive struct types did the same via default_value_for_type.
- JIT: assigning to a function parameter was silently ignored on later reads.

**Semantics & correctness**
- `finally` blocks now run even when the catch expression itself fails (both
  executors).
- `for` loops no longer delete a pre-existing variable sharing the loop
  variable's name; the prior binding is restored (both executors, checker aligned).
- Expression `try(e)` is now consistently String on both paths (checker + runtime);
  it used to be typed as e's type while holding a String on failure.
- `return` in a stratum body, `send`/`receive`/`set_period`/`set_target`/nested
  `fn` in function bodies, undeclared tcp:// channels, duplicate/missing struct
  literal fields, and bare function names as values are all now compile-time
  errors instead of guaranteed runtime failures.
- Stratum-local functions are finally callable (they type-checked but were never
  registered in the checker's table).
- Empty list literals `[]` are now assignable/passable/sendable wherever a list
  is expected.
- List channels type-check their elements (a list of strings no longer passes a
  `list<number>` channel); CPU fallbacks for GPU kernels no longer zip-truncate
  mismatched vectors.
- Negative/fractional/NaN list indices and non-finite loop bounds are errors
  instead of silent saturation; `set_period(0.4)` no longer stores a 0 period.
- Replay traces now carry a per-task identity, so a spawn's traced operations
  can no longer interleave with its parent's on replay; corrupt trace lines and
  trace write failures are reported instead of silently ignored; forcing a
  zero-probability measurement outcome is a replay-divergence error.
- Bell pairs from the standalone `quantum.rs` Qubit API now share one register —
  their measurements were completely uncorrelated before.
- Parser: comparison expressions are no longer misrouted to assignment
  (`x >= 100`), trailing `// comments` work in expressions (as SPEC.md shows),
  inline one-line block bodies are rejected instead of silently dropped, missing
  closing braces at EOF are errors, `send "go to x" to ch` parses, gpu_kernel
  accepts nested call arguments, period units other than `ms` are rejected,
  malformed types/channels/targets error instead of becoming garbage.
- CLI errors print via Display with filenames (no more quoted, double-backslash
  Debug output); `--trace` without a value is a usage error; the misleading
  per-run "JIT compiled function at 0x..." banner is gone; doctor's quantum
  detection sees actual quantum constructs, not just three builtin names.
- Spawn limit enforcement is a single atomic reservation (no more overshoot
  race); the while-loop iteration cap is configurable
  (RuntimeConfig::max_loop_iterations); GPU calls from non-initializing threads
  bind the CUDA context instead of silently falling back to CPU; huge vectors
  no longer overflow the CUDA grid computation; entangled qubits refuse
  serialization instead of silently severing.

## 0.4.1

Credibility pass: everything below was a case of Axiom not doing what it said.

**Breaking:** the parser no longer silently discards what it does not understand.
Programs that "compiled" before may now report real errors — that is the point.

- **The parser threw away stratum headers written as `stratum X { ... }`.** That
  spelling short-circuited header parsing, so every `with period`, `with target`,
  `input` and `output` written inside it was silently dropped. All ten examples in
  the beginner track used that spelling: `hello.ax`, the README's recommended
  starting point, declared `with period 1000 ms` that was ignored (it only appeared
  to work because the default is also 1000 ms); `counter.ax` asked for 500 ms and
  got 1000; `gpu_test.ax` asked for `with target gpu 0` and ran on CPU;
  `producer_consumer.ax` lost its channel declarations entirely. Both spellings are
  now parsed identically.
- **Any unrecognized statement was silently ignored.** A stratum containing
  `prnt x`, `this is complete gibberish` and a misplaced `output oops: number`
  passed `axiom check` cleanly and ran, doing nothing. For a language whose selling
  point is catching problems statically, that was the one thing the parser must not
  do. Unrecognized statements are now a parse error.
- **Four bundled examples did not compile at all** (`demo.ax`, `gpu_demo.ax`,
  `gpu_test.ax`, `producer_consumer.ax`) — pre-existing, unchanged since the first
  commit. Fixed, and a new test now compiles and type-checks *every* `.ax` under
  `examples/`, so a broken example cannot ship unnoticed again. Verified the guard
  rail actually fails when an example is broken.
- **Flagship examples printed nothing but zeros.** A top-level `let` declares
  persistent state evaluated once at startup (SPEC.md, "State model"), which
  silently froze anything computed from live data: `supervised_pipeline.ax` — the
  README's "cleanest first pipeline" — reported `cycle_count()`, tick values and
  channel state as 0 forever, and `control_plane.ax`'s entire observability body was
  frozen. Fixed in the examples, and `axiom doctor` now detects the pattern,
  including transitively (`b = a + 1` where `a` is frozen). The check deliberately
  ignores pure helpers (`max(3, 4)`) and fixed configuration
  (`restart_policy_name()`) so it does not cry wolf on correct code.
- **The `p2p` feature pulled in `libp2p` that was never imported anywhere** — 248
  extra transitive dependencies (321 vs 73 lines of `cargo tree`) for a capability
  that did not exist, and it gated a `distributed` module nothing referenced.
  Meanwhile the language's actual `tcp://` channels live in the runtime and need no
  feature flag at all. `libp2p` is gone; the feature is renamed `distributed`, with
  `p2p` kept as an alias so existing commands keep working.
- Aligned producer/consumer periods in the flagship examples so their mailboxes
  cannot grow without bound under the default `DropOldest` policy. Note the
  underlying limitation this exposed: `MailboxPolicy::KeepLatest` exists in the
  runtime but is not expressible in `.ax` source, so a correct multi-rate pipeline
  (slow consumer, latest-wins) cannot currently be written.

## 0.4.0
- **Fixed: `spawn` was completely broken.** Any `spawn { let a = 7  print a }` failed
  at runtime with `Undefined variable: a`. `execute_block` skipped top-level `let`
  for *every* block, which is right for a stratum cycle body (top-level `let` is
  persistent state, pre-initialized once — see SPEC.md "State model") but wrong for a
  spawn body, which nothing pre-initializes. It went unnoticed because no example
  used `spawn` and the only test touching it asserted the "Spawn limit reached"
  guard rail, never the happy path. Blocks now carry an explicit `BlockScope`.
- **Strata are `tokio` tasks instead of OS threads.** Each stratum used to own an OS
  thread parked in `block_on`, so thread count scaled 1:1 with stratum count. Every
  `spawn` was worse still: a whole multi-threaded `tokio` runtime (one worker per
  core) built and torn down per spawn, however trivial the body. Measured:

  | Strata | Before | After |
  |---|---|---|
  | 400 | 420 threads / 21.9 MB | 20 threads / 9.4 MB |
  | 2000 | 2020 threads / 73 MB | 20 threads / 20.7 MB |
  | 20000 | (~20020 threads — not viable) | 20 threads / 145 MB |

  Thread count is now constant regardless of stratum count.
- Added cooperative yielding (`COOP_YIELD_INTERVAL`) to interpreter `while`/`for`
  loops. Strata now share a worker pool, so a CPU-bound loop would otherwise hold a
  worker for its whole duration and starve the strata sharing it — the OS preemption
  that came free with one-thread-per-stratum is gone, and this restores fairness.
- The trace context moved from a thread-local to a `tokio::task_local`, since tasks
  migrate between workers across `.await` points. Deterministic replay was re-verified
  end to end after the migration: a live run with genuinely random quantum
  measurements still replays byte-identically, twice over.
- Recursive `execute_statement` calls now route through an explicitly `Send` boxed
  future, which is what made `tokio::spawn` possible (auto-trait inference on a
  self-recursive `async fn` can't conclude `Send` on its own).

## 0.3.11
- Fixed a real type-safety hole: two strata declaring the same channel name with
  different types (e.g. `output data: number` in one, `input data: string` in
  another) used to pass `axiom check` silently — each stratum was only checked in
  isolation. Now caught as a compile-time type error, up front.
- Fixed the root cause of a parsing bug that surfaced while building the check
  above: `tcp://host:port/path: type` channel declarations were split on the
  *first* colon (the one in `tcp:`), truncating the channel name to `"tcp"` and
  corrupting the type. Now splits on the last colon instead.
- `axiom doctor` gained three new structural checks, all against real bundled
  examples: producer/consumer period mismatches that silently drop messages
  under the default mailbox policy (found in nearly every flagship example,
  including `supervised_pipeline.ax`), multiple producers on one channel
  (non-deterministic arrival order), and self-feeding channel loops.

## 0.3.10
- The `gpu` feature now runs real CUDA kernels instead of silently computing on the
  CPU and calling it "gpu": `build.rs` compiles `src/gpu_kernels.cu` to PTX via
  `nvcc` (auto-locating the MSVC host compiler on Windows), `src/gpu.rs` loads it
  through `cust`, allocates device memory, launches, and copies results back.
  Verified on an RTX 5080: ~1.9-2.2x real measured speedup over CPU at 2M
  elements, and an honest crossover below ~100k elements where launch/copy
  overhead makes the GPU path *slower* than CPU — `axiom bench` now prints both
  numbers side by side instead of one potentially-misleading figure.
  Machines without `nvcc` still build and run correctly (falls back to CPU math
  automatically, `GpuBackendKind::CudaContextOnly`); any runtime kernel failure
  also falls back per-call rather than crashing.

## 0.3.9
- Added deterministic replay: `axiom run --trace <path>` records every `receive`, quantum `measure()`, and `now_ms()`; `axiom replay <trace> <file>` reproduces the exact same run later, independent of real thread timing.
- Documented and verified the zero-setup single-binary story (`cargo build --release` + one `.ax` file, nothing else needed).

## 0.3.8
- Consolidated the release surface into a single coherent distribution.
- Unified version references around 0.3.8.
- Removed historical patch-note clutter from the release package.
- Organized short learning examples under `examples/basic/`.
- Standardized release scripts and documentation.

## 0.3.7
- Added performance / prestige layer: bench command, GPU experimental backend, JIT subset, performance demos.

## 0.3.6
- Added product-facing surface: doctor, graph, premium demos, packaging scripts.

## 0.3.5
- Added orchestration stdlib, richer CLI, stronger docs and demos.

## 0.3.4
- Strengthened quantum and distributed feature paths.

## 0.3.3
- Added supervision, observability, restart policy, timeout metrics, runtime introspection.

## 0.3.2
- Added bounded mailboxes, backpressure policies, retry/backoff, spawn limits.

## 0.3.1
- Hardened parser precedence, runtime `let` semantics, and test coverage.
