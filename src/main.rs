use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::env;
use std::fs;
use std::path::Path;
use std::sync::Arc;

#[cfg(feature = "jit")]
use axiom::ast::Stmt;
use axiom::ast::{Expr, Stratum, Stmt as AstStmt, Type};
use axiom::compiler::Compiler;
use axiom::runtime::Runtime;
use axiom::type_checker::TypeChecker;
use axiom::AXIOM_VERSION;

#[derive(Debug, Clone, Copy)]
struct BundledExample {
    path: &'static str,
    description: &'static str,
    highlights: &'static str,
}

const BUNDLED_EXAMPLES: &[BundledExample] = &[
    BundledExample {
        path: "examples/job_pipeline.ax",
        description: "dispatcher/worker-pool job pipeline over a real TLS tcp:// connection",
        highlights: "tcp:// + TLS, spawn-based concurrent processing, parfor, and a real \
                      deliberately-triggered failure recovered by actual supervision (not simulated)",
    },
    BundledExample {
        path: "examples/supervised_pipeline.ax",
        description: "local pipeline with supervision metrics and bounded mailboxes",
        highlights: "channels, restart metrics, backpressure-aware topology",
    },
    BundledExample {
        path: "examples/control_plane.ax",
        description: "runtime observability and orchestration stdlib demo",
        highlights: "doctor-friendly control loop, runtime config introspection",
    },
    BundledExample {
        path: "examples/agent_mesh.ax",
        description: "multi-strata agent-style mesh with planner and watchdog",
        highlights: "signal fan-in, staged decisions, product demo candidate",
    },
    BundledExample {
        path: "examples/telemetry_router.ax",
        description: "telemetry routing pipeline with alert fan-out",
        highlights: "structured channels, clamp/min/max helpers, graph demo",
    },
    BundledExample {
        path: "examples/quantum_watchdog.ax",
        description: "quantum bell-pair pipeline and introspection",
        highlights: "bell_pair, probabilities, register introspection",
    },
    BundledExample {
        path: "examples/distributed_loopback.ax",
        description: "minimal single-stratum 'with target distributed' declaration",
        // Corrected: this example uses a plain local channel, not an actual
        // tcp:// connection — its old description claimed "tcp:// channels",
        // which it never demonstrated. See examples/basic/distributed_demo.ax
        // for a real tcp:// (TLS-wrapped) round trip between two strata.
        highlights: "shows the 'distributed' target keyword alone, no networking",
    },
    BundledExample {
        path: "examples/flagship_showcase.ax",
        description: "best all-around orchestration showcase for demos and sales",
        highlights: "supervision, observability, doctor + graph friendly topology",
    },
    BundledExample {
        path: "examples/watchdog_recovery.ax",
        description: "failure + recovery oriented supervision example",
        highlights: "restart policy, timeout and control-plane recovery patterns",
    },
    BundledExample {
        path: "examples/perf_vector_pipeline.ax",
        description: "GPU-oriented vector kernels with explicit result buffers",
        highlights: "add/mul/saxpy/reduce kernels, bench-friendly performance demo",
    },
    BundledExample {
        path: "examples/jit_hotloop.ax",
        description: "JIT-friendly arithmetic hot loop with scalar fusion",
        highlights: "number-only function subset, benchmark and inspect candidate",
    },
    BundledExample {
        path: "examples/monitoring_pipeline.ax",
        description: "hand-built latency-monitoring pipeline with rolling averages and alert hysteresis",
        highlights: "struct-typed channels (including over a real tcp:// hop), keep_latest under a real \
                      rate mismatch, parfor batch auditing, and a real deliberately-triggered failure \
                      recovered by actual supervision — every construct exercised end to end, not just \
                      compiled and type-checked",
    },
];

#[derive(Debug, Clone)]
struct ChannelSummary {
    channel_type: Option<Type>,
    producers: Vec<String>,
    consumers: Vec<String>,
}

