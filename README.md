# Axiom 1.0.0

Axiom is a **reactive orchestration language and runtime** built around **strata**, **typed channels**, **supervision**, **observability**, and optional **advanced targets** such as quantum, distributed, GPU, and JIT execution.

**Version 1.0.0**: the first stable release, after 26 rounds of adversarial
auditing, a hand-built real application exercise that found a bug no audit
round had, and a dedicated final-readiness pass. What 1.0.0 commits to,
precisely: the core language and runtime — strata, typed channels, mailbox
policies, supervision, observability, and the CLI — gets a major version
bump for any breaking change from here on, not a silent change under a 0.x
banner. What it deliberately does **not** claim: the optional feature-gated
advanced targets (`gpu`, `quantum`, `jit`) keep whatever honest maturity
label they already carried (`jit` and quantum support remain explicitly
experimental; GPU execution remains real but slower than the CPU fallback
at every measured size — see PERF_GUIDE.md). Also still true: CI has never
executed on real GitHub-hosted infrastructure, since this repository has no
remote yet — everything has been verified by the same commands run locally.
Full breakdown in CHANGELOG.md. Version **0.5.45**: prompted by a concrete question — is this ready to be a
final release — two fresh audits (of `jit.rs`/`gpu.rs`, the least recently
scrutinized files, and of `STDLIB.md` against the real implementation) plus a
full re-check of every "known, accepted limitation" already on record.
Found and fixed: a process-wide GPU mutex that could permanently poison
itself on a panic instead of falling back to CPU as documented; a dangling
raw pointer in the JIT compiler's public API that nothing anywhere actually
used (removed outright, not just documented); a `tcp://` bind-failure
limitation that was already fixed two rounds ago but still listed as open;
a missing determinism test for a real panic-and-restart cycle under active
tracing; a struct-channel type check that compared only the struct's name,
never its fields; and a stdlib documentation gap that left one runtime
builtin (`cycle_count()`) unclassified in the replay-determinism caveat.
Full breakdown in CHANGELOG.md. Version **0.5.44**: a different kind of round — instead of another adversarial
audit pass, a real (if small) monitoring/alerting pipeline built by hand, the
way an actual user would, to surface usability friction a fuzzer can't find.
It found one: `axiom doctor`'s frozen-`let` detector only caught the case
where the frozen value derived from a `receive`d variable, missing the
equally common case of an assignment-based counter (`let tick = 0; tick =
tick + 1`) — the exact accumulator idiom SPEC.md itself teaches. Fixed, and
confirmed to generalize (it caught the identical mistake a second time, on a
struct literal, while the example was being extended). The finished pipeline
is now `examples/monitoring_pipeline.ax` — struct-typed channels including
over a real `tcp://` hop, `keep_latest` under a genuine rate mismatch,
`parfor` batch auditing, and a real crash-and-restart cycle, all exercised
together. Three confirmed-correct-but-undocumented behaviors found along the
way are now written down: `list<T>` has no growth operation, `try(...)`
always returns a `string` (even on success), and redirecting stdout/stderr
together can interleave the two streams into garbled lines. Full breakdown
in CHANGELOG.md. Version **0.5.43**: twenty-fourth round, a deliberate shift after 23 rounds
of ad hoc audits (six in a row finding a real bug each) from "find one
more thing" to "make what we've already found stick." A systematic pass
checking every prior fix for an unfixed structural twin found exactly
that: round 23 fixed the type checker's `current_target` leaking out of
conditionally-executed blocks (`if`/`while`/`for`/`spawn`); `self.vars` —
the table backing every variable-existence check — had the identical
exposure and was never touched by that fix. `if 0 { let x = 5 }` followed
by `print x` type-checked cleanly and then crashed every single cycle at
runtime with "Undefined variable: x." Fixed the same way. Also this round:
a permanent, deterministic random-program generator now runs on every
`cargo test` (no new dependency, ~300 generated programs per run,
compensating for `cargo fuzz` not linking reliably on this project's
primary platform), and a new `CONTRIBUTING.md` states directly the pattern
this whole cycle kept finding — an untested guarantee in a comment is a
guess, not a guarantee. Full breakdown in CHANGELOG.md. Version **0.5.42**: twenty-third round, and the most consequential
type-checker finding since round 19. `with target quantum`/`with target
gpu`'s enforcement — meant to be "a real, checked contract" — could be
defeated entirely by a `set_target` placed inside a branch the type checker
itself could see would never run: `if 0 { set_target quantum }` followed by
`qubit()` type-checked with zero diagnostic, and the same held for an
empty-range `for` loop and a `spawn` body (which runs on its own decoupled
timeline regardless). Fixed by saving and restoring the effective target
around every conditionally-executed block. Also this round: the first
dedicated audit of the release and nightly-fuzz CI workflows found real
supply-chain hygiene gaps — a fuzzing job with no overall timeout, GitHub
Actions permissions granted workflow-wide instead of per-job, and every
action reference pinned from a mutable tag to the exact commit SHA it
currently resolves to. Full breakdown in CHANGELOG.md. Version **0.5.41**: twenty-second round, two more real bugs. A UTF-8 BOM at
the start of a `--trace` recording's `.jsonl` file silently corrupted
replay — the first event's value vanished, every later one shifted a
position early — the exact same failure shape as round 5's NaN/Infinity
bug, this time triggered by a trace file ever touched by a Windows text
editor. Fixed the same way as round 21's `.ax`-file BOM fix. And a stratum
declaring the same channel name twice in its own `input`/`output` list
(not two strata disagreeing — one stratum contradicting itself) produced
misleading errors, or, worst case, crashed `axiom run` with a message
blaming a phantom "another axiom process" for what was actually the
program's own single process trying to bind the same `tcp://` address
twice. Fixed with a new duplicate-channel check. A third audit re-measured
every numeric claim across `PERF_GUIDE.md`/`SECURITY.md`/`PROVENANCE.md`/
`DETERMINISM.md` against the current codebase and found nothing stale.
Full breakdown in CHANGELOG.md. Version **0.5.40**: twenty-first round. A UTF-8 byte-order mark at the start
of a `.ax` file broke compilation with a misleading error — directly
relevant on Windows, this project's primary platform, since PowerShell's own
file-writing tools default to UTF-8-with-BOM. Fixed by stripping it before
the lexer ever sees the source. Also this round: the exact same
hash-seed-dependent non-determinism bug fixed in round 20 for
`check_struct_recursion` turned out to already be present in the *other*
check round 20 added in the same commit, `check_declared_type_references` —
found by a systematic sweep of every `HashMap`/`HashSet` iteration in the
codebase prompted directly by that first fix, confirmed with 20 consecutive
real CLI runs splitting 12/8 between two equally-correct error messages for
the same input. Fixed the same way, and `DETERMINISM.md`'s own audit claim
re-verified and precisely re-scoped rather than left stale. A third audit
re-confirmed no regression across every prior round's `struct`/`gpu`/
`quantum`/`parfor` type-checker rules. Full breakdown in CHANGELOG.md.
Version **0.5.39**: twentieth round, two more real bugs, both prompted
directly by round 19's discovery that a struct-related check believed to
exist actually didn't. A struct field, function signature, or channel
naming a struct that doesn't exist anywhere in the program used to be
accepted silently — `axiom check` only ever validated a struct name at the
point a value of that type was actually constructed, never at the point a
type was merely declared. Now checked everywhere a struct name can appear,
including nested inside `list<...>`. And the error message for a
struct-cycle rejection (round 19's fix) turned out to be non-deterministic
across separate real CLI runs of the identical file — a `HashMap`'s
iteration order, reseeded fresh per process, decided which struct's name
opened the reported cycle. Caught only by running the compiled binary
repeatedly rather than trusting a single `cargo test` process, which only
ever sees one hash seed. Fixed by sorting before the walk. Full breakdown
in CHANGELOG.md. Version **0.5.38**: nineteenth round, two real bugs in different subsystems,
same underlying shape as round 18's. Two `axiom run` processes both
declaring an `input tcp://` on the same port used to leave the losing
process running silently forever — its bind failure buried in one log line,
the stratum then printing `cycle_ok` every cycle like a healthy channel that
could never actually receive anything. Fixed by binding synchronously before
any cycle starts, so a losing process now fails fast with one clear error.
And the type checker silently accepted a `struct` referencing its own type
with no indirection (`struct Node { next: Node }`) — a real, silent
violation of the language's own static typing, since no such value could
ever be constructed and the runtime quietly substituted `Value::Void` for
the field on every cycle instead. Now rejected at compile time with a
message naming the exact cycle. A third audit re-verified round 18's fix
independently and gave `axiom bench`/the JIT's measurement logic its first
dedicated look this cycle — came back clean. Full breakdown in
CHANGELOG.md. Version **0.5.37**: eighteenth round. Two real `axiom run --trace <path>`
processes pointed at the same file used to silently corrupt each other's
recording — an OS-process-level race (not a within-process concurrency bug)
that had sat outside every prior round's focus, losing roughly half of a
run's events with almost no diagnostic. Fixed with a real OS-level advisory
file lock. Also this round: a from-scratch random `.ax` program generator
(1,250+ programs, compensating for `cargo fuzz run` not linking reliably on
this Windows setup) and a dedicated concurrent-GPU audit (90,000+
`gpu_kernel` calls across an 8-minute stress run, nested inside a `parfor`
against two other strata hammering the GPU at once) both came back clean —
the latter surfacing and documenting a real, previously-unstated
architectural fact: GPU calls are globally mutex-serialized, not run in
parallel on the device. Full breakdown in CHANGELOG.md. Version **0.5.36**: seventeenth round, and a real crash bug fixed *twice* in
the same round because the first fix repeated its own mistake one build
profile later. `MAX_CALL_DEPTH` (recursion depth guard) was found unable to
prevent an ordinary missing-base-case recursive function from crashing the
whole process with an uncatchable native stack overflow — measured at depth
223 on a release build, lowered from 256 to 64 to fix it. Then the new
regression tests, run through `cargo test`'s own default debug build,
immediately crashed the same way: debug builds use far more stack per call
frame, and the real debug-mode crash point turned out to be depth 40 — below
the "fixed" cap of 64. Lowered again, to 16, with the full two-part story
documented in SECURITY.md rather than just declaring it fixed once and
moving on. Also this round: `Runtime::start()` was the one place in the
whole call chain that panicked on a recoverable setup failure instead of
returning a clean `Result`, and two documentation gaps closed in STDLIB.md/
DETERMINISM.md (`has_error()`'s replay-coverage gap, and a new section
cross-referencing which of the 27 stdlib builtins survive `axiom replay`).
Full breakdown in CHANGELOG.md. Version **0.5.34**: fifteenth round. A real, measured GPU performance
regression found in the docs, not the code: `PERF_GUIDE.md`'s headline claim
(GPU ~1.9-2.2x faster than the CPU fallback, from 0.3.10) was re-measured on
the same hardware this cycle's GPU fixes were verified on — today the GPU is
actually ~2.3-3x *slower* across the whole size range tested, no crossover
point found. Corrected. Also: `axiom doctor`'s observability detection was
missing 6 real introspection builtins (`now_ms`, `period_ms`,
`stratum_name`, and three more — the same bug shape already fixed once for
a different subset in 0.5.27), the VS Code extension had no syntax
highlighting at all for `quantum { ... }` blocks, and `CLI_GUIDE.md`'s trace
JSON example was stale since the round-3 NaN/Infinity fix. And, for the
first time this cycle: a sincere, fully-executed attempt to break `axiom
replay`'s determinism guarantee across four concrete scenarios — including
one serious-looking false positive investigated to ground — came back
completely clean. Full breakdown in CHANGELOG.md. Version **0.5.33**: fourteenth round. A seventh instance of this project's
most recurring bug shape — a parser routine confused by an unescaped
character inside a string literal — turned up at the most fundamental site
yet: `find_assign_eq`, which every statement line passes through to decide
whether it's an assignment at all, misrouted a function's tail string
literal containing `=` into a bogus assignment-target error instead of
compiling it as an implicit return. Also this round: two real SPEC.md
documentation gaps closed (the `void` type, and 0.5.32's `gpu` device-0-only
restriction — no code bugs, everything else in the spec tested exactly as
documented), and a real gap between CI and what every round believed it
verified — `ci.yml`'s clippy job had been missing `--all-targets` since it
was added, meaning every round this cycle had been compensating for it by
running the stricter flag locally without ever fixing the workflow itself.
Full breakdown in CHANGELOG.md. Version **0.5.32**: thirteenth round, targeted directly at a bug class found
twice in a row — every synchronous call reachable from the stratum-cycle and
pure-function executors was swept for "can this block without ever
yielding?" Two more instances found and fixed: `receive` during
`--trace` recording (a synchronous file write — the longest-duration
starvation case found yet, ~5.2s), and `gpu_kernel` inside a function called
from a stratum, the sync-executor twin of 0.5.31's fix that got missed —
independently rediscovered and fixed by two of this round's three agents.
Both executors are now believed exhaustively covered. Also found, by all
three agents independently: a `tcp://` channel type-mismatch check that had
been silently disabled by backwards reasoning since it was written (the
check is keyed by literal address string, so the "false positive" it was
guarding against couldn't happen — its only real effect was hiding the one
case that matters, the same address declared with two different types). And
a real bug in the fuzzing harness itself: `fuzz_execute` was quietly opening
real TCP sockets on every CI run, contradicting `FUZZING.md`'s own claim that
network I/O isn't fuzzed — now actually true. Full breakdown in
CHANGELOG.md. Version **0.5.31**: twelfth round. The exact same worker-starvation bug
0.5.30 fixed for `parfor` turned up in the sibling `Stmt::GpuKernel` arm right
next to it — a `gpu_kernel` written directly in a stratum body could freeze
every other stratum sharing the runtime, confirmed on real CUDA hardware
(zero scheduling for ~430ms), fixed the same way (`block_in_place`). Also
found: `with target gpu 1` (any device number other than 0) compiled and ran
cleanly while silently executing on device 0 the whole time — `gpu.rs`'s own
functions are hardcoded to device 0 and never actually read the declared
target; now rejected at compile time. Two other audits (supervision/mailbox/
`tcp://` retry logic, and `tls.rs`/`ast.rs`/`error.rs`) came back clean,
though the latter closed a real test-coverage gap on `tls.rs`'s hostname
fallback logic. Full breakdown in CHANGELOG.md. Version **0.5.30**: eleventh round, and probably the most consequential
determinism finding yet. `axiom replay` on one fixed trace file, run twice
back to back, could print a *different number* of measurements each time —
not a different value, a different count — because `Runtime::start` never
awaited `spawn`-created detached tasks, so the final cycle's freshly-spawned
child raced the parent's own loop shutdown and could be silently aborted
before it ran. Found by deliberately stress-testing under CPU contention
after an independent re-verification pass showed 0.5.29's own flaky-test fix
was incomplete; fixed by waiting (bounded) for spawned tasks to drain before
the runtime returns, verified clean across 45+ repeated stress runs where it
previously failed roughly 1 in 5. Also this round: a JIT bug where a variable
declared only inside an untaken `if`/`while` branch could still be assigned
to (the JIT checks declarations at compile time; the interpreter checks at
runtime — now both do), a `parfor` reached through a function call (not
written directly in a stratum body) that could freeze every other stratum
sharing the worker pool, and a CLI usability fix for a misplaced `--trace`
flag. Full breakdown in CHANGELOG.md. Version **0.5.29**: tenth round. A fourth instance of the recurring
"checker vs. runtime" divergence, this time in the opposite direction:
`return` inside a `parfor` body used to type-check (sometimes even against
the *wrong* function's return type) while `runtime.rs` always silently
discards it — now rejected consistently, with a message explaining why. A
full fresh read of `trace.rs` found two real bugs: two raw `.lock().unwrap()`
calls that could permanently poison and restart-loop a `--trace` run, and a
silent, undiagnosed replay divergence when an entangled qubit crosses a
channel while recording (documented, not fixed — entanglement can't survive
this runtime's per-value serialization). Also caught during this round's
verification: `cargo audit` newly flags `bincode` as unmaintained
(documented in SECURITY.md) and a determinism test found genuinely flaky
under CPU contention (fixed by widening its timing margin). Full breakdown
in CHANGELOG.md. Version **0.5.28**: ninth round. The first true fresh, complete read of
`type_checker.rs` this whole cycle found two more instances of the
original bug shape this exercise started with: a `parfor` written
directly in a stratum body could `send`/`receive`/`spawn` right through
`axiom check`, then crash-loop every cycle at runtime, because only
`current_return_type.is_some()` gated those statements — but
`runtime.rs` always runs a `parfor` body through the same restricted
pure-function executor regardless of where the `parfor` sits. And a
function ending in `quantum { ... return x }` was wrongly rejected as
"not returning on every path," since `QuantumCircuit` was grouped with
the genuinely conditional statements when it isn't one — it runs
unconditionally, like `TryCatch`'s `finally`. Both fixed. A proactive
sweep of all 167 tests for the "test reimplements the logic instead of
calling the real code" pattern found in `main.rs` last round turned up
nothing else. Full breakdown in CHANGELOG.md. Version **0.5.27**: eighth round. One agent was told to trust nothing
from the last commit and re-verify every claim from scratch — this time
everything held up. The other two did the first true start-to-finish
fresh reads of `compiler.rs` and `main.rs` this whole cycle. Found: the
string-literal-confusion bug fixed once for `try`/`catch` was never
propagated to `if`/`while`/`for`/`parfor`/`meta`'s own header-splitting
(`if "a" == " { " { ... }` broke), and `axiom doctor`'s "observability
use" detection was missing the exact same `globals.iter()` chain its
"quantum use" detection right next to it already had — undetected by its
own tests, which reimplemented the buggy check inline instead of calling
the real function. Both fixed; the doctor checks now share one real
implementation with their tests instead of a copy that could silently
drift. Full breakdown in CHANGELOG.md. Version **0.5.26**: seventh round. The worst find was self-inflicted — a
full fresh re-read of `runtime.rs` (six rounds of changes, never re-read
start to finish in one pass) found that `keep_latest` mailboxes didn't
actually keep the latest value below their configured capacity, silently
behaving as a plain FIFO instead and contradicting this very README. Also
found: last round's headline fix (protecting `QuantumSnapshot` from the
same bug class) was never actually written despite the commit message,
changelog, and a code comment all claiming it was — caught by an audit
that tried the round-trip itself rather than trusting the claim, now
actually fixed. And, fittingly, a project-wide consistency pass found the
changelog has been miscounting its own "N new tests" in 5 of the last 7
entries — corrected in place rather than silently rewritten. Full
breakdown in CHANGELOG.md. Version **0.5.25**: sixth round, two agents pointed at specific
follow-ups instead of open-ended re-reading — "does last round's NaN/JSON
bug exist anywhere else" and "any other divergence left between the
stratum and function execution paths." Both found something:
`QuantumSnapshot` had the identical latent NaN exposure (not yet
triggerable — only H/CNOT exist, and neither can produce it — but a real
hazard for a future gate), and `TryCatch`'s `finally` resolved a `return`
against a pending error in opposite directions between the two paths. The
third agent re-verified last round's diff and, for the first time this
whole exercise, found nothing to fix. Also cleaned up 3 clippy warnings
that only appear under `--all-targets`, a flag the project's own CI
doesn't pass — found only by actually checking rather than assuming the
previous "clippy clean" claim covered it. Full breakdown in CHANGELOG.md. Version **0.5.24**: fifth round, this time asking two of the three agents
to hunt for one specific shape — "two paths meant to agree, silently
disagreeing" — rather than generic bugs. Found the most serious replay bug
yet: a `NaN`/`Infinity` value sent over a channel (ordinary, since float
division never errors) silently corrupted the trace file's JSON, and
replay lost every value recorded after it — 16 cycles recorded, 2 replayed.
Fixed with a hand-written serializer (careful to keep working with
`bincode`, used separately for `tcp://` messages). Also closed a real gap
— a stratum's `for` loop had no iteration cap at all, unlike `while` right
next to it — and documented, rather than "fixed," that GPU `sum_reduce`
isn't even deterministic against itself on real hardware. The third
agent's job was checking whether the JIT's loop cap (fixed three rounds
running) finally holds: 12 hand-built cases plus 2,000 randomly generated
ones later, it does. Full breakdown in CHANGELOG.md. Version **0.5.23**: fourth round. The JIT's loop cap needed fixing a
*third* time (one counter for the whole call instead of one per loop, so
nested loops could hit the cap even though the interpreter runs them
fine) — the same "two things that should agree, quietly don't" bug shape
this project keeps finding in code with two parallel execution paths.
Also fixed: VS Code's syntax grammar never picked up unary `!` (renders as
plain text), three stale numbers/dates in the docs found by the first
full doc-vs-code sweep in a long while, and two real documentation gaps
(reserved words, transitive quantum/gpu enforcement through functions —
both existed in code but were never written down). Fuzzing had zero seeds
exercising unary operators or string escapes; added two, confirmed clean
with a live run. Full breakdown in CHANGELOG.md. Version **0.5.22**: third round of the same audit method. Found and fixed
the JIT's own iteration-cap fix from last round (it counted bytecode steps
instead of loop iterations, making it *more* restrictive than the
interpreter), and — the more interesting one — a real GPU/CPU divergence on
`saxpy` confirmed on actual CUDA hardware: `nvcc`'s FMA fusion made 44% of
elements differ by 1 ULP from the "always-correct" CPU fallback for the
same input. Fixed with `--fmad=false`. A cross-cutting audit of
panic-safety vs. deterministic replay came back clean, and a fresh
line-by-line re-audit of `gpu.rs`'s `unsafe` blocks and CUDA error handling
found nothing — both verified on real hardware, not assumed. Full
breakdown in CHANGELOG.md. Version **0.5.21**: 4 more background agents, this time re-reading 0.5.20's
own new code plus three files not yet freshly audited (`tls.rs`, `main.rs`,
`jit.rs`). Found the sharpest kind of regression: unary operators (added in
0.5.20) recursed without checking the parser's own recursion-depth guard —
a chain of ~1000 `-`/`!` crashed a release build with a real stack
overflow, the exact bug class this project fuzz-tested and hardened the
day *before* introducing it. Fixed, plus 5 more real bugs (2 in `main.rs`'s
doctor detection, 3 in the JIT's bytecode VM — none live-exploitable today
since the JIT isn't wired to real execution yet, but all silent
correctness bugs waiting for the day it is). `tls.rs` came back clean.
Full breakdown in CHANGELOG.md. Version **0.5.20**: four background agents did a fresh adversarial re-read
of the type checker, parser, and runtime — not a tool this time, just
careful re-reading. Found and fixed 13 real bugs, the most serious being
that a genuine Rust panic anywhere in the interpreter used to unwind
straight through a stratum's supervising task and end it *permanently*,
invisibly, regardless of `RestartPolicy` — supervision's whole reason to
exist. Also added two long-missing language features the audits kept
tripping over: unary operators (`-5`, `!flag` — previously unwritable at
all) and string escape sequences (`\"`, `\\`, `\n`...). Full breakdown in
CHANGELOG.md. Version **0.5.19**: the `for` statement (not `parfor`) turned out to be
used **nowhere** in the entire project — no example, no test. Manually
verified correct against the real CLI (accumulator semantics, shadowed-variable
restore, empty range), then pinned with three new regression tests and a
new bundled example, `examples/basic/for_loop_demo.ax`. Version **0.5.18** ran `cargo llvm-cov` for the first time and found the
CLI's actual command dispatch (`check`/`inspect`/`graph`/`doctor`/
`examples`/`version`/`help` — everything in `main.rs`'s `run()`) had zero
automated test coverage, checked only by hand all session. Added
`tests/tests_cli.rs`: 14 end-to-end tests spawning the real binary.
`main.rs` coverage: 45%/58% → 68%/79% (region/line). Version **0.5.17** ran `cargo machete` for the first time and found `log` —
declared as a direct dependency, zero usage anywhere in `src/` (this
codebase logs via `println!`/`eprintln!`, never `log::` macros). Removed;
`env_logger::init()` still works unchanged. `.github/workflows/ci.yml` now
runs `cargo machete` on every push/PR. Version **0.5.16** removed `src/quantum.rs` entirely: a second, standalone
quantum simulator with zero references anywhere outside its own tests — the
real `.ax` language quantum support lives entirely in `runtime.rs` and was
never connected to it. Found by reading the file itself, confirmed by
running `examples/quantum_watchdog.ax` end to end. A more surprising
related finding, documented rather than invasively refactored around: with
that module gone, the `quantum` Cargo feature now gates *no code at all* at
compile time (verified: identical output with or without `--features
quantum`) — the language's quantum support has always been unconditionally
compiled. Stated precisely in `Cargo.toml` rather than silently left for
someone to discover. Version **0.5.15**: a full pass over everything not yet examined this
cycle. Removed a dead backward-compat shim (`src/checker.rs`, zero
references anywhere) and three entirely unused `cranelift` crates (the
`jit` feature is a hand-rolled bytecode VM with zero relationship to
cranelift — grep confirms it appears nowhere in `src/`), which also
eliminated two of `cargo audit`'s three informational warnings outright
(dependency tree: 166 → 126 crates). Fixed two real errors in SPEC.md found
by an independent doc-vs-code audit: it claimed the `distributed` target
was "advisory only" (false since 0.5.11's real enforcement) and listed
`jit` as a valid `with target` value (false — verified `with target jit` is
a parse error; JIT is unrelated to stratum targets). Version **0.5.14** runs `cargo audit` for the first time: found and fixed a
real vulnerability (`crossbeam-epoch`, RUSTSEC-2026-0204, an invalid pointer
dereference, via `rayon`), patched an unsoundness advisory in `rand` that
checking against actual usage showed wasn't reachable here but fixed anyway
since it was free, and documented three remaining informational warnings
that aren't `axiom`'s own to fix. `.github/workflows/ci.yml` now runs
`rustsec/audit-check` on every push/PR — see PROVENANCE.md's new Claim 5.
Version **0.5.13** runs `cargo clippy` for the first time this project has
recorded doing so: 30 warnings, all style-level, zero correctness lints —
fixed all of them, and `.github/workflows/ci.yml` now gates on
`cargo clippy -- -D warnings` on every push/PR so it stays that way. Version **0.5.12** adds `editors/vscode-axiom/`: a TextMate grammar for
`.ax` files, built from what the parser actually accepts (cross-referenced
against every keyword in `src/compiler.rs` and the full stdlib in
`STDLIB.md`) and validated by tokenizing every bundled example with the real
`vscode-textmate`/`vscode-oniguruma` libraries VS Code itself uses — not
just eyeballed. Local install only; not published to the Marketplace, a
separate decision not made here. Version **0.5.11** adds `examples/job_pipeline.ax`, the most substantial
bundled demo yet: a dispatcher/worker-pool pipeline over a real TLS-wrapped
`tcp://` connection, spawn-based concurrent processing, `parfor`, and a
genuinely-triggered runtime failure (an out-of-bounds list index) that real
supervision — not a simulated health-check pattern — recovers from every
few cycles, verified in the actual logs. Building it found and fixed two
real, separate gaps: `with target distributed` was parsed but never
enforced (declaring or omitting it changed nothing, unlike the equivalent
`gpu`/`quantum` checks — now a stratum using a `tcp://` channel must declare
it), and `axiom doctor` flagged every correctly-wired `tcp://` channel pair
as "no consumer"/"no producer", because a listener's `0.0.0.0` bind address
and a sender's specific connect address are, by design, different literal
strings — a false positive on every bundled `tcp://` example that existed
before this version, not something this one introduced. Version **0.5.10** verifies sustained execution has no obvious leak (3
minutes / ~900 cycles, flat memory/thread/handle counts — see
PERF_GUIDE.md), and makes fuzzing continuous at the scale that actually
finds bugs: `.github/workflows/nightly-fuzz.yml` runs all three fuzz
targets for 20 minutes each, daily, on top of the 120-seconds-per-PR floor.
Dependabot now keeps dependencies (and the SBOM/license audit they feed)
from silently going stale. Version **0.5.9** adds [SECURITY.md](SECURITY.md) and closes the plaintext
half of a gap COMPETITIVE.md admitted honestly: `tcp://` channels are now
wrapped in TLS 1.2/1.3 by default (`src/tls.rs`), encrypting every message
against passive network observation. Precisely scoped, not overclaimed: the
client doesn't verify the server's certificate against any trust anchor, so
this is encryption without authentication — real protection against passive
eavesdropping, not against an active man-in-the-middle. Building it also
found and fixed a real, separate, pre-existing bug: `tcp://` channel
addresses with a path suffix (`tcp://host:port/path`, the documented,
intended syntax) never actually connected — `TcpListener::bind`/`TcpStream::connect`
were being handed the raw, unstripped string and failing outright, silently,
on every single connection. Version **0.5.8** closes a gap DETERMINISM.md has documented since 0.5.2
(`spawn` admission near the task limit now replays the recorded outcome
instead of re-deciding against a live counter), fixes a concurrency
fragility found by a dedicated lock-order audit of every mutex in
`runtime.rs` (one place held two locks at once — never actually deadlocked,
but removed rather than left as a landmine), and audits the only two
`unsafe` blocks in the codebase (`gpu.rs`'s CUDA kernel launches — confirmed
safe, both by an upstream length check and by every kernel's own bounds
check). Version **0.5.7** extends fuzzing past parsing into actual execution: a new
`fuzz_execute` target runs anything that parses and type-checks through
`Runtime::start()`, bounded (2 cycles per stratum, capped loop iterations, a
50ms cycle timeout, a hard wall-clock deadline around the whole run) so a
legitimate `while true {}` can't be mistaken for a crash. Building it
surfaced a real, previously-unfuzzed bug: `parfor i in 0..9_007_199_254_740_992
{ }` was a legal, type-checked program with no bound on how much work it
handed to rayon — unlike `while`, `parfor` had no iteration ceiling at all.
Fixed with a fixed structural limit (10,000,000 iterations); see
[FUZZING.md](FUZZING.md) for the full account, including a real mistake made
and caught while wiring this up (an early run pointed libFuzzer at the
committed seed directory as its *writable* corpus, dumping thousands of
generated files into a tracked directory — reverted, and documented so it
doesn't happen again). Version **0.5.6** adds [COMPETITIVE.md](COMPETITIVE.md): a sourced technical
comparison against Erlang/OTP, Akka, ROS, and Lustre/SCADE — specific,
cited claims (Dialyzer's documented unsoundness, Erlang's unbounded
mailboxes, Akka's 2022 license change to BSL and the resulting Apache Pekko
fork, ROS's runtime-only topic-type checking and DDS discovery overhead),
each matched against something Axiom already ships and verifies elsewhere
in this repo — plus an honest "what Axiom doesn't have" section, and a
deliberate non-comparison against SCADE's DO-178C certification explaining
why Axiom offers falsifiable engineering claims instead of chasing
certification it can't (and doesn't claim to) meet. Version **0.5.5** adds [PROVENANCE.md](PROVENANCE.md): a real software bill
of materials (every dependency across every feature combination is a
permissive license — zero copyleft, zero missing license info, checked not
assumed), byte-for-byte reproducible release builds (found and fixed a real
one: the MSVC linker was stamping a build timestamp into the binary, so two
builds of identical source didn't match — fixed, and verified reproducible
even from a second checkout at a different absolute path), and signed build
provenance wired into the release workflow — the last one honestly flagged
as untested end-to-end, since this repo has no GitHub remote yet to run it
against. Version **0.5.4** makes fuzzing and the test suite actually continuous:
`.github/workflows/ci.yml` now runs `cargo test` (default and
`quantum,jit` feature sets) plus a 120-second fuzz smoke run of both fuzz
targets on every push and pull request, failing the build and uploading the
reproducer if either finds a crash. Version **0.5.3** added [FUZZING.md](FUZZING.md): continuous, coverage-guided
fuzzing of the parser and type checker. Setting it up found and fixed three
real stack-overflow crashes — unbounded recursion nesting expressions,
blocks, and `list<>` types — each now a clean parse error instead of a
crashed process; see FUZZING.md for the exact inputs, the fix, and the extra
round of tuning fuzzing itself caught (a first fix that held on a plain build
but not under AddressSanitizer's larger stack frames). Version **0.5.2** publishes [DETERMINISM.md](DETERMINISM.md): a precise, audited
statement of what deterministic replay actually guarantees. Writing it — trying to
break the claim, not just restate it — found and fixed a real bug: a top-level
(persistent) `let` calling `receive`/`measure()`/`now_ms()` ran once during an
untraced bootstrap phase, so replay silently re-sampled live randomness instead of
the recorded value. Version **0.5.1** was a targeted follow-up on `runtime.rs`: `parfor` spawned one raw
OS thread per iteration with no cap (measured 2020 threads for 2000 iterations),
rewritten on `rayon`'s bounded pool (declared as a dependency since the start,
never actually used); and quantum `measure()`/`now_ms()` calls inside a `parfor`
silently fell outside deterministic replay, now fixed with per-iteration traced
identity. Version **0.5.0** closed the four known gaps left after 0.4.2: `with target` is a
checked contract instead of a no-op, `parfor` no longer blocks a shared worker,
per-channel mailbox policy (`keep_latest`) is expressible in `.ax` source, and the
always-dead `src/distributed.rs` module and its empty `distributed`/`p2p` feature
are gone. Version **0.4.2** fixed 86 adversarially-verified defects found by a
full-codebase line scan (see CHANGELOG.md). Version **0.4.1** was a credibility pass: the parser used to silently discard stratum
headers and unrecognized statements, four bundled examples did not compile, several
flagship examples printed nothing but zeros, and the `p2p` feature pulled in a
dependency it never imported — all fixed. Version 0.4.0 replaced the
one-OS-thread-per-stratum execution model with real async tasks — 20000 strata now
run on a constant ~20 threads instead of ~20000 — and fixed `spawn`, which was
completely broken. Version 0.3.11 fixed a cross-stratum
type-safety hole and added structural checks to `axiom doctor`. Version 0.3.10 made
`--features gpu` run real CUDA kernels instead of CPU math labeled "gpu". Version
0.3.9 added deterministic replay (`axiom replay`) on top of the 0.3.8
**consolidated release**:
- versioning cleaned up
- historical patch notes removed from the release surface
- docs unified around one README, one changelog, one spec, one stdlib guide, one CLI guide, and one learning guide
- examples organized into **flagship** and **basic** tracks

## What Axiom is good at
Axiom is strongest when you need to describe:
- reactive pipelines
- control loops
- watchdog / supervision flows
- typed message handoff between concurrent components
- experimental multi-target orchestration

Axiom is **not** trying to replace Rust, Python, or Go as a general-purpose language.

## Quick start
```powershell
cargo test
cargo test --features quantum,gpu,jit
cargo run -- version
cargo run -- examples
cargo run -- inspect examples/supervised_pipeline.ax
cargo run -- doctor examples/flagship_showcase.ax
cargo run -- graph examples/agent_mesh.ax
cargo run --features gpu,jit -- bench
```

## Core commands
```powershell
axiom run <file.ax>
axiom run <file.ax> --trace <path>
axiom replay <trace.jsonl> <file.ax>
axiom check <file.ax>
axiom inspect <file.ax>
axiom graph <file.ax>
axiom doctor <file.ax>
axiom bench [file.ax]
axiom examples
axiom version
```

## How Axiom compares
[COMPETITIVE.md](COMPETITIVE.md) is a sourced, specific technical comparison against Erlang/OTP, Akka, ROS, and Lustre/SCADE — every claim about another project is cited, every claim about Axiom links to something already verified in this repo, and it ends with an honest list of what Axiom doesn't have yet (production track record, ecosystem, any certification, an independent security audit).

## What sets Axiom apart
- **`tcp://` channels are encrypted by default, honestly scoped.** Every TLS 1.2/1.3 connection, no configuration required — but the client doesn't verify the server's certificate against any trust anchor, so this is encryption against passive eavesdropping, not authentication against an active attacker. See [SECURITY.md](SECURITY.md) for the precise threat model, including where Axiom is not ahead of ROS1's own well-documented gap.
- **Real supply-chain provenance, not a checkbox.** A generated SBOM across every feature combination, an audit showing zero copyleft/unlicensed dependencies, byte-for-byte reproducible release builds (verified from a second checkout at a different path, not just re-run in place), and signed build attestation wired into the release pipeline — see [PROVENANCE.md](PROVENANCE.md) for the real bug this found (an embedded linker timestamp breaking reproducibility) and the one piece honestly flagged as wired-but-unverified.
- **Fuzzed, not just tested.** The parser, type checker, and — bounded, so a legitimate `while true {}` isn't mistaken for a crash — actual execution are exercised by coverage-guided `cargo-fuzz` fuzzing, not just hand-written test cases. See [FUZZING.md](FUZZING.md) for what's covered, the four real bugs it found and fixed (unbounded recursion nesting expressions/blocks/`list<>` types, and an unbounded `parfor` range), and the honest scope of what still isn't fuzzed.
- **Deterministic replay.** A stratum is only non-deterministic through `receive`, quantum `measure()`, and `now_ms()`. Recording just those three lets `axiom replay` reproduce a run's exact sequence of state changes and prints later, independent of the real (and inherently non-deterministic) thread scheduling that produced it. See [CLI_GUIDE.md](CLI_GUIDE.md#deterministic-replay) for usage, or [DETERMINISM.md](DETERMINISM.md) for the precise claim, the audit behind it, and where it stops (with two real bugs found while writing that audit).
- **Zero-setup single binary.** No JVM, no workspace build system, no cluster config file — `cargo build --release` produces one executable; copy it plus a `.ax` file anywhere and run. See [CLI_GUIDE.md](CLI_GUIDE.md#zero-setup-single-binary).
- **Real GPU execution, honestly reported — currently slower than CPU at every size tested.** `--features gpu` compiles actual CUDA kernels (`src/gpu_kernels.cu`) and runs them via `cust`, not a CPU computation relabeled "gpu". Re-measured this round on the same RTX 5080 (now paired with a Ryzen 7 5800X): the GPU path is ~2.3-3x *slower* than the CPU fallback at the default 2M-element bench size, and a sweep from 10,000 to 20,000,000 elements found no size where it wins — these kernels do O(1) work per element, so PCIe transfer and launch overhead dominates regardless of size. `axiom bench` prints both numbers side by side so this is visible rather than hidden behind one figure. Falls back to CPU automatically, and says so, on machines without `nvcc`/a CUDA device. See [PERF_GUIDE.md](PERF_GUIDE.md#gpu-real-execution--currently-slower-than-cpu-at-every-size-tested).
- **Static topology verification.** `axiom check` now catches two strata declaring the same channel with different types at compile time instead of letting it silently pass (each stratum used to be type-checked in isolation). `axiom doctor` flags producer/consumer period mismatches that silently drop messages under the default mailbox policy — a real issue found in most of Axiom's own flagship examples — plus non-deterministic multi-producer channels and self-feeding loops.
- **Strata cost tasks, not OS threads.** A stratum is a `tokio` task on a shared runtime, so its cost is a few hundred bytes rather than a kernel thread with its own stack. Measured: 20000 strata on a constant ~20 OS threads / 145 MB, where the previous one-thread-per-stratum model would have needed ~20000 threads. Interpreter loops yield cooperatively so a CPU-bound stratum can't starve the others sharing its worker, and `parfor` runs on tokio's separate blocking pool plus `rayon`'s bounded worker pool rather than a raw OS thread per iteration (measured 2020 live threads for a 2000-iteration `parfor` before this fix).
- **`with target` is enforced, not decorative.** Declaring `gpu`/`quantum` on a stratum used to change nothing; `axiom check` now rejects `gpu_kernel` and the quantum expression forms (`qubit()`, `h(...)`, `measure(...)`, `cnot(...)`) unless the matching target is declared. Per-channel mailbox policy is real too: `output c: number keep_latest` makes a correct multi-rate pipeline (slow consumer, only the latest value matters) actually writable, and `axiom doctor` knows not to warn about it.

## Best demos to start with
- `examples/monitoring_pipeline.ax` — a latency-monitoring pipeline built by hand, end to end, the way a real user would (not written to showcase a feature list): struct-typed channels including over a real `tcp://` hop, `keep_latest` under a genuine rate mismatch, `parfor` batch auditing, and a real deliberately-triggered failure recovered by actual supervision. See CHANGELOG.md 0.5.44 for the `axiom doctor` gap building this found.
- `examples/job_pipeline.ax` — dispatcher/worker-pool pipeline over a real TLS `tcp://` connection, with spawn-based concurrent processing, `parfor`, and a genuine, deliberately-triggered failure recovered by real supervision (not simulated)
- `examples/supervised_pipeline.ax` — the cleanest first pipeline
- `examples/control_plane.ax` — runtime metrics and orchestration stdlib
- `examples/flagship_showcase.ax` — strongest general presentation demo
- `examples/agent_mesh.ax` — multi-strata coordination
- `examples/perf_vector_pipeline.ax` — GPU-oriented example
- `examples/jit_hotloop.ax` — JIT-oriented example
- `examples/basic/hello.ax` — absolute beginner starting point

## Editor support
`editors/vscode-axiom/` is a TextMate grammar for `.ax` files — syntax highlighting only (no language server, no inline `axiom check` diagnostics), built directly from what the parser actually accepts rather than guessed, and validated by tokenizing every bundled example with the real `vscode-textmate`/`vscode-oniguruma` libraries VS Code itself uses. See its README for local install steps; it is not published to the VS Code Marketplace.

## Learning path
Read **`LEARNING_GUIDE.md`** first if you are still learning how to use Axiom.

## Release verification
```powershell
cargo test
cargo test --features quantum,gpu,jit
cargo run -- doctor examples/flagship_showcase.ax
cargo run --features gpu,jit -- bench examples/jit_hotloop.ax
```
`cargo test` already includes `tests/property_fuzz.rs`, a permanent,
deterministically-seeded random-program generator run through the compiler,
type checker, and a bounded real `Runtime` on every invocation — see
[CONTRIBUTING.md](CONTRIBUTING.md) for what it covers and why it exists
alongside real `cargo fuzz`.

Optional, requires a nightly toolchain and `cargo install cargo-fuzz` — see [FUZZING.md](FUZZING.md):
```powershell
cargo +nightly fuzz run fuzz_parse -- -max_total_time=60
cargo +nightly fuzz run fuzz_typecheck -- -max_total_time=60
```

## Contributing
See [CONTRIBUTING.md](CONTRIBUTING.md) for the one rule that matters most
(a claim without a test is a guess) and how to verify a change before
proposing it.

## License
Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
