# Security: what's actually protected, and what isn't

Same model as every other claims document in this repo: state the precise
guarantee, then say exactly where it stops. This one is about network and
process trust boundaries specifically — see [DETERMINISM.md](DETERMINISM.md)
for behavioral correctness, [FUZZING.md](FUZZING.md) for crash-resistance
under adversarial input, and [PROVENANCE.md](PROVENANCE.md) for supply-chain
integrity and the audit of the codebase's two `unsafe` blocks.

**No independent security audit of this codebase has been performed.**
Everything below is this project's own, self-reported review — stated with
the same discipline as everything else here, but not a substitute for
external review.

## `tcp://` channels: encrypted, not authenticated

Every `tcp://` channel connection is wrapped in TLS 1.2/1.3 (`src/tls.rs`),
using a self-signed certificate generated fresh per process. This closes
half of a gap [COMPETITIVE.md](COMPETITIVE.md) admitted plainly: earlier
versions sent every message as raw, unencrypted, unauthenticated TCP — the
same gap ROS 1's own creators documented about their own protocol.

**What this gets you:** confidentiality against a *passive* observer reading
traffic off the wire or a shared network segment — the most common
real-world exposure for a plaintext protocol.

**What this does not get you, stated as precisely as possible:** the client
does not verify the server's certificate against any trust anchor
(`tls::AcceptAnyServerCert` accepts whatever certificate is presented). There
is no shared CA and no pre-distributed pinned certificate for a from-scratch
implementation to check against, so an *active* man-in-the-middle presenting
its own certificate is accepted exactly as readily as the real peer.
Encrypted-but-unauthenticated is a real, meaningful step up from
plaintext-and-unauthenticated — it is not the same thing as secure against a
network-position attacker who can intercept and re-terminate the connection.

**What a deployment that needs real authentication should do instead (not
implemented here):** pin a known certificate or stand up a real CA and
verify against it, rather than trusting whatever the peer presents. This is
a reasonable, scoped follow-up — deliberately not attempted in this pass,
because a half-built mutual-TLS story that still didn't verify anything
would invite exactly the kind of overclaiming this project's documentation
has tried consistently not to do.

**`tcp://` delivery is best-effort, not acknowledged, and that can lose a
message under contention.** Found empirically while stress-testing this
change (repeated runs of `tcp_send_and_receive_roundtrip_over_tls` under the
full test suite's concurrent load): the client's own `send_via_tcp` call can
return `Ok` — its handshake, write, and shutdown all completed — while the
server's accept/read is still aborted by a connection reset, because there
is no application-level acknowledgment that the value was actually pushed
into the receiving mailbox. `output tcp://...` channels already send through
`send_via_tcp_with_retry`, which retries on a *client-visible* error, but
that doesn't help here since the client sees no error at all. This was
always true of the plaintext protocol too — TLS didn't introduce it, testing
under real concurrent load just surfaced it. Not fixed in this pass (would
need a request/acknowledgment round trip, a real protocol change, not a
TLS-layer one); stated here rather than left for a production deployment to
discover as an unexplained dropped message.

**Measured, not just described as possible**: a 65-minute run of
`examples/job_pipeline.ax` (see PERF_GUIDE.md's "Sustained execution"
section) sending a real `tcp://` message every 300ms lost 215 of roughly
13,000 — about 1.6%. That is the actual scale of "best-effort" for this
protocol on one machine under its own self-generated load, not a
worst-case or a guarantee for other conditions.

## What a running `.ax` program can and cannot touch

Checked directly in `src/runtime.rs`, not assumed: a `.ax` program has no
built-in access to the filesystem (no `read_file`/`write_file`/`open`
anywhere in the stdlib) and no way to spawn an OS process (`std::process::Command`
appears exactly once in this codebase, in `build.rs`, invoking `nvcc` at
*compile* time for the `gpu` feature — never reachable from running program
logic). A program's only I/O surface is: `print` to stdout, channels (local,
in-process mailboxes, or `tcp://`, now TLS-wrapped), and — controlled by the
CLI invocation, not by the program itself — the `--trace` file `axiom run`
may be told to write to. There is no sandboxing beyond that: a `.ax`
program runs with the same OS-level privileges as the `axiom` process
itself, same as any interpreted language with no explicit capability model.

