//! Enregistrement et rejeu déterministe.
//!
//! Un stratum est nondéterministe à travers trois points d'entrée principaux : ce
//! qu'il `receive` d'un canal, le résultat d'une `measure()` quantique, et
//! `now_ms()`. En capturant exactement ces trois choses pendant une exécution
//! réelle (où l'ordonnancement des tâches reste, lui, non déterministe), on peut
//! rejouer un stratum donné plus tard et obtenir la même séquence de changements
//! d'état et de `print`, indépendamment du timing d'origine.
//!
//! Exception : les builtins d'introspection (`last_cycle_ms()`, `timeout_count()`,
//! `failure_count()`, `restart_count()`, `channel_depth()`, `channel_dropped()`,
//! `channel_has_data()`, `active_spawns()`, `last_error()`) lisent des métriques
//! temps réel du runtime et ne sont PAS tracés — la garantie de rejeu exact ne
//! vaut que pour les programmes dont l'état et les prints n'en dépendent pas
//! (voir CLI_GUIDE.md, section "Deterministic replay > Scope").
//!
//! Le contexte actif est conservé dans un task-local tokio (et non un
//! thread-local) : chaque stratum est une tâche `tokio::spawn` sur un runtime
//! multithread partagé (voir `Runtime::start`) et peut migrer d'un worker à
//! l'autre à chaque `.await` — un thread-local se perdrait en cours de route.
//! Les task-locals n'étant pas hérités par les tâches filles, `Stmt::Spawn` crée
//! une tâche fille qui ré-attache explicitement un contexte de trace dérivé
//! (même mode, identité de tâche distincte) au moment du spawn (voir
//! `runtime.rs`).

use crate::runtime::Value;
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TraceEvent {
    pub stratum: String,
    /// Task path within the stratum: "" for the stratum's own task, "/1", "/1/2"...
    /// for spawn-created children. Serde default keeps older trace files loadable.
    #[serde(default)]
    pub task: String,
    pub cycle: u64,
    pub kind: String,
    pub channel: Option<String>,
    pub value: Value,
}

pub struct TraceRecorder {
    writer: Mutex<BufWriter<File>>,
    write_failed: std::sync::atomic::AtomicBool,
}

impl TraceRecorder {
    /// Two `axiom run --trace <path>` processes pointed at the SAME file path
    /// corrupt each other silently, confirmed empirically with two real OS
    /// processes (not two tasks in one process) racing on one trace file: a
    /// plain `File::create` truncates immediately on open (`CREATE_ALWAYS` on
    /// Windows) with no cross-process coordination at all, and each process
    /// then writes from its own independently-advancing file-position cursor,
    /// so the two processes' writes land at overlapping byte offsets and
    /// overwrite each other throughout the run — not just once at the start.
    /// A ~4s run recorded roughly half of the ~500 events the two processes
    /// generated between them; only the rare accidentally-split JSON line
    /// surfaced as a "corrupt trace line" warning at replay time (see
    /// `TraceReplayer::load` below) — the rest of the loss was silent,
    /// syntactically valid JSON for events that were simply never there,
    /// with no diagnostic anywhere.
    ///
    /// Fixed at the root with an OS-level advisory lock (`File::try_lock`,
    /// stable since Rust 1.89): the file is opened WITHOUT truncating first,
    /// so a second, losing process fails fast at the lock — before it can
    /// destroy anything the first process already wrote — instead of after.
    /// Truncation (mirroring old `File::create`'s implicit behavior, so a
    /// normal single-writer re-run still starts the trace fresh) only
    /// happens once the lock is actually held. The lock is tied to this
    /// open file handle and released automatically by the OS when it's
    /// closed, including on a crash — no sidecar lock file that could be
    /// left orphaned by a hard kill.
    pub fn create(path: &str) -> std::io::Result<Self> {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        file.try_lock().map_err(|err| {
            let io_err: std::io::Error = err.into();
            std::io::Error::new(
                io_err.kind(),
                format!(
                    "trace file '{}' is already open for writing by another axiom process — concurrent `axiom run --trace` on the same file is not supported ({})",
                    path, io_err
                ),
            )
        })?;
        file.set_len(0)?;
        Ok(Self {
            writer: Mutex::new(BufWriter::new(file)),
            write_failed: std::sync::atomic::AtomicBool::new(false),
        })
    }

