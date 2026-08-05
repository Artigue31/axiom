//! Permanent, deterministic random-program testing.
//!
//! Born from a round-18 audit's own ad hoc Python generator (1,250+ generated
//! `.ax` programs run through `axiom check`/`run`, found nothing that round —
//! but the *method* had already found real bugs in earlier rounds elsewhere in
//! this project, and a tool that only exists for the duration of one audit
//! session can't catch a regression introduced afterward). `cargo fuzz run`
//! doesn't link reliably on this project's primary development platform
//! (Windows/MSVC — see FUZZING.md), so this is the durable substitute: no new
//! dependency (built on `rand`, already a normal dependency of the crate
//! itself, not just `dev-dependencies`), runs on every `cargo test` on every
//! platform, and uses a fixed seed range so a failure is always exactly
//! reproducible from the seed printed in the panic message.
//!
//! Scope deliberately stops at `check` (parse + type-check) for the bulk of
//! the generated corpus: fully random `Runtime::start()` execution risks real
//! flakiness (timing, `tcp://` ports, unbounded loops) that would make this
//! test untrustworthy — exactly the property a permanent CI guardrail cannot
//! afford. A second, much smaller pass actually runs a curated subset of
//! programs (bounded to a handful of cycles each, no `tcp://`, no `spawn`)
//! through a real `Runtime`, to also catch the class of runtime-level
//! regression this project has repeatedly found (round 19's `tcp://` bind
//! race, round 22's duplicate-channel crash, round 23's `set_target` leak)
//! without paying for full execution-fuzzing's flakiness cost.

use axiom::compiler::Compiler;
use axiom::runtime::{Runtime, RuntimeConfig};
use axiom::type_checker::TypeChecker;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use std::collections::HashMap;
use std::sync::Arc;

/// How many distinct random programs `random_valid_programs_never_panic`
/// generates and runs through `check`. Deliberately generous (this phase is
/// cheap — no execution, just parse + type-check) since round 18's own
/// campaign needed 1,250+ programs to build confidence; a permanent test
/// that runs on every `cargo test` can afford far fewer per run without
/// losing much, but this stays closer to that proven volume since it's the
/// cheap phase.
const CHECK_ONLY_PROGRAM_COUNT: u64 = 300;

/// How many of the generated programs also get a bounded, real `Runtime`
/// execution. Kept small deliberately — see the module doc comment on why
/// full execution-fuzzing risks flakiness a permanent CI test can't afford.
const EXECUTED_PROGRAM_COUNT: u64 = 40;

struct Generator {
    rng: StdRng,
}

impl Generator {
    fn new(seed: u64) -> Self {
        Self {
            rng: StdRng::seed_from_u64(seed),
        }
    }