**Two `axiom run --trace <path>` processes pointed at the same file used to
corrupt each other's recording silently; now the second one fails fast
instead.** This is an OS-process-level race (two separate `axiom` invocations
racing on one file), not a within-process concurrency bug, so it sat outside
every prior round's focus on `Runtime`-internal races. Confirmed empirically
with two real OS processes: a plain `File::create` truncates immediately with
no cross-process coordination, and each process then writes from its own
independently-advancing file cursor, so the two processes' writes land on
overlapping byte offsets throughout the run — a ~4s run recorded roughly half
of the ~500 events the two processes generated between them, with only the
rare accidentally-split JSON line surfacing as a "corrupt trace line" warning
at replay time; the rest of the loss was silent. Fixed with an OS-level
advisory lock (`File::try_lock`) taken before any truncation happens, so a
losing second process gets a clear "already open for writing by another axiom
process" error and never touches a byte of the first process's file. The lock
is tied to the open file handle and released by the OS on process exit,
including a crash, so a killed `axiom run --trace` doesn't leave the path
permanently wedged for the next run.

**A second, distinct cross-process race, found by deliberately testing
scenarios adjacent to but different from the trace-file race above: two
`axiom run` processes declaring an `input tcp://` on the same port used to
leave the losing process running silently, forever, with a channel that
could never receive anything — not a clean "port already in use" failure.**
`run_tcp_listener` used to call `TcpListener::bind` from *inside* its own
spawned background task, well after the stratum's mailbox had already been
wired into `inputs` and its cycle loop started. A losing second process's
bind failure (OS error 10048 on Windows, "address already in use") was
swallowed into a single `eprintln!` line, easy to lose among the ordinary
`[Axiom][...][cycle_start]`/`[cycle_ok]` observability log the stratum kept
producing every period exactly as if the channel were healthy — confirmed
empirically with two real `axiom.exe` processes both declaring `input
tcp://0.0.0.0:7799/...` (different channel paths, same host:port, which is
all `bind` sees): the first bound the port and ran normally; the second
printed one buried error line and then ran the same stratum forever anyway,
silently starved of that channel for the rest of the process's life. Fixed
by moving the bind into `build_channels`, synchronously, *before* the
listener task is spawned or any stratum cycle runs at all: a losing second
process now fails the whole `axiom run` immediately with one clear "failed
to bind tcp:// input '...': ... (is another axiom process already listening
on this port?)" error and exit code 1, instead of a process that looks
identical to a healthy one in its logs. 1 new regression test
(`runtime.rs`), using a real OS socket bound first (standing in for the
other process) against a real `Runtime::start()` call on the same port —
the same underlying OS-level bind contention two real processes hit, not a
reimplementation of it.

**The other cross-process scenarios checked this round came back clean, by
reading the relevant source rather than assuming:**
- **Two `axiom run` (no `--trace`) processes on the same `.ax` file**: safe.
  `compile_and_check` in `main.rs` only calls `fs::read_to_string` followed
  by in-memory compilation and type-checking — there is no compilation
  cache, no temp file, and no on-disk artifact of any kind written by `axiom
  run`/`check`/`inspect`/`graph`/`doctor` outside of the (already-covered)
  `--trace` file. Confirmed by running two real processes on the same
  example program concurrently: identical successful startup output, no
  interference.
- **Two `axiom replay` processes on the same trace file**: safe by
  construction. `TraceReplayer::load` reads the whole file once at startup
  into an in-memory structure with no further disk access and no write path
  at all. Confirmed by running two real processes replaying the same
  recorded trace concurrently: both completed with identical per-stratum
  cycle counts (deterministic replay preserved under concurrent readers).