    pub fn record(&self, event: &TraceEvent) {
        // Failures are reported once instead of being silently discarded: a
        // disk-full trace used to truncate quietly, and its replay then diverged
        // with no diagnostic at all.
        match serde_json::to_string(event) {
            Ok(line) => {
                let mut writer = self.writer.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                let outcome = writeln!(writer, "{}", line).and_then(|_| writer.flush());
                if let Err(err) = outcome {
                    self.report_write_failure(&err.to_string());
                }
            }
            Err(err) => self.report_write_failure(&err.to_string()),
        }
    }

    fn report_write_failure(&self, err: &str) {
        if !self.write_failed.swap(true, Ordering::Relaxed) {
            eprintln!(
                "axiom: failed to write trace event ({}); trace file will be incomplete and replay may diverge",
                err
            );
        }
    }

    /// True if any trace event failed to serialize or write.
    pub fn had_write_failure(&self) -> bool {
        self.write_failed.load(Ordering::Relaxed)
    }
}

type ReplayKey = (String, String, String, Option<String>);

pub struct TraceReplayer {
    queues: Mutex<HashMap<ReplayKey, VecDeque<Value>>>,
    cycles_per_stratum: HashMap<String, u64>,
}

impl TraceReplayer {
    pub fn load(path: &str) -> std::io::Result<Self> {
        let reader = BufReader::new(File::open(path)?);
        let mut queues: HashMap<ReplayKey, VecDeque<Value>> = HashMap::new();
        let mut cycles_per_stratum: HashMap<String, u64> = HashMap::new();

        let mut skipped = 0usize;
        let mut first_bad: Option<(usize, String)> = None;
        for (index, line) in reader.lines().enumerate() {
            let mut line = line?;
            // A leading UTF-8 BOM on the trace file itself — not the `.ax` source
            // `main.rs::compile_and_check` already strips one from — hits the exact
            // same platform tools identified there (Notepad's "UTF-8" save option,
            // PowerShell's `Out-File`/`>`/`>>`) if a user opens or re-saves a
            // `--trace`-recorded `.jsonl` file in one of them. `BufRead::lines()`
            // performs no BOM stripping any more than `fs::read_to_string` does, so
            // it silently became the first character of line 1's JSON, and
            // `serde_json::from_str` rejected it with "expected value at line 1
            // column 1" — confirmed empirically: a real trace recorded via `axiom
            // run --trace`, then a BOM prepended exactly as a Windows editor would,
            // replayed with the first `receive` event silently missing and the
            // FIFO queue desynchronized for the rest of the run, one position off —
            // the identical failure mode already documented above on
            // `Value::Number`'s NaN/Infinity sentinel (a dropped line doesn't just
            // lose one value, it shifts every later value on that key down by one).
            // Stripped here, once, only from the first line, the same targeted way
            // `compile_and_check` strips it from source text.
            if index == 0 {
                if let Some(stripped) = line.strip_prefix('\u{FEFF}') {
                    line = stripped.to_string();
                }
            }
            if line.trim().is_empty() {
                continue;
            }
            let event = match serde_json::from_str::<TraceEvent>(&line) {
                Ok(event) => event,
                Err(err) => {
                    // Silently skipping desynchronizes per-key queues with no
                    // diagnostic; at minimum the user must know replay may diverge.
                    skipped += 1;
                    if first_bad.is_none() {
                        first_bad = Some((index + 1, err.to_string()));
                    }
                    continue;
                }
            };
            let seen = cycles_per_stratum.entry(event.stratum.clone()).or_insert(0);
            // saturating_add: a corrupt trace with cycle = u64::MAX must not panic
            // (debug) or wrap to a cycle count of 0 (release).
            let next_cycle = event.cycle.saturating_add(1);
            if next_cycle > *seen {
                *seen = next_cycle;
            }
            let key = (
                event.stratum.clone(),
                event.task.clone(),
                event.kind.clone(),
                event.channel.clone(),
            );
            queues.entry(key).or_default().push_back(event.value);
        }

        if skipped > 0 {
            let (line_no, err) = first_bad.expect("skipped > 0 implies a recorded first error");
            eprintln!(
                "Warning: {} corrupt trace line(s) skipped (first at line {}: {}) — replay may be incomplete and non-deterministic",
                skipped, line_no, err
            );
        }

        Ok(Self {
            queues: Mutex::new(queues),
            cycles_per_stratum,
        })
    }