    fn choice<'a, T>(&mut self, options: &'a [T]) -> &'a T {
        &options[self.rng.gen_range(0..options.len())]
    }

    fn ident(&mut self, prefix: &str) -> String {
        format!("{prefix}{}", self.rng.gen_range(0..1000))
    }

    fn number_literal(&mut self) -> String {
        // A mix of integers, decimals, and small negatives -- unary minus
        // (round 4) and decimal parsing are both real parser surface.
        match self.rng.gen_range(0..4) {
            0 => self.rng.gen_range(0..1000).to_string(),
            1 => format!("{:.2}", self.rng.gen_range(-500..500) as f64 / 3.0),
            2 => format!("-{}", self.rng.gen_range(1..500)),
            _ => "0".to_string(),
        }
    }

    /// Emits 0-2 struct declarations with plain `number`/`string`/`bool`
    /// fields only -- struct-typed fields are exercised separately by
    /// existing hand-written regression tests (rounds 18-20 already cover
    /// recursive/undeclared-type struct fields thoroughly), so the generator
    /// stays in the space that's actually meant to always be valid.
    fn gen_structs(&mut self) -> String {
        let mut out = String::new();
        let count = self.rng.gen_range(0..3);
        for _ in 0..count {
            let name = self.ident("Struct");
            let field_count = self.rng.gen_range(1..4);
            let mut fields = Vec::new();
            for i in 0..field_count {
                let ty = *self.choice(&["number", "string", "bool"]);
                fields.push((format!("f{i}"), ty));
            }
            out.push_str(&format!("struct {name} {{\n"));
            for (i, (fname, fty)) in fields.iter().enumerate() {
                out.push_str(&format!("    {fname}: {fty}"));
                if i + 1 < fields.len() {
                    out.push('\n');
                }
            }
            out.push_str("\n}\n\n");
        }
        out
    }

    /// Emits 0-2 global functions over `number` only, each with an explicit
    /// base case if recursive -- `MAX_CALL_DEPTH` is 16 as of round 16, so
    /// recursion depth here is kept small and bounded by construction rather
    /// than relying on the generator to reliably avoid a real stack-depth
    /// error (which itself isn't a bug -- a clean `Error::Runtime` is exactly
    /// the correct outcome -- but would make "did this program run cleanly"
    /// a less useful signal for this test's purpose).
    fn gen_functions(&mut self) -> (String, Vec<String>) {
        let mut out = String::new();
        let mut names = Vec::new();
        let count = self.rng.gen_range(0..3);
        for _ in 0..count {
            let name = self.ident("fn_");
            let recursive = self.rng.gen_bool(0.4);
            if recursive {
                out.push_str(&format!(
                    "fn {name}(n: number) -> number {{\n    if n <= 0 {{\n        return 0\n    }}\n    return {name}(n - 1) + 1\n}}\n\n"
                ));
            } else {
                let body_val = self.number_literal();
                out.push_str(&format!(
                    "fn {name}(x: number) -> number {{\n    return x + {body_val}\n}}\n\n"
                ));
            }
            names.push(name);
        }
        (out, names)
    }

    /// One statement, indented by `indent` spaces. `fn_names` lets a call
    /// expression reference an actually-declared function; `depth` bounds
    /// recursive generation of nested control flow so the generator itself
    /// can't produce something past `MAX_BLOCK_DEPTH`.
    fn gen_stmt(&mut self, indent: usize, depth: u32, fn_names: &[String]) -> String {
        let pad = " ".repeat(indent);
        if depth == 0 {
            return format!("{pad}let leaf{} = {}\n", self.rng.gen_range(0..1000), self.number_literal());
        }
        match self.rng.gen_range(0..7) {
            0 => {
                let v = self.ident("v");
                format!("{pad}let {v} = {}\n", self.number_literal())
            }
            1 => {
                // Deliberately references a variable that was never declared
                // in this scope -- an invalid program, on purpose (see
                // `gen_program`'s doc comment on why the generator doesn't
                // only ever produce valid output). Must be rejected cleanly
                // by the type checker, never panic.
                let undeclared = self.ident("undeclared");
                format!("{pad}print {undeclared}\n")
            }
            2 => {
                // Bounded for loop -- small range, never near MAX_CALL_DEPTH
                // or any iteration cap.
                let var = self.ident("i");
                let end = self.rng.gen_range(1..6);
                let mut body = String::new();
                body.push_str(&format!("{pad}for {var} in 0..{end} {{\n"));
                body.push_str(&self.gen_stmt(indent + 4, depth - 1, fn_names));
                body.push_str(&format!("{pad}}}\n"));
                body
            }
            3 => {
                let cond_l = self.number_literal();
                let cond_r = self.number_literal();
                let op = *self.choice(&[">", "<", ">=", "<=", "==", "!="]);
                let mut body = String::new();
                body.push_str(&format!("{pad}if {cond_l} {op} {cond_r} {{\n"));
                body.push_str(&self.gen_stmt(indent + 4, depth - 1, fn_names));
                body.push_str(&format!("{pad}}}\n"));
                body
            }
            4 if !fn_names.is_empty() => {
                let f = self.choice(fn_names).clone();
                let arg = self.rng.gen_range(0..8);
                let v = self.ident("callres");
                format!("{pad}let {v} = {f}({arg})\n")
            }
            5 => {
                // parfor: bounded range, body restricted to what a pure
                // function body allows (round 10/11's restrict_side_effects)
                // -- only `let`/arithmetic here, deliberately, since send/
                // receive/spawn inside parfor are supposed to be rejected and
                // that's already covered by dedicated regression tests, not
                // this generator's job to rediscover.
                let var = self.ident("pi");
                let end = self.rng.gen_range(1..5);
                let v = self.ident("pv");
                format!(
                    "{pad}parfor {var} in 0..{end} {{\n{pad}    let {v} = {var} + {}\n{pad}}}\n",
                    self.number_literal()
                )
            }
            _ => {
                let v = self.ident("v");
                format!("{pad}let {v} = {}\n", self.number_literal())
            }
        }
    }

    /// Generates one full program's source text. Returns `None` for a
    /// deliberately-invalid variant (about 1 in 6 programs), to also
    /// exercise the "rejected with a clear error, not a panic" path -- the
    /// generator otherwise only ever produces programs meant to be valid,
    /// and a fuzzer that only ever tests the happy path misses half of what
    /// this project's own audits have found (a bad `axiom check` message
    /// masking a real crash, not just crashes on clean input).
    fn gen_program(&mut self) -> String {
        let mut out = String::new();
        out.push_str(&self.gen_structs());
        let (fn_src, fn_names) = self.gen_functions();
        out.push_str(&fn_src);

        let stratum_count = self.rng.gen_range(1..3);
        let mut prev_output: Option<(String, &'static str)> = None;
        for s in 0..stratum_count {
            let name = format!("Stratum{s}_{}", self.rng.gen_range(0..1000));
            let period = self.rng.gen_range(1..500);
            out.push_str(&format!("stratum {name}\nwith period {period} ms\n"));

            // Every stratum after the first receives from the previous
            // one's output, on a fresh channel each time -- exercises
            // multi-stratum channel wiring without needing the generator to
            // reason about a full producer/consumer graph.
            let mut own_output: Option<(String, &'static str)> = None;
            if let Some((chan, ty)) = &prev_output {
                out.push_str(&format!("input {chan}: {ty}\n"));
            }
            if self.rng.gen_bool(0.6) {
                let chan = self.ident("chan");
                let ty = *self.choice(&["number", "string", "bool"]);
                out.push_str(&format!("output {chan}: {ty}\n"));
                own_output = Some((chan, ty));
            }
            out.push_str("{\n");
            if let Some((chan, _)) = &prev_output {
                let v = self.ident("recv");
                out.push_str(&format!("    receive {v} from {chan}\n"));
            }
            let stmt_count = self.rng.gen_range(1..5);
            for _ in 0..stmt_count {
                out.push_str(&self.gen_stmt(4, 2, &fn_names));
            }
            if let Some((chan, ty)) = &own_output {
                let val = match *ty {
                    "string" => "\"x\"".to_string(),
                    "bool" => "true".to_string(),
                    _ => self.number_literal(),
                };
                out.push_str(&format!("    send {val} to {chan}\n"));
            }
            out.push_str("}\n\n");
            prev_output = own_output;
        }
        out
    }
}

/// Generates `CHECK_ONLY_PROGRAM_COUNT` deterministic random programs (seeds
/// `0..COUNT`, so any failure is reproducible from the seed alone) and runs
/// each through the real `Compiler`/`TypeChecker` pipeline `axiom check`
/// itself uses. A syntactically or semantically invalid program is an
/// entirely expected, fine outcome (the generator deliberately doesn't try
/// to guarantee every output is valid) -- what this test actually asserts is
/// narrower and absolute: neither stage may ever panic, regardless of which
/// combination of constructs a given seed happens to produce.
#[test]
fn random_generated_programs_never_panic_the_compiler_or_type_checker() {
    for seed in 0..CHECK_ONLY_PROGRAM_COUNT {
        let src = Generator::new(seed).gen_program();
        let result = std::panic::catch_unwind(|| {
            let mut compiler = Compiler::new(&src);
            match compiler.compile() {
                Ok((strata, globals)) => {
                    let _ = TypeChecker::new().check_program(&strata, &globals);
                }
                Err(_) => {
                    // A parse error is a fine, expected outcome for a
                    // deliberately-imperfect generator -- only a panic
                    // (caught by catch_unwind, below) fails this test.
                }
            }
        });
        assert!(
            result.is_ok(),
            "seed {seed} panicked the compiler or type checker (source below):\n{src}"
        );
    }
}

/// A much smaller, curated pass: takes a subset of the same generated
/// programs, and for the ones that pass `check` cleanly, actually runs them
/// through a real bounded `Runtime` (1-3 cycles per stratum, so this stays
/// fast and never hangs regardless of what the generator produced). Catches
/// the class of runtime-level regression `check` alone can't see -- rounds
/// 19/22/23 all found real bugs that only manifested once a program actually
/// ran, not at compile time.
#[test]
fn random_generated_programs_that_pass_check_run_without_panicking() {
    for seed in 1000..(1000 + EXECUTED_PROGRAM_COUNT) {
        let src = Generator::new(seed).gen_program();
        let mut compiler = Compiler::new(&src);
        let (strata, globals) = match compiler.compile() {
            Ok(parsed) => parsed,
            Err(_) => continue,
        };
        if TypeChecker::new().check_program(&strata, &globals).is_err() {
            continue;
        }

        let mut limits = HashMap::new();
        for stratum in &strata {
            limits.insert(stratum.name.clone(), 2u64);
        }
        let config = RuntimeConfig {
            max_cycles: Some(Arc::new(limits)),
            ..Default::default()
        };

        let runtime = Runtime::with_config(strata, globals, config);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| runtime.start()));
        assert!(
            result.is_ok(),
            "seed {seed} panicked during Runtime::start (source below):\n{src}"
        );
        // A clean Err (e.g. a runtime type mismatch this generator's static
        // checks didn't happen to construct) is an acceptable outcome here
        // too -- same reasoning as the check-only test above. Only a panic
        // fails this test.
    }
}
