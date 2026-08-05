use axiom::ast::MailboxPolicy;
use axiom::compiler::Compiler;

#[test]
fn compile_rejects_unrecognized_top_level() {
    // Top-level `let` was never functional (only fn/struct/stratum are global items);
    // it used to be silently discarded. It must now be a parse error — still without
    // crashing, which is the guarantee the old test pinned.
    let mut compiler = Compiler::new("let x = 42");
    assert!(compiler.compile().is_err());
}

#[test]
fn compile_rejects_typoed_stratum_header() {
    let mut compiler = Compiler::new("stratm Main {\n    print \"hello\"\n}");
    let err = compiler.compile().unwrap_err();
    assert!(err.to_string().contains("Unrecognized top-level declaration"));
}

#[test]
fn stratum_header_rejects_a_gpu_target_naming_a_device_other_than_0() {
    // gpu.rs's own free functions (run_vector_add/run_saxpy/run_sum_reduce/...)
    // are hardcoded to `GpuBackend::detect(0)` regardless of what device a
    // stratum declares, and runtime.rs's execute_gpu_kernel never reads the
    // stratum's actual target when routing a gpu_kernel call. Before this
    // fix, `with target gpu 1` type-checked and ran a gpu_kernel statement to
    // completion with no error at all -- silently executing on device 0 the
    // entire time, confirmed by actually running it. `gpu::init_cuda` already
    // refuses any device other than 0 for the identical reason ("claiming
    // success for another id while silently running on 0 was a lie"), but
    // that check only ever ran from `axiom bench`'s own hardcoded
    // `init_cuda(0)` call, never from a stratum's declared target. Found by a
    // fresh adversarial audit of ast.rs's `Target::Gpu(u32)` field asking
    // "is this device number actually used anywhere" -- it wasn't.
    let mut compiler = Compiler::new("stratum Main\nwith target gpu 1\n{\n    print \"hello\"\n}");
    let err = compiler.compile().unwrap_err();
    assert!(err.to_string().contains("only device 0 is supported"), "{}", err);
}

#[test]
fn stratum_header_still_accepts_gpu_device_0_explicitly() {
    // Companion case: `gpu 0` (device 0 named explicitly, as
    // examples/basic/gpu_test.ax does) is the one device number gpu.rs
    // actually runs on, and must keep working exactly as before.
    let mut compiler = Compiler::new("stratum Main\nwith target gpu 0\n{\n    print \"hello\"\n}");
    assert!(compiler.compile().is_ok());
}

#[test]
fn channel_declares_keep_latest_mailbox_policy() {
    let source = r#"
        stratum Fast
        with period 50 ms
        output ticks: number keep_latest
        {
            let v = 1
            send v to ticks
        }

        stratum Slow
        with period 500 ms
        input ticks: number
        {
            let latest = 0
            receive latest from ticks
            print latest
        }
    "#;
    let mut compiler = Compiler::new(source);
    let (strata, _) = compiler.compile().unwrap();
    let fast = strata.iter().find(|s| s.name == "Fast").unwrap();
    assert_eq!(
        fast.channel_policies.get("ticks"),
        Some(&MailboxPolicy::KeepLatest)
    );
    // Slow's own declaration carries no override — the policy lives on whichever
    // stratum happened to write it, cross-checked for conflicts separately.
    let slow = strata.iter().find(|s| s.name == "Slow").unwrap();
    assert_eq!(slow.channel_policies.get("ticks"), None);
}

#[test]
fn plain_channel_declaration_has_no_policy_override() {
    let source = r#"
        stratum T
        with period 100 ms
        output c: number
        {
            let v = 1
            send v to c
        }
    "#;
    let mut compiler = Compiler::new(source);
    let (strata, _) = compiler.compile().unwrap();
    assert!(strata[0].channel_policies.is_empty());
}