    pub fn cycles_for(&self, stratum: &str) -> u64 {
        self.cycles_per_stratum.get(stratum).copied().unwrap_or(0)
    }

    pub fn next(&self, stratum: &str, task: &str, kind: &str, channel: Option<&str>) -> Option<Value> {
        let key = (
            stratum.to_string(),
            task.to_string(),
            kind.to_string(),
            channel.map(str::to_string),
        );
        self.queues
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get_mut(&key)
            .and_then(VecDeque::pop_front)
    }
}

#[derive(Clone)]
pub enum TraceGlobalMode {
    Record(Arc<TraceRecorder>),
    Replay(Arc<TraceReplayer>),
}

impl std::fmt::Debug for TraceGlobalMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TraceGlobalMode::Record(_) => write!(f, "TraceGlobalMode::Record"),
            TraceGlobalMode::Replay(_) => write!(f, "TraceGlobalMode::Replay"),
        }
    }
}

pub struct StratumTrace {
    pub mode: TraceGlobalMode,
    pub stratum: String,
    /// "" for the stratum's root task; "/1", "/1/2"... for spawn children.
    pub task: String,
    pub cycle: AtomicU64,
    /// Ordinal source for children of THIS task. Spawn statements execute in
    /// program order within a task, so ordinals are reproducible once the task's
    /// replayed inputs are fixed — which is exactly what makes per-task replay
    /// keys deterministic.
    pub spawn_counter: AtomicU64,
}

impl StratumTrace {
    pub fn root(mode: TraceGlobalMode, stratum: String) -> Self {
        Self {
            mode,
            stratum,
            task: String::new(),
            cycle: AtomicU64::new(0),
            spawn_counter: AtomicU64::new(0),
        }
    }

    /// Context for a spawn-created child task. Without a distinct task identity,
    /// parent and child events on the same (stratum, kind, channel) key recorded
    /// in one scheduler-dependent interleaving and replayed in another — values
    /// went to the wrong task. Safe here because `Stmt::Spawn` statements execute
    /// in program order within their enclosing task, so the ordinal is reproducible.
    pub fn child(&self) -> Self {
        let ordinal = self.spawn_counter.fetch_add(1, Ordering::Relaxed) + 1;
        Self {
            mode: self.mode.clone(),
            stratum: self.stratum.clone(),
            task: format!("{}/{}", self.task, ordinal),
            cycle: AtomicU64::new(self.cycle.load(Ordering::Relaxed)),
            spawn_counter: AtomicU64::new(0),
        }
    }

    /// Context for one `parfor` iteration, keyed by the loop INDEX rather than an
    /// incrementing counter. `parfor` iterations run concurrently on a shared
    /// thread pool, so there is no "program order" between them to make a counter
    /// reproducible across replay — but the index itself already is: it is the
    /// same value on every run regardless of which pool thread happens to process
    /// it, or in what order.
    pub fn indexed_child(&self, index: i64) -> Self {
        Self {
            mode: self.mode.clone(),
            stratum: self.stratum.clone(),
            task: format!("{}/p{}", self.task, index),
            cycle: AtomicU64::new(self.cycle.load(Ordering::Relaxed)),
            spawn_counter: AtomicU64::new(0),
        }
    }
}

tokio::task_local! {
    static TRACE: Arc<StratumTrace>;
}

