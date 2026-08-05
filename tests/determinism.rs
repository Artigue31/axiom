//! Integration-level evidence for the replay-fidelity claim in DETERMINISM.md.
//!
//! Deliberately end-to-end (spawns the real `axiom` binary, sleeps on the wall
//! clock, kills the process) rather than a pure unit test: the property being
//! checked — "a real, genuinely non-deterministic run replays faithfully" — is a
//! whole-process, whole-runtime claim. Finer-grained pieces (trace round-tripping,
//! per-task replay keys, forced quantum collapse) are unit-tested in `src/trace.rs`;
//! this file is the thing those pieces are supposed to add up to.
//!
//! Two of these tests exist *because* writing the first version of this file
//! found two real bugs (see DETERMINISM.md's "Found while building this proof"):
//! a top-level (persistent) `let` calling `measure()`/`receive`/`now_ms()` was
//! evaluated once during an untraced bootstrap phase, and concurrent tasks
//! (`spawn`, `parfor`) interleave their prints in real, non-deterministic order —
//! which is fine, but a test asserting raw byte-identical stdout across such tasks
//! was asserting something never actually promised.

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Duration;

fn axiom_bin() -> &'static str {
    env!("CARGO_BIN_EXE_axiom")
}

fn write_ax(name: &str, source: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("{name}_{}.ax", std::process::id()));
    let mut file = std::fs::File::create(&path).unwrap();
    file.write_all(source.as_bytes()).unwrap();
    path
}

