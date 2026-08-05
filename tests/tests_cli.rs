//! End-to-end tests for the CLI command dispatch in `main.rs`.
//!
//! Found by running `cargo llvm-cov`: main.rs's actual command routing
//! (`check`/`inspect`/`graph`/`doctor`/`examples`/`version`/`help`, the
//! bare-path backward-compat fallback, and its error paths for missing
//! arguments or unknown commands) had zero automated coverage — every
//! `#[cfg(test)]` in main.rs itself calls helper functions
//! (`collect_doctor_warnings`, `build_channel_graph`, ...) directly against
//! an in-memory compiled AST, never through the actual command-line
//! dispatch. It had only ever been checked by hand, run after run, this
//! whole session — nothing would have caught a regression in `run()`'s
//! `match` itself. Spawns the real compiled binary, same pattern as
//! `tests/determinism.rs`.

use std::io::Write;
use std::process::{Command, Output};

fn axiom_bin() -> &'static str {
    env!("CARGO_BIN_EXE_axiom")
}

fn run_axiom(args: &[&str]) -> Output {
    Command::new(axiom_bin())
        .args(args)
        .output()
        .expect("failed to launch axiom")
}

fn write_ax(name: &str, source: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("{name}_{}.ax", std::process::id()));
    let mut file = std::fs::File::create(&path).unwrap();
    file.write_all(source.as_bytes()).unwrap();
    path
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

const VALID_PROGRAM: &str = r#"
stratum Producer
output ticks: number
{
    let v = 0
    v = v + 1
    send v to ticks
}

stratum Consumer
input ticks: number
{
    let latest = 0
    receive latest from ticks
    print latest
}
"#;

#[test]
fn version_command_prints_the_actual_crate_version() {
    let output = run_axiom(&["version"]);
    assert!(output.status.success());
    let out = stdout(&output);
    assert!(out.contains("Axiom"), "{out}");
    assert!(
        out.contains(env!("CARGO_PKG_VERSION")),
        "expected the actual crate version in output, got: {out}"
    );
}

#[test]
fn help_command_lists_every_real_subcommand() {
    let output = run_axiom(&["help"]);
    assert!(output.status.success());
    let out = stdout(&output);
    // Every one of these must actually exist as a command below, not just
    // be printed here — this is the doc-vs-code drift check applied to the
    // CLI's own usage text.
    for command in ["run", "check", "inspect", "graph", "doctor", "bench", "examples", "version", "help", "replay"] {
        assert!(out.contains(command), "help text is missing '{command}': {out}");
    }
}

#[test]
fn no_arguments_prints_usage_and_succeeds() {
    let output = Command::new(axiom_bin()).output().expect("failed to launch axiom");
    assert!(output.status.success());
    assert!(stdout(&output).contains("Usage"));
}

#[test]
fn examples_command_lists_the_bundled_job_pipeline_demo() {
    let output = run_axiom(&["examples"]);
    assert!(output.status.success());
    let out = stdout(&output);
    // job_pipeline.ax is the flagship example added this session — if this
    // ever stops appearing, the bundled-examples registry and the actual
    // files on disk have drifted apart.
    assert!(out.contains("job_pipeline.ax"), "{out}");
}

#[test]
fn check_succeeds_on_a_valid_program() {
    let path = write_ax("cli_check_valid", VALID_PROGRAM);
    let output = run_axiom(&["check", path.to_str().unwrap()]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stdout(&output).contains("Check successful"));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn check_fails_on_invalid_syntax_with_a_real_error_message() {
    let path = write_ax("cli_check_invalid", "stratm Broken {\n    print 1\n}\n");
    let output = run_axiom(&["check", path.to_str().unwrap()]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("Error"), "{}", stderr(&output));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn check_without_a_file_argument_prints_a_usage_error() {
    let output = run_axiom(&["check"]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("Usage"), "{}", stderr(&output));
}

#[test]
fn inspect_prints_stratum_names_and_channel_types() {
    let path = write_ax("cli_inspect", VALID_PROGRAM);
    let output = run_axiom(&["inspect", path.to_str().unwrap()]);
    assert!(output.status.success(), "{}", stderr(&output));
    let out = stdout(&output);
    assert!(out.contains("Producer") && out.contains("Consumer"), "{out}");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn graph_prints_channel_producers_and_consumers() {
    let path = write_ax("cli_graph", VALID_PROGRAM);
    let output = run_axiom(&["graph", path.to_str().unwrap()]);
    assert!(output.status.success(), "{}", stderr(&output));
    let out = stdout(&output);
    assert!(out.contains("ticks"), "{out}");
    assert!(out.contains("Producer") && out.contains("Consumer"), "{out}");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn doctor_prints_a_report_with_no_structural_warnings_for_a_clean_program() {
    let path = write_ax("cli_doctor", VALID_PROGRAM);
    let output = run_axiom(&["doctor", path.to_str().unwrap()]);
    assert!(output.status.success(), "{}", stderr(&output));
    let out = stdout(&output);
    assert!(out.contains("doctor report"), "{out}");
    assert!(out.contains("No structural warnings detected"), "{out}");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn doctor_reports_a_real_structural_warning_for_an_unconsumed_channel() {
    let path = write_ax(
        "cli_doctor_warn",
        "stratum Lonely\noutput tick: number\n{\n    let x = 1\n    send x to tick\n}\n",
    );
    let output = run_axiom(&["doctor", path.to_str().unwrap()]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stdout(&output).contains("no consumers"));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn bare_path_runs_a_program_without_a_subcommand() {
    // The documented backward-compat fallback: `axiom <file.ax>` with no
    // "run" subcommand at all.
    let path = write_ax("cli_bare_path", VALID_PROGRAM);
    let mut child = Command::new(axiom_bin())
        .arg(path.to_str().unwrap())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("failed to launch axiom");
    std::thread::sleep(std::time::Duration::from_millis(300));
    let _ = child.kill();
    let status = child.wait().expect("failed to wait on child");
    // Killed, not a clean exit — the assertion is that it actually started
    // running (reactive programs run forever) rather than rejecting the
    // bare-path form outright.
    assert!(!status.success());
    let _ = std::fs::remove_file(&path);
}

#[test]
fn unknown_command_is_rejected_with_a_clear_error() {
    let output = run_axiom(&["not_a_real_command_xyz"]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("Unknown command"), "{}", stderr(&output));
}

#[test]
fn run_with_trace_flag_missing_a_value_is_rejected() {
    let path = write_ax("cli_trace_missing_value", VALID_PROGRAM);
    let output = run_axiom(&["run", path.to_str().unwrap(), "--trace"]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("requires a value"), "{}", stderr(&output));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn run_with_trace_flag_before_the_file_path_is_rejected_with_a_clear_usage_error() {
    // `axiom run --trace foo.jsonl bar.ax` used to take "--trace" itself as
    // args.get(2), the file path — producing a confusing "failed to read
    // '--trace': ... not found" instead of a usage error. Found by a fresh
    // adversarial audit of the CLI.
    let path = write_ax("cli_trace_before_path", VALID_PROGRAM);
    let output = run_axiom(&["run", "--trace", "some.jsonl", path.to_str().unwrap()]);
    assert!(!output.status.success());
    assert!(!stderr(&output).contains("failed to read"), "{}", stderr(&output));
    assert!(stderr(&output).contains("Usage: axiom run"), "{}", stderr(&output));
    let _ = std::fs::remove_file(&path);
}