/// Attache un contexte de trace à une tâche pour toute sa durée de vie.
///
/// C'est un **task**-local et non un thread-local : les strata sont des tâches
/// `tokio::spawn` qui peuvent migrer d'un worker à l'autre à chaque `.await`, donc
/// un thread-local se perdrait en cours de route. Un task-local suit la tâche.
/// Il reste lisible depuis le code synchrone (`evaluate`, `execute_statement`)
/// appelé pendant le poll de la tâche, ce qui évite de faire traverser un
/// paramètre supplémentaire à tout l'interpréteur.
///
/// Les task-locals ne sont **pas** hérités par les tâches filles : `Stmt::Spawn`
/// doit donc ré-attacher explicitement le contexte (voir `runtime.rs`).
pub async fn with_trace<F, R>(ctx: Option<Arc<StratumTrace>>, future: F) -> R
where
    F: std::future::Future<Output = R>,
{
    match ctx {
        Some(ctx) => TRACE.scope(ctx, future).await,
        None => future.await,
    }
}

pub fn current_trace() -> Option<Arc<StratumTrace>> {
    TRACE.try_with(Arc::clone).ok()
}

/// Synchronous counterpart to `with_trace`, for code with no `.await` points to
/// scope a future around. `parfor` bodies run through the fully synchronous
/// function executor (no `async fn` in that call chain at all), on rayon pool
/// threads that are not tokio tasks — without this, `current_trace()` inside a
/// parfor body would silently return `None` and any `measure()`/`now_ms()` call
/// in it would fall outside deterministic replay with no error or indication.
pub fn with_trace_sync<R>(ctx: Option<Arc<StratumTrace>>, f: impl FnOnce() -> R) -> R {
    match ctx {
        Some(ctx) => TRACE.sync_scope(ctx, f),
        None => f(),
    }
}

pub fn mark_cycle(cycle: u64) {
    if let Some(ctx) = current_trace() {
        ctx.cycle.store(cycle, Ordering::Relaxed);
    }
}

fn real_now_ms() -> f64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as f64)
        .unwrap_or(0.0)
}

/// Rejoue ou enregistre un `receive`. Retourne la valeur à utiliser pour cette
/// réception : en mode rejeu, la boîte aux lettres réelle n'est jamais consultée.
pub fn receive_value(channel: &str, fallback: impl FnOnce() -> Value, live: impl FnOnce() -> Value) -> Value {
    match current_trace() {
        None => live(),
        Some(ctx) => match &ctx.mode {
            TraceGlobalMode::Replay(replayer) => replayer
                .next(&ctx.stratum, &ctx.task, "receive", Some(channel))
                .unwrap_or_else(fallback),
            TraceGlobalMode::Record(recorder) => {
                let value = live();
                recorder.record(&TraceEvent {
                    stratum: ctx.stratum.clone(),
                    task: ctx.task.clone(),
                    cycle: ctx.cycle.load(Ordering::Relaxed),
                    kind: "receive".to_string(),
                    channel: Some(channel.to_string()),
                    value: value.clone(),
                });
                value
            }
        },
    }
}

/// Rejoue ou enregistre une mesure quantique. `live` sample réellement (aléatoire),
/// `forced` force l'effondrement de l'état sur le bit rejoué.
pub fn measure_outcome(
    live: impl FnOnce() -> crate::error::Result<u8>,
    forced: impl FnOnce(u8) -> crate::error::Result<u8>,
) -> crate::error::Result<u8> {
    match current_trace() {
        None => live(),
        Some(ctx) => match &ctx.mode {
            TraceGlobalMode::Replay(replayer) => {
                match replayer.next(&ctx.stratum, &ctx.task, "measure", None) {
                    Some(Value::Number(bit)) => forced(bit as u8),
                    _ => live(),
                }
            }
            TraceGlobalMode::Record(recorder) => {
                let bit = live()?;
                recorder.record(&TraceEvent {
                    stratum: ctx.stratum.clone(),
                    task: ctx.task.clone(),
                    cycle: ctx.cycle.load(Ordering::Relaxed),
                    kind: "measure".to_string(),
                    channel: None,
                    value: Value::Number(bit as f64),
                });
                Ok(bit)
            }
        },
    }
}

