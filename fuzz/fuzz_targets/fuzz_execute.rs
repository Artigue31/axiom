#![no_main]

use axiom::compiler::Compiler;
use axiom::runtime::{Runtime, RuntimeConfig};
use axiom::type_checker::TypeChecker;
use libfuzzer_sys::fuzz_target;
use std::collections::HashMap;
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

// One step past fuzz_parse/fuzz_typecheck: anything that type-checks is
// actually *run*, briefly. Unlike those two targets, execution is not
// naturally bounded — a `.ax` program can contain `while true { }` by
// design, which is legitimate, not a bug. So every knob that bounds
// execution is turned down hard here: 2 cycles per stratum, a tight
// iteration cap on `while`, and a short per-cycle timeout. A `parfor` range
// is bounded structurally in runtime.rs itself (MAX_PARFOR_RANGE), not just
// by this harness's config, since that gap is real regardless of fuzzing.
//
// `Runtime::start()` blocks the calling thread until every stratum's bounded
// cycle count is reached — normally fast, but not guaranteed (a `tcp://`
// stratum waiting on a connection that never arrives, for instance). Rather
// than trust every code path to self-terminate under adversarial input, it
// runs on its own thread with a hard wall-clock deadline: if it doesn't
// finish in time, this iteration's thread is abandoned (leaked) rather than
// letting one pathological input stall the whole fuzzing run. A goal for
// *this* target is finding panics, not measuring how long a run takes.
fuzz_target!(|data: &[u8]| {
    let Ok(source) = std::str::from_utf8(data) else {
        return;
    };
    let Ok((strata, globals)) = Compiler::new(source).compile() else {
        return;
    };
    if strata.is_empty() {
        return;
    }
    let mut checker = TypeChecker::new();
    if checker.check_program(&strata, &globals).is_err() {
        return;
    }

    // FUZZING.md documents "network I/O on tcp:// channels" as explicitly
    // NOT covered by fuzzing — but that was only ever true by omission, not
    // by anything this harness enforced. `fuzz/seeds` (fed as this target's
    // corpus by both ci.yml and nightly-fuzz.yml) contains two real,
    // type-checking `tcp://` programs (`basic_distributed_demo.ax`,
    // `examples_job_pipeline.ax`) — the same seed files fuzz_parse/
    // fuzz_typecheck also use harmlessly, since neither of them executes
    // anything. libFuzzer always runs the target function once over every
    // corpus entry before mutating, so every single invocation of this
    // target, including the 120s-per-PR smoke job, was unconditionally
    // running `Runtime::start()` on both of those programs — real
    // `TcpListener::bind`/`TcpStream::connect` calls (with a real TLS
    // handshake) on 127.0.0.1:7001/0.0.0.0:7001, confirmed by reading
    // runtime.rs's `initialize_stratum_state`, which has no feature flag or
    // dry-run mode gating that path off. Skipping any program that declares
    // a `tcp://` channel closes that gap and makes the documented claim
    // actually true, the same way `MAX_PARFOR_RANGE` closes a structural gap
    // this same harness surfaced rather than just working around it locally.
    if strata
        .iter()
        .flat_map(|s| s.inputs.iter().chain(s.outputs.iter()))
        .any(|(name, _)| name.starts_with("tcp://"))
    {
        return;
    }

    let mut max_cycles = HashMap::new();
    for stratum in &strata {
        max_cycles.insert(stratum.name.clone(), 2u64);
    }

    let config = RuntimeConfig {
        default_period_ms: 1,
        max_cycles: Some(Arc::new(max_cycles)),
        max_loop_iterations: Some(10_000),
        cycle_timeout_ms: Some(50),
        observability_enabled: false,
        ..RuntimeConfig::default()
    };

    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        Runtime::with_config(strata, globals, config).start();
        let _ = tx.send(());
    });
    let _ = rx.recv_timeout(Duration::from_millis(500));
});
