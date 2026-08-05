#![cfg(feature = "jit")]

use crate::ast::*;
use std::collections::HashMap;
use std::time::Instant;

#[derive(Debug, Clone)]
enum Instruction {
    PushConst(f64),
    LoadLocal(String),
    StoreLocal(String),
    // Distinct from StoreLocal: checks `locals` at *runtime* the same way
    // runtime.rs's Stmt::Assign checks `map.contains_key(name)` — the name
    // may have only been `let`-declared inside an `if`/`while` branch that
    // did not actually run, which compile-time tracking (`declared` below)
    // cannot know. Compiling Assign straight to StoreLocal made
    // `if flag { let x = 5 } x = 10` succeed under the JIT with `flag =
    // false` while the interpreter correctly rejects it as undeclared —
    // found by a fresh adversarial audit, confirmed by execution.
    AssignLocal(String),
    Add,
    Sub,
    Mul,
    Div,
    Gt,
    Lt,
    Ge,
    Le,
    Eq,
    Ne,
    JumpIfFalse(usize),
    Jump(usize),
    Return,
}

#[derive(Debug, Clone)]
pub struct CompiledFunction {
    pub name: String,
    pub params: Vec<String>,
    pub return_type: Type,
    code: Vec<Instruction>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct JitBenchmarkReport {
    pub function_name: String,
    pub iterations: usize,
    pub elapsed_ms: f64,
    pub result: f64,
    pub instruction_count: usize,
}

pub struct JitCompiler {
    compiled: HashMap<String, Box<CompiledFunction>>,
}

impl Default for JitCompiler {
    fn default() -> Self {
        Self::new()
    }
}

impl JitCompiler {
    pub fn new() -> Self {
        Self {
            compiled: HashMap::new(),
        }
    }

    // Returns `Result<(), String>`, not a pointer into the compiled function: an
    // earlier version returned `*const u8` pointing into the `Box<CompiledFunction>`
    // just inserted into `self.compiled` — but recompiling a function under the same
    // `name` (a real, reachable call pattern, not a hypothetical one: `axiom bench`
    // recompiles on every invocation) drops the old `Box` and its backing
    // allocation, silently invalidating any pointer returned by the earlier call.
    // Found by a fresh adversarial audit; every caller in this codebase, including
    // every test, only ever checked `.is_ok()`/called `.unwrap()` and discarded the
    // pointer value itself, so nothing anywhere actually depended on it — removing
    // it closes the hazard rather than just documenting it, with no loss of real
    // functionality. Execution always goes through `execute_compiled`'s bytecode
    // interpreter (looked up by name in `self.compiled`), never through this
    // pointer.
    pub fn compile_function(
        &mut self,
        name: &str,
        params: &[(String, Type)],
        ret_type: Type,
        body: &[Stmt],
    ) -> Result<(), String> {
        let compiled = compile_function_subset(name, params, ret_type, body)?;
        self.compiled.insert(name.to_string(), Box::new(compiled));
        Ok(())
    }

    pub fn compiled_names(&self) -> Vec<String> {
        let mut names = self.compiled.keys().cloned().collect::<Vec<_>>();
        names.sort();
        names
    }

    pub fn compiled_count(&self) -> usize {
        self.compiled.len()
    }

    pub fn execute_number(&self, name: &str, args: &[f64]) -> Result<f64, String> {
        let function = self
            .compiled
            .get(name)
            .ok_or_else(|| format!("Function '{}' is not JIT-compiled", name))?;
        execute_compiled(function, args)
    }

    pub fn benchmark_number(
        &self,
        name: &str,
        args: &[f64],
        iterations: usize,
    ) -> Result<JitBenchmarkReport, String> {
        let function = self
            .compiled
            .get(name)
            .ok_or_else(|| format!("Function '{}' is not JIT-compiled", name))?;
        let iterations = iterations.max(1);
        let start = Instant::now();
        let mut result = 0.0;
        for _ in 0..iterations {
            result = execute_compiled(function, args)?;
        }
        Ok(JitBenchmarkReport {
            function_name: name.to_string(),
            iterations,
            elapsed_ms: start.elapsed().as_secs_f64() * 1000.0,
            result,
            instruction_count: function.code.len(),
        })
    }