/// Rejoue ou enregistre la décision d'admission d'un `spawn` (limite atteinte
/// ou non). `live` effectue réellement la réservation atomique contre le
/// compteur `active_spawns` — issue non déterministe, puisqu'elle dépend de
/// la vitesse réelle à laquelle des tâches précédemment spawnées se sont
/// terminées. En rejeu, l'issue enregistrée est utilisée telle quelle sans
/// consulter le compteur live ; si elle indique une admission, `force_reserve`
/// incrémente quand même ce compteur (sans repasser par la limite) pour que le
/// `fetch_sub` fait par la tâche fille à sa fin ne parte pas en dessous de
/// zéro — une correction de cohérence interne, pas une garantie de rejeu:
/// `active_spawns()` reste un builtin d'introspection hors du périmètre de
/// fidélité de rejeu (voir DETERMINISM.md).
pub fn spawn_admit_outcome(live: impl FnOnce() -> bool, force_reserve: impl FnOnce()) -> bool {
    match current_trace() {
        None => live(),
        Some(ctx) => match &ctx.mode {
            TraceGlobalMode::Replay(replayer) => {
                match replayer.next(&ctx.stratum, &ctx.task, "spawn_admit", None) {
                    Some(Value::Bool(admitted)) => {
                        if admitted {
                            force_reserve();
                        }
                        admitted
                    }
                    _ => live(),
                }
            }
            TraceGlobalMode::Record(recorder) => {
                let admitted = live();
                recorder.record(&TraceEvent {
                    stratum: ctx.stratum.clone(),
                    task: ctx.task.clone(),
                    cycle: ctx.cycle.load(Ordering::Relaxed),
                    kind: "spawn_admit".to_string(),
                    channel: None,
                    value: Value::Bool(admitted),
                });
                admitted
            }
        },
    }
}