#[test]
fn conflicting_channel_policies_across_strata_are_rejected() {
    let source = r#"
        stratum A
        with period 100 ms
        output c: number fifo
        {
            let v = 1
            send v to c
        }

        stratum B
        with period 100 ms
        input c: number keep_latest
        {
            let v = 0
            receive v from c
            print v
        }
    "#;
    let mut compiler = Compiler::new(source);
    let err = compiler.compile().unwrap_err();
    assert!(err.to_string().contains("mailbox policy"), "{}", err);
}

// The four regression tests below pin real crashes found by fuzzing (see
// FUZZING.md): recursive-descent parsing of nested parens, list literals,
// blocks, and list<> types had no depth limit, so deeply nested input
// stack-overflowed a release build. Each must now fail cleanly with a Result
// instead of crashing the process.

#[test]
fn deeply_nested_parentheses_are_rejected_not_stack_overflowed() {
    let body = format!("let x = {}1{}", "(".repeat(10_000), ")".repeat(10_000));
    let source = format!(
        "stratum s {{\n with period 1000 ms\n {{\n  {}\n  print x\n }}\n}}\n",
        body
    );
    let mut compiler = Compiler::new(&source);
    let err = compiler.compile().unwrap_err();
    assert!(err.to_string().contains("nested too deeply"), "{}", err);
}

#[test]
fn deeply_nested_list_literals_are_rejected_not_stack_overflowed() {
    let body = format!("let x = {}1{}", "[".repeat(10_000), "]".repeat(10_000));
    let source = format!(
        "stratum s {{\n with period 1000 ms\n {{\n  {}\n  print x\n }}\n}}\n",
        body
    );
    let mut compiler = Compiler::new(&source);
    let err = compiler.compile().unwrap_err();
    assert!(err.to_string().contains("nested too deeply"), "{}", err);
}

#[test]
fn deeply_nested_blocks_are_rejected_not_stack_overflowed() {
    let body = format!("{}print 1\n{}", "if true {\n".repeat(10_000), "}\n".repeat(10_000));
    let source = format!("stratum s {{\n with period 1000 ms\n {{\n{}\n }}\n}}\n", body);
    let mut compiler = Compiler::new(&source);
    let err = compiler.compile().unwrap_err();
    assert!(err.to_string().contains("nested too deeply"), "{}", err);
}

#[test]
fn deeply_chained_unary_operators_are_rejected_not_stack_overflowed() {
    // Found by a fresh adversarial audit the same day unary operators were
    // added: parse_unary_with_pos recursed directly into itself for each `-`
    // without ever consulting MAX_EXPR_DEPTH, unlike every other recursive
    // parse site above — ~1000 consecutive `-` crashed a release build with a
    // real stack overflow.
    let body = format!("let x = {}5", "-".repeat(10_000));
    let source = format!(
        "stratum s {{\n with period 1000 ms\n {{\n  {}\n  print x\n }}\n}}\n",
        body
    );
    let mut compiler = Compiler::new(&source);
    let err = compiler.compile().unwrap_err();
    assert!(err.to_string().contains("nested too deeply"), "{}", err);
}

#[test]
fn deeply_nested_list_types_are_rejected_not_stack_overflowed() {
    let ty = format!("{}number{}", "list<".repeat(10_000), ">".repeat(10_000));
    let source = format!(
        "stratum s {{\n output o: {}\n with period 1000 ms\n {{\n  print 1\n }}\n}}\n",
        ty
    );
    let mut compiler = Compiler::new(&source);
    let err = compiler.compile().unwrap_err();
    assert!(err.to_string().contains("nested too deeply"), "{}", err);
}

#[test]
fn compile_inline_stratum_header() {
    let source = r#"
        stratum Tick {
            with period 50 ms
            {
                let x = 1
                print x
            }
        }
    "#;
    let mut compiler = Compiler::new(source);
    let (strata, _) = compiler.compile().unwrap();
    assert_eq!(strata.len(), 1);
    assert_eq!(strata[0].name, "Tick");
}