    pub fn benchmark_synthetic_hot_loop(&mut self, iterations: usize) -> Result<JitBenchmarkReport, String> {
        if !self.compiled.contains_key("__axiom_hot_loop") {
            let body = vec![
                Stmt::Let(
                    "mixed".to_string(),
                    Expr::BinaryOp(
                        Box::new(Expr::BinaryOp(
                            Box::new(Expr::Variable("a".to_string())),
                            BinOp::Mul,
                            Box::new(Expr::Variable("b".to_string())),
                        )),
                        BinOp::Add,
                        Box::new(Expr::Variable("c".to_string())),
                    ),
                ),
                Stmt::Return(Expr::BinaryOp(
                    Box::new(Expr::Variable("mixed".to_string())),
                    BinOp::Add,
                    Box::new(Expr::Variable("a".to_string())),
                )),
            ];
            self.compile_function(
                "__axiom_hot_loop",
                &[
                    ("a".to_string(), Type::Number),
                    ("b".to_string(), Type::Number),
                    ("c".to_string(), Type::Number),
                ],
                Type::Number,
                &body,
            )?;
        }
        self.benchmark_number("__axiom_hot_loop", &[3.0, 7.0, 11.0], iterations)
    }
}

fn compile_function_subset(
    name: &str,
    params: &[(String, Type)],
    ret_type: Type,
    body: &[Stmt],
) -> Result<CompiledFunction, String> {
    if !matches!(&ret_type, Type::Number | Type::Bool) {
        return Err(format!(
            "JIT subset currently supports Number/Bool returns, got {:?}",
            ret_type
        ));
    }
    for (_, ty) in params {
        if !matches!(ty, Type::Number | Type::Bool) {
            return Err(format!(
                "JIT subset currently supports Number/Bool params, got {:?}",
                ty
            ));
        }
    }

    let mut ctx = CompileContext {
        code: Vec::new(),
        declared: params.iter().map(|(name, _)| name.clone()).collect(),
    };
    for stmt in body {
        compile_stmt(stmt, &mut ctx)?;
    }
    if !matches!(ctx.code.last(), Some(Instruction::Return)) {
        return Err(format!(
            "JIT subset requires an explicit or compiler-promoted return in function '{}'",
            name
        ));
    }

    Ok(CompiledFunction {
        name: name.to_string(),
        params: params.iter().map(|(name, _)| name.clone()).collect(),
        return_type: ret_type,
        code: ctx.code,
    })
}

struct CompileContext {
    code: Vec<Instruction>,
    // Every name that's had a `let` (or is a function parameter) compiled so
    // far — lets `Stmt::Assign` reject a name that was never declared, the
    // same way the interpreter does. Let and Assign used to compile
    // identically (both just a StoreLocal), so a typo'd reassignment to an
    // undeclared name silently succeeded under the JIT while
    // `execute_statement`/`execute_function_stmt` in runtime.rs would reject
    // it with "Variable '{}' not declared" — found by a fresh adversarial
    // audit and confirmed by execution, not just by reading.
    declared: std::collections::HashSet<String>,
}

fn compile_stmt(stmt: &Stmt, ctx: &mut CompileContext) -> Result<(), String> {
    match stmt {
        Stmt::Let(name, expr) => {
            compile_expr(expr, ctx)?;
            ctx.code.push(Instruction::StoreLocal(name.clone()));
            ctx.declared.insert(name.clone());
            Ok(())
        }
        Stmt::Assign(name, expr) => {
            // `declared` only proves a name was NEVER let-declared anywhere in
            // the function — a useful early compile-time rejection for plain
            // typos — but it cannot prove the opposite: a name declared only
            // inside an `if`/`while` branch is in this set regardless of
            // whether that branch runs. AssignLocal below re-checks at
            // runtime, mirroring the interpreter's actual per-execution
            // `map.contains_key(name)` gate.
            if !ctx.declared.contains(name) {
                return Err(format!(
                    "Variable '{}' not declared (use let first)",
                    name
                ));
            }
            compile_expr(expr, ctx)?;
            ctx.code.push(Instruction::AssignLocal(name.clone()));
            Ok(())
        }
        Stmt::Return(expr) => {
            compile_expr(expr, ctx)?;
            ctx.code.push(Instruction::Return);
            Ok(())
        }
        Stmt::If(cond, body) => {
            compile_expr(cond, ctx)?;
            let jump_pos = ctx.code.len();
            ctx.code.push(Instruction::JumpIfFalse(usize::MAX));
            for stmt in body {
                compile_stmt(stmt, ctx)?;
            }
            let end = ctx.code.len();
            if let Some(Instruction::JumpIfFalse(target)) = ctx.code.get_mut(jump_pos) {
                *target = end;
            }
            Ok(())
        }
        Stmt::While(cond, body) => {
            let loop_start = ctx.code.len();
            compile_expr(cond, ctx)?;
            let jump_pos = ctx.code.len();
            ctx.code.push(Instruction::JumpIfFalse(usize::MAX));
            for stmt in body {
                compile_stmt(stmt, ctx)?;
            }
            ctx.code.push(Instruction::Jump(loop_start));
            let end = ctx.code.len();
            if let Some(Instruction::JumpIfFalse(target)) = ctx.code.get_mut(jump_pos) {
                *target = end;
            }
            Ok(())
        }
        other => Err(format!(
            "JIT subset does not yet support statement {:?}",
            other
        )),
    }
}

fn compile_expr(expr: &Expr, ctx: &mut CompileContext) -> Result<(), String> {
    match expr {
        Expr::Number(value) => {
            ctx.code.push(Instruction::PushConst(*value));
            Ok(())
        }
        Expr::Bool(value) => {
            ctx.code.push(Instruction::PushConst(if *value { 1.0 } else { 0.0 }));
            Ok(())
        }
        Expr::Variable(name) => {
            // Parameters live in the same namespace as locals (matching the
            // interpreter, which binds params into the same map): resolving param
            // names to a separate LoadArg slot meant `a = a + 1` stored a local
            // that later reads of `a` never saw.
            ctx.code.push(Instruction::LoadLocal(name.clone()));
            Ok(())
        }
        Expr::BinaryOp(left, op, right) => {
            compile_expr(left, ctx)?;
            compile_expr(right, ctx)?;
            ctx.code.push(match op {
                BinOp::Add => Instruction::Add,
                BinOp::Sub => Instruction::Sub,
                BinOp::Mul => Instruction::Mul,
                BinOp::Div => Instruction::Div,
                BinOp::Gt => Instruction::Gt,
                BinOp::Lt => Instruction::Lt,
                BinOp::Ge => Instruction::Ge,
                BinOp::Le => Instruction::Le,
                BinOp::Eq => Instruction::Eq,
                BinOp::Ne => Instruction::Ne,
            });
            Ok(())
        }
        other => Err(format!("JIT subset does not support expression {:?}", other)),
    }
}

fn execute_compiled(function: &CompiledFunction, args: &[f64]) -> Result<f64, String> {
    if args.len() != function.params.len() {
        return Err(format!(
            "Compiled function '{}' expects {} arguments, got {}",
            function.name,
            function.params.len(),
            args.len()
        ));
    }

    let mut ip = 0usize;
    let mut stack = Vec::<f64>::new();
    // Parameters are pre-bound as locals; the args-length check above guarantees
    // the zip is exact.
    let mut locals: HashMap<String, f64> = function
        .params
        .iter()
        .cloned()
        .zip(args.iter().copied())
        .collect();

    // Unlike the interpreter's `while` loops (capped by
    // RuntimeConfig::max_loop_iterations, default 1,000,000), this bytecode
    // loop had no bound at all — combined with the NaN fix just below, a
    // condition that evaluates to NaN and never changes would otherwise hang
    // forever instead of erroring, since nothing here would ever make `ip`
    // reach `code.len()`.
    //
    // Counts actual loop iterations via `Instruction::Jump`, not total
    // bytecode steps: a first version counted every instruction executed,
    // which made the JIT fail on loops the interpreter would happily run
    // (each iteration costs several steps — condition, jump, body — so a
    // loop of a few hundred thousand iterations with a handful of statements
    // per body blew through a 10-million-*step* budget well before reaching
    // anywhere near a million *iterations*). Found by a fresh adversarial
    // audit, confirmed by execution. `Jump` is the only backward branch this
    // bytecode ever emits (see `compile_stmt`'s `Stmt::While` — it's the
    // sole place a `Jump` is pushed, always back to the loop's start), so
    // counting its executions is exactly "how many times has a `while` body
    // run", the same thing `max_loop_iterations` counts.
    //
    // One counter *per loop*, keyed by that loop's own jump target (its
    // `loop_start`), not one cumulative counter for the whole function call:
    // a second adversarial audit found the first version of this fix still
    // diverged from the interpreter for nested or repeated loops within one
    // function — the interpreter caps each *entry* into a `while` statement
    // independently (`runtime.rs` declares a fresh `iterations = 0` every
    // time that AST node is (re-)evaluated), so an outer loop of 2,000
    // iterations wrapping an inner loop of 2,000 iterations (2,000 fresh
    // entries of 2,000 each, none of which individually approaches the cap)
    // runs fine under the interpreter — but a single cumulative JIT counter
    // saw 4,000,000+ total backward jumps and wrongly rejected it. Confirmed
    // by execution. Fixed by resetting a loop's counter to 0 whenever its
    // `loop_start` is reached any way *other than* that same loop's own
    // `Jump` (i.e. via ordinary fallthrough, meaning this is a fresh entry —
    // the first time ever, or a fresh re-entry from an outer loop iterating
    // again) and only incrementing it when reached via that `Jump` itself.
    let mut loop_iterations: HashMap<usize, u64> = HashMap::new();
    let mut just_continued_loop: Option<usize> = None;
    const MAX_JIT_LOOP_ITERATIONS: u64 = 1_000_000;

    while ip < function.code.len() {
        if just_continued_loop != Some(ip) {
            loop_iterations.remove(&ip);
        }
        just_continued_loop = None;
        match &function.code[ip] {
            Instruction::PushConst(value) => stack.push(*value),
            Instruction::LoadLocal(name) => stack.push(*locals.get(name).ok_or_else(|| {
                format!("Undefined local '{}' in compiled function '{}'", name, function.name)
            })?),
            Instruction::StoreLocal(name) => {
                let value = pop_stack(&mut stack, "store local")?;
                locals.insert(name.clone(), value);
            }
            Instruction::AssignLocal(name) => {
                let value = pop_stack(&mut stack, "assign local")?;
                if !locals.contains_key(name) {
                    return Err(format!("Variable '{}' not declared (use let first)", name));
                }
                locals.insert(name.clone(), value);
            }
            Instruction::Add => push_binop(&mut stack, |a, b| a + b)?,
            Instruction::Sub => push_binop(&mut stack, |a, b| a - b)?,
            Instruction::Mul => push_binop(&mut stack, |a, b| a * b)?,
            Instruction::Div => push_binop(&mut stack, |a, b| a / b)?,
            Instruction::Gt => push_binop(&mut stack, |a, b| if a > b { 1.0 } else { 0.0 })?,
            Instruction::Lt => push_binop(&mut stack, |a, b| if a < b { 1.0 } else { 0.0 })?,
            Instruction::Ge => push_binop(&mut stack, |a, b| if a >= b { 1.0 } else { 0.0 })?,
            Instruction::Le => push_binop(&mut stack, |a, b| if a <= b { 1.0 } else { 0.0 })?,
            // Exact equality, matching the interpreter's Value comparison and IEEE
            // NaN semantics — the old epsilon tolerance made `1e-20 == 0.0` true
            // under JIT but false interpreted.
            Instruction::Eq => push_binop(&mut stack, |a, b| if a == b { 1.0 } else { 0.0 })?,
            Instruction::Ne => push_binop(&mut stack, |a, b| if a != b { 1.0 } else { 0.0 })?,
            Instruction::JumpIfFalse(target) => {
                let value = pop_stack(&mut stack, "jump-if-false")?;
                // NaN != 0.0 under IEEE-754, so "not (value == 0.0)" treated a
                // NaN condition (e.g. from a division by zero) as truthy —
                // diverging from the interpreter's own truthy() in
                // runtime.rs, which explicitly rejects NaN. Reject it here
                // the same way instead of silently taking the "true" branch.
                if value.is_nan() {
                    return Err(format!(
                        "Compiled function '{}': condition evaluated to NaN (not a number)",
                        function.name
                    ));
                }
                if value == 0.0 {
                    ip = *target;
                    continue;
                }
            }
            Instruction::Jump(target) => {
                let counter = loop_iterations.entry(*target).or_insert(0);
                *counter += 1;
                if *counter > MAX_JIT_LOOP_ITERATIONS {
                    return Err(format!(
                        "Compiled function '{}' exceeded {} loop iterations (likely an infinite loop)",
                        function.name, MAX_JIT_LOOP_ITERATIONS
                    ));
                }
                just_continued_loop = Some(*target);
                ip = *target;
                continue;
            }
            Instruction::Return => return pop_stack(&mut stack, "return"),
        }
        ip += 1;
    }

    Err(format!(
        "Compiled function '{}' terminated without returning",
        function.name
    ))
}

fn pop_stack(stack: &mut Vec<f64>, context: &str) -> Result<f64, String> {
    stack
        .pop()
        .ok_or_else(|| format!("JIT stack underflow during {}", context))
}

fn push_binop<F>(stack: &mut Vec<f64>, f: F) -> Result<(), String>
where
    F: FnOnce(f64, f64) -> f64,
{
    let right = pop_stack(stack, "binary op rhs")?;
    let left = pop_stack(stack, "binary op lhs")?;
    stack.push(f(left, right));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jit_compiles_and_executes_arithmetic_function() {
        let mut jit = JitCompiler::new();
        let body = vec![
            Stmt::Let(
                "mixed".to_string(),
                Expr::BinaryOp(
                    Box::new(Expr::Variable("a".to_string())),
                    BinOp::Mul,
                    Box::new(Expr::Variable("b".to_string())),
                ),
            ),
            Stmt::Return(Expr::BinaryOp(
                Box::new(Expr::Variable("mixed".to_string())),
                BinOp::Add,
                Box::new(Expr::Variable("c".to_string())),
            )),
        ];
        jit.compile_function(
            "fused",
            &[
                ("a".to_string(), Type::Number),
                ("b".to_string(), Type::Number),
                ("c".to_string(), Type::Number),
            ],
            Type::Number,
            &body,
        )
        .unwrap();
        let out = jit.execute_number("fused", &[2.0, 3.0, 5.0]).unwrap();
        assert_eq!(out, 11.0);
    }

    #[test]
    fn jit_supports_while_loops() {
        let mut jit = JitCompiler::new();
        let body = vec![
            Stmt::Let("i".to_string(), Expr::Number(0.0)),
            Stmt::Let("acc".to_string(), Expr::Number(0.0)),
            Stmt::While(
                Box::new(Expr::BinaryOp(
                    Box::new(Expr::Variable("i".to_string())),
                    BinOp::Lt,
                    Box::new(Expr::Variable("limit".to_string())),
                )),
                vec![
                    Stmt::Assign(
                        "acc".to_string(),
                        Expr::BinaryOp(
                            Box::new(Expr::Variable("acc".to_string())),
                            BinOp::Add,
                            Box::new(Expr::Variable("step".to_string())),
                        ),
                    ),
                    Stmt::Assign(
                        "i".to_string(),
                        Expr::BinaryOp(
                            Box::new(Expr::Variable("i".to_string())),
                            BinOp::Add,
                            Box::new(Expr::Number(1.0)),
                        ),
                    ),
                ],
            ),
            Stmt::Return(Expr::Variable("acc".to_string())),
        ];
        jit.compile_function(
            "accumulate",
            &[
                ("limit".to_string(), Type::Number),
                ("step".to_string(), Type::Number),
            ],
            Type::Number,
            &body,
        )
        .unwrap();
        let out = jit.execute_number("accumulate", &[4.0, 1.5]).unwrap();
        assert_eq!(out, 6.0);
    }

    #[test]
    fn jit_benchmark_report_is_emitted() {
        let mut jit = JitCompiler::new();
        let report = jit.benchmark_synthetic_hot_loop(8).unwrap();
        assert_eq!(report.function_name, "__axiom_hot_loop");
        assert_eq!(report.iterations, 8);
        assert!(report.instruction_count > 0);
    }

    #[test]
    fn nan_condition_is_rejected_instead_of_treated_as_truthy() {
        // JumpIfFalse used to test only `value == 0.0`; NaN != 0.0 under
        // IEEE-754, so a NaN condition (e.g. from a division by zero) was
        // silently treated as "true" here — diverging from the
        // interpreter's own truthy() in runtime.rs, which explicitly rejects
        // NaN. Found by a fresh adversarial audit, confirmed by execution.
        let mut jit = JitCompiler::new();
        let body = vec![
            Stmt::Let(
                "d".to_string(),
                Expr::BinaryOp(
                    Box::new(Expr::Variable("z".to_string())),
                    BinOp::Div,
                    Box::new(Expr::Variable("z".to_string())),
                ),
            ),
            Stmt::While(Box::new(Expr::Variable("d".to_string())), vec![Stmt::Return(Expr::Number(1.0))]),
            Stmt::Return(Expr::Number(0.0)),
        ];
        jit.compile_function("nan_cond", &[("z".to_string(), Type::Number)], Type::Number, &body)
            .unwrap();
        let err = jit.execute_number("nan_cond", &[0.0]).unwrap_err();
        assert!(err.contains("NaN"), "{}", err);
    }

    #[test]
    fn assign_to_an_undeclared_variable_is_rejected_at_compile_time() {
        // Stmt::Let and Stmt::Assign used to compile identically (both just
        // a StoreLocal), so a typo'd reassignment to a name that was never
        // `let`-bound (and isn't a parameter) silently succeeded under the
        // JIT — while the interpreter rejects exactly this with "Variable
        // not declared". Found by a fresh adversarial audit.
        let mut jit = JitCompiler::new();
        let body = vec![
            Stmt::Assign("ghost".to_string(), Expr::Number(42.0)),
            Stmt::Return(Expr::Variable("ghost".to_string())),
        ];
        let err = jit
            .compile_function("typo", &[], Type::Number, &body)
            .unwrap_err();
        assert!(err.contains("not declared"), "{}", err);
    }

    #[test]
    fn assign_to_a_declared_variable_still_works() {
        let mut jit = JitCompiler::new();
        let body = vec![
            Stmt::Let("x".to_string(), Expr::Number(1.0)),
            Stmt::Assign("x".to_string(), Expr::Number(2.0)),
            Stmt::Return(Expr::Variable("x".to_string())),
        ];
        jit.compile_function("reassign", &[], Type::Number, &body).unwrap();
        assert_eq!(jit.execute_number("reassign", &[]).unwrap(), 2.0);
    }

    #[test]
    fn assign_after_an_untaken_if_branch_declaring_the_variable_is_rejected_at_runtime() {
        // `ctx.declared` is populated at COMPILE time by visiting every
        // Stmt::Let reachable in program order, including inside an `if`
        // whose condition may be false at runtime. Assign used to compile
        // straight to StoreLocal once compile-time `declared` contained the
        // name, so `if flag { let x = 5 } x = 10; return x` called with
        // flag == 0 silently returned 10.0 instead of erroring the way
        // runtime.rs's interpreter does (map.contains_key check at the
        // moment Assign actually executes). Found by a fresh adversarial
        // audit comparing the JIT against the interpreter on the same
        // program, confirmed by execution on both paths.
        let mut jit = JitCompiler::new();
        let body = vec![
            Stmt::If(
                Box::new(Expr::Variable("flag".to_string())),
                vec![Stmt::Let("x".to_string(), Expr::Number(5.0))],
            ),
            Stmt::Assign("x".to_string(), Expr::Number(10.0)),
            Stmt::Return(Expr::Variable("x".to_string())),
        ];
        jit.compile_function("conditional_declare", &[("flag".to_string(), Type::Number)], Type::Number, &body)
            .unwrap();
        let err = jit.execute_number("conditional_declare", &[0.0]).unwrap_err();
        assert!(err.contains("not declared"), "{}", err);
    }

    #[test]
    fn assign_after_a_taken_if_branch_declaring_the_variable_still_works() {
        // Companion case: the branch that actually declares `x` must still
        // let the later assign through and use the assigned value.
        let mut jit = JitCompiler::new();
        let body = vec![
            Stmt::If(
                Box::new(Expr::Variable("flag".to_string())),
                vec![Stmt::Let("x".to_string(), Expr::Number(5.0))],
            ),
            Stmt::Assign("x".to_string(), Expr::Number(10.0)),
            Stmt::Return(Expr::Variable("x".to_string())),
        ];
        jit.compile_function("conditional_declare_taken", &[("flag".to_string(), Type::Number)], Type::Number, &body)
            .unwrap();
        assert_eq!(jit.execute_number("conditional_declare_taken", &[1.0]).unwrap(), 10.0);
    }

    #[test]
    fn loop_iteration_cap_counts_iterations_not_bytecode_steps() {
        // A first version of the loop-bound fix counted every bytecode
        // instruction executed (MAX_JIT_STEPS = 10_000_000) rather than
        // actual loop iterations. Each iteration costs several steps
        // (condition, jump, body), so a loop with more than a handful of
        // statements per body blew through that step budget well before a
        // million *iterations* — well under RuntimeConfig::max_loop_iterations'
        // own default of 1,000,000, meaning the JIT failed on loops the
        // interpreter would happily run. Found by a fresh adversarial audit,
        // confirmed by execution (a 6-statement body failed at 900,000
        // iterations). Fixed by counting `Instruction::Jump` executions
        // (each one closes exactly one `while` iteration) instead.
        let mut jit = JitCompiler::new();
        let body = vec![
            Stmt::Let("i".to_string(), Expr::Number(0.0)),
            Stmt::Let("a".to_string(), Expr::Number(0.0)),
            Stmt::Let("b".to_string(), Expr::Number(0.0)),
            Stmt::Let("c".to_string(), Expr::Number(0.0)),
            Stmt::While(
                Box::new(Expr::BinaryOp(
                    Box::new(Expr::Variable("i".to_string())),
                    BinOp::Lt,
                    Box::new(Expr::Variable("limit".to_string())),
                )),
                vec![
                    Stmt::Assign(
                        "a".to_string(),
                        Expr::BinaryOp(Box::new(Expr::Variable("a".to_string())), BinOp::Add, Box::new(Expr::Number(1.0))),
                    ),
                    Stmt::Assign(
                        "b".to_string(),
                        Expr::BinaryOp(Box::new(Expr::Variable("b".to_string())), BinOp::Add, Box::new(Expr::Number(1.0))),
                    ),
                    Stmt::Assign(
                        "c".to_string(),
                        Expr::BinaryOp(Box::new(Expr::Variable("c".to_string())), BinOp::Add, Box::new(Expr::Number(1.0))),
                    ),
                    Stmt::Assign(
                        "i".to_string(),
                        Expr::BinaryOp(Box::new(Expr::Variable("i".to_string())), BinOp::Add, Box::new(Expr::Number(1.0))),
                    ),
                ],
            ),
            Stmt::Return(Expr::Variable("a".to_string())),
        ];
        jit.compile_function("six_stmt_loop", &[("limit".to_string(), Type::Number)], Type::Number, &body)
            .unwrap();
        // 900,000 iterations, ~6 steps each: used to exceed the old 10M-step
        // budget; must now succeed since it's under the 1M-iteration cap.
        assert_eq!(jit.execute_number("six_stmt_loop", &[900_000.0]).unwrap(), 900_000.0);
    }

    #[test]
    fn nested_loops_are_capped_per_loop_not_cumulatively_per_call() {
        // The Jump-counting fix above still used a single counter shared by
        // the whole `execute_compiled` call — a second adversarial audit
        // found this diverges from the interpreter for nested loops, which
        // caps each *entry* into a `while` independently (runtime.rs resets
        // `iterations = 0` every time that AST node is (re-)evaluated). An
        // outer loop of 1,500 iterations wrapping an inner loop of 1,500
        // iterations produces 1,500 fresh entries of 1,500 each — none
        // individually near the 1,000,000 cap, and the interpreter runs it
        // fine — but the cumulative total (2,250,000 inner `Jump`s) blew
        // through a single shared counter. Confirmed by execution. Fixed by
        // keying the counter per loop (its own Jump target) and resetting it
        // whenever that loop is entered any way other than its own Jump.
        let mut jit = JitCompiler::new();
        let body = vec![
            Stmt::Let("outer_i".to_string(), Expr::Number(0.0)),
            Stmt::Let("total".to_string(), Expr::Number(0.0)),
            Stmt::While(
                Box::new(Expr::BinaryOp(
                    Box::new(Expr::Variable("outer_i".to_string())),
                    BinOp::Lt,
                    Box::new(Expr::Variable("outer_limit".to_string())),
                )),
                vec![
                    Stmt::Let("inner_i".to_string(), Expr::Number(0.0)),
                    Stmt::While(
                        Box::new(Expr::BinaryOp(
                            Box::new(Expr::Variable("inner_i".to_string())),
                            BinOp::Lt,
                            Box::new(Expr::Variable("inner_limit".to_string())),
                        )),
                        vec![
                            Stmt::Assign(
                                "total".to_string(),
                                Expr::BinaryOp(Box::new(Expr::Variable("total".to_string())), BinOp::Add, Box::new(Expr::Number(1.0))),
                            ),
                            Stmt::Assign(
                                "inner_i".to_string(),
                                Expr::BinaryOp(Box::new(Expr::Variable("inner_i".to_string())), BinOp::Add, Box::new(Expr::Number(1.0))),
                            ),
                        ],
                    ),
                    Stmt::Assign(
                        "outer_i".to_string(),
                        Expr::BinaryOp(Box::new(Expr::Variable("outer_i".to_string())), BinOp::Add, Box::new(Expr::Number(1.0))),
                    ),
                ],
            ),
            Stmt::Return(Expr::Variable("total".to_string())),
        ];
        jit.compile_function(
            "nested_loops",
            &[("outer_limit".to_string(), Type::Number), ("inner_limit".to_string(), Type::Number)],
            Type::Number,
            &body,
        )
        .unwrap();
        // 1,500 x 1,500 = 2,250,000 inner iterations total, over the old
        // cumulative cap of 1,000,000 — must still succeed, since no single
        // loop entry ever exceeds it.
        assert_eq!(
            jit.execute_number("nested_loops", &[1500.0, 1500.0]).unwrap(),
            2_250_000.0
        );
    }

    #[test]
    fn assign_to_a_parameter_still_works() {
        let mut jit = JitCompiler::new();
        let body = vec![
            Stmt::Assign(
                "a".to_string(),
                Expr::BinaryOp(Box::new(Expr::Variable("a".to_string())), BinOp::Add, Box::new(Expr::Number(1.0))),
            ),
            Stmt::Return(Expr::Variable("a".to_string())),
        ];
        jit.compile_function("bump", &[("a".to_string(), Type::Number)], Type::Number, &body)
            .unwrap();
        assert_eq!(jit.execute_number("bump", &[41.0]).unwrap(), 42.0);
    }
}
