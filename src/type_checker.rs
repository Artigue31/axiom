//! Vérification de type statique pour Axiom.

use crate::ast::*;
use crate::error::{Error, Result};
use std::collections::HashMap;

fn builtin_signature(name: &str) -> Option<(Vec<Type>, Type)> {
    match name {
        "cycle_count" | "failure_count" | "restart_count" | "timeout_count" | "period_ms" | "last_cycle_ms" | "active_spawns" | "now_ms" => {
            Some((vec![], Type::Number))
        }
        "stratum_name" | "last_error" | "restart_policy_name" | "mailbox_policy_name" => Some((vec![], Type::String)),
        "channel_depth" | "channel_dropped" => Some((vec![Type::String], Type::Number)),
        "channel_has_data" => Some((vec![Type::String], Type::Bool)),
        "has_error" | "is_supervised" | "timeout_enabled" | "observability_enabled" => Some((vec![], Type::Bool)),
        "timeout_ms" => Some((vec![], Type::Number)),
        "min" | "max" => Some((vec![Type::Number, Type::Number], Type::Number)),
        "clamp" => Some((vec![Type::Number, Type::Number, Type::Number], Type::Number)),
        "abs" => Some((vec![Type::Number], Type::Number)),
        "bell_pair" => Some((vec![], Type::List(Box::new(Type::Qubit)))),
        "qubit_register_size" => Some((vec![Type::Qubit], Type::Number)),
        "qubit_probabilities" => Some((vec![Type::Qubit], Type::List(Box::new(Type::Number)))),
        _ => None,
    }
}

#[derive(Default)]
pub struct TypeChecker {
    vars: HashMap<String, Type>,
    structs: HashMap<String, Vec<(String, Type)>>,
    functions: HashMap<String, (Vec<Type>, Type)>,
    /// Function bodies, kept alongside `functions`' signatures solely to compute
    /// `function_requirements` (see below) — never used for anything else.
    function_bodies: HashMap<String, Vec<Stmt>>,
    /// Whether each function directly or *transitively* (through the functions
    /// it calls) uses a quantum expression form / a `gpu_kernel` statement —
    /// (requires_quantum, requires_gpu). Computed by `compute_function_requirements`
    /// as a fixpoint closure over the call graph. A global `fn` used to be
    /// type-checked with `current_target` at its ambient (default `Cpu`) value,
    /// so *any* function using `qubit()`/`h()`/`gpu_kernel` failed to define at
    /// all, regardless of which stratum's target would have permitted it at the
    /// call site. This map lets the definition itself check cleanly (target is
    /// overridden permissively while its own body is checked — see
    /// `suppress_quantum_gate`/`suppress_gpu_gate`) while the *call site* inside
    /// a stratum body is what's actually gated against that stratum's target.
    function_requirements: HashMap<String, (bool, bool)>,
    input_channels: HashMap<String, Type>,
    output_channels: HashMap<String, Type>,
    current_return_type: Option<Type>,
    /// The enclosing stratum's declared `with target`. Used to give `with target
    /// quantum`/`gpu` real compile-time meaning instead of being purely advisory:
    /// quantum expressions and `gpu_kernel` statements now require the matching
    /// target to be declared.
    current_target: Target,
    /// Set only while checking a function body whose own `function_requirements`
    /// says it needs quantum/gpu — suppresses the target gate for that body's
    /// direct use, since the real check happens at the function's call site(s).
    suppress_quantum_gate: bool,
    suppress_gpu_gate: bool,
    /// Set while checking a `parfor` body, independent of `current_return_type`
    /// (a `parfor` written directly in a stratum body, not inside a `fn`, still
    /// has `current_return_type == None`). `runtime.rs::execute_parallel_loop`
    /// always runs a `parfor` body through `execute_function_block` — the same
    /// pure-function executor a real `fn` body uses — regardless of whether the
    /// `parfor` itself sits in a stratum or a function, and that executor
    /// unconditionally rejects `send`/`receive`/`set_period`/`set_target`/`spawn`.
    /// Before this flag existed, only `current_return_type.is_some()` gated
    /// those five statements, so a `parfor` written directly in a stratum body
    /// let them through `axiom check` and then crash-looped on every cycle at
    /// runtime. Found by a fresh adversarial audit, confirmed by execution.
    restrict_side_effects: bool,
}

impl TypeChecker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn check_program(&mut self, strata: &[Stratum], global_items: &[Stmt]) -> Result<()> {
        self.structs.clear();
        self.functions.clear();
        self.function_bodies.clear();
        Self::check_no_duplicate_channels_within_stratum(strata)?;
        Self::check_channel_consistency(strata)?;

        for stmt in global_items {
            match stmt {
                Stmt::Struct(name, fields) => {
                    // HashMap::insert silently keeps only the last definition on a
                    // name collision — a second `struct Point {...}` used to
                    // overwrite the first with no diagnostic, so field-order or
                    // -type mistakes in an earlier definition just vanished.
                    if self.structs.contains_key(name) {
                        return Err(Error::TypeError(format!(
                            "Struct '{}' is defined more than once",
                            name
                        )));
                    }
                    self.structs.insert(name.clone(), fields.clone());
                }
                Stmt::Function(name, params, ret_type, body) => {
                    if self.functions.contains_key(name) {
                        return Err(Error::TypeError(format!(
                            "Function '{}' is defined more than once",
                            name
                        )));
                    }
                    let param_types = params.iter().map(|(_, ty)| ty.clone()).collect();
                    self.functions.insert(name.clone(), (param_types, ret_type.clone()));
                    self.function_bodies.insert(name.clone(), body.clone());
                }
                _ => {}
            }
        }
        self.function_requirements = Self::compute_function_requirements(&self.function_bodies);
        self.check_declared_type_references()?;
        self.check_struct_recursion()?;

        for stmt in global_items {
            if let Stmt::Function(..) = stmt {
                // Nested definitions at ANY depth are rejected inside check_stmt's
                // Function arm (the old scan here only caught direct children).
                self.check_stmt(stmt)?;
            }
        }

        for stratum in strata {
            self.check_stratum(stratum)?;
        }