fn main() -> std::process::ExitCode {
    env_logger::init();
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(message) => {
            // Display, not Debug: the old `fn main() -> Result<(), String>` printed
            // errors quoted with escaped backslashes (`Error: "examples\\demo"`).
            eprintln!("Error: {message}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        print_usage();
        return Ok(());
    }

    match args[1].as_str() {
        "help" | "--help" | "-h" => {
            print_usage();
            Ok(())
        }
        "version" | "--version" | "-V" => {
            println!("Axiom {}", AXIOM_VERSION);
            Ok(())
        }
        "examples" => {
            println!("Bundled examples:");
            for example in BUNDLED_EXAMPLES {
                println!("  {:<34} {}", example.path, example.description);
                println!("      ↳ {}", example.highlights);
            }
            Ok(())
        }
        "check" => {
            let path = args.get(2).ok_or_else(|| "Usage: axiom check <file.ax>".to_string())?;
            let (strata, globals) = compile_and_check(path)?;
            println!(
                "Check successful for {}: {} strata, {} global items.",
                path,
                strata.len(),
                globals.len()
            );
            Ok(())
        }
        "inspect" => {
            let path = args.get(2).ok_or_else(|| "Usage: axiom inspect <file.ax>".to_string())?;
            let (strata, globals) = compile_and_check(path)?;
            print_summary(path, &strata, &globals);
            Ok(())
        }
        "graph" => {
            let path = args.get(2).ok_or_else(|| "Usage: axiom graph <file.ax>".to_string())?;
            let (strata, globals) = compile_and_check(path)?;
            print_graph(path, &strata, &globals);
            Ok(())
        }
        "doctor" => {
            let path = args.get(2).ok_or_else(|| "Usage: axiom doctor <file.ax>".to_string())?;
            let (strata, globals) = compile_and_check(path)?;
            print_doctor(path, &strata, &globals);
            Ok(())
        }
        "bench" => {
            let path = args.get(2).map(|value| value.as_str());
            print_bench_report(path)
        }
        "run" => {
            let path = args.get(2).ok_or_else(|| "Usage: axiom run <file.ax> [--trace <path>]".to_string())?;
            // `axiom run --trace foo.jsonl bar.ax` (flag before the file) used to
            // treat "--trace" itself as the file path, then fail with a
            // confusing "failed to read '--trace'" instead of a usage error —
            // found by a fresh adversarial audit of the CLI.
            if path.starts_with("--") {
                return Err(format!(
                    "'{}' is not a file path. Usage: axiom run <file.ax> [--trace <path>]",
                    path
                ));
            }
            let trace_path = parse_flag_value(&args, "--trace")?;
            run_program(path, trace_path.as_deref())
        }
        "replay" => {
            let trace_path = args
                .get(2)
                .ok_or_else(|| "Usage: axiom replay <trace.jsonl> <file.ax>".to_string())?;
            let path = args
                .get(3)
                .ok_or_else(|| "Usage: axiom replay <trace.jsonl> <file.ax>".to_string())?;
            replay_program(path, trace_path)
        }
        maybe_path => {
            if maybe_path.ends_with(".ax") || Path::new(maybe_path).exists() {
                run_program(maybe_path, None)
            } else {
                Err(format!(
                    "Unknown command '{}'. Use 'axiom help' for usage.",
                    maybe_path
                ))
            }
        }
    }
}

fn compile_and_check(path: &str) -> Result<(Vec<Stratum>, Vec<AstStmt>), String> {
    let source = fs::read_to_string(path).map_err(|e| format!("failed to read '{}': {}", path, e))?;
    // A leading UTF-8 BOM (`\u{FEFF}`, the byte sequence `EF BB BF`) is invisible in
    // most editors but very real to the lexer: `fs::read_to_string` performs no BOM
    // stripping (Rust's `str` treats it as an ordinary, valid codepoint), so it
    // silently became the first character of the first top-level declaration's
    // identifier. Every ordinary text editor and tool on this project's primary
    // development platform can produce one without the user asking for it — Windows
    // Notepad's "UTF-8" save option writes a BOM by default, and PowerShell's own
    // `Out-File`/`>`/`>>` redirections default to UTF-8-with-BOM (unlike `bash`'s
    // heredocs/redirection, which never add one) — so a `.ax` file created or edited
    // through routine Windows tooling could carry one with nothing about the visible
    // source suggesting why compilation then failed. Confirmed empirically: a BOM
    // prepended to an otherwise valid `fn add(...) { ... }` program failed with
    // `Unrecognized top-level declaration: <BOM>fn add(a: number, b: number) -> ...`
    // — a message naming what looks, to the eye, like perfectly ordinary, valid
    // syntax, actively misleading about the real cause. Stripped once, here, before
    // the lexer ever sees the source, so every command that reads a `.ax` file
    // (`check`/`inspect`/`graph`/`doctor`/`run`/`replay`, all funneled through this
    // one function) is covered uniformly.
    let source = source.strip_prefix('\u{FEFF}').map(str::to_string).unwrap_or(source);
    let mut compiler = Compiler::new(&source);
    let (strata, global_items) = compiler.compile().map_err(|e| e.to_string())?;
    let mut checker = TypeChecker::new();
    checker
        .check_program(&strata, &global_items)
        .map_err(|e| e.to_string())?;
    Ok((strata, global_items))
}

fn parse_flag_value(args: &[String], flag: &str) -> Result<Option<String>, String> {
    match args.iter().position(|arg| arg == flag) {
        None => Ok(None),
        Some(index) => match args.get(index + 1) {
            Some(value) if !value.starts_with("--") => Ok(Some(value.clone())),
            // `axiom run file.ax --trace` used to run silently WITHOUT recording.
            _ => Err(format!(
                "{} requires a value. Usage: axiom run <file.ax> [--trace <path>]",
                flag
            )),
        },
    }
}

fn run_program(path: &str, trace_path: Option<&str>) -> Result<(), String> {
    let (strata, global_items) = compile_and_check(path)?;
    println!(
        "Compilation + type-check successful. Found {} strata and {} global items.",
        strata.len(),
        global_items.len()
    );

    let rt = if let Some(trace_path) = trace_path {
        let recorder = axiom::trace::TraceRecorder::create(trace_path)
            .map_err(|e| format!("failed to create trace file '{}': {}", trace_path, e))?;
        let config = axiom::runtime::RuntimeConfig {
            trace_mode: Some(axiom::trace::TraceGlobalMode::Record(Arc::new(recorder))),
            ..Default::default()
        };
        println!("Recording deterministic trace to {}...", trace_path);
        Runtime::with_config(strata, global_items, config)
    } else {
        Runtime::new(strata, global_items)
    };
    println!("Starting Axiom runtime...");
    rt.start()?;
    Ok(())
}

fn replay_program(path: &str, trace_path: &str) -> Result<(), String> {
    let (strata, global_items) = compile_and_check(path)?;
    let replayer = axiom::trace::TraceReplayer::load(trace_path)
        .map_err(|e| format!("failed to load trace '{}': {}", trace_path, e))?;

    let mut limits = HashMap::new();
    let mut any_recorded = false;
    for stratum in &strata {
        let recorded = replayer.cycles_for(&stratum.name);
        any_recorded |= recorded > 0;
        limits.insert(stratum.name.clone(), recorded.max(1));
    }
    if !any_recorded {
        eprintln!(
            "Warning: trace '{}' has no recorded events for any stratum in '{}' — replay will just run each stratum once with default input values.",
            trace_path, path
        );
    }

    let config = axiom::runtime::RuntimeConfig {
        max_cycles: Some(Arc::new(limits)),
        trace_mode: Some(axiom::trace::TraceGlobalMode::Replay(Arc::new(replayer))),
        ..Default::default()
    };

    println!("Replaying {} from trace {}...", path, trace_path);
    let rt = Runtime::with_config(strata, global_items, config);
    rt.start()?;

    println!("\nReplay complete — cycles per stratum:");
    for stratum in rt.metrics_snapshot().strata {
        println!(
            "  {:<20} completed={} failed={}",
            stratum.name, stratum.cycles_completed, stratum.cycles_failed
        );
    }
    Ok(())
}

fn print_bench_report(path: Option<&str>) -> Result<(), String> {
    println!("Axiom {} performance report", AXIOM_VERSION);

    #[cfg(feature = "jit")]
    let mut program_globals = Vec::<AstStmt>::new();
    let mut program_strata = Vec::<Stratum>::new();
    if let Some(path) = path {
        let (strata, globals) = compile_and_check(path)?;
        println!("  program           : {}", path);
        println!("  strata            : {}", strata.len());
        println!("  global items      : {}", globals.len());
        println!("  gpu kernels       : {}", count_gpu_kernels(&strata, &globals));
        println!("  user functions    : {}", count_functions(&globals));
        #[cfg(feature = "jit")]
        {
            program_globals = globals.clone();
        }
        program_strata = strata;
    } else {
        println!("  program           : <synthetic suite>");
    }

    #[cfg(feature = "gpu")]
    {
        let backend = axiom::gpu::init_cuda(0).map_err(|err| err.to_string())?;
        println!("  gpu backend       : {}", backend.device_label);
        // 2M elements: small enough to stay a sub-second bench, large enough for the
        // kernel launch/copy overhead to stop dominating so the GPU/CPU comparison is
        // honest — at only a couple thousand elements the GPU consistently *loses*
        // to CPU because launch overhead outweighs the actual compute.
        let gpu_reports = axiom::gpu::benchmark_suite(2_000_000, 3).map_err(|err| err.to_string())?;
        let cpu_reports = axiom::gpu::benchmark_suite_cpu_only(2_000_000, 3);
        for (gpu_report, cpu_report) in gpu_reports.iter().zip(cpu_reports.iter()) {
            let speedup = if gpu_report.elapsed_ms > 0.0 {
                cpu_report.elapsed_ms / gpu_report.elapsed_ms
            } else {
                0.0
            };
            println!(
                "    {:<12} gpu {:>8.3} ms | cpu {:>8.3} ms | speedup {:>6.2}x | {:>5} elts x {:>2} iter",
                gpu_report.kernel,
                gpu_report.elapsed_ms,
                cpu_report.elapsed_ms,
                speedup,
                gpu_report.elements,
                gpu_report.iterations,
            );
        }
    }
    #[cfg(not(feature = "gpu"))]
    {
        println!("  gpu backend       : unavailable (build with --features gpu)");
    }

    #[cfg(feature = "jit")]
    {
        let mut jit = axiom::jit::JitCompiler::new();
        let mut bench_printed = false;
        for item in &program_globals {
            if let Stmt::Function(name, params, ret_type, body) = item {
                if jit.compile_function(name, params, ret_type.clone(), body).is_ok() {
                    if let Some(args) = default_bench_args(params) {
                        let report = jit.benchmark_number(name, &args, 10_000).map_err(|err| err.to_string())?;
                        println!(
                            "  jit function      : {:<18} {:>8.3} ms for {:>6} iters | result {:>10.3} | {} insns",
                            report.function_name,
                            report.elapsed_ms,
                            report.iterations,
                            report.result,
                            report.instruction_count,
                        );
                        bench_printed = true;
                        break;
                    }
                }
            }
        }
        if !bench_printed {
            let report = jit.benchmark_synthetic_hot_loop(25_000).map_err(|err| err.to_string())?;
            println!(
                "  jit synthetic     : {:<18} {:>8.3} ms for {:>6} iters | result {:>10.3} | {} insns",
                report.function_name,
                report.elapsed_ms,
                report.iterations,
                report.result,
                report.instruction_count,
            );
        }
        println!("  jit compiled      : {} function(s)", jit.compiled_count());
    }
    #[cfg(not(feature = "jit"))]
    {
        println!("  jit backend       : unavailable (build with --features jit)");
    }

    if !program_strata.is_empty() {
        let targets = program_strata.iter().map(|s| format!("{:?}", s.target)).collect::<Vec<_>>();
        println!("  targets           : {}", join_or_dash(&targets));
    }

    Ok(())
}

fn count_functions(globals: &[AstStmt]) -> usize {
    globals.iter().filter(|stmt| matches!(stmt, AstStmt::Function(..))).count()
}

fn count_gpu_kernels(strata: &[Stratum], globals: &[AstStmt]) -> usize {
    let strata_count: usize = strata.iter().map(|stratum| count_gpu_kernels_in_stmts(&stratum.body)).sum();
    strata_count + count_gpu_kernels_in_stmts(globals)
}

fn count_gpu_kernels_in_stmts(stmts: &[AstStmt]) -> usize {
    stmts.iter().map(count_gpu_kernels_in_stmt).sum()
}

fn count_gpu_kernels_in_stmt(stmt: &AstStmt) -> usize {
    match stmt {
        AstStmt::GpuKernel(_, _) => 1,
        AstStmt::For(_, _, _, body)
        | AstStmt::ParFor(_, _, _, body)
        | AstStmt::While(_, body)
        | AstStmt::If(_, body)
        | AstStmt::Meta(_, body)
        | AstStmt::Function(_, _, _, body)
        | AstStmt::Spawn(body)
        | AstStmt::QuantumCircuit(body) => count_gpu_kernels_in_stmts(body),
        AstStmt::TryCatch(_, _, finally_body) => count_gpu_kernels_in_stmts(finally_body),
        _ => 0,
    }
}

#[cfg(feature = "jit")]
fn default_bench_args(params: &[(String, Type)]) -> Option<Vec<f64>> {
    let mut values = Vec::with_capacity(params.len());
    for (index, (_, ty)) in params.iter().enumerate() {
        match ty {
            Type::Number => values.push((index + 1) as f64 * 1.5),
            Type::Bool => values.push(if index % 2 == 0 { 1.0 } else { 0.0 }),
            _ => return None,
        }
    }
    Some(values)
}

fn print_summary(path: &str, strata: &[Stratum], globals: &[AstStmt]) {
    println!("Axiom {} summary for {}", AXIOM_VERSION, path);
    println!("  strata : {}", strata.len());
    println!("  globals: {}", globals.len());
    for stratum in strata {
        println!("\n- stratum {}", stratum.name);
        println!("    target : {:?}", stratum.target);
        println!("    period : {} ms", stratum.period_ms.unwrap_or(1000));
        println!("    inputs : {}", stratum.inputs.len());
        for (name, ty) in &stratum.inputs {
            println!("      - {}: {:?}", name, ty);
        }
        println!("    outputs: {}", stratum.outputs.len());
        for (name, ty) in &stratum.outputs {
            println!("      - {}: {:?}", name, ty);
        }
        println!("    body statements: {}", stratum.body.len());
    }
}

fn build_channel_graph(strata: &[Stratum]) -> BTreeMap<String, ChannelSummary> {
    let mut graph = BTreeMap::<String, ChannelSummary>::new();
    for stratum in strata {
        for (name, ty) in &stratum.outputs {
            let entry = graph.entry(name.clone()).or_insert(ChannelSummary {
                channel_type: Some(ty.clone()),
                producers: Vec::new(),
                consumers: Vec::new(),
            });
            if !entry.producers.contains(&stratum.name) {
                entry.producers.push(stratum.name.clone());
            }
        }
        for (name, ty) in &stratum.inputs {
            let entry = graph.entry(name.clone()).or_insert(ChannelSummary {
                channel_type: Some(ty.clone()),
                producers: Vec::new(),
                consumers: Vec::new(),
            });
            if !entry.consumers.contains(&stratum.name) {
                entry.consumers.push(stratum.name.clone());
            }
        }
    }
    graph
}

fn contains_call(expr: &Expr, names: &[&str]) -> bool {
    match expr {
        Expr::Call(name, args) => names.contains(&name.as_str()) || args.iter().any(|arg| contains_call(arg, names)),
        Expr::BinaryOp(lhs, _, rhs) => contains_call(lhs, names) || contains_call(rhs, names),
        Expr::StructLiteral(_, fields) => fields.iter().any(|(_, e)| contains_call(e, names)),
        Expr::ListLiteral(items) => items.iter().any(|e| contains_call(e, names)),
        Expr::Index(target, index) => contains_call(target, names) || contains_call(index, names),
        Expr::FieldAccess(target, _) => contains_call(target, names),
        Expr::Try(inner) | Expr::H(inner) | Expr::Measure(inner) | Expr::Neg(inner) | Expr::Not(inner) => {
            contains_call(inner, names)
        }
        Expr::CNOT(a, b) => contains_call(a, names) || contains_call(b, names),
        _ => false,
    }
}

fn stmt_contains_calls(stmt: &AstStmt, names: &[&str]) -> bool {
    match stmt {
        AstStmt::Let(_, expr)
        | AstStmt::Assign(_, expr)
        | AstStmt::Print(expr)
        | AstStmt::Return(expr)
        | AstStmt::SetPeriod(expr) => contains_call(expr, names),
        AstStmt::For(_, start, end, body)
        | AstStmt::ParFor(_, start, end, body) => {
            contains_call(start, names) || contains_call(end, names) || body.iter().any(|stmt| stmt_contains_calls(stmt, names))
        }
        AstStmt::While(cond, body)
        | AstStmt::If(cond, body)
        | AstStmt::Meta(cond, body) => {
            contains_call(cond, names) || body.iter().any(|stmt| stmt_contains_calls(stmt, names))
        }
        AstStmt::Send(_, expr) => contains_call(expr, names),
        AstStmt::Receive(_, _) => false,
        AstStmt::GpuKernel(_, exprs) => exprs.iter().any(|expr| contains_call(expr, names)),
        AstStmt::Function(_, _, _, body)
        | AstStmt::Spawn(body)
        | AstStmt::QuantumCircuit(body) => body.iter().any(|stmt| stmt_contains_calls(stmt, names)),
        AstStmt::Struct(_, _) | AstStmt::SetTarget(_) => false,
        AstStmt::TryCatch(try_expr, catch_expr, finally_body) => {
            contains_call(try_expr, names)
                || contains_call(catch_expr, names)
                || finally_body.iter().any(|stmt| stmt_contains_calls(stmt, names))
        }
    }
}

/// Builtins whose result changes from cycle to cycle.
///
/// Deliberately excludes the pure helpers (`min`/`max`/`clamp`/`abs`) and the ones
/// that report fixed configuration (`restart_policy_name`, `is_supervised`,
/// `timeout_ms`, …): freezing those is harmless, and warning about them would make
/// the check cry wolf on correct code.
const CYCLE_VARYING_BUILTINS: &[&str] = &[
    "cycle_count",
    "failure_count",
    "restart_count",
    "timeout_count",
    "last_cycle_ms",
    "active_spawns",
    "last_error",
    "has_error",
    "channel_depth",
    "channel_dropped",
    "channel_has_data",
    "period_ms",
    "now_ms",
];

/// Whether an expression's value can differ between cycles — either because it calls
/// a cycle-varying builtin, or because it reads a variable that does.
fn depends_on_cycle_state(expr: &Expr, varying: &BTreeSet<String>) -> bool {
    match expr {
        Expr::Number(_) | Expr::Bool(_) | Expr::StringLit(_) | Expr::Qubit => false,
        Expr::Variable(name) => varying.contains(name),
        Expr::Call(name, args) => {
            CYCLE_VARYING_BUILTINS.contains(&name.as_str())
                || args.iter().any(|a| depends_on_cycle_state(a, varying))
        }
        Expr::BinaryOp(lhs, _, rhs) | Expr::CNOT(lhs, rhs) => {
            depends_on_cycle_state(lhs, varying) || depends_on_cycle_state(rhs, varying)
        }
        Expr::ListLiteral(items) => items.iter().any(|e| depends_on_cycle_state(e, varying)),
        Expr::StructLiteral(_, fields) => {
            fields.iter().any(|(_, e)| depends_on_cycle_state(e, varying))
        }
        Expr::Index(target, index) => {
            depends_on_cycle_state(target, varying) || depends_on_cycle_state(index, varying)
        }
        Expr::FieldAccess(target, _) => depends_on_cycle_state(target, varying),
        Expr::Try(inner) | Expr::H(inner) | Expr::Measure(inner) | Expr::Neg(inner) | Expr::Not(inner) => {
            depends_on_cycle_state(inner, varying)
        }
    }
}

/// Collects every variable a `receive` writes into, at any nesting depth.
fn collect_received_vars(stmts: &[AstStmt], found: &mut BTreeSet<String>) {
    for stmt in stmts {
        match stmt {
            AstStmt::Receive(var, _) => {
                found.insert(var.clone());
            }
            AstStmt::For(_, _, _, body)
            | AstStmt::ParFor(_, _, _, body)
            | AstStmt::While(_, body)
            | AstStmt::If(_, body)
            | AstStmt::Meta(_, body)
            | AstStmt::Spawn(body)
            | AstStmt::QuantumCircuit(body)
            | AstStmt::Function(_, _, _, body) => collect_received_vars(body, found),
            AstStmt::TryCatch(_, _, finally_body) => collect_received_vars(finally_body, found),
            _ => {}
        }
    }
}

/// Collects every variable a bare `name = expr` reassigns, at any nesting
/// depth. A top-level `let count = 0` followed by `count = count + 1` is the
/// idiomatic accumulator SPEC.md itself teaches — but that means `count`
/// changes every cycle exactly like a received variable does, so any other
/// top-level `let` deriving from it is frozen the same way `let derived =
/// received_var + 1` is. Without this, `collect_doctor_warnings`'s `varying`
/// set only ever grew from `collect_received_vars`, so a frozen `let` whose
/// only cycle-varying input was an assignment-based counter (not a `receive`)
/// slipped through with zero warning — found by hand-building a real pipeline
/// (`let latency = base + tick` next to a `let tick = 0; tick = tick + 1`
/// counter) where `axiom doctor` reported "No structural warnings detected"
/// on a program whose printed output was frozen at its first-cycle value the
/// entire run, directly contradicting SPEC.md's "`axiom doctor` reports this,
/// including transitively."
fn collect_reassigned_vars(stmts: &[AstStmt], found: &mut BTreeSet<String>) {
    for stmt in stmts {
        match stmt {
            AstStmt::Assign(var, _) => {
                found.insert(var.clone());
            }
            AstStmt::For(_, _, _, body)
            | AstStmt::ParFor(_, _, _, body)
            | AstStmt::While(_, body)
            | AstStmt::If(_, body)
            | AstStmt::Meta(_, body)
            | AstStmt::Spawn(body)
            | AstStmt::QuantumCircuit(body)
            | AstStmt::Function(_, _, _, body) => collect_reassigned_vars(body, found),
            AstStmt::TryCatch(_, _, finally_body) => collect_reassigned_vars(finally_body, found),
            _ => {}
        }
    }
}

/// True when the expression itself is a quantum construct (`qubit()`, `h(...)`,
/// `cnot(...)`, `measure(...)`) or contains one. Doctor's "quantum use" detection
/// used to look only for three builtin *call names*, so a program full of actual
/// quantum syntax reported `quantum use : no`.
fn expr_uses_quantum(expr: &Expr) -> bool {
    match expr {
        Expr::Qubit | Expr::H(_) | Expr::CNOT(_, _) | Expr::Measure(_) => true,
        Expr::BinaryOp(lhs, _, rhs) => expr_uses_quantum(lhs) || expr_uses_quantum(rhs),
        Expr::Call(_, args) => args.iter().any(expr_uses_quantum),
        Expr::StructLiteral(_, fields) => fields.iter().any(|(_, e)| expr_uses_quantum(e)),
        Expr::ListLiteral(items) => items.iter().any(expr_uses_quantum),
        Expr::Index(target, index) => expr_uses_quantum(target) || expr_uses_quantum(index),
        Expr::FieldAccess(target, _) => expr_uses_quantum(target),
        Expr::Try(inner) | Expr::Neg(inner) | Expr::Not(inner) => expr_uses_quantum(inner),
        _ => false,
    }
}

fn stmt_uses_quantum(stmt: &AstStmt) -> bool {
    match stmt {
        AstStmt::QuantumCircuit(_) => true,
        AstStmt::Let(_, expr)
        | AstStmt::Assign(_, expr)
        | AstStmt::Print(expr)
        | AstStmt::Return(expr)
        | AstStmt::SetPeriod(expr) => expr_uses_quantum(expr),
        AstStmt::Send(_, expr) => expr_uses_quantum(expr),
        AstStmt::For(_, start, end, body) | AstStmt::ParFor(_, start, end, body) => {
            expr_uses_quantum(start)
                || expr_uses_quantum(end)
                || body.iter().any(stmt_uses_quantum)
        }
        AstStmt::While(cond, body) | AstStmt::If(cond, body) | AstStmt::Meta(cond, body) => {
            expr_uses_quantum(cond) || body.iter().any(stmt_uses_quantum)
        }
        AstStmt::Function(_, _, _, body) | AstStmt::Spawn(body) => {
            body.iter().any(stmt_uses_quantum)
        }
        AstStmt::TryCatch(try_expr, catch_expr, finally_body) => {
            expr_uses_quantum(try_expr)
                || expr_uses_quantum(catch_expr)
                || finally_body.iter().any(stmt_uses_quantum)
        }
        AstStmt::GpuKernel(_, args) => args.iter().any(expr_uses_quantum),
        _ => false,
    }
}

fn collect_doctor_warnings(strata: &[Stratum]) -> Vec<String> {
    let mut warnings = Vec::new();
    // A "keep globals minimal" warning used to fire on ANY global item at
    // all — but `globals` can only ever contain `Stmt::Function`/`Stmt::Struct`
    // (see compiler.rs::compile(): the grammar has no top-level `let`, no
    // global mutable state whatsoever), so this fired as a systematic false
    // positive on any program using a helper function or a struct type,
    // reproduced on two bundled examples. There was never a real risk here to
    // warn about — removed rather than reworded, since a warning that always
    // fires on idiomatic code isn't salvageable by rephrasing.
    if strata.is_empty() {
        warnings.push("No strata found; runtime has nothing to schedule.".to_string());
    }
    let graph = build_channel_graph(strata);
    // Matches RuntimeConfig::default_period_ms — the period a stratum actually gets
    // at runtime when it declares no `with period` of its own.
    const DEFAULT_PERIOD_MS: u64 = 1000;
    let stratum_periods: BTreeMap<&str, u64> = strata
        .iter()
        .map(|s| (s.name.as_str(), s.period_ms.unwrap_or(DEFAULT_PERIOD_MS)))
        .collect();

    for (channel, summary) in &graph {
        // "No producer"/"no consumer" is exempt specifically for tcp://
        // channels: a listener conventionally binds
        // `tcp://0.0.0.0:PORT/path` (all interfaces) while a sender connects
        // to a specific reachable address on that same port
        // (`tcp://127.0.0.1:PORT/path`, or a real hostname) — producer and
        // consumer are *supposed* to use different address strings, the
        // same reason type_checker.rs's check_channel_consistency already
        // skips tcp:// channels for its own cross-stratum check. This graph
        // is keyed by the literal name, so it can't see that two differently
        // spelled addresses share a port; flagging every correctly-wired
        // tcp:// pair as "no consumer"/"no producer" was a false positive on
        // every bundled example using one (found while adding job_pipeline.ax).
        // Other checks below (multiple producers on the same literal
        // address, self-feedback, period mismatch) still apply — those
        // aren't false positives for tcp:// the same way.
        let is_tcp = channel.starts_with("tcp://");
        if !is_tcp && !summary.producers.is_empty() && summary.consumers.is_empty() {
            warnings.push(format!(
                "Channel '{}' has producer(s) {:?} but no consumers.",
                channel, summary.producers
            ));
        }
        if !is_tcp && summary.producers.is_empty() && !summary.consumers.is_empty() {
            warnings.push(format!(
                "Channel '{}' has consumer(s) {:?} but no producers.",
                channel, summary.consumers
            ));
        }
        if summary.producers.len() > 1 {
            warnings.push(format!(
                "Channel '{}' has {} producers ({}) — arrival order between them is not deterministic.",
                channel,
                summary.producers.len(),
                summary.producers.join(", ")
            ));
        }
        let self_feeding: Vec<&String> = summary
            .producers
            .iter()
            .filter(|p| summary.consumers.contains(p))
            .collect();
        if !self_feeding.is_empty() {
            warnings.push(format!(
                "Channel '{}' is both sent to and received from by the same stratum ({}) — confirm this self-feedback loop is intentional.",
                channel,
                self_feeding.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
            ));
        }
        for producer in &summary.producers {
            for consumer in &summary.consumers {
                if producer == consumer {
                    continue; // already flagged above as a self-feedback loop
                }
                let (Some(&producer_period), Some(&consumer_period)) =
                    (stratum_periods.get(producer.as_str()), stratum_periods.get(consumer.as_str()))
                else {
                    continue;
                };
                if producer_period < consumer_period {
                    // `keep_latest` is the purpose-built answer to exactly this
                    // shape (slow consumer, only the latest value matters) — flagging
                    // it as a problem after the user explicitly opted in would just
                    // be crying wolf.
                    let declared_keep_latest = strata.iter().any(|s| {
                        matches!(
                            s.channel_policies.get(channel.as_str()),
                            Some(axiom::ast::MailboxPolicy::KeepLatest)
                        )
                    });
                    if !declared_keep_latest {
                        warnings.push(format!(
                            "Channel '{}': producer '{}' runs every {} ms but consumer '{}' only every {} ms — under the effective mailbox policy, messages will be dropped once the queue fills (declare `keep_latest` on this channel if that is intentional).",
                            channel, producer, producer_period, consumer, consumer_period
                        ));
                    }
                }
            }
        }
    }

    for stratum in strata {
        if stratum.inputs.is_empty() && stratum.outputs.is_empty() {
            warnings.push(format!(
                "Stratum '{}' is isolated (no inputs, no outputs).",
                stratum.name
            ));
        }
        if stratum.body.is_empty() {
            warnings.push(format!("Stratum '{}' has an empty body.", stratum.name));
        }
        // A top-level `let` is persistent state: evaluated once at startup and never
        // re-run (SPEC.md, "State model"). That is exactly what `let count = 0` wants,
        // but it silently freezes anything derived from live data — which is why
        // several bundled examples used to print nothing but zeros forever.
        let mut varying = BTreeSet::new();
        collect_received_vars(&stratum.body, &mut varying);
        collect_reassigned_vars(&stratum.body, &mut varying);
        for stmt in &stratum.body {
            if let AstStmt::Let(name, expr) = stmt {
                if depends_on_cycle_state(expr, &varying) {
                    warnings.push(format!(
                        "Stratum '{}': top-level `let {}` is persistent state, evaluated once at startup, but its value depends on data that changes every cycle — it will stay frozen at the first cycle's value. Initialize it with a constant and re-assign it in the body instead.",
                        stratum.name, name
                    ));
                    // Anything derived from it is frozen for the same reason.
                    varying.insert(name.clone());
                }
            }
        }
    }

    let periods: BTreeSet<u64> = strata
        .iter()
        .map(|s| s.period_ms.unwrap_or(DEFAULT_PERIOD_MS))
        .collect();
    if periods.len() > 3 {
        warnings.push(format!(
            "Program uses {} distinct periods; scheduling may be harder to reason about.",
            periods.len()
        ));
    }

    warnings
}

fn print_graph(path: &str, strata: &[Stratum], globals: &[AstStmt]) {
    let graph = build_channel_graph(strata);
    println!("Axiom {} graph for {}", AXIOM_VERSION, path);
    println!("  strata : {}", strata.len());
    println!("  globals: {}", globals.len());
    if graph.is_empty() {
        println!("  channels: none");
        return;
    }
    println!("  channels:");
    for (name, summary) in graph {
        let ty = summary
            .channel_type
            .map(|ty| format!("{:?}", ty))
            .unwrap_or_else(|| "Unknown".to_string());
        println!("\n  - {}: {}", name, ty);
        println!("      producers: {}", join_or_dash(&summary.producers));
        println!("      consumers: {}", join_or_dash(&summary.consumers));
    }
}

// Kept in sync with every introspection-reading entry in
// `type_checker.rs::builtin_signature` (excluding the pure math helpers
// `min`/`max`/`clamp`/`abs` and the quantum builtins, which
// `program_uses_quantum` tracks separately). This list previously omitted
// `now_ms`, `period_ms`, `stratum_name`, `is_supervised`, `timeout_enabled`,
// and `timeout_ms` — the same "doctor's detection set drifted from the real
// builtin list" gap already fixed once for `active_spawns`/`last_error` in
// an earlier round, just for a different subset of builtins this time.
// Confirmed by execution: `axiom doctor` on a program whose only statement
// is `let t = now_ms()` (or any of the other five) reported
// "observability use: no" despite the program plainly reading runtime
// introspection state.
const OBSERVABILITY_BUILTINS: &[&str] = &[
    "cycle_count",
    "failure_count",
    "restart_count",
    "timeout_count",
    "last_cycle_ms",
    "active_spawns",
    "last_error",
    "has_error",
    "channel_depth",
    "channel_dropped",
    "channel_has_data",
    "restart_policy_name",
    "mailbox_policy_name",
    "observability_enabled",
    "now_ms",
    "period_ms",
    "stratum_name",
    "is_supervised",
    "timeout_enabled",
    "timeout_ms",
];

// Extracted so tests exercise the exact same logic `print_doctor` runs,
// rather than an inline reimplementation that can silently drift from it —
// which is exactly what happened here: `uses_observability`'s own tests used
// to inline this check *without* `.chain(globals.iter())`, so they kept
// passing even after that omission made `print_doctor` itself report "no"
// for a global helper function that plainly calls an observability builtin.
// Found by a fresh, complete re-read of this file.
fn program_uses_quantum(strata: &[Stratum], globals: &[AstStmt]) -> bool {
    let quantum_builtins = ["bell_pair", "qubit_probabilities", "qubit_register_size"];
    strata
        .iter()
        .flat_map(|s| s.body.iter())
        .chain(globals.iter())
        .any(|stmt| stmt_uses_quantum(stmt) || stmt_contains_calls(stmt, &quantum_builtins))
}

fn program_uses_observability(strata: &[Stratum], globals: &[AstStmt]) -> bool {
    strata
        .iter()
        .flat_map(|s| s.body.iter())
        .chain(globals.iter())
        .any(|stmt| stmt_contains_calls(stmt, OBSERVABILITY_BUILTINS))
}

fn print_doctor(path: &str, strata: &[Stratum], globals: &[AstStmt]) {
    let graph = build_channel_graph(strata);
    let warnings = collect_doctor_warnings(strata);
    let uses_quantum = program_uses_quantum(strata, globals);
    let uses_observability = program_uses_observability(strata, globals);

    println!("Axiom {} doctor report for {}", AXIOM_VERSION, path);
    println!("  strata            : {}", strata.len());
    println!("  globals           : {}", globals.len());
    println!("  channels          : {}", graph.len());
    println!("  observability use : {}", yes_no(uses_observability));
    println!("  quantum use       : {}", yes_no(uses_quantum));
    println!("  targets           : {}", join_or_dash(&strata.iter().map(|s| format!("{:?}", s.target)).collect::<Vec<_>>()));

    if warnings.is_empty() {
        println!("\nNo structural warnings detected.");
    } else {
        println!("\nWarnings:");
        for warning in warnings {
            println!("  - {}", warning);
        }
    }

    println!("\nSuggested next commands:");
    println!("  axiom inspect {}", path);
    println!("  axiom graph {}", path);
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

fn join_or_dash(items: &[String]) -> String {
    if items.is_empty() {
        "-".to_string()
    } else {
        items.join(", ")
    }
}

fn print_usage() {
    println!("Axiom {}", AXIOM_VERSION);
    println!("Usage:");
    println!("  axiom <file.ax>            Run a program (backward compatible)");
    println!("  axiom run <file.ax>        Compile, type-check and run");
    println!("  axiom run <file.ax> --trace <path>   Run and record a deterministic replay trace");
    println!("  axiom replay <trace> <file.ax>        Deterministically replay a recorded trace");
    println!("  axiom check <file.ax>      Compile and type-check only");
    println!("  axiom inspect <file.ax>    Print a structural summary");
    println!("  axiom graph <file.ax>      Print channel topology and ownership");
    println!("  axiom doctor <file.ax>     Print structural warnings and product hints");
    println!("  axiom bench [file.ax]      Run performance-oriented capability checks");
    println!("  axiom examples             List bundled demo programs");
    println!("  axiom version              Print version");
    println!("  axiom help                 Show this help");
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom::compiler::Compiler;
    use axiom::type_checker::TypeChecker;

    fn compile(src: &str) -> (Vec<Stratum>, Vec<AstStmt>) {
        let mut compiler = Compiler::new(src);
        let (strata, globals) = compiler.compile().unwrap();
        let mut checker = TypeChecker::new();
        checker.check_program(&strata, &globals).unwrap();
        (strata, globals)
    }

    // Round 21 finding: a leading UTF-8 BOM (`EF BB BF`) — routinely produced by
    // Windows tooling a user never explicitly asked for BOM from, e.g. Notepad's
    // "UTF-8" save option or PowerShell's `Out-File`/`>` redirection — made
    // `compile_and_check` fail an otherwise entirely valid program with
    // `Unrecognized top-level declaration: <BOM>fn ...`, a message that looks, to
    // the eye, like ordinary valid syntax. Exercises the real file-reading path
    // (`compile_and_check`), not just `Compiler::new` on an in-memory string, since
    // the BOM is a property of the bytes on disk `fs::read_to_string` hands back
    // verbatim.
    #[test]
    fn compile_and_check_strips_a_leading_utf8_bom() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("axiom_bom_test_{}.ax", std::process::id()));
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(
            b"fn add(a: number, b: number) -> number {\n    a + b\n}\n\nstratum Main {\n    with period 1000 ms\n    {\n        let r = add(2, 3)\n        print r\n    }\n}\n",
        );
        std::fs::write(&path, &bytes).unwrap();

        let path_str = path.to_str().unwrap();
        let result = compile_and_check(path_str);
        std::fs::remove_file(&path).ok();

        let (strata, globals) = result.unwrap_or_else(|e| panic!("BOM-prefixed source should compile cleanly, got: {}", e));
        assert_eq!(strata.len(), 1);
        assert_eq!(globals.len(), 1);
    }

    #[test]
    fn channel_graph_links_producers_and_consumers() {
        let (strata, globals) = compile(r#"
            stratum A
            output tick: number
            {
                let x = 1
                send x to tick
            }

            stratum B
            input tick: number
            {
                let y = 0
                receive y from tick
                print y
            }
        "#);
        let graph = build_channel_graph(&strata);
        assert_eq!(globals.len(), 0);
        let tick = graph.get("tick").unwrap();
        assert_eq!(tick.producers, vec!["A".to_string()]);
        assert_eq!(tick.consumers, vec!["B".to_string()]);
    }

    #[test]
    fn doctor_warns_about_unconsumed_outputs() {
        let (strata, _globals) = compile(r#"
            stratum Lonely
            output tick: number
            {
                let x = 1
                send x to tick
            }
        "#);
        let warnings = collect_doctor_warnings(&strata);
        assert!(warnings.iter().any(|w| w.contains("no consumers")));
    }

    #[test]
    fn doctor_does_not_warn_about_tcp_channel_address_mismatch() {
        // A tcp:// listener conventionally binds 0.0.0.0 (all interfaces)
        // while the sender connects to a specific reachable address on the
        // same port — different literal strings for a correctly-wired pair,
        // not a real "no producer"/"no consumer" topology mistake. Found
        // (as a real false positive on every bundled tcp:// example) while
        // adding examples/job_pipeline.ax.
        let (strata, _globals) = compile(r#"
            stratum Sender
            with target distributed
            output tcp://127.0.0.1:9100/jobs: number
            {
                let x = 1
                send x to tcp://127.0.0.1:9100/jobs
            }

            stratum Receiver
            with target distributed
            input tcp://0.0.0.0:9100/jobs: number
            {
                let y = 0
                receive y from tcp://0.0.0.0:9100/jobs
                print y
            }
        "#);
        let warnings = collect_doctor_warnings(&strata);
        assert!(
            !warnings.iter().any(|w| w.contains("no consumers") || w.contains("no producers")),
            "{:?}",
            warnings
        );
    }

    #[test]
    fn doctor_warns_about_producer_faster_than_consumer() {
        let (strata, _globals) = compile(r#"
            stratum Fast
            with period 100 ms
            output tick: number
            {
                let x = 1
                send x to tick
            }

            stratum Slow
            with period 500 ms
            input tick: number
            {
                let y = 0
                receive y from tick
                print y
            }
        "#);
        let warnings = collect_doctor_warnings(&strata);
        assert!(
            warnings.iter().any(|w| w.contains("messages will be dropped")),
            "expected a period-mismatch warning, got: {:?}",
            warnings
        );
    }

    #[test]
    fn doctor_does_not_warn_when_channel_declares_keep_latest() {
        let (strata, _globals) = compile(r#"
            stratum Fast
            with period 100 ms
            output tick: number keep_latest
            {
                let x = 1
                send x to tick
            }

            stratum Slow
            with period 500 ms
            input tick: number
            {
                let y = 0
                receive y from tick
                print y
            }
        "#);
        let warnings = collect_doctor_warnings(&strata);
        assert!(
            !warnings.iter().any(|w| w.contains("messages will be dropped")),
            "keep_latest is the intentional answer to this exact shape, must not warn: {:?}",
            warnings
        );
    }

    #[test]
    fn doctor_does_not_warn_when_consumer_keeps_up() {
        let (strata, _globals) = compile(r#"
            stratum Fast
            with period 500 ms
            output tick: number
            {
                let x = 1
                send x to tick
            }

            stratum Slow
            with period 100 ms
            input tick: number
            {
                let y = 0
                receive y from tick
                print y
            }
        "#);
        let warnings = collect_doctor_warnings(&strata);
        assert!(
            !warnings.iter().any(|w| w.contains("messages will be dropped")),
            "unexpected period-mismatch warning: {:?}",
            warnings
        );
    }

    #[test]
    fn doctor_warns_about_multiple_producers() {
        let (strata, _globals) = compile(r#"
            stratum A
            output tick: number
            {
                let x = 1
                send x to tick
            }

            stratum B
            output tick: number
            {
                let x = 2
                send x to tick
            }

            stratum C
            input tick: number
            {
                let y = 0
                receive y from tick
                print y
            }
        "#);
        let warnings = collect_doctor_warnings(&strata);
        assert!(warnings.iter().any(|w| w.contains("not deterministic")));
    }

    #[test]
    fn doctor_warns_about_self_feedback_loop() {
        let (strata, _globals) = compile(r#"
            stratum Loopy
            input tick: number
            output tick: number
            {
                let y = 0
                receive y from tick
                send y to tick
            }
        "#);
        let warnings = collect_doctor_warnings(&strata);
        assert!(warnings.iter().any(|w| w.contains("self-feedback loop")));
    }

    #[test]
    fn doctor_warns_about_top_level_let_frozen_on_cycle_one() {
        let (strata, _globals) = compile(r#"
            stratum Bad
            input t: number
            {
                let seen = 0
                receive seen from t
                let derived = seen + 1
                let deeper = derived * 2
                let metric = cycle_count()
                print derived
                print deeper
                print metric
            }
        "#);
        let warnings = collect_doctor_warnings(&strata);
        let frozen: Vec<&String> = warnings.iter().filter(|w| w.contains("stay frozen")).collect();
        // `derived` reads a received variable, `deeper` is derived from `derived`
        // (transitively frozen), `metric` calls a cycle-varying builtin.
        assert_eq!(frozen.len(), 3, "expected 3 frozen-state warnings, got: {:?}", warnings);
        assert!(frozen.iter().any(|w| w.contains("`let deeper`")), "{:?}", frozen);
    }

    #[test]
    fn doctor_warns_about_top_level_let_frozen_on_an_assignment_based_counter() {
        // `tick` is never `receive`d — it's the exact accumulator idiom
        // SPEC.md itself teaches (`let tick = 0; tick = tick + 1`) — but it
        // still changes every cycle, so `let latency = 15 + tick` freezes at
        // cycle 1 for the same reason `let derived = seen + 1` does above
        // when `seen` comes from `receive`. Before this fix, `varying` was
        // seeded only from `collect_received_vars`, so this exact shape (a
        // real pipeline's `ServiceB` stratum) produced zero warnings from
        // `axiom doctor` while printing a frozen value forever.
        let (strata, _globals) = compile(r#"
            stratum ServiceB
            output service_b_latency: number
            {
                let tick = 0
                tick = tick + 1
                let latency = 15 + tick
                send latency to service_b_latency
            }
        "#);
        let warnings = collect_doctor_warnings(&strata);
        let frozen: Vec<&String> = warnings.iter().filter(|w| w.contains("stay frozen")).collect();
        assert_eq!(frozen.len(), 1, "expected 1 frozen-state warning, got: {:?}", warnings);
        assert!(frozen.iter().any(|w| w.contains("`let latency`")), "{:?}", frozen);
    }

    #[test]
    fn doctor_does_not_warn_about_deterministic_top_level_let() {
        let (strata, _globals) = compile(r#"
            stratum Fine
            input t: number
            {
                let seen = 0
                let pure = max(3, 4)
                let policy = restart_policy_name()
                let literal = [1, 2, 3]
                receive seen from t
                print pure
                print policy
                print literal
            }
        "#);
        let warnings = collect_doctor_warnings(&strata);
        assert!(
            !warnings.iter().any(|w| w.contains("stay frozen")),
            "pure helpers and fixed config must not be flagged: {:?}",
            warnings
        );
    }

    #[test]
    fn doctor_detects_observability_usage() {
        let (strata, globals) = compile(r#"
            stratum Control {
                {
                    let c = cycle_count()
                    print c
                }
            }
        "#);
        assert!(program_uses_observability(&strata, &globals));
    }

    #[test]
    fn doctor_detects_observability_usage_wrapped_in_unary_not() {
        // contains_call used to fall through Expr::Neg/Expr::Not into its
        // wildcard `_ => false` arm — an entirely natural idiom like
        // `if !has_error() { ... }` was invisible to this detection, giving
        // a false "observability use: no" on a program that plainly checks
        // has_error(). Same structural gap existed in expr_uses_quantum.
        let (strata, globals) = compile(r#"
            stratum Control {
                {
                    let ok = !has_error()
                    print ok
                }
            }
        "#);
        assert!(program_uses_observability(&strata, &globals));
    }

    #[test]
    fn doctor_detects_observability_usage_inside_a_global_function() {
        // `program_uses_observability` used to omit `.chain(globals.iter())`
        // that `program_uses_quantum` right next to it already had — so a
        // perfectly natural refactor (factoring an observability read into a
        // helper function) made `axiom doctor` silently report
        // "observability use: no". These tests used to inline the buggy
        // expression directly (without the `globals` chain) instead of
        // calling the real function, so they kept passing straight through
        // this bug's entire lifetime — found by a fresh, complete re-read of
        // this file. Now calls the actual function `print_doctor` uses.
        let (strata, globals) = compile(r#"
            fn report() -> number {
                return cycle_count()
            }

            stratum Control {
                {
                    let c = report()
                    print c
                }
            }
        "#);
        assert!(program_uses_observability(&strata, &globals));
    }

    #[test]
    fn doctor_detects_observability_usage_via_builtins_missing_before_this_fix() {
        // OBSERVABILITY_BUILTINS drifted from type_checker.rs's full
        // `builtin_signature` list: `now_ms`, `period_ms`, `stratum_name`,
        // `is_supervised`, `timeout_enabled`, and `timeout_ms` all
        // type-check, compile, and read real runtime introspection state
        // (confirmed against `runtime.rs`'s `call_function` dispatch) but
        // were absent from this detection set, giving a false
        // "observability use: no" on any program using only one of them.
        // Same bug shape as `active_spawns`/`last_error` fixed earlier this
        // project; a different subset of the same builtin list drifted out
        // of sync this time.
        for builtin in [
            "now_ms",
            "period_ms",
            "stratum_name",
            "is_supervised",
            "timeout_enabled",
            "timeout_ms",
        ] {
            let source = format!(
                r#"
                stratum Control {{
                    {{
                        let v = {builtin}()
                        print v
                    }}
                }}
            "#
            );
            let (strata, globals) = compile(&source);
            assert!(
                program_uses_observability(&strata, &globals),
                "{builtin} not detected as observability usage"
            );
        }
    }

    #[test]
    fn doctor_does_not_warn_about_global_functions_or_structs() {
        // `globals` can only ever contain Stmt::Function/Stmt::Struct (the
        // grammar has no top-level `let`, no global mutable state at all —
        // see compiler.rs::compile()), so a warning that fired on ANY global
        // item was a systematic false positive on any program using a helper
        // function or a struct type, reproduced on two bundled examples.
        let (strata, globals) = compile(r#"
            struct Point {
                x: number,
                y: number
            }

            fn add(a: number, b: number) -> number {
                return a + b
            }

            stratum S {
                with period 1000 ms
                {
                    let p = Point { x: 1, y: 2 }
                    let sum = add(p.x, p.y)
                    print sum
                }
            }
        "#);
        assert!(!globals.is_empty());
        let warnings = collect_doctor_warnings(&strata);
        assert!(
            !warnings.iter().any(|w| w.contains("global statement")),
            "{:?}",
            warnings
        );
    }

    #[test]
    fn gpu_kernel_counter_finds_nested_kernels() {
        let (strata, globals) = compile(r#"
            stratum Perf
            with target gpu
            {
                let left = [1, 2]
                let right = [3, 4]
                let out = []
                if true {
                    gpu_kernel "add_vectors"(left, right, out)
                }
            }
        "#);
        assert_eq!(count_gpu_kernels(&strata, &globals), 1);
    }
}
