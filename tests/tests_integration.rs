use std::fs;

use axiom::compiler::Compiler;

#[test]
fn compile_simple_program() {
    let src = r#"
        stratum Test {
            with period 100 ms
            {
                let x = 42
                print x
            }
        }
    "#;
    let mut compiler = Compiler::new(src);
    let (strata, _) = compiler.compile().unwrap();
    assert_eq!(strata.len(), 1);
    assert_eq!(strata[0].name, "Test");
}

#[test]
fn compile_function_with_implicit_return_expression() {
    let src = r#"
        fn add(a: number, b: number) -> number {
            let c = a + b
            c
        }

        stratum Test {
            {
                let result = add(2, 3)
                print result
            }
        }
    "#;
    let mut compiler = Compiler::new(src);
    let (strata, globals) = compiler.compile().unwrap();
    assert_eq!(strata.len(), 1);
    assert_eq!(globals.len(), 1);
}

#[test]
fn compile_channel_pipeline_with_bool_condition() {
    let src = r#"
        stratum Producer
        output tick: number
        {
            let count = 0
            send count to tick
        }

        stratum Consumer
        input tick: number
        {
            let seen = 0
            receive seen from tick
            if seen == 0 {
                print true
            }
        }
    "#;
    let mut compiler = Compiler::new(src);
    let (strata, _) = compiler.compile().unwrap();
    assert_eq!(strata.len(), 2);
}

#[test]
fn compile_quantum_pipeline_with_bell_pair() {
    let src = r#"
        stratum QuantumCheck {
            {
                let pair = bell_pair()
                let left = pair[0]
                let size = qubit_register_size(left)
                let probs = qubit_probabilities(left)
                print size
                print probs
            }
        }
    "#;
    let mut compiler = Compiler::new(src);
    let (strata, _) = compiler.compile().unwrap();
    assert_eq!(strata.len(), 1);
    assert_eq!(strata[0].name, "QuantumCheck");
}

#[test]
fn compile_control_plane_stdlib_program() {
    let src = r#"
        stratum Control {
            input events: bool
            {
                let depth = channel_depth("events")
                let hot = channel_has_data("events")
                let policy = restart_policy_name()
                let limited = clamp(depth, 0, 10)
                print hot
                print policy
                print limited
            }
        }
    "#;
    let mut compiler = Compiler::new(src);
    let (strata, _) = compiler.compile().unwrap();
    assert_eq!(strata.len(), 1);
    assert_eq!(strata[0].name, "Control");
}

fn compile_example(path: &str) {
    let src = fs::read_to_string(path).unwrap();
    let mut compiler = Compiler::new(&src);
    // compile() runs the type checker internally and propagates its errors.
    let (strata, _) = compiler.compile().unwrap();
    assert!(!strata.is_empty(), "example {} should define at least one stratum", path);
}

fn collect_ax_files(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
    for entry in fs::read_dir(dir).expect("examples directory should be readable") {
        let path = entry.expect("readable dir entry").path();
        if path.is_dir() {
            collect_ax_files(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "ax") {
            found.push(path);
        }
    }
}

/// Every shipped example must compile and type-check.
///
/// The named tests below only cover a hand-picked handful, which is how four
/// examples in the beginner track — including ones the README points newcomers at —
/// stayed broken without anything failing. This walks the whole directory instead,
/// so a new or regressed example cannot pass unnoticed.
#[test]
fn every_bundled_example_compiles_and_type_checks() {
    let mut examples = Vec::new();
    collect_ax_files(std::path::Path::new("examples"), &mut examples);
    examples.sort();
    assert!(
        examples.len() >= 20,
        "expected the bundled example set, found only {} files",
        examples.len()
    );

    let mut failures = Vec::new();
    for path in &examples {
        let src = match fs::read_to_string(path) {
            Ok(src) => src,
            Err(err) => {
                failures.push(format!("{}: unreadable ({})", path.display(), err));
                continue;
            }
        };
        let mut compiler = Compiler::new(&src);
        match compiler.compile() {
            Ok((strata, _)) => {
                if strata.is_empty() {
                    failures.push(format!("{}: defines no stratum", path.display()));
                }
            }
            Err(err) => failures.push(format!("{}: {}", path.display(), err)),
        }
    }

    assert!(
        failures.is_empty(),
        "{} of {} bundled examples do not compile:\n  {}",
        failures.len(),
        examples.len(),
        failures.join("\n  ")
    );
}


#[test]
fn compile_function_with_return_after_while_block() {
    let src = r#"
        fn accumulate(limit: number, step: number) -> number {
            let i = 0
            let acc = 0
            while i < limit {
                acc = acc + step
                i = i + 1
            }
            return acc
        }

        stratum HotLoop {
            {
                let total = accumulate(5, 2)
                print total
            }
        }
    "#;
    let mut compiler = Compiler::new(src);
    let (strata, _) = compiler.compile().unwrap();
    assert_eq!(strata.len(), 1);
}

#[test]
fn compile_agent_mesh_example() {
    compile_example("examples/agent_mesh.ax");
}

#[test]
fn compile_flagship_showcase_example() {
    compile_example("examples/flagship_showcase.ax");
}

#[test]
fn compile_watchdog_recovery_example() {
    compile_example("examples/watchdog_recovery.ax");
}

#[test]
fn compile_perf_vector_pipeline_example() {
    compile_example("examples/perf_vector_pipeline.ax");
}

#[test]
fn compile_jit_hotloop_example() {
    compile_example("examples/jit_hotloop.ax");
}