        Ok(())
    }

    /// Each stratum is otherwise type-checked in isolation (`check_stratum` resets
    /// `input_channels`/`output_channels` per stratum), so nothing previously
    /// noticed if two strata declared the same channel name with different types —
    /// that only surfaced as a runtime `Error::Runtime` from `ensure_value_matches_type`
    /// on whichever cycle first sent a mismatched value, if it ever ran. Catch the
    /// whole-program topology mistake once, up front, instead.
    /// A stratum's own `input`/`output` list is a Vec, not a Map, so nothing
    /// previously rejected the same channel name appearing twice in one
    /// stratum's own list. A same-type duplicate silently collapsed into one
    /// entry (harmless for a local channel, since both names resolve to the
    /// identical shared `local_bus` queue at runtime, confirmed by actually
    /// running one) — but a different-type duplicate used to fall through to
    /// `check_channel_consistency` below, which quotes the SAME stratum name on
    /// both sides of its error ("declared as Number in stratum 'X' but as
    /// String in stratum 'X'"), reading like a cross-stratum conflict when it's
    /// really one stratum contradicting itself. Worse, for a `tcp://` input, a
    /// same-type duplicate reached `runtime.rs::build_channels` completely
    /// unchecked and tried to bind the identical address twice in the same
    /// process — confirmed by actually running it — crashing with "is another
    /// axiom process already listening on this port?", blaming an external
    /// process for a collision the program caused entirely against itself.
    /// Runs before `check_channel_consistency` so this clearer, more specific
    /// diagnostic always wins over that check's cross-stratum-shaped message
    /// for what is actually a single stratum's own internal duplicate.
    fn check_no_duplicate_channels_within_stratum(strata: &[Stratum]) -> Result<()> {
        for stratum in strata {
            let mut seen_inputs: std::collections::HashSet<&str> = std::collections::HashSet::new();
            for (name, _) in &stratum.inputs {
                if !seen_inputs.insert(name.as_str()) {
                    return Err(Error::TypeError(format!(
                        "Input channel '{}' is declared more than once in stratum '{}'",
                        name, stratum.name
                    )));
                }
            }
            let mut seen_outputs: std::collections::HashSet<&str> = std::collections::HashSet::new();
            for (name, _) in &stratum.outputs {
                if !seen_outputs.insert(name.as_str()) {
                    return Err(Error::TypeError(format!(
                        "Output channel '{}' is declared more than once in stratum '{}'",
                        name, stratum.name
                    )));
                }
            }
        }
        Ok(())
    }

    fn check_channel_consistency(strata: &[Stratum]) -> Result<()> {
        // No blanket `tcp://` skip here (there used to be one, reasoned as "a
        // producer and consumer of the same logical tcp:// connection
        // conventionally use different literal address strings, e.g.
        // `tcp://0.0.0.0:PORT/path` binding vs. `tcp://127.0.0.1:PORT/path`
        // connecting, so this check would false-positive on them"). That
        // reasoning was backwards: `declared` below is keyed by the literal
        // address string, so two *different* strings never collide in the
        // map regardless of any skip — the skip was a no-op for exactly the
        // case it was written for. Its only real effect was to silently
        // disable the check for the one case that matters: the SAME literal
        // `tcp://` address declared with two different types (or two
        // different mailbox policies) in different strata, e.g. a producer's
        // `output tcp://127.0.0.1:9000/x: number` against a consumer's
        // `input tcp://127.0.0.1:9000/x: string` on the identical address —
        // confirmed to pass `axiom check` cleanly before this fix, with
        // `axiom graph` then silently showing only the producer's type,
        // completely hiding the mismatch (`build_channel_graph`'s
        // `or_insert` never updates the type after the first stratum that
        // declares the name). Same runtime risk the comment above already
        // warns about for ordinary channels: a mismatched value sent over
        // the wire fails `ensure_value_matches_type` on whichever cycle first
        // triggers it, if it ever runs at all.
        let mut declared: HashMap<&str, (&Type, &str)> = HashMap::new();
        let mut declared_policy: HashMap<&str, (MailboxPolicy, &str)> = HashMap::new();
        for stratum in strata {
            for (name, ty) in stratum.inputs.iter().chain(stratum.outputs.iter()) {
                match declared.get(name.as_str()) {
                    Some((existing_ty, first_stratum)) if *existing_ty != ty => {
                        return Err(Error::TypeError(format!(
                            "Channel '{}' is declared as {:?} in stratum '{}' but as {:?} in stratum '{}' — every stratum using a channel must agree on its type",
                            name, existing_ty, first_stratum, ty, stratum.name
                        )));
                    }
                    Some(_) => {}
                    None => {
                        declared.insert(name.as_str(), (ty, stratum.name.as_str()));
                    }
                }

                // Same principle for an explicit mailbox policy override: a
                // producer declaring `fifo` and a consumer declaring `keep_latest`
                // on the same channel name is a contradiction, not a preference —
                // only one Mailbox is ever built for that channel name.
                if let Some(&policy) = stratum.channel_policies.get(name.as_str()) {
                    match declared_policy.get(name.as_str()) {
                        Some((existing_policy, first_stratum)) if *existing_policy != policy => {
                            return Err(Error::TypeError(format!(
                                "Channel '{}' is declared with mailbox policy {:?} in stratum '{}' but {:?} in stratum '{}' — every stratum using a channel must agree on its policy",
                                name, existing_policy, first_stratum, policy, stratum.name
                            )));
                        }
                        Some(_) => {}
                        None => {
                            declared_policy.insert(name.as_str(), (policy, stratum.name.as_str()));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Rejects a leaf `Type::Struct(name)` — anywhere it appears, including
    /// nested inside `list<...>` at any depth — that doesn't match a struct
    /// actually declared in this program. Found by the same kind of
    /// completeness audit that found round 19's struct-recursion gap, asking
    /// one layer earlier: before asking whether a struct's OWN field graph is
    /// well-formed, does every struct NAME a type annotation mentions even
    /// resolve to something real? It didn't. `check_expr` only ever validates
    /// a struct name at the point a VALUE of that type is actually
    /// constructed (`StructLiteral`) or a field is actually accessed
    /// (`FieldAccess`) — never at the point a type is merely declared. A
    /// struct field, a function parameter/return type, or a channel type that
    /// named a nonexistent struct and was never fed through a `StructLiteral`
    /// or `FieldAccess` sailed straight through with zero diagnostic.
    /// Confirmed by execution before this fix: `struct Foo { bar: Undeclared
    /// }`, `fn f(x: Undeclared) -> Undeclared { return x }`, `input jobs:
    /// Undeclared`, and `struct Foo { items: list<Undeclared> }` all printed
    /// "Check successful" on `axiom check` with no error at all — the last
    /// one is also why `check_struct_recursion` alone can't cover this case:
    /// it only walks a struct field's type when it's a *bare* `Type::Struct`,
    /// never when a `Type::Struct` sits inside a `Type::List`, so an
    /// undeclared name wrapped in `list<...>` was invisible to it either way.
    fn check_type_exists(&self, ty: &Type, context: &str) -> Result<()> {
        match ty {
            Type::Struct(name) if !self.structs.contains_key(name) => Err(Error::TypeError(format!(
                "{} references undefined struct type '{}'",
                context, name
            ))),
            Type::List(inner) => self.check_type_exists(inner, context),
            _ => Ok(()),
        }
    }

    /// Runs `check_type_exists` over every struct field and every global
    /// function's parameter/return types, once both tables are fully
    /// populated. Stratum-local channel types and stratum-local function
    /// signatures aren't known yet at this point in `check_program` — those
    /// are validated separately, inside `check_stratum`, as each stratum is
    /// visited.
    ///
    /// Both `self.structs` and `self.functions` are `HashMap`s, and this
    /// function returns on the FIRST bad reference it finds via `?` — so
    /// iterating either one in its native (hash-seeded) order means that,
    /// on a program with two or more struct/function declarations that each
    /// reference an undeclared type, which one's error message gets reported
    /// depends on process-to-process hash-seed luck, not on the program
    /// text. Exactly the same shape of bug as `check_struct_recursion` before
    /// its own fix this round — found the same way, by running the compiled
    /// CLI repeatedly (not `cargo test`) against a file with two bad structs
    /// and, separately, two bad functions: 20 consecutive real `axiom check`
    /// invocations of `struct Foo { bar: Undeclared1 }` / `struct Baz { qux:
    /// Undeclared2 }` split 12/8 between the two possible error messages, and
    /// the same split shape for two functions with bad parameter types.
    /// Sorting both key lists before iterating fixes it the same way.
    fn check_declared_type_references(&self) -> Result<()> {
        let mut struct_names: Vec<&String> = self.structs.keys().collect();
        struct_names.sort();
        for struct_name in struct_names {
            let fields = &self.structs[struct_name];
            for (field_name, field_ty) in fields {
                self.check_type_exists(
                    field_ty,
                    &format!("Field '{}' of struct '{}'", field_name, struct_name),
                )?;
            }
        }
        let mut fn_names: Vec<&String> = self.functions.keys().collect();
        fn_names.sort();
        for fn_name in fn_names {
            let (param_types, ret_type) = &self.functions[fn_name];
            for param_ty in param_types {
                self.check_type_exists(param_ty, &format!("A parameter of function '{}'", fn_name))?;
            }
            self.check_type_exists(ret_type, &format!("The return type of function '{}'", fn_name))?;
        }
        Ok(())
    }

    /// Rejects a `struct` whose fields make it infinitely large: a direct
    /// self-reference (`struct Node { next: Node }`) or a mutual cycle
    /// (`struct A { b: B }` / `struct B { a: A }`) with no indirection anywhere
    /// on the cycle. Found by an adversarial audit asking exactly this question
    /// and discovering the answer was neither "rejected" nor "crashes" but a
    /// third, worse option: silently accepted by `axiom check`, then silently
    /// broken at runtime. `runtime.rs::default_value_for_type` already carries a
    /// `visiting`-stack guard against this exact shape (added as "defense in
    /// depth" against `Runtime::new` being fed an unchecked program by an
    /// embedder) with a comment claiming "the type checker rejects them" — false
    /// at the time it was written: nothing in this file ever checked struct
    /// field types for cycles, so every real `.ax` program compiled through
    /// `axiom check` hit the exact same guard as the embedder case the comment
    /// carved out as the exception. Confirmed by execution before this fix:
    /// `struct Node { value: number, next: Node }` passed `axiom check` cleanly,
    /// then every cycle that touched a `Node`-typed value printed a "substituting
    /// void" warning and silently produced a value whose `next` field held
    /// `Value::Void` instead of the declared `Node` type — a real, silent
    /// violation of the language's own static typing, not merely a missing
    /// diagnostic. `list<Node>`/`list<T>` fields are exempt: a list is backed by
    /// `Vec`, defaults to empty regardless of its element type (see
    /// `default_value_for_type`'s `Type::List(_)` arm), and is exactly the kind
    /// of indirection that makes a recursive type constructible in the first
    /// place (the same reason `Vec<Self>` is fine in Rust while `Self` as a
    /// direct field is not).
    fn check_struct_recursion(&self) -> Result<()> {
        // `self.structs` is a HashMap, so `.keys()` iterates in an order seeded
        // per-process (Rust's default hasher reuses one random seed for every
        // HashMap in a thread, but that seed itself is freshly randomized each
        // time the process starts) — not per-call, so a single `cargo test`
        // binary never sees it change, but two separate real `axiom check`
        // invocations of the exact same file do. Confirmed empirically: running
        // the compiled CLI five times in a row against the same `struct A { b:
        // B } struct B { a: A }` file produced the message "Struct 'B' has
        // infinite size: B -> A -> B" once and "Struct 'A' has infinite size: A
        // -> B -> A" four times, purely because which struct name the outer
        // loop happened to visit first varied between processes — the exact
        // same file rejected with two different, if equally correct, cycle
        // descriptions depending on nothing the user did. Sorting the names
        // before walking makes which struct's name opens the cycle description
        // (and, for programs with more than one independent cycle, which cycle
        // is reported first) depend only on the program text, not on hash-seed
        // luck — the DFS itself (`check_struct_acyclic`, walking each struct's
        // `fields` Vec in declaration order) was already fully deterministic;
        // this was the only source of run-to-run variation.
        let mut names: Vec<&String> = self.structs.keys().collect();
        names.sort();
        for name in names {
            let mut visiting = Vec::new();
            self.check_struct_acyclic(name, &mut visiting)?;
        }
        Ok(())
    }

    fn check_struct_acyclic(&self, name: &str, visiting: &mut Vec<String>) -> Result<()> {
        if let Some(pos) = visiting.iter().position(|seen| seen == name) {
            let mut cycle = visiting[pos..].to_vec();
            cycle.push(name.to_string());
            return Err(Error::TypeError(format!(
                "Struct '{}' has infinite size: {} — every field type in the cycle is a direct struct field with no indirection; wrap one of them in a list (e.g. 'list<{}>') to break the cycle",
                name,
                cycle.join(" -> "),
                name
            )));
        }
        // Structs referenced only inside a `list<...>` field are never walked here
        // (see the doc comment above) -- only a struct sitting directly as a field's
        // own type can make the type infinitely large.
        if let Some(fields) = self.structs.get(name) {
            visiting.push(name.to_string());
            for (_, field_ty) in fields {
                if let Type::Struct(inner) = field_ty {
                    self.check_struct_acyclic(inner, visiting)?;
                }
            }
            visiting.pop();
        }
        Ok(())
    }

    fn check_stratum(&mut self, stratum: &Stratum) -> Result<()> {
        let saved_vars = self.vars.clone();
        let saved_inputs = self.input_channels.clone();
        let saved_outputs = self.output_channels.clone();
        let saved_return = self.current_return_type.clone();
        let saved_target = self.current_target.clone();

        self.vars.clear();
        self.input_channels.clear();
        self.output_channels.clear();
        self.current_return_type = None;
        self.current_target = stratum.target.clone();

        for (name, ty) in &stratum.inputs {
            self.input_channels.insert(name.clone(), ty.clone());
        }
        for (name, ty) in &stratum.outputs {
            self.output_channels.insert(name.clone(), ty.clone());
        }
        // Same completeness gap as check_declared_type_references, for channel
        // types: `input jobs: Undeclared` used to compile cleanly unless some
        // later statement happened to feed the received value through a
        // StructLiteral/FieldAccess. Checked here, per-stratum, since channel
        // types aren't known until each stratum is visited.
        for (name, ty) in stratum.inputs.iter().chain(stratum.outputs.iter()) {
            self.check_type_exists(ty, &format!("Channel '{}' in stratum '{}'", name, stratum.name))?;
        }

        // `with target distributed` was parsed (Target::Distributed is a real
        // variant) but never checked against anything — declaring it changed
        // nothing, and a stratum could use tcp:// channels with no target
        // declared at all just as freely. The same "declaring a target
        // enforces something real" contract already applied to gpu/quantum
        // (see README's "with target is enforced, not decorative") just
        // hadn't been extended here. `tcp://` channel detection is purely by
        // name prefix in runtime.rs regardless of this check — this doesn't
        // change what runs, only what compiles.
        let uses_tcp_channel = stratum
            .inputs
            .iter()
            .chain(stratum.outputs.iter())
            .any(|(name, _)| name.starts_with("tcp://"));
        if uses_tcp_channel && self.current_target != Target::Distributed {
            return Err(Error::TypeError(format!(
                "Stratum '{}' uses a tcp:// channel but does not declare 'with target distributed'",
                stratum.name
            )));
        }

        // Pre-register stratum-local function signatures (top level only, matching
        // the runtime's collect_functions): they were type-checked but never added
        // to the table, so every call to one failed with "Function not defined".
        let saved_functions = self.functions.clone();
        let saved_function_bodies = self.function_bodies.clone();
        let saved_function_requirements = self.function_requirements.clone();
        let mut stratum_local_names: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for stmt in &stratum.body {
            if let Stmt::Function(name, params, ret_type, body) = stmt {
                // Same "last insert silently wins" collision as the global-items
                // prescan above, scoped to this stratum's own function names.
                if !stratum_local_names.insert(name.as_str()) {
                    return Err(Error::TypeError(format!(
                        "Function '{}' is defined more than once in stratum '{}'",
                        name, stratum.name
                    )));
                }
                let param_types = params.iter().map(|(_, ty)| ty.clone()).collect();
                self.functions.insert(name.clone(), (param_types, ret_type.clone()));
                self.function_bodies.insert(name.clone(), body.clone());
            }
        }
        self.function_requirements = Self::compute_function_requirements(&self.function_bodies);
        // Same completeness gap as check_declared_type_references, for a
        // function declared local to this stratum: it's inserted into
        // self.functions above, dynamically, per-stratum, so the global pass
        // in check_program never saw it — checked here instead.
        for stmt in &stratum.body {
            if let Stmt::Function(name, params, ret_type, _) = stmt {
                for (_, param_ty) in params {
                    self.check_type_exists(
                        param_ty,
                        &format!("A parameter of function '{}' in stratum '{}'", name, stratum.name),
                    )?;
                }
                self.check_type_exists(
                    ret_type,
                    &format!("The return type of function '{}' in stratum '{}'", name, stratum.name),
                )?;
            }
        }

        for stmt in &stratum.body {
            self.check_stmt(stmt)?;
        }

        self.functions = saved_functions;
        self.function_bodies = saved_function_bodies;
        self.function_requirements = saved_function_requirements;
        self.vars = saved_vars;
        self.input_channels = saved_inputs;
        self.output_channels = saved_outputs;
        self.current_return_type = saved_return;
        self.current_target = saved_target;
        Ok(())
    }

    /// Type compatibility with one deliberate loosening: `List(Void)` is the
    /// placeholder type of an empty list literal (`[]`), compatible with any list
    /// type — the runtime is element-agnostic for empty lists.
    fn types_compatible(expected: &Type, actual: &Type) -> bool {
        match (expected, actual) {
            (a, b) if a == b => true,
            (Type::List(a), Type::List(b)) => {
                **a == Type::Void || **b == Type::Void || Self::types_compatible(a, b)
            }
            _ => false,
        }
    }

    /// Recursively collects, from one function body, whether it directly uses a
    /// quantum expression form (`qubit()`/`h()`/`cnot()`/`measure()`), whether it
    /// directly contains a `gpu_kernel` statement, and the names of every
    /// function it calls. `compute_function_requirements` folds this over the
    /// call graph so a helper function's requirement propagates to every caller
    /// that (transitively) reaches it.
    fn scan_body(stmts: &[Stmt]) -> (bool, bool, std::collections::HashSet<String>) {
        fn scan_expr(expr: &Expr, quantum: &mut bool, calls: &mut std::collections::HashSet<String>) {
            match expr {
                Expr::Qubit | Expr::H(_) | Expr::CNOT(_, _) | Expr::Measure(_) => *quantum = true,
                _ => {}
            }
            match expr {
                Expr::H(a)
                | Expr::Measure(a)
                | Expr::FieldAccess(a, _)
                | Expr::Try(a)
                | Expr::Neg(a)
                | Expr::Not(a) => scan_expr(a, quantum, calls),
                Expr::CNOT(a, b) | Expr::BinaryOp(a, _, b) | Expr::Index(a, b) => {
                    scan_expr(a, quantum, calls);
                    scan_expr(b, quantum, calls);
                }
                Expr::Call(name, args) => {
                    calls.insert(name.clone());
                    for arg in args {
                        scan_expr(arg, quantum, calls);
                    }
                }
                Expr::StructLiteral(_, fields) => {
                    for (_, e) in fields {
                        scan_expr(e, quantum, calls);
                    }
                }
                Expr::ListLiteral(elements) => {
                    for e in elements {
                        scan_expr(e, quantum, calls);
                    }
                }
                Expr::Number(_) | Expr::Bool(_) | Expr::StringLit(_) | Expr::Variable(_) | Expr::Qubit => {}
            }
        }

        let mut quantum = false;
        let mut gpu = false;
        let mut calls = std::collections::HashSet::new();
        for stmt in stmts {
            match stmt {
                Stmt::GpuKernel(_, args) => {
                    gpu = true;
                    for arg in args {
                        scan_expr(arg, &mut quantum, &mut calls);
                    }
                }
                Stmt::Let(_, e)
                | Stmt::Assign(_, e)
                | Stmt::Print(e)
                | Stmt::Return(e)
                | Stmt::Send(_, e)
                | Stmt::SetPeriod(e) => scan_expr(e, &mut quantum, &mut calls),
                Stmt::If(cond, body) | Stmt::While(cond, body) | Stmt::Meta(cond, body) => {
                    scan_expr(cond, &mut quantum, &mut calls);
                    let (q, g, c) = Self::scan_body(body);
                    quantum |= q;
                    gpu |= g;
                    calls.extend(c);
                }
                Stmt::For(_, start, end, body) | Stmt::ParFor(_, start, end, body) => {
                    scan_expr(start, &mut quantum, &mut calls);
                    scan_expr(end, &mut quantum, &mut calls);
                    let (q, g, c) = Self::scan_body(body);
                    quantum |= q;
                    gpu |= g;
                    calls.extend(c);
                }
                Stmt::Spawn(body) | Stmt::QuantumCircuit(body) => {
                    let (q, g, c) = Self::scan_body(body);
                    quantum |= q;
                    gpu |= g;
                    calls.extend(c);
                }
                Stmt::TryCatch(try_e, catch_e, finally_body) => {
                    scan_expr(try_e, &mut quantum, &mut calls);
                    scan_expr(catch_e, &mut quantum, &mut calls);
                    let (q, g, c) = Self::scan_body(finally_body);
                    quantum |= q;
                    gpu |= g;
                    calls.extend(c);
                }
                Stmt::Receive(_, _) | Stmt::SetTarget(_) | Stmt::Function(..) | Stmt::Struct(..) => {}
            }
        }
        (quantum, gpu, calls)
    }

    /// Fixpoint closure over the call graph: a function that doesn't itself use
    /// `qubit()`/`gpu_kernel` but calls one that does still "requires" it —
    /// otherwise a global `fn wrapper() { helper() }` where only `helper` uses
    /// quantum ops would incorrectly pass the definition-time check (fine) but
    /// then be callable from a plain `Cpu`-target stratum with no gate at all.
    fn compute_function_requirements(
        bodies: &HashMap<String, Vec<Stmt>>,
    ) -> HashMap<String, (bool, bool)> {
        let mut requires: HashMap<String, (bool, bool)> = HashMap::new();
        let mut calls_by_fn: HashMap<String, std::collections::HashSet<String>> = HashMap::new();
        for (name, body) in bodies {
            let (q, g, calls) = Self::scan_body(body);
            requires.insert(name.clone(), (q, g));
            calls_by_fn.insert(name.clone(), calls);
        }
        loop {
            let mut changed = false;
            for (name, callees) in &calls_by_fn {
                let (mut q, mut g) = requires[name];
                for callee in callees {
                    if let Some(&(cq, cg)) = requires.get(callee) {
                        q |= cq;
                        g |= cg;
                    }
                }
                if (q, g) != requires[name] {
                    requires.insert(name.clone(), (q, g));
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        requires
    }

    /// Given two already-`types_compatible` types, returns the more specific one
    /// — recursing into `List` so a `Void` placeholder nested at any depth is
    /// replaced by whatever concrete type the other side has there. Used to fold
    /// a list literal's running element type across all elements instead of
    /// pinning it to the first element forever.
    fn refine_placeholder(a: &Type, b: &Type) -> Type {
        match (a, b) {
            (Type::Void, _) => b.clone(),
            (Type::List(inner_a), Type::List(inner_b)) => {
                Type::List(Box::new(Self::refine_placeholder(inner_a, inner_b)))
            }
            _ => a.clone(),
        }
    }

    /// Whether this statement sequence is guaranteed to hit a `return` on every
    /// path through it, checked in program order. Axiom has no `if`/`else` — `If`
    /// is a bare conditional with an implicit empty else — so a `return` nested
    /// inside `If`/`While`/`For`/`Spawn`/`Meta` is never guaranteed to run (the
    /// condition could be false, the range empty) and does not count here.
    /// `TryCatch`'s `finally` block and `QuantumCircuit`'s body both always run
    /// unconditionally, inline, once execution reaches that statement — neither
    /// has a condition or a range that could skip it — so a guaranteed return
    /// inside either does count.
    ///
    /// This used to be a much weaker "does a `return` appear *anywhere*, at any
    /// nesting depth" scan, which let `fn f(x: number) -> number { if x > 0 {
    /// return 1 } }` pass type-checking. Called with `x <= 0`, no `return` ever
    /// executes and `call_function`'s fallthrough silently substitutes the
    /// return type's default value — a wrong answer with zero diagnostic. Found
    /// by a fresh adversarial audit of runtime.rs's evaluation core.
    ///
    /// `QuantumCircuit` was originally left out here alongside the genuinely
    /// conditional constructs — but unlike them, `runtime.rs`'s
    /// `Stmt::QuantumCircuit(body) => execute_function_block(body, ...)` has no
    /// guard at all, so it runs exactly like a `finally` block does: always,
    /// once reached. A function ending in `quantum { ... return x }` (its only
    /// return) was wrongly rejected as "not returning on every path" despite
    /// being guaranteed to. Found by a second fresh, complete re-read of this
    /// file, confirmed by execution (a value constructed by calling the runtime
    /// directly, bypassing the type checker, does return correctly).
    fn always_returns(stmts: &[Stmt]) -> bool {
        stmts.iter().any(|stmt| match stmt {
            Stmt::Return(_) => true,
            Stmt::TryCatch(_, _, inner_body) | Stmt::QuantumCircuit(inner_body) => {
                Self::always_returns(inner_body)
            }
            _ => false,
        })
    }

    fn check_stmt(&mut self, stmt: &Stmt) -> Result<()> {
        match stmt {
            Stmt::Let(var, expr) => {
                let ty = self.check_expr(expr)?;
                self.vars.insert(var.clone(), ty);
                Ok(())
            }
            Stmt::Assign(var, expr) => {
                let expr_ty = self.check_expr(expr)?;
                match self.vars.get(var) {
                    Some(var_ty) if Self::types_compatible(var_ty, &expr_ty) => Ok(()),
                    Some(var_ty) => Err(Error::TypeError(format!(
                        "Cannot assign value of type {:?} to variable '{}' of type {:?}",
                        expr_ty, var, var_ty
                    ))),
                    None => Err(Error::TypeError(format!("Variable '{}' not declared", var))),
                }
            }
            Stmt::Print(expr) => {
                self.check_expr(expr)?;
                Ok(())
            }
            Stmt::Return(expr) => {
                let expr_ty = self.check_expr(expr)?;
                // A `parfor` body's returned value is discarded unconditionally by
                // execute_parallel_loop (`Ok(Ok(_)) => {}`), whether the `parfor`
                // sits at stratum top level or nested inside a real `fn` — so unlike
                // return in an `if`/`while`/`for`, it never reaches any caller.
                // Reject it here rather than silently type-checking it against the
                // enclosing function's return type, which would be misleading: the
                // check would pass but the value still goes nowhere at runtime.
                if self.restrict_side_effects {
                    return Err(Error::TypeError(
                        "return has no effect inside a parfor body: each iteration's return value is discarded".to_string(),
                    ));
                }
                match &self.current_return_type {
                    Some(expected) if !Self::types_compatible(expected, &expr_ty) => {
                        Err(Error::TypeError(format!(
                            "Return type mismatch: expected {:?}, got {:?}",
                            expected, expr_ty
                        )))
                    }
                    Some(_) => Ok(()),
                    // The runtime rejects this on every cycle; silently passing the
                    // check made a stratum-body `return` a guaranteed runtime error.
                    None => Err(Error::TypeError(
                        "return is only valid inside function bodies".to_string(),
                    )),
                }
            }
            Stmt::For(var, start, end, body) => {
                self.expect_number(start, "loop lower bound")?;
                self.expect_number(end, "loop upper bound")?;
                // `current_target` is given a full save/restore around this body: a
                // `for` loop can run zero times (`for i in 5..5 { ... }` is legal and
                // does exactly that), so a `set_target` inside the body is not
                // guaranteed to have executed. Letting it leak past the loop made
                // `with target cpu` + `for i in 5..5 { set_target quantum }` +
                // `qubit()` type-check cleanly — qubit()/measure()/gpu_kernel's "real,
                // checked contract" (the comment on their own gate, below) defeated by
                // a loop body the type checker itself knows never runs.
                //
                // `vars` used to get different, weaker treatment here: only the loop
                // variable's own prior binding was restored, and every other `let`
                // newly declared inside the body was left to "persist after the
                // loop" — reasoned about as mirroring the runtime, since a full
                // snapshot restore rejected the admittedly-fine `for i in 0..2 { let
                // s = 1 }` + `print s`. That reasoning missed the exact same
                // zero-iterations case `current_target` was fixed for one round
                // earlier: the runtime only ever inserts a body `let` into `env` if
                // the body actually executes, and an empty-range loop's body never
                // does. Confirmed empirically before this fix: `for i in 5..5 { let
                // s = 1 }` + `print s` passed `axiom check` with zero diagnostic and
                // then crashed every single cycle at runtime with "Undefined
                // variable: s" — the identical failure signature the `current_target`
                // leak produced, just for a plain variable instead of the
                // quantum/gpu gate. Fixed the same way `ParFor` already handles this
                // (full save/restore of `vars`, not just the loop variable) rather
                // than special-casing only the provably-empty-range case, since a
                // dynamic-bound `for` (`for i in a..b` with `a`/`b` not literals) can
                // be empty at runtime with no way for the type checker to know.
                let saved_vars = self.vars.clone();
                let saved_target = self.current_target.clone();
                self.vars.insert(var.clone(), Type::Number);
                let result = (|| {
                    for stmt in body {
                        self.check_stmt(stmt)?;
                    }
                    Ok(())
                })();
                self.current_target = saved_target;
                self.vars = saved_vars;
                result
            }
            Stmt::ParFor(var, start, end, body) => {
                // parfor bodies run on cloned env snapshots (execute_parallel_loop),
                // so nothing leaks back to the parent scope: full save/restore.
                self.expect_number(start, "loop lower bound")?;
                self.expect_number(end, "loop upper bound")?;
                let saved = self.vars.clone();
                self.vars.insert(var.clone(), Type::Number);
                // See `restrict_side_effects`'s doc comment: a parfor body is
                // always run through the same pure-function executor a real
                // `fn` body uses, regardless of whether this `parfor` sits in
                // a stratum or a function — so it must be gated the same way
                // regardless of `current_return_type`.
                let saved_restrict = self.restrict_side_effects;
                self.restrict_side_effects = true;
                let result = (|| {
                    for stmt in body {
                        self.check_stmt(stmt)?;
                    }
                    Ok(())
                })();
                self.restrict_side_effects = saved_restrict;
                self.vars = saved;
                result
            }
            Stmt::While(cond, body) | Stmt::If(cond, body) | Stmt::Meta(cond, body) => {
                self.expect_truthy(cond)?;
                // Same reasoning as `Stmt::For` just above: `if`/`while`/`meta` bodies
                // are conditionally executed (an `if` may run zero or one time; a
                // `while` may run zero or more), so a `set_target` inside one is not
                // guaranteed to have actually run by the time control reaches the
                // statement after the block. Without this save/restore,
                // `with target cpu` followed by `if 0 { set_target quantum }` then
                // `qubit()`/`measure()` (or `set_target gpu` then `gpu_kernel`)
                // type-checked cleanly with zero diagnostic — confirmed empirically —
                // even though the branch containing `set_target` can never run, since
                // `check_stmt` walked straight into the (always-present) body without
                // regard for whether the condition holds. Real damage: the gate on
                // `qubit()`/`h()`/`cnot()`/`measure()`/`gpu_kernel` exists specifically
                // to make `with target quantum`/`with target gpu` "a real, checked
                // contract" (see `require_quantum_target`'s and `Stmt::GpuKernel`'s own
                // comments) rather than decorative — a single unreachable `set_target`
                // silently defeated that contract entirely.
                let saved_target = self.current_target.clone();
                // `vars` gets the identical save/restore treatment for the identical
                // reason: an `if`/`while`/`meta` body may run zero times (or, for
                // `while`, any number of times including zero), so a `let` newly
                // declared inside it is not guaranteed to exist in the real `env` by
                // the time control reaches the statement after the block — the
                // runtime only ever inserts a body `let` if the body actually
                // executes. Confirmed empirically before this fix: `if 0 { let x = 5
                // }` + `print x` passed `axiom check` with zero diagnostic and then
                // crashed every single cycle at runtime with "Undefined variable: x"
                // — the same failure signature the `current_target` leak fixed one
                // round earlier produced, just for a plain variable instead of the
                // quantum/gpu gate. A variable that already existed before the block
                // (declared earlier, only reassigned inside) is unaffected — its
                // entry in `vars` is restored to the exact same pre-block value,
                // since `Stmt::Assign` never changes a variable's recorded type.
                let saved_vars = self.vars.clone();
                for stmt in body {
                    self.check_stmt(stmt)?;
                }
                self.current_target = saved_target;
                self.vars = saved_vars;
                Ok(())
            }
            Stmt::Send(channel, expr) => {
                if self.current_return_type.is_some() || self.restrict_side_effects {
                    // Mirrors the runtime's unconditional rejection in pure fn bodies.
                    return Err(Error::TypeError(
                        "'send' is not allowed inside a pure function body".to_string(),
                    ));
                }
                let expr_ty = self.check_expr(expr)?;
                match self.output_channels.get(channel) {
                    Some(expected) if Self::types_compatible(expected, &expr_ty) => Ok(()),
                    Some(expected) => Err(Error::TypeError(format!(
                        "Channel '{}' expects {:?}, got {:?}",
                        channel, expected, expr_ty
                    ))),
                    // No tcp:// escape: the runtime only registers DECLARED channels,
                    // so an undeclared tcp:// send failed on every single cycle.
                    None => Err(Error::TypeError(format!(
                        "Unknown output channel '{}'",
                        channel
                    ))),
                }
            }
            Stmt::Receive(var, channel) => {
                if self.current_return_type.is_some() || self.restrict_side_effects {
                    return Err(Error::TypeError(
                        "'receive' is not allowed inside a pure function body".to_string(),
                    ));
                }
                let channel_ty = match self.input_channels.get(channel) {
                    Some(ty) => ty.clone(),
                    None => {
                        return Err(Error::TypeError(format!(
                            "Unknown input channel '{}'",
                            channel
                        )))
                    }
                };

                if let Some(existing) = self.vars.get(var) {
                    if channel_ty != Type::Void && *existing != channel_ty {
                        return Err(Error::TypeError(format!(
                            "Receive into '{}' expects {:?}, but channel '{}' provides {:?}",
                            var, existing, channel, channel_ty
                        )));
                    }
                } else if channel_ty != Type::Void {
                    self.vars.insert(var.clone(), channel_ty);
                }
                Ok(())
            }
            Stmt::SetPeriod(expr) => {
                if self.current_return_type.is_some() || self.restrict_side_effects {
                    return Err(Error::TypeError(
                        "'set_period' is not allowed inside a pure function body".to_string(),
                    ));
                }
                self.expect_number(expr, "set_period value")
            }
            Stmt::GpuKernel(_, args) => {
                // `with target` used to be purely advisory — declaring `gpu` changed
                // nothing, and a stratum could call gpu_kernel without declaring it
                // at all. Now it is a real, checked contract.
                if !matches!(self.current_target, Target::Gpu(_)) && !self.suppress_gpu_gate {
                    return Err(Error::TypeError(
                        "gpu_kernel requires `with target gpu` on this stratum".to_string(),
                    ));
                }
                for arg in args {
                    self.check_expr(arg)?;
                }
                Ok(())
            }
            Stmt::Function(name, params, ret_type, body) => {
                // Only the Function arm sets current_return_type and check_stratum
                // resets it, so Some here means "already inside a function body":
                // nested definitions at any depth are rejected (the runtime never
                // registers them).
                if self.current_return_type.is_some() {
                    return Err(Error::TypeError(
                        "Nested function definitions are not supported".to_string(),
                    ));
                }
                let saved_vars = self.vars.clone();
                let saved_return = self.current_return_type.clone();
                let saved_suppress_quantum = self.suppress_quantum_gate;
                let saved_suppress_gpu = self.suppress_gpu_gate;

                self.vars.clear();
                for (param_name, param_ty) in params {
                    self.vars.insert(param_name.clone(), param_ty.clone());
                }
                self.current_return_type = Some(ret_type.clone());
                // The gate belongs at this function's call site(s), checked against
                // whichever stratum's target is active there — not here, where
                // `current_target` is just whatever was ambient when this
                // definition happened to be checked (default `Cpu` for every
                // global `fn`, regardless of which quantum/gpu stratum calls it).
                let (requires_quantum, requires_gpu) = self
                    .function_requirements
                    .get(name)
                    .copied()
                    .unwrap_or((false, false));
                self.suppress_quantum_gate = requires_quantum;
                self.suppress_gpu_gate = requires_gpu;

                for stmt in body {
                    self.check_stmt(stmt)?;
                }

                if *ret_type != Type::Void && !Self::always_returns(body) {
                    return Err(Error::TypeError(format!(
                        "Function '{}' does not return {:?} on every path — a `return` only inside `if`/`while`/`for`/`spawn` is not guaranteed to run, since Axiom has no `if`/`else`. Add an unconditional `return` (or a trailing tail expression) at the end of the function body.",
                        name, ret_type
                    )));
                }

                self.vars = saved_vars;
                self.current_return_type = saved_return;
                self.suppress_quantum_gate = saved_suppress_quantum;
                self.suppress_gpu_gate = saved_suppress_gpu;
                Ok(())
            }
            Stmt::Struct(_, _) => Ok(()),
            Stmt::TryCatch(try_expr, catch_expr, finally_body) => {
                let try_ty = self.check_expr(try_expr)?;
                let catch_ty = self.check_expr(catch_expr)?;
                if !Self::types_compatible(&try_ty, &catch_ty) {
                    return Err(Error::TypeError(format!(
                        "try/catch type mismatch: try returns {:?}, catch returns {:?}",
                        try_ty, catch_ty
                    )));
                }
                for stmt in finally_body {
                    self.check_stmt(stmt)?;
                }
                Ok(())
            }
            Stmt::SetTarget(target) => {
                if self.current_return_type.is_some() || self.restrict_side_effects {
                    return Err(Error::TypeError(
                        "'set_target' is not allowed inside a pure function body".to_string(),
                    ));
                }
                // Statements after this one in program order are checked against
                // the new target, matching set_target's intended runtime effect.
                self.current_target = target.clone();
                Ok(())
            }
            Stmt::Spawn(body) => {
                // Was wrongly grouped with QuantumCircuit below, which really is
                // allowed inside a pure function body (the runtime just delegates
                // it to execute_function_block). Spawn is not — runtime.rs's
                // execute_function_stmt rejects it unconditionally, the same as
                // Send/Receive/SetPeriod/SetTarget above — so a program with
                // `spawn` inside a `fn` body used to pass `axiom check` cleanly
                // and then fail with "This statement is not allowed inside a pure
                // function body" on every single call.
                if self.current_return_type.is_some() || self.restrict_side_effects {
                    return Err(Error::TypeError(
                        "'spawn' is not allowed inside a pure function body".to_string(),
                    ));
                }
                // Same `current_target` leak as `if`/`while`/`for` just above, for a
                // different reason: a `spawn` body runs as its own decoupled async
                // task (see `runtime.rs`'s `Stmt::Spawn` — a fresh tokio task, not
                // inline execution), so even when it does run, it runs on its own
                // timeline, not "before the next statement" the way a straight-line
                // stratum body would suggest. A `set_target` inside `spawn { ... }`
                // must not be allowed to satisfy the `with target quantum`/`gpu` gate
                // for code after the `spawn` statement — confirmed empirically this
                // let `with target cpu` + `spawn { set_target quantum }` + `qubit()`
                // type-check with zero diagnostic before this fix.
                let saved_target = self.current_target.clone();
                // `vars` needs the same save/restore, for a reason specific to
                // `spawn` rather than copied verbatim from `if`/`while`/`for`: a
                // spawned task shares the SAME `env` as its parent (`Arc::clone` in
                // `runtime.rs`'s `Stmt::Spawn`, not a cloned snapshot the way
                // `parfor`'s bodies get) — but it runs as a separately-scheduled
                // tokio task, so a `let` inside `spawn { ... }` is not guaranteed to
                // have actually run by the time the statement right after `spawn {
                // ... }` executes. Confirmed empirically before this fix: `spawn {
                // let z = 5 }` + `print z` passed `axiom check` with zero diagnostic
                // and then crashed every single cycle at runtime with "Undefined
                // variable: z", the identical failure signature to the
                // `current_target`/`if`/`while`/`for` cases above.
                let saved_vars = self.vars.clone();
                for stmt in body {
                    self.check_stmt(stmt)?;
                }
                self.current_target = saved_target;
                self.vars = saved_vars;
                Ok(())
            }
            Stmt::QuantumCircuit(body) => {
                for stmt in body {
                    self.check_stmt(stmt)?;
                }
                Ok(())
            }
        }
    }

    fn check_expr(&self, expr: &Expr) -> Result<Type> {
        match expr {
            Expr::Number(_) => Ok(Type::Number),
            Expr::Bool(_) => Ok(Type::Bool),
            Expr::StringLit(_) => Ok(Type::String),
            Expr::Variable(name) => self.vars.get(name).cloned().ok_or_else(|| {
                // Resolving a bare function name to its return type made
                // `let x = myfn` type-check and then fail on every run with
                // "Undefined variable" — functions are not values in Axiom.
                if self.functions.contains_key(name) {
                    Error::TypeError(format!(
                        "'{}' is a function — call it with parentheses: {}(...)",
                        name, name
                    ))
                } else {
                    Error::TypeError(format!("Undefined variable: {}", name))
                }
            }),
            Expr::Neg(inner) => {
                let ty = self.check_expr(inner)?;
                if ty == Type::Number {
                    Ok(Type::Number)
                } else {
                    Err(Error::TypeError(format!(
                        "Unary '-' requires a number, got {:?}",
                        ty
                    )))
                }
            }
            Expr::Not(inner) => {
                let ty = self.check_expr(inner)?;
                if ty == Type::Bool {
                    Ok(Type::Bool)
                } else {
                    Err(Error::TypeError(format!(
                        "Unary '!' requires a bool, got {:?}",
                        ty
                    )))
                }
            }
            Expr::BinaryOp(left, op, right) => {
                let left_ty = self.check_expr(left)?;
                let right_ty = self.check_expr(right)?;
                match op {
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div => {
                        if left_ty == Type::Number && right_ty == Type::Number {
                            Ok(Type::Number)
                        } else {
                            Err(Error::TypeError(
                                "Arithmetic operations require numbers".to_string(),
                            ))
                        }
                    }
                    BinOp::Gt | BinOp::Lt | BinOp::Ge | BinOp::Le => {
                        if left_ty == Type::Number && right_ty == Type::Number {
                            Ok(Type::Bool)
                        } else {
                            Err(Error::TypeError(
                                "Ordering comparisons require numbers".to_string(),
                            ))
                        }
                    }
                    BinOp::Eq | BinOp::Ne => {
                        if Self::types_compatible(&left_ty, &right_ty) {
                            Ok(Type::Bool)
                        } else {
                            Err(Error::TypeError(format!(
                                "Equality comparison requires identical types, got {:?} and {:?}",
                                left_ty, right_ty
                            )))
                        }
                    }
                }
            }
            Expr::Call(name, args) => {
                let builtin_sig = builtin_signature(name);
                let (param_types, ret_type) = if let Some(sig) = builtin_sig.clone() {
                    sig
                } else {
                    self.functions
                        .get(name)
                        .cloned()
                        .ok_or_else(|| Error::TypeError(format!("Function '{}' not defined", name)))?
                };
                if args.len() != param_types.len() {
                    return Err(Error::TypeError(format!(
                        "Function '{}' expects {} arguments, got {}",
                        name,
                        param_types.len(),
                        args.len()
                    )));
                }
                for (arg, expected) in args.iter().zip(param_types.iter()) {
                    let arg_ty = self.check_expr(arg)?;
                    if !Self::types_compatible(expected, &arg_ty) {
                        let message = if builtin_sig.is_some() {
                            format!(
                                "Builtin '{}' expects {:?}, got {:?}",
                                name, expected, arg_ty
                            )
                        } else {
                            format!(
                                "Argument type mismatch for function '{}': expected {:?}, got {:?}",
                                name, expected, arg_ty
                            )
                        };
                        return Err(Error::TypeError(message));
                    }
                }
                // The gate is enforced here, at the call site inside a stratum
                // body — not while checking the callee's own definition (that
                // check is suppressed via suppress_quantum_gate/suppress_gpu_gate,
                // see the Function arm). Skipped when this call itself occurs
                // inside another function body (current_return_type.is_some()):
                // that outer function's own requirement already carries this
                // callee's requirement via compute_function_requirements's
                // closure, so it will be gated once, at its own call site.
                if builtin_sig.is_none() && self.current_return_type.is_none() {
                    if let Some(&(requires_quantum, requires_gpu)) =
                        self.function_requirements.get(name)
                    {
                        if requires_quantum && self.current_target != Target::Quantum {
                            return Err(Error::TypeError(format!(
                                "Call to '{}' requires `with target quantum` on this stratum (it uses a quantum expression, directly or through a function it calls)",
                                name
                            )));
                        }
                        if requires_gpu && !matches!(self.current_target, Target::Gpu(_)) {
                            return Err(Error::TypeError(format!(
                                "Call to '{}' requires `with target gpu` on this stratum (it uses gpu_kernel, directly or through a function it calls)",
                                name
                            )));
                        }
                    }
                }
                Ok(ret_type)
            }
            Expr::StructLiteral(name, fields) => {
                let field_defs = self.structs.get(name).ok_or_else(|| {
                    Error::TypeError(format!("Undefined struct: {}", name))
                })?;
                // Duplicates and completeness are checked explicitly: the old
                // count-only comparison let `Point { x: 1, x: 2 }` mask a missing
                // `y`, which then failed at runtime on first access.
                let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
                for (field_name, field_expr) in fields {
                    if !seen.insert(field_name.as_str()) {
                        return Err(Error::TypeError(format!(
                            "Duplicate field '{}' in struct literal '{}'",
                            field_name, name
                        )));
                    }
                    let expected_ty = field_defs
                        .iter()
                        .find(|(name, _)| name == field_name)
                        .map(|(_, ty)| ty)
                        .ok_or_else(|| {
                            Error::TypeError(format!(
                                "Field '{}' not found in struct '{}'",
                                field_name, name
                            ))
                        })?;
                    let actual_ty = self.check_expr(field_expr)?;
                    if !Self::types_compatible(expected_ty, &actual_ty) {
                        return Err(Error::TypeError(format!(
                            "Field '{}' of struct '{}' expects {:?}, got {:?}",
                            field_name, name, expected_ty, actual_ty
                        )));
                    }
                }
                for (def_name, _) in field_defs {
                    if !seen.contains(def_name.as_str()) {
                        return Err(Error::TypeError(format!(
                            "Missing field '{}' in struct literal '{}'",
                            def_name, name
                        )));
                    }
                }
                Ok(Type::Struct(name.clone()))
            }
            Expr::ListLiteral(elements) => {
                if elements.is_empty() {
                    Ok(Type::List(Box::new(Type::Void)))
                } else {
                    // Comparing every element against the literal *first* element's
                    // type let an empty nested list ([], typed List(Void)) in the
                    // first slot fool the whole check: types_compatible treats
                    // List(Void) as compatible with any list, so every later
                    // comparison against that placeholder vacuously passed —
                    // [[], [1, 2], ["a", "b"]] type-checked as List(List(Void))
                    // despite Number and String lists sharing a list. Track a
                    // running "effective" type instead, refined by each element
                    // seen, so once a concrete type appears, later elements are
                    // checked against it, not the placeholder.
                    let mut effective_ty = self.check_expr(&elements[0])?;
                    for elem in &elements[1..] {
                        let ty = self.check_expr(elem)?;
                        if !Self::types_compatible(&effective_ty, &ty) {
                            return Err(Error::TypeError(
                                "List elements must have the same type".to_string(),
                            ));
                        }
                        effective_ty = Self::refine_placeholder(&effective_ty, &ty);
                    }
                    Ok(Type::List(Box::new(effective_ty)))
                }
            }
            Expr::Index(container, index) => {
                self.expect_number(index, "list index")?;
                match self.check_expr(container)? {
                    Type::List(elem_ty) => Ok(*elem_ty),
                    other => Err(Error::TypeError(format!(
                        "Indexing only supported on lists, got {:?}",
                        other
                    ))),
                }
            }
            Expr::FieldAccess(object, field) => match self.check_expr(object)? {
                Type::Struct(name) => {
                    let fields = self.structs.get(&name).ok_or_else(|| {
                        Error::TypeError(format!("Undefined struct: {}", name))
                    })?;
                    fields
                        .iter()
                        .find(|(candidate, _)| candidate == field)
                        .map(|(_, ty)| ty.clone())
                        .ok_or_else(|| {
                            Error::TypeError(format!(
                                "Field '{}' not found in struct '{}'",
                                field, name
                            ))
                        })
                }
                other => Err(Error::TypeError(format!(
                    "Field access only supported on structs, got {:?}",
                    other
                ))),
            },
            Expr::Try(inner) => {
                // Both paths yield String: on failure the runtime substitutes the
                // error message, so typing try(e) as e's type let a "well-typed"
                // Number variable actually hold a String at runtime.
                self.check_expr(inner)?;
                Ok(Type::String)
            }
            Expr::Qubit => {
                self.require_quantum_target("qubit()")?;
                Ok(Type::Qubit)
            }
            Expr::H(q) => {
                self.require_quantum_target("h()")?;
                self.expect_type(q, Type::Qubit, "h")?;
                Ok(Type::Qubit)
            }
            Expr::CNOT(control, target) => {
                self.require_quantum_target("cnot()")?;
                self.expect_type(control, Type::Qubit, "cnot control")?;
                self.expect_type(target, Type::Qubit, "cnot target")?;
                Ok(Type::Qubit)
            }
            Expr::Measure(q) => {
                self.require_quantum_target("measure()")?;
                self.expect_type(q, Type::Qubit, "measure")?;
                Ok(Type::Number)
            }
        }
    }

    /// Same real-contract enforcement as `gpu_kernel`, for the quantum expression
    /// forms (`qubit()`, `h(...)`, `cnot(...)`, `measure(...)`). Builtins like
    /// `bell_pair()` stay ungated: they are ordinary function calls, not part of
    /// this dedicated quantum-expression syntax.
    fn require_quantum_target(&self, what: &str) -> Result<()> {
        if self.current_target == Target::Quantum || self.suppress_quantum_gate {
            Ok(())
        } else {
            Err(Error::TypeError(format!(
                "{} requires `with target quantum` on this stratum",
                what
            )))
        }
    }

    fn expect_type(&self, expr: &Expr, expected: Type, context: &str) -> Result<Type> {
        let actual = self.check_expr(expr)?;
        if actual == expected {
            Ok(expected)
        } else {
            Err(Error::TypeError(format!(
                "{} expects {:?}, got {:?}",
                context, expected, actual
            )))
        }
    }

    fn expect_number(&self, expr: &Expr, context: &str) -> Result<()> {
        self.expect_type(expr, Type::Number, context).map(|_| ())
    }

    fn expect_truthy(&self, expr: &Expr) -> Result<()> {
        let ty = self.check_expr(expr)?;
        match ty {
            Type::Bool | Type::Number => Ok(()),
            other => Err(Error::TypeError(format!(
                "Condition must be bool or number, got {:?}",
                other
            ))),
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bool_conditions_are_accepted() {
        let strata = vec![Stratum {
            name: "Gate".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![Stmt::If(Box::new(Expr::Bool(true)), vec![Stmt::Print(Expr::Number(1.0))])],
        }];
        let globals: Vec<Stmt> = vec![];
        TypeChecker::new().check_program(&strata, &globals).unwrap();
    }

    #[test]
    fn send_channel_type_mismatch_is_rejected() {
        let strata = vec![Stratum {
            name: "Producer".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![("out".to_string(), Type::Number)],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![Stmt::Send("out".to_string(), Expr::Bool(true))],
        }];
        let globals: Vec<Stmt> = vec![];
        let err = TypeChecker::new().check_program(&strata, &globals).unwrap_err();
        assert!(err.to_string().contains("Channel 'out' expects Number"));
    }

    #[test]
    fn receive_type_mismatch_is_rejected() {
        let strata = vec![Stratum {
            name: "Consumer".to_string(),
            period_ms: None,
            inputs: vec![("in".to_string(), Type::Bool)],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![
                Stmt::Let("flag".to_string(), Expr::Number(1.0)),
                Stmt::Receive("flag".to_string(), "in".to_string()),
            ],
        }];
        let globals: Vec<Stmt> = vec![];
        let err = TypeChecker::new().check_program(&strata, &globals).unwrap_err();
        assert!(err.to_string().contains("Receive into 'flag'"));
    }

    #[test]
    fn direct_self_referential_struct_is_rejected() {
        // struct Node { value: number, next: Node } — `next` is a direct field of
        // the struct's own type, no indirection, so no value of type Node could
        // ever actually be constructed (every literal would need to nest forever).
        // Before check_struct_recursion existed this passed axiom check silently
        // and only broke at runtime: default_value_for_type's recursion guard
        // silently substituted Value::Void for `next`, a real violation of the
        // struct's own declared field type that no diagnostic ever surfaced at
        // compile time.
        let globals = vec![Stmt::Struct(
            "Node".to_string(),
            vec![
                ("value".to_string(), Type::Number),
                ("next".to_string(), Type::Struct("Node".to_string())),
            ],
        )];
        let strata: Vec<Stratum> = vec![];
        let err = TypeChecker::new().check_program(&strata, &globals).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("infinite size"), "{msg}");
        assert!(msg.contains("Node"), "{msg}");
    }

    #[test]
    fn mutually_recursive_structs_are_rejected() {
        // struct A { b: B } / struct B { a: A } — same infinite-size problem one
        // level removed: neither struct alone looks self-referential, but the
        // field graph still has a cycle with no indirection anywhere on it.
        let globals = vec![
            Stmt::Struct("A".to_string(), vec![("b".to_string(), Type::Struct("B".to_string()))]),
            Stmt::Struct("B".to_string(), vec![("a".to_string(), Type::Struct("A".to_string()))]),
        ];
        let strata: Vec<Stratum> = vec![];
        let err = TypeChecker::new().check_program(&strata, &globals).unwrap_err();
        assert!(err.to_string().contains("infinite size"), "{}", err);
    }

    #[test]
    fn mutually_recursive_struct_cycle_message_is_deterministic() {
        // Found by actually running the compiled `axiom check` CLI (not just
        // `cargo test`) five times in a row against this exact program:
        // `check_struct_recursion` used to iterate `self.structs.keys()`
        // directly, a HashMap whose iteration order is seeded fresh per
        // process — so the same file's error alternated between "Struct 'A'
        // has infinite size: A -> B -> A" and "Struct 'B' has infinite size: B
        // -> A -> B" across separate CLI invocations, even though nothing
        // about the input changed. A single `cargo test` process only ever
        // sees one hash seed, so this never surfaced as a flaky assertion
        // here — it only showed up under repeated real-process execution.
        // Fixed by sorting struct names before walking them; this test pins
        // the now-guaranteed exact message so a regression (e.g. someone
        // reintroducing an unsorted `.keys()` iteration) fails deterministically
        // rather than only intermittently across process runs.
        let globals = vec![
            Stmt::Struct("A".to_string(), vec![("b".to_string(), Type::Struct("B".to_string()))]),
            Stmt::Struct("B".to_string(), vec![("a".to_string(), Type::Struct("A".to_string()))]),
        ];
        let strata: Vec<Stratum> = vec![];
        for _ in 0..10 {
            let err = TypeChecker::new().check_program(&strata, &globals).unwrap_err();
            assert_eq!(
                err.to_string(),
                "Type error: Struct 'A' has infinite size: A -> B -> A — every field type in the cycle is a direct struct field with no indirection; wrap one of them in a list (e.g. 'list<A>') to break the cycle"
            );
        }
    }

    #[test]
    fn struct_holding_a_list_of_its_own_type_is_accepted() {
        // struct Node { value: number, children: list<Node> } — a list is backed
        // by Vec and defaults to empty regardless of its element type
        // (default_value_for_type's Type::List(_) arm), the same indirection that
        // makes Vec<Self> constructible in Rust while a direct Self field isn't.
        // Must NOT be rejected by check_struct_recursion, unlike the two tests
        // above.
        let globals = vec![Stmt::Struct(
            "Node".to_string(),
            vec![
                ("value".to_string(), Type::Number),
                ("children".to_string(), Type::List(Box::new(Type::Struct("Node".to_string())))),
            ],
        )];
        let strata: Vec<Stratum> = vec![];
        TypeChecker::new().check_program(&strata, &globals).unwrap();
    }

    #[test]
    fn struct_field_referencing_an_undeclared_struct_type_is_rejected() {
        // struct Foo { bar: Undeclared } — `Undeclared` names no struct in this
        // program at all. Before check_declared_type_references existed, this
        // passed `axiom check` silently: nothing in this file validated a
        // struct field's type name against the struct table unless a value of
        // that type was actually constructed via a StructLiteral.
        let globals = vec![Stmt::Struct(
            "Foo".to_string(),
            vec![("bar".to_string(), Type::Struct("Undeclared".to_string()))],
        )];
        let strata: Vec<Stratum> = vec![];
        let err = TypeChecker::new().check_program(&strata, &globals).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("undefined struct type 'Undeclared'"), "{msg}");
    }

    #[test]
    fn struct_field_list_of_an_undeclared_struct_type_is_rejected() {
        // struct Foo { items: list<Undeclared> } — check_struct_recursion only
        // ever walks a field when it's a BARE Type::Struct, never one nested
        // inside Type::List, so a list-wrapped undeclared name was invisible
        // to it and passed `axiom check` silently before this fix.
        let globals = vec![Stmt::Struct(
            "Foo".to_string(),
            vec![(
                "items".to_string(),
                Type::List(Box::new(Type::Struct("Undeclared".to_string()))),
            )],
        )];
        let strata: Vec<Stratum> = vec![];
        let err = TypeChecker::new().check_program(&strata, &globals).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("undefined struct type 'Undeclared'"), "{msg}");
    }

    #[test]
    fn function_parameter_or_return_type_referencing_an_undeclared_struct_is_rejected() {
        // fn identity(y: Undeclared) -> Undeclared { return y } — no struct
        // literal of the undeclared type is ever constructed (there's no way
        // to construct one), so the return-type-mismatch check never fires
        // either; this used to pass `axiom check` silently.
        let globals = vec![Stmt::Function(
            "identity".to_string(),
            vec![("y".to_string(), Type::Struct("Undeclared".to_string()))],
            Type::Struct("Undeclared".to_string()),
            vec![Stmt::Return(Expr::Variable("y".to_string()))],
        )];
        let strata: Vec<Stratum> = vec![];
        let err = TypeChecker::new().check_program(&strata, &globals).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("undefined struct type 'Undeclared'"), "{msg}");
    }

    #[test]
    fn channel_typed_with_an_undeclared_struct_is_rejected() {
        // input jobs: Undeclared — if the received value is never fed through
        // a StructLiteral/FieldAccess, this used to pass `axiom check`
        // silently: channel types were never validated against the struct
        // table at all.
        let strata = vec![Stratum {
            name: "Main".to_string(),
            period_ms: None,
            inputs: vec![("jobs".to_string(), Type::Struct("Undeclared".to_string()))],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![],
        }];
        let err = TypeChecker::new().check_program(&strata, &[]).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("undefined struct type 'Undeclared'"), "{msg}");
    }

    #[test]
    fn undeclared_struct_type_reference_message_is_deterministic_across_multiple_bad_structs() {
        // Found the same way as round 20's check_struct_recursion determinism
        // bug: by running the compiled `axiom check` CLI repeatedly (not
        // `cargo test`) against a file with TWO structs each referencing an
        // undeclared type. check_declared_type_references iterated
        // `self.structs`/`self.functions` — both HashMaps — directly and
        // returned on the first bad reference found via `?`, so which
        // struct's (or function's) error message was reported depended on
        // process-to-process hash-seed luck: 20 consecutive real CLI
        // invocations of `struct Foo { bar: Undeclared1 } struct Baz { qux:
        // Undeclared2 }` split 12/8 between the two possible messages, and
        // the same shape for two functions with bad parameter types. Fixed
        // by sorting both key lists before iterating, the same fix shape as
        // check_struct_recursion. This test pins the now-guaranteed exact
        // message (alphabetically first struct name, "Baz" < "Foo") across
        // repeated `TypeChecker` runs so a regression (e.g. reintroducing an
        // unsorted `.keys()`/direct `&self.structs` iteration) fails
        // deterministically rather than only intermittently across process
        // runs.
        let globals = vec![
            Stmt::Struct("Foo".to_string(), vec![("bar".to_string(), Type::Struct("Undeclared1".to_string()))]),
            Stmt::Struct("Baz".to_string(), vec![("qux".to_string(), Type::Struct("Undeclared2".to_string()))]),
        ];
        let strata: Vec<Stratum> = vec![];
        for _ in 0..10 {
            let err = TypeChecker::new().check_program(&strata, &globals).unwrap_err();
            assert_eq!(
                err.to_string(),
                "Type error: Field 'qux' of struct 'Baz' references undefined struct type 'Undeclared2'"
            );
        }
    }

    #[test]
    fn undeclared_struct_type_reference_message_is_deterministic_across_multiple_bad_functions() {
        // Same bug, same fix, for the `self.functions` half of
        // check_declared_type_references — see the struct-side test above
        // for the full explanation and the empirical CLI evidence.
        let globals = vec![
            Stmt::Function(
                "f".to_string(),
                vec![("x".to_string(), Type::Struct("Undeclared1".to_string()))],
                Type::Number,
                vec![Stmt::Return(Expr::Number(0.0))],
            ),
            Stmt::Function(
                "g".to_string(),
                vec![("y".to_string(), Type::Struct("Undeclared2".to_string()))],
                Type::Number,
                vec![Stmt::Return(Expr::Number(0.0))],
            ),
        ];
        let strata: Vec<Stratum> = vec![];
        for _ in 0..10 {
            let err = TypeChecker::new().check_program(&strata, &globals).unwrap_err();
            assert_eq!(
                err.to_string(),
                "Type error: A parameter of function 'f' references undefined struct type 'Undeclared1'"
            );
        }
    }

    #[test]
    fn stratum_local_function_with_an_undeclared_struct_type_is_rejected() {
        // Same gap as the global-function case, but for a function declared
        // local to a stratum body — inserted into self.functions dynamically
        // per-stratum, so it isn't covered by check_program's global pass.
        let strata = vec![Stratum {
            name: "Main".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![Stmt::Function(
                "helper".to_string(),
                vec![("y".to_string(), Type::Struct("Undeclared".to_string()))],
                Type::Number,
                vec![Stmt::Return(Expr::Number(1.0))],
            )],
        }];
        let err = TypeChecker::new().check_program(&strata, &[]).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("undefined struct type 'Undeclared'"), "{msg}");
    }

    #[test]
    fn struct_field_referencing_a_properly_declared_struct_type_is_accepted() {
        // Non-regression companion: a field type naming a struct that DOES
        // exist must still compile cleanly through the new check.
        let globals = vec![
            Stmt::Struct("Inner".to_string(), vec![("v".to_string(), Type::Number)]),
            Stmt::Struct(
                "Outer".to_string(),
                vec![("inner".to_string(), Type::Struct("Inner".to_string()))],
            ),
        ];
        let strata: Vec<Stratum> = vec![];
        TypeChecker::new().check_program(&strata, &globals).unwrap();
    }

    #[test]
    fn cross_stratum_channel_type_mismatch_is_rejected() {
        let strata = vec![
            Stratum {
                name: "Producer".to_string(),
                period_ms: None,
                inputs: vec![],
                outputs: vec![("data".to_string(), Type::Number)],
                target: Target::Cpu,
                channel_policies: std::collections::HashMap::new(),
                body: vec![Stmt::Send("data".to_string(), Expr::Number(1.0))],
            },
            Stratum {
                name: "Consumer".to_string(),
                period_ms: None,
                inputs: vec![("data".to_string(), Type::String)],
                outputs: vec![],
                target: Target::Cpu,
                channel_policies: std::collections::HashMap::new(),
                body: vec![
                    Stmt::Let("y".to_string(), Expr::StringLit(String::new())),
                    Stmt::Receive("y".to_string(), "data".to_string()),
                ],
            },
        ];
        let globals: Vec<Stmt> = vec![];
        let err = TypeChecker::new().check_program(&strata, &globals).unwrap_err();
        let message = err.to_string();
        assert!(message.contains("Channel 'data'"), "{}", message);
        assert!(message.contains("Producer") && message.contains("Consumer"), "{}", message);
    }

    #[test]
    fn same_channel_type_across_strata_is_accepted() {
        let strata = vec![
            Stratum {
                name: "Producer".to_string(),
                period_ms: None,
                inputs: vec![],
                outputs: vec![("data".to_string(), Type::Number)],
                target: Target::Cpu,
                channel_policies: std::collections::HashMap::new(),
                body: vec![Stmt::Send("data".to_string(), Expr::Number(1.0))],
            },
            Stratum {
                name: "Consumer".to_string(),
                period_ms: None,
                inputs: vec![("data".to_string(), Type::Number)],
                outputs: vec![],
                target: Target::Cpu,
                channel_policies: std::collections::HashMap::new(),
                body: vec![
                    Stmt::Let("y".to_string(), Expr::Number(0.0)),
                    Stmt::Receive("y".to_string(), "data".to_string()),
                ],
            },
        ];
        let globals: Vec<Stmt> = vec![];
        TypeChecker::new().check_program(&strata, &globals).unwrap();
    }

    #[test]
    fn quantum_expressions_require_target_quantum() {
        let strata = vec![Stratum {
            name: "Bad".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![Stmt::Let("q".to_string(), Expr::Qubit)],
        }];
        let err = TypeChecker::new().check_program(&strata, &[]).unwrap_err();
        assert!(err.to_string().contains("with target quantum"), "{}", err);
    }

    #[test]
    fn quantum_expressions_pass_with_target_quantum() {
        let strata = vec![Stratum {
            name: "Good".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Quantum,
            channel_policies: std::collections::HashMap::new(),
            body: vec![
                Stmt::Let("q".to_string(), Expr::Qubit),
                Stmt::Let("bit".to_string(), Expr::Measure(Box::new(Expr::Variable("q".to_string())))),
            ],
        }];
        TypeChecker::new().check_program(&strata, &[]).unwrap();
    }

    #[test]
    fn tcp_channel_requires_target_distributed() {
        let strata = vec![Stratum {
            name: "Bad".to_string(),
            period_ms: None,
            inputs: vec![("tcp://0.0.0.0:9000/jobs".to_string(), Type::Number)],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![],
        }];
        let err = TypeChecker::new().check_program(&strata, &[]).unwrap_err();
        assert!(err.to_string().contains("with target distributed"), "{}", err);
    }

    #[test]
    fn tcp_channel_passes_with_target_distributed() {
        let strata = vec![Stratum {
            name: "Good".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![("tcp://127.0.0.1:9000/jobs".to_string(), Type::Number)],
            target: Target::Distributed,
            channel_policies: std::collections::HashMap::new(),
            body: vec![],
        }];
        TypeChecker::new().check_program(&strata, &[]).unwrap();
    }

    #[test]
    fn tcp_channel_same_address_rejects_mismatched_type() {
        // The literal `tcp://` address is identical in both strata here —
        // unlike the bundled examples, which always use two different
        // literal strings (a `0.0.0.0` bind vs. a specific connect address)
        // for the same logical connection. `check_channel_consistency` used
        // to skip every `tcp://` name unconditionally, so this passed
        // `check_program` cleanly and `axiom graph` silently reported only
        // the producer's type (`Number`), hiding that the consumer declared
        // `String` on the exact same address.
        let strata = vec![
            Stratum {
                name: "Sender".to_string(),
                period_ms: None,
                inputs: vec![],
                outputs: vec![("tcp://127.0.0.1:9000/x".to_string(), Type::Number)],
                target: Target::Distributed,
                channel_policies: std::collections::HashMap::new(),
                body: vec![],
            },
            Stratum {
                name: "Receiver".to_string(),
                period_ms: None,
                inputs: vec![("tcp://127.0.0.1:9000/x".to_string(), Type::String)],
                outputs: vec![],
                target: Target::Distributed,
                channel_policies: std::collections::HashMap::new(),
                body: vec![],
            },
        ];
        let err = TypeChecker::new().check_program(&strata, &[]).unwrap_err();
        assert!(err.to_string().contains("must agree on its type"), "{}", err);
    }

    #[test]
    fn tcp_channel_different_addresses_still_pass_with_different_types() {
        // Sanity check for the fix above: two DIFFERENT literal `tcp://`
        // addresses (the normal bind-vs-connect pattern) must still be free
        // to declare independent types — they are genuinely different
        // channel names as far as this check is concerned, same as any two
        // differently-named plain channels.
        let strata = vec![
            Stratum {
                name: "Sender".to_string(),
                period_ms: None,
                inputs: vec![],
                outputs: vec![("tcp://127.0.0.1:9000/x".to_string(), Type::Number)],
                target: Target::Distributed,
                channel_policies: std::collections::HashMap::new(),
                body: vec![],
            },
            Stratum {
                name: "Receiver".to_string(),
                period_ms: None,
                inputs: vec![("tcp://0.0.0.0:9000/x".to_string(), Type::String)],
                outputs: vec![],
                target: Target::Distributed,
                channel_policies: std::collections::HashMap::new(),
                body: vec![],
            },
        ];
        TypeChecker::new().check_program(&strata, &[]).unwrap();
    }

    #[test]
    fn gpu_kernel_requires_target_gpu() {
        let strata = vec![Stratum {
            name: "Bad".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![Stmt::GpuKernel(
                "add_vectors".to_string(),
                vec![Expr::Variable("a".to_string())],
            )],
        }];
        let err = TypeChecker::new().check_program(&strata, &[]).unwrap_err();
        assert!(err.to_string().contains("with target gpu"), "{}", err);
    }

    #[test]
    fn function_without_required_return_is_rejected() {
        let globals = vec![Stmt::Function(
            "bad".to_string(),
            vec![("x".to_string(), Type::Number)],
            Type::Number,
            vec![Stmt::Print(Expr::Variable("x".to_string()))],
        )];
        let err = TypeChecker::new().check_program(&[], &globals).unwrap_err();
        assert!(err.to_string().contains("does not return Number on every path"));
    }

    #[test]
    fn function_returning_only_inside_an_if_is_rejected() {
        // A `return` nested inside `if` is never guaranteed to run — Axiom has
        // no `if`/`else` — so this must still be rejected even though the old,
        // weaker "does a return appear anywhere" scan let it through. Confirmed
        // this used to pass `axiom check` and then crash-loop at runtime,
        // silently returning the return type's default value on every call
        // where `x <= 0`.
        let globals = vec![Stmt::Function(
            "f".to_string(),
            vec![("x".to_string(), Type::Number)],
            Type::Number,
            vec![Stmt::If(
                Box::new(Expr::BinaryOp(
                    Box::new(Expr::Variable("x".to_string())),
                    BinOp::Gt,
                    Box::new(Expr::Number(0.0)),
                )),
                vec![Stmt::Return(Expr::Number(1.0))],
            )],
        )];
        let err = TypeChecker::new().check_program(&[], &globals).unwrap_err();
        assert!(err.to_string().contains("does not return Number on every path"));
    }

    #[test]
    fn duplicate_global_function_names_are_rejected() {
        let globals = vec![
            Stmt::Function(
                "add".to_string(),
                vec![("a".to_string(), Type::Number), ("b".to_string(), Type::Number)],
                Type::Number,
                vec![Stmt::Return(Expr::BinaryOp(
                    Box::new(Expr::Variable("a".to_string())),
                    BinOp::Add,
                    Box::new(Expr::Variable("b".to_string())),
                ))],
            ),
            Stmt::Function(
                "add".to_string(),
                vec![("a".to_string(), Type::Number), ("b".to_string(), Type::Number)],
                Type::Number,
                vec![Stmt::Return(Expr::BinaryOp(
                    Box::new(Expr::Variable("a".to_string())),
                    BinOp::Sub,
                    Box::new(Expr::Variable("b".to_string())),
                ))],
            ),
        ];
        let err = TypeChecker::new().check_program(&[], &globals).unwrap_err();
        assert!(err.to_string().contains("defined more than once"));
    }

    #[test]
    fn list_literal_with_leading_empty_list_still_checks_later_elements() {
        // [] in the first slot used to make types_compatible vacuously pass
        // every later comparison (List(Void) is compatible with any list type),
        // so [[], [1,2], ["a","b"]] wrongly type-checked as a single list type.
        let strata = vec![Stratum {
            name: "S".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![Stmt::Let(
                "x".to_string(),
                Expr::ListLiteral(vec![
                    Expr::ListLiteral(vec![]),
                    Expr::ListLiteral(vec![Expr::Number(1.0), Expr::Number(2.0)]),
                    Expr::ListLiteral(vec![
                        Expr::StringLit("a".to_string()),
                        Expr::StringLit("b".to_string()),
                    ]),
                ]),
            )],
        }];
        let err = TypeChecker::new().check_program(&strata, &[]).unwrap_err();
        assert!(err.to_string().contains("must have the same type"));
    }

    #[test]
    fn list_literal_with_leading_empty_list_and_consistent_elements_is_accepted() {
        let strata = vec![Stratum {
            name: "S".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![Stmt::Let(
                "x".to_string(),
                Expr::ListLiteral(vec![
                    Expr::ListLiteral(vec![]),
                    Expr::ListLiteral(vec![Expr::Number(1.0), Expr::Number(2.0)]),
                ]),
            )],
        }];
        TypeChecker::new().check_program(&strata, &[]).unwrap();
    }

    #[test]
    fn spawn_inside_a_pure_function_body_is_rejected() {
        // Was wrongly grouped with QuantumCircuit (which the runtime does allow
        // inside a pure function body), so this used to pass `axiom check` and
        // then fail on every single call at runtime instead.
        let globals = vec![Stmt::Function(
            "foo".to_string(),
            vec![],
            Type::Number,
            vec![
                Stmt::Spawn(vec![Stmt::Print(Expr::Number(1.0))]),
                Stmt::Return(Expr::Number(5.0)),
            ],
        )];
        let err = TypeChecker::new().check_program(&[], &globals).unwrap_err();
        assert!(err.to_string().contains("'spawn' is not allowed inside a pure function body"));
    }

    #[test]
    fn duplicate_output_channel_name_in_same_stratum_is_rejected() {
        // `stratum.outputs` is a Vec, not a Map: nothing previously rejected the
        // exact same channel name appearing twice in one stratum's own `output`
        // list. Confirmed by actually running the compiled binary that a
        // same-type duplicate used to compile and run cleanly (redundant but
        // silently accepted), while a different-type duplicate fell through to
        // `check_channel_consistency` and produced a confusing error quoting the
        // same stratum name as both sides of a "conflict" with itself.
        let strata = vec![Stratum {
            name: "Producer".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![
                ("result".to_string(), Type::Number),
                ("result".to_string(), Type::Number),
            ],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![],
        }];
        let err = TypeChecker::new().check_program(&strata, &[]).unwrap_err();
        assert!(
            err.to_string()
                .contains("Output channel 'result' is declared more than once in stratum 'Producer'"),
            "unexpected error: {}",
            err
        );
    }

    #[test]
    fn duplicate_input_channel_name_in_same_stratum_is_rejected() {
        // Same shape as the output case, but for `input`. Real-world impact
        // confirmed by actually running a `tcp://` input declared twice in one
        // stratum through the compiled binary: `build_channels` bound the exact
        // same address twice in the same process and crashed with "is another
        // axiom process already listening on this port?" — a misleading
        // diagnostic for a collision the program caused entirely against
        // itself. Caught here at type-check time instead, before either symptom
        // can occur.
        let strata = vec![Stratum {
            name: "Receiver".to_string(),
            period_ms: None,
            inputs: vec![
                ("tcp://127.0.0.1:59902".to_string(), Type::Number),
                ("tcp://127.0.0.1:59902".to_string(), Type::Number),
            ],
            outputs: vec![],
            target: Target::Distributed,
            channel_policies: std::collections::HashMap::new(),
            body: vec![],
        }];
        let err = TypeChecker::new().check_program(&strata, &[]).unwrap_err();
        assert!(
            err.to_string().contains(
                "Input channel 'tcp://127.0.0.1:59902' is declared more than once in stratum 'Receiver'"
            ),
            "unexpected error: {}",
            err
        );
    }

    #[test]
    fn parfor_written_directly_in_a_stratum_body_still_rejects_send() {
        // Only `current_return_type.is_some()` gated `send`/`receive`/
        // `set_period`/`set_target`/`spawn` — but `runtime.rs::execute_parallel_loop`
        // always runs a `parfor` body through the same pure-function executor a
        // real `fn` body uses, regardless of whether the `parfor` itself sits in
        // a stratum (current_return_type == None there) or a function. A
        // `parfor` written directly in a stratum body used to let `send` through
        // `axiom check` and then crash-loop on every cycle at runtime. Found by
        // a fresh, complete re-read of this file, confirmed by execution.
        let strata = vec![Stratum {
            name: "S".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![("out".to_string(), Type::Number)],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![Stmt::ParFor(
                "i".to_string(),
                Box::new(Expr::Number(0.0)),
                Box::new(Expr::Number(4.0)),
                vec![Stmt::Send("out".to_string(), Expr::Variable("i".to_string()))],
            )],
        }];
        let err = TypeChecker::new().check_program(&strata, &[]).unwrap_err();
        assert!(err.to_string().contains("'send' is not allowed inside a pure function body"));
    }

    #[test]
    fn parfor_body_type_checks_normally_when_it_only_uses_allowed_statements() {
        // Non-regression companion to the test above: a parfor doing only what
        // its own body legitimately allows (arithmetic on the loop variable)
        // must still type-check cleanly.
        let strata = vec![Stratum {
            name: "S".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![Stmt::ParFor(
                "i".to_string(),
                Box::new(Expr::Number(0.0)),
                Box::new(Expr::Number(4.0)),
                vec![Stmt::Print(Expr::Variable("i".to_string()))],
            )],
        }];
        TypeChecker::new().check_program(&strata, &[]).unwrap();
    }

    #[test]
    fn parfor_written_directly_in_a_stratum_body_rejects_return() {
        // Round 10's audit: `return` inside a parfor body was only gated by
        // `current_return_type.is_some()`, so a bare parfor in a stratum body
        // (current_return_type == None) rejected it with "return is only valid
        // inside function bodies" — but runtime.rs::execute_parallel_loop
        // discards every iteration's return value unconditionally
        // (`Ok(Ok(_)) => {}`), whether the parfor sits at stratum top level or
        // nested in a real `fn`. `return` inside a parfor is therefore always
        // inert at runtime and is now rejected consistently via
        // `restrict_side_effects`, with a message describing why rather than
        // implying it would work inside a function.
        let strata = vec![Stratum {
            name: "S".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![Stmt::ParFor(
                "i".to_string(),
                Box::new(Expr::Number(0.0)),
                Box::new(Expr::Number(4.0)),
                vec![Stmt::Return(Expr::Variable("i".to_string()))],
            )],
        }];
        let err = TypeChecker::new().check_program(&strata, &[]).unwrap_err();
        assert!(err.to_string().contains("return has no effect inside a parfor body"));
    }

    #[test]
    fn parfor_nested_inside_a_function_also_rejects_return() {
        // Companion case: before this fix, a parfor nested inside a real `fn`
        // had current_return_type == Some(_), so `return` inside its body
        // type-checked against the ENCLOSING function's return type — passing
        // the check while still being silently discarded by
        // execute_parallel_loop at runtime, exactly like the bare-stratum case
        // above. restrict_side_effects now rejects it regardless of whether an
        // enclosing function's return type is in scope.
        let globals = vec![Stmt::Function(
            "f".to_string(),
            vec![],
            Type::Number,
            vec![
                Stmt::ParFor(
                    "i".to_string(),
                    Box::new(Expr::Number(0.0)),
                    Box::new(Expr::Number(4.0)),
                    vec![Stmt::Return(Expr::Variable("i".to_string()))],
                ),
                Stmt::Return(Expr::Number(0.0)),
            ],
        )];
        let err = TypeChecker::new().check_program(&[], &globals).unwrap_err();
        assert!(err.to_string().contains("return has no effect inside a parfor body"));
    }

    #[test]
    fn function_returning_only_inside_a_quantum_circuit_is_accepted() {
        // always_returns originally excluded QuantumCircuit alongside the
        // genuinely conditional constructs (If/While/For/Spawn/Meta) — but
        // unlike them, runtime.rs's Stmt::QuantumCircuit has no guard at all,
        // running exactly like TryCatch's finally does: unconditionally, once
        // reached. A function ending in `quantum { ... return x }` (its only
        // return) was wrongly rejected as "not returning on every path" despite
        // being guaranteed to. Found by a second fresh, complete re-read of
        // this file, confirmed by execution.
        let globals = vec![Stmt::Function(
            "make_bit".to_string(),
            vec![],
            Type::Number,
            vec![Stmt::QuantumCircuit(vec![
                Stmt::Let("q".to_string(), Expr::Qubit),
                Stmt::Return(Expr::Measure(Box::new(Expr::Variable("q".to_string())))),
            ])],
        )];
        let strata = vec![Stratum {
            name: "S".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Quantum,
            channel_policies: std::collections::HashMap::new(),
            body: vec![Stmt::Let(
                "bit".to_string(),
                Expr::Call("make_bit".to_string(), vec![]),
            )],
        }];
        TypeChecker::new().check_program(&strata, &globals).unwrap();
    }

    #[test]
    fn global_function_using_quantum_ops_is_callable_from_a_quantum_target_stratum() {
        // A global `fn` is type-checked once, in isolation, with `current_target`
        // at its ambient default (Cpu) — so a helper function using qubit()/h()/
        // measure() used to fail to even *define*, regardless of which stratum
        // would have called it under `with target quantum`.
        let globals = vec![Stmt::Function(
            "make_qubit".to_string(),
            vec![],
            Type::Qubit,
            vec![Stmt::Return(Expr::Qubit)],
        )];
        let strata = vec![Stratum {
            name: "Q".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Quantum,
            channel_policies: std::collections::HashMap::new(),
            body: vec![Stmt::Let(
                "q".to_string(),
                Expr::Call("make_qubit".to_string(), vec![]),
            )],
        }];
        TypeChecker::new().check_program(&strata, &globals).unwrap();
    }

    #[test]
    fn global_function_using_quantum_ops_is_rejected_from_a_cpu_target_stratum() {
        let globals = vec![Stmt::Function(
            "make_qubit".to_string(),
            vec![],
            Type::Qubit,
            vec![Stmt::Return(Expr::Qubit)],
        )];
        let strata = vec![Stratum {
            name: "Q".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![Stmt::Let(
                "q".to_string(),
                Expr::Call("make_qubit".to_string(), vec![]),
            )],
        }];
        let err = TypeChecker::new().check_program(&strata, &globals).unwrap_err();
        assert!(err.to_string().contains("requires `with target quantum`"));
    }

    #[test]
    fn set_target_inside_an_unreachable_if_branch_does_not_satisfy_the_gate() {
        // Found by the free hunt: `check_stmt`'s `Stmt::If` arm used to walk
        // straight into the body and let any `set_target` there mutate
        // `current_target` for the rest of the stratum, with no regard for
        // whether the condition could ever be true. `if 0 { ... }` never
        // runs — `0` is falsy and this is the only branch, no `else` exists
        // in Axiom — so a `set_target quantum` inside it must not license a
        // `qubit()` call afterward. Before the fix this `check_program`
        // returned `Ok(())`.
        let strata = vec![Stratum {
            name: "Q".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![
                Stmt::If(
                    Box::new(Expr::Number(0.0)),
                    vec![Stmt::SetTarget(Target::Quantum)],
                ),
                Stmt::Let("q".to_string(), Expr::Qubit),
            ],
        }];
        let err = TypeChecker::new().check_program(&strata, &[]).unwrap_err();
        assert!(err.to_string().contains("requires `with target quantum`"));
    }

    #[test]
    fn set_target_inside_a_zero_iteration_for_loop_does_not_satisfy_the_gate() {
        // Same shape as the `if` case above, for `for`: `for i in 5..5 { ... }`
        // is legal Axiom (an empty range) and runs its body zero times, so a
        // `set_target gpu` inside it must not license a `gpu_kernel` call
        // that follows the loop.
        let strata = vec![Stratum {
            name: "G".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![
                Stmt::For(
                    "i".to_string(),
                    Box::new(Expr::Number(5.0)),
                    Box::new(Expr::Number(5.0)),
                    vec![Stmt::SetTarget(Target::Gpu(0))],
                ),
                Stmt::GpuKernel(
                    "add_vectors".to_string(),
                    vec![
                        Expr::ListLiteral(vec![]),
                        Expr::ListLiteral(vec![]),
                        Expr::ListLiteral(vec![]),
                    ],
                ),
            ],
        }];
        let err = TypeChecker::new().check_program(&strata, &[]).unwrap_err();
        assert!(err.to_string().contains("requires `with target gpu`"));
    }

    #[test]
    fn set_target_inside_a_spawn_body_does_not_satisfy_the_gate_after_the_spawn() {
        // A `spawn` body runs as its own decoupled async task (see
        // `runtime.rs`'s `Stmt::Spawn`), not inline before the next
        // statement — a `set_target` inside it must not license a quantum op
        // placed right after the `spawn` statement in the same stratum body.
        let strata = vec![Stratum {
            name: "S".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![
                Stmt::Spawn(vec![Stmt::SetTarget(Target::Quantum)]),
                Stmt::Let("q".to_string(), Expr::Qubit),
            ],
        }];
        let err = TypeChecker::new().check_program(&strata, &[]).unwrap_err();
        assert!(err.to_string().contains("requires `with target quantum`"));
    }

    #[test]
    fn set_target_at_the_top_level_of_a_stratum_body_still_applies_forward() {
        // The fix above must not break the one case `set_target` is actually
        // for: an unconditional, sequential statement directly in the
        // stratum body really does run before whatever follows it, so it
        // must still satisfy the gate for later statements in the same body
        // — matching the doc comment on `Stmt::SetTarget`'s own type-checker
        // arm ("statements after this one in program order are checked
        // against the new target").
        let strata = vec![Stratum {
            name: "Q".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![
                Stmt::SetTarget(Target::Quantum),
                Stmt::Let("q".to_string(), Expr::Qubit),
            ],
        }];
        TypeChecker::new().check_program(&strata, &[]).unwrap();
    }

    #[test]
    fn let_declared_inside_an_unreachable_if_branch_is_rejected_after_the_block() {
        // `vars`' own twin of the `current_target` leak fixed above, for the
        // same reason and found the same way: `check_stmt`'s `Stmt::If` arm
        // used to walk into the body and let any `Stmt::Let` there stay in
        // `self.vars` for the rest of the stratum, with no regard for
        // whether the body could ever actually run. `if 0 { let x = 5 }`
        // never runs (`0` is falsy, no `else` exists in Axiom) — so
        // `print x` right after must be rejected exactly like an undeclared
        // variable, since the real runtime `env` never gets `x` inserted
        // either. Confirmed empirically before this fix: `axiom check`
        // accepted this program with zero diagnostic, then `axiom run`
        // crashed every single cycle with "Undefined variable: x".
        let strata = vec![Stratum {
            name: "Q".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![
                Stmt::If(
                    Box::new(Expr::Number(0.0)),
                    vec![Stmt::Let("x".to_string(), Expr::Number(5.0))],
                ),
                Stmt::Print(Expr::Variable("x".to_string())),
            ],
        }];
        let err = TypeChecker::new().check_program(&strata, &[]).unwrap_err();
        assert!(err.to_string().contains("Undefined variable: x"));
    }

    #[test]
    fn let_declared_inside_a_while_body_that_never_runs_is_rejected_after_the_loop() {
        // Same shape as the `if` case above, for `while`: `while 0 { ... }`
        // is legal Axiom and runs its body zero times.
        let strata = vec![Stratum {
            name: "Q".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![
                Stmt::While(
                    Box::new(Expr::Number(0.0)),
                    vec![Stmt::Let("y".to_string(), Expr::Number(5.0))],
                ),
                Stmt::Print(Expr::Variable("y".to_string())),
            ],
        }];
        let err = TypeChecker::new().check_program(&strata, &[]).unwrap_err();
        assert!(err.to_string().contains("Undefined variable: y"));
    }

    #[test]
    fn let_declared_inside_a_zero_iteration_for_loop_is_rejected_after_the_loop() {
        // Same shape as `set_target_inside_a_zero_iteration_for_loop_does_not_
        // satisfy_the_gate` above, for a plain `let` instead of `set_target`.
        // `Stmt::For` used to restore only the loop variable's own prior
        // binding and let every other new `let` leak forward permanently,
        // reasoned about as "mirroring the runtime" — but the runtime only
        // ever inserts a body `let` into `env` if the body actually
        // executes, and `for i in 5..5 { ... }` never does.
        let strata = vec![Stratum {
            name: "G".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![
                Stmt::For(
                    "i".to_string(),
                    Box::new(Expr::Number(5.0)),
                    Box::new(Expr::Number(5.0)),
                    vec![Stmt::Let("s".to_string(), Expr::Number(1.0))],
                ),
                Stmt::Print(Expr::Variable("s".to_string())),
            ],
        }];
        let err = TypeChecker::new().check_program(&strata, &[]).unwrap_err();
        assert!(err.to_string().contains("Undefined variable: s"));
    }

    #[test]
    fn let_declared_inside_a_spawn_body_is_rejected_after_the_spawn() {
        // Same shape as `set_target_inside_a_spawn_body_does_not_satisfy_the_
        // gate_after_the_spawn` above, for a plain `let`. A spawned task
        // shares the SAME `env` as its parent (`Arc::clone`, not a cloned
        // snapshot — see `runtime.rs`'s `Stmt::Spawn`), but runs as a
        // separately-scheduled tokio task, so a `let` inside `spawn { ... }`
        // is not guaranteed to have actually run by the time the statement
        // right after it executes.
        let strata = vec![Stratum {
            name: "S".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![
                Stmt::Spawn(vec![Stmt::Let("z".to_string(), Expr::Number(5.0))]),
                Stmt::Print(Expr::Variable("z".to_string())),
            ],
        }];
        let err = TypeChecker::new().check_program(&strata, &[]).unwrap_err();
        assert!(err.to_string().contains("Undefined variable: z"));
    }

    #[test]
    fn reassigning_a_pre_existing_variable_inside_if_while_for_spawn_still_works_after() {
        // The fixes above must not break the one case that's actually sound:
        // a variable declared BEFORE a conditional/decoupled block, only
        // reassigned (not re-`let`) inside it, keeps its type-checker entry
        // regardless of whether the block runs — `Stmt::Assign` never
        // changes a variable's recorded type, so restoring `vars` to its
        // pre-block snapshot loses nothing for a variable that was already
        // there. Mirrors the real bundled examples (`for_loop_demo.ax`,
        // `while_demo.ax`, `agent_mesh.ax`'s `bounded`), none of which
        // declare a NEW variable inside a conditional body and use it after.
        let strata = vec![Stratum {
            name: "R".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![
                Stmt::Let("total".to_string(), Expr::Number(0.0)),
                Stmt::If(
                    Box::new(Expr::Bool(true)),
                    vec![Stmt::Assign("total".to_string(), Expr::Number(1.0))],
                ),
                Stmt::For(
                    "i".to_string(),
                    Box::new(Expr::Number(0.0)),
                    Box::new(Expr::Number(2.0)),
                    vec![Stmt::Assign("total".to_string(), Expr::Number(2.0))],
                ),
                Stmt::Spawn(vec![Stmt::Assign("total".to_string(), Expr::Number(3.0))]),
                Stmt::Print(Expr::Variable("total".to_string())),
            ],
        }];
        TypeChecker::new().check_program(&strata, &[]).unwrap();
    }

    #[test]
    fn unary_minus_requires_a_number() {
        let strata = vec![Stratum {
            name: "S".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![Stmt::Let(
                "x".to_string(),
                Expr::Neg(Box::new(Expr::Bool(true))),
            )],
        }];
        let err = TypeChecker::new().check_program(&strata, &[]).unwrap_err();
        assert!(err.to_string().contains("requires a number"));
    }

    #[test]
    fn unary_not_requires_a_bool_and_types_as_bool() {
        let strata = vec![Stratum {
            name: "S".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![Stmt::Let(
                "x".to_string(),
                Expr::Not(Box::new(Expr::Bool(false))),
            )],
        }];
        TypeChecker::new().check_program(&strata, &[]).unwrap();

        let bad = vec![Stratum {
            name: "S".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![Stmt::Let(
                "x".to_string(),
                Expr::Not(Box::new(Expr::Number(1.0))),
            )],
        }];
        let err = TypeChecker::new().check_program(&bad, &[]).unwrap_err();
        assert!(err.to_string().contains("requires a bool"));
    }

    #[test]
    fn quantum_requirement_propagates_transitively_through_a_wrapper_function() {
        // `wrapper` doesn't itself use a quantum expression — it just calls
        // `make_qubit`, which does. The fixpoint closure over the call graph
        // must still mark `wrapper` as requiring quantum, or a Cpu-target
        // stratum could reach quantum ops through one extra layer of
        // indirection with no gate at all.
        let globals = vec![
            Stmt::Function(
                "make_qubit".to_string(),
                vec![],
                Type::Qubit,
                vec![Stmt::Return(Expr::Qubit)],
            ),
            Stmt::Function(
                "wrapper".to_string(),
                vec![],
                Type::Qubit,
                vec![Stmt::Return(Expr::Call("make_qubit".to_string(), vec![]))],
            ),
        ];
        let strata = vec![Stratum {
            name: "Q".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![Stmt::Let(
                "q".to_string(),
                Expr::Call("wrapper".to_string(), vec![]),
            )],
        }];
        let err = TypeChecker::new().check_program(&strata, &globals).unwrap_err();
        assert!(err.to_string().contains("requires `with target quantum`"));
    }

    #[test]
    fn stdlib_metrics_and_channel_calls_are_typed() {
        let strata = vec![Stratum {
            name: "Inspector".to_string(),
            period_ms: None,
            inputs: vec![("events".to_string(), Type::Bool)],
            outputs: vec![("events".to_string(), Type::Bool)],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![
                Stmt::Let("cycles".to_string(), Expr::Call("cycle_count".to_string(), vec![])),
                Stmt::Let("name".to_string(), Expr::Call("stratum_name".to_string(), vec![])),
                Stmt::Let(
                    "depth".to_string(),
                    Expr::Call(
                        "channel_depth".to_string(),
                        vec![Expr::StringLit("events".to_string())],
                    ),
                ),
            ],
        }];
        TypeChecker::new().check_program(&strata, &[]).unwrap();
    }

    #[test]
    fn stdlib_channel_calls_require_string_argument() {
        let strata = vec![Stratum {
            name: "Inspector".to_string(),
            period_ms: None,
            inputs: vec![("events".to_string(), Type::Bool)],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![Stmt::Let(
                "depth".to_string(),
                Expr::Call("channel_depth".to_string(), vec![Expr::Number(1.0)]),
            )],
        }];
        let err = TypeChecker::new().check_program(&strata, &[]).unwrap_err();
        assert!(err.to_string().contains("expects String"));
    }

    #[test]
    fn quantum_stdlib_is_typed() {
        let strata = vec![Stratum {
            name: "QuantumInspector".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![
                Stmt::Let("pair".to_string(), Expr::Call("bell_pair".to_string(), vec![])),
                Stmt::Let(
                    "size".to_string(),
                    Expr::Call(
                        "qubit_register_size".to_string(),
                        vec![Expr::Index(
                            Box::new(Expr::Variable("pair".to_string())),
                            Box::new(Expr::Number(0.0)),
                        )],
                    ),
                ),
                Stmt::Let(
                    "probs".to_string(),
                    Expr::Call(
                        "qubit_probabilities".to_string(),
                        vec![Expr::Index(
                            Box::new(Expr::Variable("pair".to_string())),
                            Box::new(Expr::Number(1.0)),
                        )],
                    ),
                ),
            ],
        }];
        TypeChecker::new().check_program(&strata, &[]).unwrap();
    }

    #[test]
    fn quantum_stdlib_rejects_non_qubit_arguments() {
        let strata = vec![Stratum {
            name: "QuantumInspector".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![Stmt::Let(
                "size".to_string(),
                Expr::Call("qubit_register_size".to_string(), vec![Expr::Number(1.0)]),
            )],
        }];
        let err = TypeChecker::new().check_program(&strata, &[]).unwrap_err();
        assert!(err.to_string().contains("expects Qubit"));
    }


    #[test]
    fn orchestration_stdlib_is_typed() {
        let strata = vec![Stratum {
            name: "Control".to_string(),
            period_ms: None,
            inputs: vec![("events".to_string(), Type::Bool)],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![
                Stmt::Let("has_data".to_string(), Expr::Call("channel_has_data".to_string(), vec![Expr::StringLit("events".to_string())])),
                Stmt::Let("timed".to_string(), Expr::Call("timeout_enabled".to_string(), vec![])),
                Stmt::Let("policy".to_string(), Expr::Call("restart_policy_name".to_string(), vec![])),
                Stmt::Let("bounded".to_string(), Expr::Call("clamp".to_string(), vec![Expr::Number(5.0), Expr::Number(0.0), Expr::Number(10.0)])),
                Stmt::Let("m".to_string(), Expr::Call("max".to_string(), vec![Expr::Number(1.0), Expr::Number(2.0)])),
            ],
        }];
        TypeChecker::new().check_program(&strata, &[]).unwrap();
    }

    #[test]
    fn orchestration_stdlib_rejects_wrong_arguments() {
        let strata = vec![Stratum {
            name: "Control".to_string(),
            period_ms: None,
            inputs: vec![],
            outputs: vec![],
            target: Target::Cpu,
            channel_policies: std::collections::HashMap::new(),
            body: vec![Stmt::Let(
                "oops".to_string(),
                Expr::Call("clamp".to_string(), vec![Expr::Bool(true), Expr::Number(0.0), Expr::Number(1.0)]),
            )],
        }];
        let err = TypeChecker::new().check_program(&strata, &[]).unwrap_err();
        assert!(err.to_string().contains("expects Number") || err.to_string().contains("expected Number"));
    }

}