pub fn now_ms_value() -> Value {
    match current_trace() {
        None => Value::Number(real_now_ms()),
        Some(ctx) => match &ctx.mode {
            TraceGlobalMode::Replay(replayer) => replayer
                .next(&ctx.stratum, &ctx.task, "now_ms", None)
                .unwrap_or_else(|| Value::Number(real_now_ms())),
            TraceGlobalMode::Record(recorder) => {
                let value = Value::Number(real_now_ms());
                recorder.record(&TraceEvent {
                    stratum: ctx.stratum.clone(),
                    task: ctx.task.clone(),
                    cycle: ctx.cycle.load(Ordering::Relaxed),
                    kind: "now_ms".to_string(),
                    channel: None,
                    value: value.clone(),
                });
                value
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression for the concurrent-`--trace`-writer corruption found by a
    /// round-18 adversarial audit: two real `axiom run --trace <path>`
    /// processes pointed at the same file silently lost roughly half their
    /// combined events, because plain `File::create` truncates and starts
    /// writing with no cross-process coordination at all. `File::try_lock`
    /// (real OS-level advisory locks, confirmed to contend across two
    /// distinct file handles even within one process — the actual mechanism
    /// this test exercises, not a reimplementation of it) should now make a
    /// second `create()` on the same still-open path fail fast with a clear
    /// error, before it can touch a byte of the first recorder's file.
    #[test]
    fn create_rejects_a_second_recorder_on_the_same_already_open_path() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("axiom_trace_test_lock_{}.jsonl", std::process::id()));
        let path_str = path.to_str().unwrap();

        let first = TraceRecorder::create(path_str).unwrap();
        first.record(&TraceEvent {
            stratum: "S".to_string(),
            task: String::new(),
            cycle: 0,
            kind: "receive".to_string(),
            channel: Some("c".to_string()),
            value: Value::Number(1.0),
        });

        let second = TraceRecorder::create(path_str);
        assert!(
            second.is_err(),
            "a second recorder on the same open trace file must be rejected, not silently corrupt it"
        );
        let msg = second.err().unwrap().to_string();
        assert!(
            msg.contains("already open for writing by another axiom process"),
            "unexpected error message: {}",
            msg
        );

        // The first recorder's already-written event must survive untouched —
        // the whole point of locking before truncating.
        drop(first);
        let replayer = TraceReplayer::load(path_str).unwrap();
        assert_eq!(replayer.cycles_for("S"), 1);

        // Once the first recorder is dropped (OS releases the lock on
        // handle close, exactly like a crash would), the path is free again
        // for an ordinary fresh re-run — locking must not permanently wedge
        // a trace path after a clean exit.
        let third = TraceRecorder::create(path_str);
        assert!(third.is_ok(), "path must become writable again once the lock is released: {:?}", third.err());

        let _ = std::fs::remove_file(path);
    }

    /// Regression for a leading UTF-8 BOM on a `--trace` `.jsonl` file: found by
    /// following up on the BOM fix already applied to `.ax` source files in
    /// `main.rs::compile_and_check` and asking whether any other file this
    /// project reads from disk has the same exposure. A real trace, recorded via
    /// `TraceRecorder` exactly as `axiom run --trace` would, with a BOM prepended
    /// to its first byte exactly as Notepad's "UTF-8" save option or
    /// PowerShell's `Out-File`/`>` would if a user re-saved the file — confirmed
    /// before the fix to silently drop the first line's event (parse failure,
    /// only a generic "corrupt trace line" warning) while every later event on
    /// that same (stratum, task, kind, channel) key still got queued, so the
    /// FIFO queue desynchronized one position for the rest of the replay: the
    /// exact same failure shape as the NaN/Infinity sentinel bug documented on
    /// `Value`'s `Serialize` impl in `runtime.rs`, just reached from a different
    /// direction (a byte prefix on disk, not an unrepresentable float).
    #[test]
    fn trace_replayer_load_strips_a_leading_utf8_bom_on_the_first_line() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("axiom_trace_bom_test_{}.jsonl", std::process::id()));
        let path_str = path.to_str().unwrap();

        {
            let recorder = TraceRecorder::create(path_str).unwrap();
            for cycle in 0..3 {
                recorder.record(&TraceEvent {
                    stratum: "Consumer".to_string(),
                    task: String::new(),
                    cycle,
                    kind: "receive".to_string(),
                    channel: Some("chan".to_string()),
                    value: Value::Number(cycle as f64 * 10.0),
                });
            }
        }

        // Prepend a real UTF-8 BOM to the already-recorded file, the same way an
        // editor re-saving it as "UTF-8" would — not something `TraceRecorder`
        // itself would ever write, but exactly what a user's tooling can add
        // after the fact.
        let original = std::fs::read(&path).unwrap();
        let mut bom_prefixed = vec![0xEFu8, 0xBB, 0xBF];
        bom_prefixed.extend_from_slice(&original);
        std::fs::write(&path, &bom_prefixed).unwrap();

        let replayer = TraceReplayer::load(path_str)
            .unwrap_or_else(|e| panic!("BOM-prefixed trace file should still load: {}", e));

        // All 3 events must survive, in order, at their recorded values — not
        // just 2 with the first silently dropped and every later value shifted.
        assert_eq!(
            replayer.next("Consumer", "", "receive", Some("chan")),
            Some(Value::Number(0.0))
        );
        assert_eq!(
            replayer.next("Consumer", "", "receive", Some("chan")),
            Some(Value::Number(10.0))
        );
        assert_eq!(
            replayer.next("Consumer", "", "receive", Some("chan")),
            Some(Value::Number(20.0))
        );

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn recorder_then_replayer_round_trips_receive_events_in_order() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("axiom_trace_test_{}.jsonl", std::process::id()));
        let path_str = path.to_str().unwrap();

        {
            let recorder = TraceRecorder::create(path_str).unwrap();
            for cycle in 0..3 {
                recorder.record(&TraceEvent {
                    stratum: "Consumer".to_string(),
                    task: String::new(),
                    cycle,
                    kind: "receive".to_string(),
                    channel: Some("ticks".to_string()),
                    value: Value::Number(cycle as f64 * 10.0),
                });
            }
            recorder.record(&TraceEvent {
                stratum: "Consumer".to_string(),
                task: String::new(),
                cycle: 0,
                kind: "measure".to_string(),
                channel: None,
                value: Value::Number(1.0),
            });
        }

        let replayer = TraceReplayer::load(path_str).unwrap();
        assert_eq!(replayer.cycles_for("Consumer"), 3);
        assert_eq!(replayer.next("Consumer", "", "receive", Some("ticks")), Some(Value::Number(0.0)));
        assert_eq!(replayer.next("Consumer", "", "receive", Some("ticks")), Some(Value::Number(10.0)));
        assert_eq!(replayer.next("Consumer", "", "measure", None), Some(Value::Number(1.0)));
        assert_eq!(replayer.next("Consumer", "", "receive", Some("ticks")), Some(Value::Number(20.0)));
        assert_eq!(replayer.next("Consumer", "", "receive", Some("ticks")), None);

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn measure_outcome_replays_recorded_bit_instead_of_sampling_live() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("axiom_trace_test_measure_{}.jsonl", std::process::id()));
        let path_str = path.to_str().unwrap();
        {
            let recorder = TraceRecorder::create(path_str).unwrap();
            recorder.record(&TraceEvent {
                stratum: "Consumer".to_string(),
                task: String::new(),
                cycle: 0,
                kind: "measure".to_string(),
                channel: None,
                value: Value::Number(1.0),
            });
        }
        let replayer = Arc::new(TraceReplayer::load(path_str).unwrap());

        let ctx = Arc::new(StratumTrace::root(
            TraceGlobalMode::Replay(replayer),
            "Consumer".to_string(),
        ));

        // The trace context is a task-local now, so it has to be read from inside
        // a task scoped to it — exactly how the runtime uses it.
        let rt = tokio::runtime::Runtime::new().unwrap();
        let outcome = rt.block_on(with_trace(Some(ctx), async {
            measure_outcome(
                || panic!("live() must not run while a recorded measure event is available"),
                Ok,
            )
        }));

        let _ = std::fs::remove_file(path);
        assert_eq!(outcome.unwrap(), 1);
    }

    #[test]
    fn trace_context_is_absent_outside_any_scope() {
        assert!(current_trace().is_none());
    }

    #[test]
    fn indexed_child_task_id_depends_only_on_index_not_call_order() {
        let parent = StratumTrace::root(
            TraceGlobalMode::Record(Arc::new(TraceRecorder::create(&format!(
                "{}/axiom_trace_test_indexed_{}.jsonl",
                std::env::temp_dir().display(),
                std::process::id()
            )).unwrap())),
            "S".to_string(),
        );
        // Deliberately out of order, as concurrent parfor iterations would produce:
        let out_of_order: Vec<i64> = vec![3, 1, 2];
        let ids: Vec<String> = out_of_order.iter().map(|&i| parent.indexed_child(i).task).collect();
        assert_eq!(ids, vec!["/p3", "/p1", "/p2"]);
        // Calling it again for the same index yields the same id (unlike `child()`,
        // which increments a counter) — that's what makes it safe under concurrency.
        assert_eq!(parent.indexed_child(1).task, "/p1");
    }

    #[test]
    fn with_trace_sync_scopes_a_context_for_synchronous_code() {
        assert!(current_trace().is_none());
        let dir = std::env::temp_dir();
        let path = dir.join(format!("axiom_trace_test_sync_{}.jsonl", std::process::id()));
        let ctx = Arc::new(StratumTrace::root(
            TraceGlobalMode::Record(Arc::new(TraceRecorder::create(path.to_str().unwrap()).unwrap())),
            "S".to_string(),
        ));
        let observed = with_trace_sync(Some(ctx), || current_trace().map(|c| c.stratum.clone()));
        assert_eq!(observed, Some("S".to_string()));
        assert!(current_trace().is_none(), "must not leak outside the scope");
        let _ = std::fs::remove_file(path);
    }
}