- **The self-signed TLS certificate (`src/tls.rs`)**: never touches disk.
  `self_signed_cert`/`server_config`/`client_config` hold the generated
  cert/key only in an in-process `OnceLock`, generated fresh in memory per
  process (see the module's own doc comment) — there is no shared file path
  for two concurrent processes to collide on.
- **`build.rs`'s GPU PTX output (`OUT_DIR/axiom_kernels.ptx`) under two
  parallel `cargo build` invocations**: not an axiom-specific risk. Cargo
  itself serializes concurrent builds of the same package against the same
  target directory with its own file lock before either build script or
  `rustc` invocation runs, so two simultaneous `cargo build --features gpu`
  calls in the same checkout cannot race on `OUT_DIR` — one simply waits for
  the other, a Cargo-level guarantee this codebase does not need to
  reimplement.

## Resource exhaustion

Covered in detail in [FUZZING.md](FUZZING.md)'s "Found by fuzzing" section:
recursive-descent parsing had no depth limit (fixed, four separate
vectors), and `parfor` had no bound on how large a range it would hand to
the parallel executor (fixed, a fixed structural ceiling). Both were real,
externally-triggerable ways a `.ax` program — malicious or just buggy —
could exhaust the process's stack or CPU/memory with no ceiling at all.
`while` loops have had a configurable iteration cap
(`RuntimeConfig::max_loop_iterations`) since before this pass.

**A fourth stack-exhaustion vector, in ordinary function recursion, found
this round by actually executing real `.ax` programs instead of trusting
the existing `MAX_CALL_DEPTH` guard's own comment — and the first fix for
it repeated the exact same mistake one build profile later.**
`call_function`'s `CallDepthGuard` was meant to convert a missing base case
into a clean `Error::Runtime` ("exceeded maximum call depth") instead of a
native stack overflow — the same intent as the parser's depth limits above
— but its cap, 256, was never actually exercised end-to-end through
`axiom run`. A plain `cargo build --release` binary on Windows, given
nothing more adversarial than
`fn recurse(n: number) -> number { if n <= 0 { return 0 } return recurse(n
- 1) + 1 }` called from a stratum cycle, crashed with a genuine,
uncatchable `STATUS_STACK_OVERFLOW` (`thread 'main' has overflowed its
stack`) at a real recursion depth of **223** — bisected precisely (222
clean, 223 crashes) — 33 levels *below* the old cap of 256. First fixed by
lowering `MAX_CALL_DEPTH` to 64, matching the margin already chosen for
`MAX_EXPR_DEPTH`/`MAX_BLOCK_DEPTH`/`MAX_TYPE_DEPTH` for the identical
reason, with two regression tests running the real interpreter on a
deliberately small (1 MiB) thread matching Windows' default main-thread
stack reservation.

**That fix was itself insufficient — the same "verified safe on one build
profile, not the one that actually matters" mistake `FUZZING.md`'s own
parser-depth section already documented once, now repeated for release vs.
debug instead of release vs. ASan.** Those two regression tests, run
through `cargo test`'s own default (debug, not release) build, immediately
reproduced a real `STATUS_STACK_OVERFLOW` — crashing the entire test
binary, not just failing an assertion. Debug builds use substantially more
stack per call frame than release does; bisecting the same recursive
function on the same real `axiom run` main thread, same 1 MiB reservation,
found the actual debug-mode crash point at depth **40** — 24 levels
*below* the "fixed" cap of 64, meaning anyone running `cargo run` or a
debug build (routine during development, and not an unusual way to invoke
the binary) could still crash the whole process on ordinary recursion.
Lowered again, to **16** — a ~2.5x margin below the smaller (debug) of the
two measured crash points, since that is the binding constraint across
both profiles a real user might run. Re-verified empirically at depths 16,
20, 25, 35, 39 (clean) and 40, 45, 50 (crash, unfixed) to confirm the exact
boundary, then confirmed clean at the new cap in both profiles. Note this
protects the common case, not an absolute guarantee: a per-call-count cap
cannot bound stack usage for a frame with unusually many local variables —
a function with a much larger local footprint than the minimal test case
above could still find a lower real crash point than 16. The same caveat
already applies to the parser's nesting-depth limits.

## Dependencies and supply chain

Covered in full in [PROVENANCE.md](PROVENANCE.md): a generated SBOM audited
across every feature combination (zero copyleft, zero missing license
metadata, including after adding the TLS dependencies), byte-for-byte
reproducible release builds, and signed build provenance for tagged
releases (wired into CI, not yet exercised end-to-end — see that document
for the precise, honestly-stated gap).

`cargo audit` flags `bincode` 1.3.3 as unmaintained (RUSTSEC-2025-0141, published
2025-12-16). This is worth stating precisely rather than silently living with:
`bincode::deserialize::<Value>` runs directly on bytes read off a `tcp://`
socket (`src/runtime.rs`, `receive_via_tcp`'s TLS-terminated stream), so this
is an unmaintained library parsing attacker-reachable network input, not just
an internal serialization format — TLS with client-cert auth (see above)
already limits who can reach that deserializer, but the library itself no
longer receives security fixes. Not migrated this round: bincode 2.x is a
breaking API change (a different top-level `encode`/`decode` API, `serde`
support behind its own feature flag) that would need re-verifying the tagged
(not `#[serde(untagged)]`) representation `Value`/`QuantumSnapshot`'s
hand-written `Serialize`/`Deserialize` already work around bincode 1's
`deserialize_any` limitation for — deferred as a tracked follow-up rather than
rushed into this round's fixes.

## Known, accepted limitations

Found by a fresh adversarial audit of `runtime.rs`'s evaluation core; not
fixed, stated here precisely instead of left for someone to discover.

- **`print` has no type tag, so distinct values can print identically.**
  `Bool(true)` and `String("true")` both print `true`; `Number(1.0)` and
  `String("1")` both print `1`; `Void` and `String("void")` both print
  `void` — and the same collision propagates into struct/list rendering.
  This is a consequence of `print`/`send`-to-console being genuinely
  untyped-at-output by design (Axiom has no `repr`/debug-format distinct
  from display), not a bug with a narrow fix: tagging the output would
  change every example's and test's expected output. Anything that needs to
  actually distinguish these cases at runtime should branch on the value
  before printing, not parse the printed text back.
- **`ensure_value_matches_type`'s struct check is shallow.** It compares a
  `Value::Struct`'s name against the expected type's name but never checks
  that the struct's actual fields match the type's declared field types —
  and `Expr::StructLiteral` itself performs no field-type validation when
  constructing the value. In practice this is defense-in-depth with no
  known way to trigger it: the type checker's own `StructLiteral` handling
  (`check_expr`) already validates every field's type and rejects
  mismatches before a `Value::Struct` can be constructed from `.ax` source,
  so this gap only matters to an embedder feeding the runtime an
  unchecked, hand-built AST directly (see `default_value_for_type`'s own
  doc comment on that same caveat).
- **A `tcp://` listener that fails to bind used to be silently
  indistinguishable from a healthy-but-idle channel — fixed in 0.5.38
  (round 19), listed here as a closed item rather than dropped silently.**
  `run_tcp_listener` used to bind from inside its own spawned background
  task, after the stratum's mailbox was already live and its cycle loop
  already running, so a losing process's bind failure ("address already in
  use") was swallowed into one `eprintln!` line lost among the ordinary
  per-cycle observability log — the stratum then ran forever afterward,
  printing `cycle_ok` every period exactly like a healthy channel,
  permanently unable to receive anything. Fixed by moving the bind into
  `build_channels`, synchronously, before the listener task is spawned or
  any stratum cycle runs: a losing process now fails the whole `axiom run`
  immediately with one clear "failed to bind tcp:// input ... (is another
  axiom process already listening on this port?)" error and a non-zero
  exit code. Confirmed empirically both within one process (two strata
  declaring the same `input tcp://` address) and across two real, separate
  `axiom.exe` processes racing for the same port — both fail fast with the
  same clear error rather than one running silently idle. See CHANGELOG.md
  0.5.38 and `runtime::tests` for the regression test.
- **`with target gpu`/`with target quantum` are enforced statically, not at
  runtime.** `gpu.rs`/`runtime.rs`'s GPU and quantum execution paths have no
  knowledge of which target the calling stratum declared — the only gate is
  `type_checker.rs`'s compile-time check, exercised by every CLI entry point
  (`check`/`run`/`replay`/`bench`, all go through `compile_and_check`). Code
  that builds or evaluates an AST directly without going through
  `TypeChecker::check_program` — an embedder using this crate as a library,
  a future REPL, or (found while auditing this) `gpu.rs`'s own unit tests,
  which call `run_vector_add`/`run_saxpy` etc. as bare functions with no
  stratum or target in sight — bypasses the gate entirely. Same
  architectural shape as the `quantum` feature flag's documented
  compile-time-only status in `Cargo.toml`; accepted here for the same
  reason (this is how every `.ax` program actually runs, and threading
  target information down into the low-level GPU/quantum call sites for a
  library-embedding edge case is a real feature, not a bug fix). **The
  `gpu` device-0-only restriction added since is enforced at exactly this
  same layer, not a separate guarantee.** `compiler.rs::parse_target_word`
  rejects `with target gpu N` for any `N != 0` at compile time (closing the
  gap where `gpu 1` used to type-check and then silently run on device 0
  anyway — see CHANGELOG.md 0.5.31), but `runtime.rs::execute_gpu_kernel`
  and `gpu.rs`'s free functions still take no device argument at all and
  are hardcoded to device 0 regardless of caller. An embedder building or
  evaluating a `Target::Gpu(5)` AST node directly, bypassing
  `TypeChecker::check_program`/`Compiler::compile`, hits the identical
  silent-fallback-to-device-0 behavior this whole bullet already describes
  for `with target gpu`/`with target quantum` generally — confirmed by
  reading `execute_gpu_kernel`'s signature, which has no `target`/`device`
  parameter to check in the first place. Not a new gap, just made explicit
  here since the device-restriction fix landed after this bullet was
  originally written and could otherwise be mistaken for a runtime-enforced
  guarantee.
- **`saxpy`'s GPU and CPU paths could silently disagree by 1 ULP** on the
  same input, found and fixed by a fresh adversarial audit (confirmed on
  real hardware: `nvcc` was fusing `alpha * a[i] + b[i]` into a single
  `fma.rn.f32`, one rounding, while the CPU fallback in `gpu.rs` does two
  separately-rounded operations). Fixed with `--fmad=false` in `build.rs`
  and locked in by `gpu::tests::saxpy_gpu_and_cpu_paths_agree_bit_for_bit`
  — listed here as a fixed item, not a remaining gap, since it's exactly
  the kind of divergence this section exists to catch and this one didn't
  stay latent.
- **A real Rust panic combined with an active trace (record and replay) is
  now covered end to end — `tests/determinism.rs`'s
  `recording_a_real_panic_and_restart_cycle_replays_identically`.** `catch_
  panic` and `trace.rs`'s FIFO-per-key (not per-cycle) replay design were
  checked by a dedicated cross-cutting audit and found to interact
  correctly in every code path traced (a captured panic takes the exact
  same branch as an ordinary `Err`; `reset_runtime_state` never reads
  potentially-torn state to build the next state) — that reasoning is now
  backed by a real test: a stratum indexing past a fixed-size list every
  4th cycle, recorded live with `--trace`, replayed twice, asserting the
  trace file parses cleanly line-by-line despite the panic and that both
  replays are byte-identical. The theoretical risk that same audit
  flagged: replaying a trace against a `.ax` file that's been edited since
  it was recorded, in a way that moves where a panic occurs, could make
  replay diverge silently downstream of the panic (only a `stderr` line as
  a signal, exit code stays 0) — a pre-existing property of the
  FIFO-per-key design, not something `catch_panic` introduced, but worth
  stating precisely rather than assuming it's covered.
- **A declared mailbox policy (`fifo`/`drop_oldest`/`keep_latest`) is a
  no-op on the *sending* side of an `output tcp://...` channel.** The
  receiving side's `input tcp://...` mailbox does honor its declared
  policy — incoming values go through the same `mailbox_push` every local
  channel uses. But the sending stratum's own outbound buffer is a plain
  bounded `tokio::sync::mpsc` channel (capacity
  `RuntimeConfig::remote_channel_capacity`), not a `Mailbox`, and a full
  one simply backpressures `send`ing (blocks that stratum's cycle) rather
  than applying whatever policy was declared. Found by a fresh, complete
  re-read of `runtime.rs`; not fixed here since retrofitting drop/replace
  semantics onto a bounded mpsc channel is a real feature addition given
  the two ends work at different capacities and time scales (a per-value
  buffer that's dropped/replaced locally vs. one physically in flight over
  a socket), not a one-line correctness fix — and blocking backpressure is
  arguably a safer default than dropping outbound network data silently,
  so this may be intentional rather than an oversight. Stated here
  precisely either way.
- **Concurrent `gpu_kernel` calls from multiple strata are correctness-safe
  but fully serialized process-wide — never actually parallel on the GPU
  itself.** `gpu.rs`'s `GPU_RUNTIME` is a single `Mutex<GpuRuntime>` behind
  a process-wide `OnceLock`, and `with_runtime` holds that lock for the
  *entire* duration of a call — device-buffer allocation, kernel launch,
  `stream.synchronize()`, and the result copy-back all happen while the
  mutex is held. Two strata calling `gpu_kernel` at the same real-world
  instant (each already isolated onto its own OS thread by the
  `block_in_place` fixes in CHANGELOG.md 0.5.30/0.5.31) simply queue on this
  mutex rather than racing on `CurrentContext`/device buffers, so results
  never mix between concurrent callers. Confirmed empirically on real CUDA
  hardware (RTX 5080), not just by reading the code: a 5-stratum program
  with distinct, non-overlapping expected values per stratum (two
  `sum_reduce`s over differently-sized differently-valued buffers, one
  `add_vectors`, one `mul_vectors`, one `saxpy`, all at an 8ms period) ran
  for 15s producing 6,013 GPU results with zero mismatches; an 8-stratum
  stress variant (all four kernels, 20-45ms periods) ran for ~8 minutes
  producing 90,324 results, again zero mismatches, with GPU memory
  (`nvidia-smi`) flat at 1893-1923 MiB and process RSS flat at 436.9 MB the
  entire time — no leaked `DeviceBuffer`s, no drift. The cost of this
  safety is real: it means `gpu_kernel` calls from different strata never
  overlap on-device regardless of how many are issued concurrently, which
  compounds the existing PERF_GUIDE.md finding that the GPU path is already
  slower than the CPU fallback per call — concurrency cannot recover any of
  that gap here, since the mutex removes the parallelism a reader might
  otherwise assume `with target gpu` strata get. Not fixed (coarsening the
  lock to per-buffer or per-stream granularity is a real redesign, and
  `cust`'s `Context`/`Stream` types are not `Send`-safe to shard naively
  across concurrent callers without a deeper audit of `cust`'s own
  thread-safety contract), just documented precisely since no existing file
  stated it. `parfor` (rayon) and `gpu_kernel` (this same mutex) were also
  checked running concurrently in different strata, and in the more
  adversarial nested shape — a `gpu_kernel` call inside a `parfor` body,
  so `block_in_place` runs on a rayon worker thread with no tokio context
  at all, while two *other* strata hammer the same GPU mutex from ordinary
  tokio worker threads at the same time. No deadlock, no starvation, no
  panics: over a 60s run, 128,623 nested GPU calls (2,010 completed
  64-iteration `parfor`s) and thousands of plain GPU-caller/CPU-`parfor`
  cycles all completed with exactly their expected, mutually
  distinguishable values (verified with disjoint value ranges per stratum
  so cross-stratum corruption could not hide behind an accidental value
  collision).