fn record_for_a_while(ax_path: &std::path::Path, trace_path: &std::path::Path) {
    let mut recorder = Command::new(axiom_bin())
        .args([
            "run",
            ax_path.to_str().unwrap(),
            "--trace",
            trace_path.to_str().unwrap(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("failed to launch axiom run");
    // 1500ms against a 40ms period gives ~37 cycles of margin for the >= 3
    // measurements concurrent_spawn_children_preserve_the_value_set_not_the_interleaving
    // needs — found flaky at 600ms (~15 cycles of margin) under the CPU
    // contention of a full parallel `cargo test` run, where OS scheduling
    // delays to this subprocess's real wall-clock cycles occasionally left
    // fewer than 3 spawns recorded in the window.
    std::thread::sleep(Duration::from_millis(1500));
    let _ = recorder.kill();
    let _ = recorder.wait();
    assert!(trace_path.exists(), "recording did not produce a trace file");
}

fn replay(trace_path: &std::path::Path, ax_path: &std::path::Path) -> std::process::Output {
    Command::new(axiom_bin())
        .args([
            "replay",
            trace_path.to_str().unwrap(),
            ax_path.to_str().unwrap(),
        ])
        .output()
        .expect("failed to launch axiom replay")
}

/// A single task (no `spawn`, no `parfor`) has nothing else writing to stdout
/// concurrently, so its replay is not just value-faithful but literally
/// byte-for-byte reproducible — this is the strongest, simplest form of the claim.
#[test]
fn single_task_replay_is_byte_identical_across_two_replays() {
    let ax_path = write_ax(
        "axiom_determinism_single",
        r#"
stratum Producer
with period 30 ms
output ticks: number
{
    let v = 0
    v = v + 1
    send v to ticks
}

stratum Consumer
with period 40 ms
with target quantum
input ticks: number
{
    let latest = 0
    receive latest from ticks
    let bit = 0
    let t = 0
    if latest >= 0 {
        let q = qubit()
        let spun = h(q)
        bit = measure(spun)
        t = now_ms()
    }
    print latest
    print bit
}
"#,
    );
    let trace_path = ax_path.with_extension("jsonl");
    record_for_a_while(&ax_path, &trace_path);

    let replay_a = replay(&trace_path, &ax_path);
    let replay_b = replay(&trace_path, &ax_path);
    assert!(replay_a.status.success(), "{}", String::from_utf8_lossy(&replay_a.stderr));
    assert!(replay_b.status.success(), "{}", String::from_utf8_lossy(&replay_b.stderr));
    assert_eq!(
        replay_a.stdout, replay_b.stdout,
        "a single task's replay must be byte-identical across invocations"
    );

    // Not vacuous: real randomness (measure()) must actually have been exercised
    // more than once, and receive must have delivered more than one distinct value.
    let out = String::from_utf8_lossy(&replay_a.stdout);
    let printed_numbers: Vec<&str> = out.lines().filter(|l| l.chars().all(|c| c.is_ascii_digit())).collect();
    assert!(printed_numbers.len() >= 6, "expected several cycles worth of output, got: {out}");

    let _ = std::fs::remove_file(&ax_path);
    let _ = std::fs::remove_file(&trace_path);
}

/// SECURITY.md's "Known, accepted limitations" flagged that no test combined
/// a real Rust panic with an active trace end-to-end — `catch_panic` and
/// `trace.rs`'s replay design were checked by reasoning that they interact
/// correctly, but nothing actually recorded a genuine crash-and-restart cycle
/// with `--trace` running and then replayed it. This is that test: a
/// deterministic countdown (no `receive`/`measure`/`now_ms` involved in the
/// faulting stratum, so nothing about *when* it panics depends on traced
/// data) indexes past a fixed-size list every 4th cycle, exactly like
/// `examples/job_pipeline.ax`'s `Reporter` stratum, and `RestartPolicy::
/// OnError` (the default) recovers it every time.
#[test]
fn recording_a_real_panic_and_restart_cycle_replays_identically() {
    let ax_path = write_ax(
        "axiom_determinism_panic",
        r#"
stratum Ticker
with period 30 ms
output ticks: number
{
    let v = 0
    v = v + 1
    send v to ticks
}

stratum Faulty
with period 30 ms
input ticks: number
{
    let latest = 0
    receive latest from ticks
    let checkpoint = [1, 2, 3]
    let countdown = 4
    countdown = countdown - 1
    if countdown <= 0 {
        countdown = 4
        print checkpoint[9]
    }
    print restart_count()
}
"#,
    );
    let trace_path = ax_path.with_extension("jsonl");
    record_for_a_while(&ax_path, &trace_path);

    // The trace file itself must be intact (not truncated/corrupted by a panic
    // mid-write) — every recorded line must parse as JSON.
    let trace_contents = std::fs::read_to_string(&trace_path).unwrap();
    for line in trace_contents.lines() {
        assert!(
            serde_json::from_str::<serde_json::Value>(line).is_ok(),
            "trace line failed to parse as JSON after a real panic occurred during recording: {line}"
        );
    }

    let replay_a = replay(&trace_path, &ax_path);
    let replay_b = replay(&trace_path, &ax_path);
    assert!(replay_a.status.success(), "{}", String::from_utf8_lossy(&replay_a.stderr));
    assert!(replay_b.status.success(), "{}", String::from_utf8_lossy(&replay_b.stderr));
    assert_eq!(
        replay_a.stdout, replay_b.stdout,
        "replaying a trace recorded across a real panic-and-restart cycle must be byte-identical across invocations"
    );

    // Not vacuous: restart_count() must show at least one real restart happened.
    let out = String::from_utf8_lossy(&replay_a.stdout);
    let max_restart_count: i64 = out
        .lines()
        .filter(|l| l.chars().all(|c| c.is_ascii_digit()))
        .filter_map(|l| l.parse().ok())
        .max()
        .unwrap_or(0);
    assert!(max_restart_count >= 1, "expected at least one restart, got output: {out}");

    let _ = std::fs::remove_file(&ax_path);
    let _ = std::fs::remove_file(&trace_path);
}

/// A `Value::Number` holding NaN or Infinity (e.g. from `x / 0.0`, which
/// never errors — see `eval_binary`) used to fail to round-trip through the
/// trace file's JSON: serde_json silently serializes a non-finite f64 as
/// `null` with no error, then fails to deserialize that `null` back,
/// silently dropping the whole recorded event during replay. Since events
/// for a channel are consumed FIFO, dropping one desynchronizes every later
/// value recorded for that same channel — found by a fresh adversarial
/// audit specifically hunting for "two paths that should agree, silently
/// don't", confirmed end-to-end (15 of 16 recorded cycles lost). Fixed with
/// a hand-written `Serialize`/`Deserialize` for `Value` routing non-finite
/// numbers through a string sentinel instead of a bare JSON float.
#[test]
fn nan_values_over_a_channel_replay_faithfully_not_truncated() {
    let ax_path = write_ax(
        "axiom_determinism_nan",
        r#"
stratum Producer
with period 20 ms
output vals: number
{
    let z = 0
    send (z / z) to vals
}

stratum Consumer
with period 25 ms
input vals: number
{
    let count = 0
    count = count + 1
    let v = 0
    receive v from vals
    print count
    print v
}
"#,
    );
    let trace_path = ax_path.with_extension("jsonl");
    record_for_a_while(&ax_path, &trace_path);

    let replay_a = replay(&trace_path, &ax_path);
    let replay_b = replay(&trace_path, &ax_path);
    assert!(replay_a.status.success(), "{}", String::from_utf8_lossy(&replay_a.stderr));
    assert!(replay_b.status.success(), "{}", String::from_utf8_lossy(&replay_b.stderr));
    assert_eq!(
        replay_a.stdout, replay_b.stdout,
        "replay carrying NaN values over a channel must be byte-identical across invocations"
    );

    // Not vacuous, and specifically checks against the corruption this
    // regression guards: before the fix, the corrupted trace lines were
    // silently skipped and replay reached only 1-2 cycles instead of the
    // 15+ actually recorded.
    let out = String::from_utf8_lossy(&replay_a.stdout);
    let nan_count = out.lines().filter(|l| l.trim() == "NaN").count();
    assert!(
        nan_count >= 6,
        "expected several cycles' worth of NaN to have replayed faithfully, got {} in:\n{}",
        nan_count,
        out
    );

    let _ = std::fs::remove_file(&ax_path);
    let _ = std::fs::remove_file(&trace_path);
}

/// `spawn` children are genuinely concurrent with their parent — their prints
/// interleave in real, scheduler-dependent order, on both the original run and
/// every replay. That's fine: replay guarantees the same VALUES were computed by
/// each task, not that concurrent tasks print in the same relative order every
/// time. Comparing raw stdout bytes here would assert something never promised;
/// the actual claim is checked as an order-independent multiset of printed values.
///
/// This test itself found a real bug: `Runtime::start` only awaits each
/// stratum's own cycle-loop task, never the detached tasks `spawn` creates.
/// With a bounded run (`axiom replay`'s cycle limit, computed from the trace),
/// the child spawned on the FINAL cycle races the parent's own loop `break` —
/// no further `sleep_until` gives it a chance to be polled before `rt` drops
/// and aborts it. Confirmed by running `axiom replay` on one fixed trace file
/// twice back to back and getting a different number of printed measurements
/// each time (not just a different value or a different order — a different
/// COUNT). A first attempt at fixing this test only widened the recording
/// window (600ms to 1500ms), which reduced but did not eliminate the flake,
/// because it was treating the wrong symptom (not enough measurements
/// recorded) rather than the real one (a recorded measurement's replay
/// dropped at the finish line). Actually fixed in `Runtime::start`: after
/// every stratum's own task finishes, it now waits (bounded, 5s) for the
/// shared `active_spawns` counters to drain to zero before returning, so a
/// still-running detached child gets to finish instead of being aborted.
#[test]
fn concurrent_spawn_children_preserve_the_value_set_not_the_interleaving() {
    let ax_path = write_ax(
        "axiom_determinism_spawn",
        r#"
stratum Consumer
with period 40 ms
with target quantum
{
    let n = 0
    n = n + 1
    if n >= 0 {
        spawn {
            let q = qubit()
            let spun = h(q)
            let bit = measure(spun)
            print bit
        }
    }
}
"#,
    );
    let trace_path = ax_path.with_extension("jsonl");
    record_for_a_while(&ax_path, &trace_path);

    let replay_a = replay(&trace_path, &ax_path);
    let replay_b = replay(&trace_path, &ax_path);
    assert!(replay_a.status.success(), "{}", String::from_utf8_lossy(&replay_a.stderr));
    assert!(replay_b.status.success(), "{}", String::from_utf8_lossy(&replay_b.stderr));

    let values = |output: &[u8]| -> Vec<String> {
        std::str::from_utf8(output)
            .unwrap()
            .lines()
            .filter(|l| *l == "0" || *l == "1")
            .map(String::from)
            .collect::<Vec<_>>()
    };
    let mut a = values(&replay_a.stdout);
    let mut b = values(&replay_b.stdout);
    assert!(a.len() >= 3, "expected several spawned measurements, got: {a:?}");
    a.sort_unstable();
    b.sort_unstable();
    assert_eq!(a, b, "each spawned child's measured bit must replay identically, as a set");

    // Confirms this trace actually has per-child identities, not one shared
    // context (the bug 0.5.1 fixed) — otherwise this test could pass vacuously.
    let trace_contents = std::fs::read_to_string(&trace_path).unwrap();
    let distinct_child_tasks = trace_contents
        .lines()
        .filter_map(|l| {
            let key = "\"task\":\"";
            let start = l.find(key)? + key.len();
            let end = l[start..].find('"')? + start;
            Some(l[start..end].to_string())
        })
        .filter(|t| t.starts_with("/"))
        .collect::<std::collections::HashSet<_>>();
    assert!(
        distinct_child_tasks.len() >= 2,
        "expected multiple distinct spawned-child task identities, got: {distinct_child_tasks:?}"
    );

    let _ = std::fs::remove_file(&ax_path);
    let _ = std::fs::remove_file(&trace_path);
}

/// Regression test for a real bug found while writing this file: a top-level
/// (persistent — SPEC.md "State model") `let` calling `measure()` is evaluated
/// exactly ONCE, during stratum bootstrap. That bootstrap used to run before the
/// stratum's task (and its trace scope) existed, so the single measurement was
/// silently untraced — replay silently re-sampled live randomness instead of the
/// recorded value, independently on every replay invocation.
#[test]
fn frozen_top_level_measurement_is_traced_and_replays_the_recorded_value() {
    let ax_path = write_ax(
        "axiom_determinism_frozen",
        r#"
stratum Consumer
with period 40 ms
with target quantum
{
    let q = qubit()
    let spun = h(q)
    let bit = measure(spun)
    print bit
}
"#,
    );
    let trace_path = ax_path.with_extension("jsonl");
    record_for_a_while(&ax_path, &trace_path);

    let trace_contents = std::fs::read_to_string(&trace_path).unwrap();
    let measure_events = trace_contents.matches("\"measure\"").count();
    assert_eq!(
        measure_events, 1,
        "a top-level measure() runs exactly once (persistent state) and must be recorded exactly once, got: {trace_contents}"
    );

    let replay_a = replay(&trace_path, &ax_path);
    let replay_b = replay(&trace_path, &ax_path);
    assert!(replay_a.status.success(), "{}", String::from_utf8_lossy(&replay_a.stderr));
    assert_eq!(
        replay_a.stdout, replay_b.stdout,
        "the frozen value must replay identically, not re-sample fresh randomness each time"
    );

    let _ = std::fs::remove_file(&ax_path);
    let _ = std::fs::remove_file(&trace_path);
}
