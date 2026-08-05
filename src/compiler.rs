//! Compilateur / parseur de surface Axiom.

use crate::ast::*;
use crate::error::{Error, Result};
use crate::type_checker::TypeChecker;

/// Position of a standalone assignment `=` in a line — one that is not part of a
/// comparison operator (`==`, `!=`, `<=`, `>=`). Routing on a bare `contains('=')`
/// used to send comparison expressions like `x >= 100` into parse_assign, which
/// split at the `=` inside `>=` and produced an assignment to the garbage name `x >`.
///
/// Quote-aware for the same reason `occurrences_outside_strings` exists: this
/// function is also used by `parse_statement` itself to decide whether an
/// otherwise-unrecognized line is an assignment at all, so any bare expression
/// statement (in particular a function body's tail expression, promoted to an
/// implicit `return`) whose text happens to contain a string literal with an
/// unescaped `=` inside it used to be misdetected as an assignment — e.g. a
/// function ending in the single line `"status = ok"` (a plain string, meant as
/// its implicit return value) was routed into `parse_assign`, which then tried
/// to use everything before that `=` (including the opening quote) as the
/// target name and failed with a confusing `Invalid assignment target name:
/// '"status'` instead of compiling. Same escape/quote-toggle scan as
/// `occurrences_outside_strings`, char-based rather than byte-based so a
/// multi-byte UTF-8 character never gets split mid-character by the
/// backslash-escape skip.
fn find_assign_eq(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut in_string = false;
    let mut chars = line.char_indices().peekable();
    while let Some((i, ch)) = chars.next() {
        if in_string && ch == '\\' {
            chars.next();
            continue;
        }
        if ch == '"' {
            in_string = !in_string;
            continue;
        }
        if in_string {
            continue;
        }
        if ch == '='
            && (i == 0 || !matches!(bytes[i - 1], b'<' | b'>' | b'!' | b'='))
            && bytes.get(i + 1) != Some(&b'=')
        {
            return Some(i);
        }
    }
    None
}

/// Rejects binder/assignment names that are not plain identifiers. Repeated-keyword
/// typos like `let let x = 1` used to bind the residue as a garbage variable name
/// (`let x`) instead of erroring at parse time.
/// Every byte offset in `haystack` where `needle` starts, ignoring any match
/// that falls inside a `"..."` string literal (quotes toggle a running
/// in-string flag via one forward scan). Used for `try`/`catch`/`finally`
/// splitting: `try_expr`/`catch_expr` are arbitrary expressions that may
/// themselves contain a string literal whose contents happen to include the
/// separator text — e.g. `try " catch " catch h finally { }` — which a plain
/// `str::split_once`/`rsplit_once` can't tell apart from the real delimiter.
fn occurrences_outside_strings(haystack: &str, needle: &str) -> Vec<usize> {
    let mut in_string = false;
    let mut out = Vec::new();
    let mut chars = haystack.char_indices().peekable();
    while let Some((i, ch)) = chars.next() {
        // A backslash inside a string escapes the next character — in
        // particular `\"` must not end the string early, or the same
        // string-literal-confusion bug this function exists to avoid would
        // resurface for strings using the escape mechanism.
        if in_string && ch == '\\' {
            chars.next();
            continue;
        }
        if ch == '"' {
            in_string = !in_string;
            continue;
        }
        if !in_string && haystack[i..].starts_with(needle) {
            out.push(i);
        }
    }
    out
}

/// Quote-aware `str::split_once`: splits on the first occurrence of `needle`
/// that isn't inside a `"..."` string literal. `try`/`catch`/`finally` got
/// this treatment when the same string-literal-confusion bug was first
/// found there, but it was never propagated to the other constructs that
/// split an arbitrary expression away from a fixed keyword/brace the same
/// way (`if`/`while`/`for`/`parfor`'s ` {`, `for`/`parfor`'s `..` range
/// separator, `meta when`'s ` rewrite {`) — found by a fresh, complete
/// re-read of this file. A condition as ordinary as `if "a" == " { " { ... }`
/// used to split inside the string literal itself, failing with a
/// misleading "Inline block bodies are not supported" instead of parsing
/// correctly.
fn split_once_outside_strings<'a>(haystack: &'a str, needle: &str) -> Option<(&'a str, &'a str)> {
    let idx = *occurrences_outside_strings(haystack, needle).first()?;
    Some((&haystack[..idx], &haystack[idx + needle.len()..]))
}

/// Identifiers intercepted unconditionally by `parse_identifier_expr`'s builtin
/// match arms, regardless of what (if anything) is actually declared under
/// that name. A `fn h(x: number) -> number {...}` used to parse without
/// complaint — but every call site `h(x)` still parsed as `Expr::H` (the
/// Hadamard gate), never `Expr::Call("h", ...)`, leaving the declared function
/// permanently uncallable with no diagnostic pointing at why. Same story for a
/// `let`/`receive`/loop-variable named `h`: it could be declared, then never
/// referenced as an expression again.
const RESERVED_IDENTIFIERS: &[&str] = &["true", "false", "qubit", "h", "measure", "try", "cnot"];

fn validate_identifier(name: &str, what: &str) -> Result<()> {
    let mut chars = name.chars();
    let valid = matches!(chars.next(), Some(c) if c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || c == '_');
    if !valid {
        return Err(Error::Parse(format!("Invalid {} name: '{}'", what, name)));
    }
    if RESERVED_IDENTIFIERS.contains(&name) {
        return Err(Error::Parse(format!(
            "'{}' is a reserved word and cannot be used as a {} name",
            name, what
        )));
    }
    Ok(())
}

/// Rejects non-comment text after the opening `{` of a block header. The parser is
/// line-oriented: `for i in 0..3 { print i }` used to silently drop `print i }` and
/// then swallow the following lines into the loop body until an unrelated `}`.
fn reject_inline_body(tail: &str, construct: &str) -> Result<()> {
    let tail = tail.trim();
    if tail.is_empty() || tail.starts_with("//") {
        Ok(())
    } else {
        Err(Error::Parse(format!(
            "Inline block bodies are not supported in {}; move '{}' to its own line inside the block",
            construct, tail
        )))
    }
}

// These limits exist for the same reason `runtime.rs`'s MAX_CALL_DEPTH does:
// recursive descent has no natural bound on maliciously (or just accidentally)
// deep input. `((((((...1...))))))`, `[[[[...1...]]]]`, `if { if { if { ... }
// } }`, and `list<list<list<...>>>` each stack-overflowed a release build
// before these existed — found by fuzzing under AddressSanitizer (see
// FUZZING.md). 64 is deliberately far below any depth a real program needs:
// an initial cap of 256 still overflowed the stack under ASan instrumentation
// (its redzone bookkeeping inflates every stack frame well past a plain
// build's), so the margin here is chosen to survive that, not just a plain
// release build.
const MAX_EXPR_DEPTH: usize = 64;
const MAX_BLOCK_DEPTH: usize = 64;
const MAX_TYPE_DEPTH: usize = 64;

pub struct Compiler {
    lines: Vec<String>,
    pos: usize,
    expr_depth: std::cell::Cell<usize>,
    block_depth: usize,
    type_depth: std::cell::Cell<usize>,
}

impl Compiler {
    pub fn new(source: &str) -> Self {
        let lines = source.lines().map(|line| line.to_string()).collect();
        Self {
            lines,
            pos: 0,
            expr_depth: std::cell::Cell::new(0),
            block_depth: 0,
            type_depth: std::cell::Cell::new(0),
        }
    }

    pub fn compile(&mut self) -> Result<(Vec<Stratum>, Vec<Stmt>)> {
        let mut strata = Vec::new();
        let mut globals = Vec::new();

        while self.pos < self.lines.len() {
            let line = self.current_trimmed();
            if line.is_empty() || line.starts_with("//") {
                self.pos += 1;
                continue;
            }

            if line.starts_with("stratum ") {
                strata.push(self.parse_stratum()?);
                continue;
            }

            if line.starts_with("fn ") {
                if let Some(stmt) = self.parse_function_stmt(&line)? {
                    globals.push(stmt);
                }
                continue;
            }

            if line.starts_with("struct ") {
                if let Some(stmt) = self.parse_struct(&line)? {
                    globals.push(stmt);
                }
                continue;
            }

            // Same principle as parse_statement: silently discarding source is the
            // one thing the parser must not do — a typo'd header like `stratm Main {`
            // used to compile clean to an empty program.
            return Err(Error::Parse(format!(
                "Unrecognized top-level declaration: {}",
                line
            )));
        }

        let mut checker = TypeChecker::new();
        checker.check_program(&strata, &globals)?;
        Ok((strata, globals))
    }

    #[allow(dead_code)]
    pub fn parse_single_statement(&mut self, line: &str) -> Result<Option<Stmt>> {
        self.parse_statement(line, BlockKind::Normal)
    }

    fn parse_stratum(&mut self) -> Result<Stratum> {
        let line = self.current_trimmed();
        let rest = line
            .strip_prefix("stratum ")
            .ok_or_else(|| Error::Parse("Expected stratum declaration".to_string()))?;

        // Two spellings are accepted, and the header means the same in both:
        //
        //     stratum X                 stratum X {
        //     with period 100 ms            with period 100 ms
        //     output c: number              output c: number
        //     {                             {
        //         ...body...                    ...body...
        //     }                             }
        //                               }
        //
        // The braced spelling used to short-circuit header parsing entirely, so every
        // `with period` / `with target` / `input` / `output` written inside it was
        // silently discarded — the whole `examples/basic/` track was affected.
        let mut brace_wrapped = false;
        let name = if let Some((name, after_brace)) = rest.split_once('{') {
            let trailing = after_brace.trim();
            if !trailing.is_empty() && !trailing.starts_with("//") {
                return Err(Error::Parse(format!(
                    "Unexpected text after '{{' on stratum declaration line: {}",
                    trailing
                )));
            }
            brace_wrapped = true;
            name.trim().to_string()
        } else {
            rest.trim().to_string()
        };

        if name.is_empty() {
            return Err(Error::Parse("Invalid stratum declaration".to_string()));
        }
        self.pos += 1;

        let mut period_ms = None;
        let mut inputs = Vec::new();
        let mut outputs = Vec::new();
        let mut target = Target::default();
        let mut channel_policies = std::collections::HashMap::new();

        let mut body_open = false;
        while self.pos < self.lines.len() {
            let line = self.current_trimmed();
            if line == "{" {
                body_open = true;
                self.pos += 1;
                break;
            }
            if line.starts_with("with period ") {
                period_ms = Some(self.parse_period_value(&line)?);
                self.pos += 1;
                continue;
            }
            if line.starts_with("with target ") {
                target = self.parse_target_word(line.strip_prefix("with target ").unwrap_or(&line).trim())?;
                self.pos += 1;
                continue;
            }
            if line.starts_with("input ") {
                let (name, ty, policy) = self.parse_channel_decl(line.strip_prefix("input ").unwrap_or(&line).trim())?;
                if let Some(policy) = policy {
                    channel_policies.insert(name.clone(), policy);
                }
                inputs.push((name, ty));
                self.pos += 1;
                continue;
            }
            if line.starts_with("output ") {
                let (name, ty, policy) = self.parse_channel_decl(line.strip_prefix("output ").unwrap_or(&line).trim())?;
                if let Some(policy) = policy {
                    channel_policies.insert(name.clone(), policy);
                }
                outputs.push((name, ty));
                self.pos += 1;
                continue;
            }
            if line.is_empty() || line.starts_with("//") {
                self.pos += 1;
                continue;
            }
            if brace_wrapped {
                // `stratum X {` whose body starts immediately, with no inner `{`:
                // the brace already consumed on the declaration line opens the body.
                body_open = true;
                brace_wrapped = false;
                break;
            }
            return Err(Error::Parse(format!(
                "Unexpected line in stratum header: {}",
                line
            )));
        }

        if !body_open {
            return Err(Error::Parse("Expected '{' after stratum declaration".to_string()));
        }

        let body = self.read_block(BlockKind::Normal)?;

        if brace_wrapped {
            // Consume the brace opened by the `stratum X {` line itself.
            if self.pos < self.lines.len() && self.current_trimmed() == "}" {
                self.pos += 1;
            } else {
                return Err(Error::Parse(format!(
                    "Expected '}}' to close stratum '{}'",
                    name
                )));
            }
        }

        Ok(Stratum {
            name,
            period_ms,
            inputs,
            outputs,
            target,
            channel_policies,
            body,
        })
    }

    fn parse_statement(&mut self, line: &str, kind: BlockKind) -> Result<Option<Stmt>> {
        let line = line.trim();
        if line.is_empty() || line.starts_with("//") {
            return Ok(None);
        }

        if line.starts_with("let ") {
            return self.parse_let(line);
        }
        if line.starts_with("print ") {
            return self.parse_print(line);
        }
        if line.starts_with("return ") {
            return self.parse_return(line);
        }
        if line.starts_with("for ") {
            return self.parse_for(line, kind);
        }
        if line.starts_with("parfor ") {
            return self.parse_parfor(line, kind);
        }
        if line.starts_with("while ") {
            return self.parse_while(line, kind);
        }
        if line.starts_with("if ") {
            return self.parse_if(line, kind);
        }
        if line.starts_with("send ") {
            return self.parse_send(line);
        }
        if line.starts_with("receive ") {
            return self.parse_receive(line);
        }
        if line.starts_with("meta when ") {
            return self.parse_meta(line, kind);
        }
        if line.starts_with("set_period ") {
            return self.parse_set_period(line);
        }
        if line.starts_with("gpu_kernel ") {
            return self.parse_gpu_kernel(line);
        }
        if line.starts_with("fn ") {
            return self.parse_function_stmt(line);
        }
        if line.starts_with("struct ") {
            return self.parse_struct(line);
        }
        if line.starts_with("try ") {
            return self.parse_try(line, kind);
        }
        if line.starts_with("set_target ") {
            return self.parse_set_target(line);
        }
        if line.starts_with("spawn ") {
            return self.parse_spawn(line, kind);
        }
        if line.starts_with("quantum ") {
            return self.parse_quantum(line, kind);
        }
        if find_assign_eq(line).is_some() {
            return self.parse_assign(line);
        }
        if kind == BlockKind::Function {
            let expr = self.parse_expr(line)?;
            return Ok(Some(Stmt::Return(expr)));
        }
        // Anything unrecognized used to be silently dropped, which meant a typo
        // (`prnt x`) or a misplaced declaration (`output c: number` inside a body)
        // compiled clean and did nothing at runtime. For a language whose selling
        // point is `axiom check` catching problems statically, silently discarding
        // statements is the one thing the parser must not do.
        Err(Error::Parse(format!("Unrecognized statement: {}", line)))
    }

    fn parse_let(&self, line: &str) -> Result<Option<Stmt>> {
        let rest = line.strip_prefix("let ").unwrap_or(line).trim();
        let index = find_assign_eq(rest)
            .ok_or_else(|| Error::Parse("Invalid let statement".to_string()))?;
        let (var, expr) = (rest[..index].trim(), rest[index + 1..].trim());
        validate_identifier(var, "variable")?;
        Ok(Some(Stmt::Let(
            var.to_string(),
            self.parse_expr(expr)?,
        )))
    }

    fn parse_print(&self, line: &str) -> Result<Option<Stmt>> {
        Ok(Some(Stmt::Print(self.parse_expr(
            line.strip_prefix("print ").unwrap_or(line).trim(),
        )?)))
    }

    fn parse_return(&self, line: &str) -> Result<Option<Stmt>> {
        Ok(Some(Stmt::Return(self.parse_expr(
            line.strip_prefix("return ").unwrap_or(line).trim(),
        )?)))
    }

    fn parse_assign(&self, line: &str) -> Result<Option<Stmt>> {
        // Split at the standalone `=` found by find_assign_eq, not the first `=`,
        // so comparison operators inside the right-hand side stay intact.
        let index = find_assign_eq(line)
            .ok_or_else(|| Error::Parse("Invalid assignment".to_string()))?;
        let (var, expr) = (&line[..index], &line[index + 1..]);
        let var = var.trim();
        validate_identifier(var, "assignment target")?;
        Ok(Some(Stmt::Assign(
            var.to_string(),
            self.parse_expr(expr.trim())?,
        )))
    }

    fn parse_for(&mut self, line: &str, kind: BlockKind) -> Result<Option<Stmt>> {
        let after = line.strip_prefix("for ").unwrap_or(line).trim();
        let (var, rest) = after
            .split_once(" in ")
            .ok_or_else(|| Error::Parse("Invalid for statement".to_string()))?;
        let (range, tail) = split_once_outside_strings(rest, " {")
            .ok_or_else(|| Error::Parse("Expected '{' in for statement".to_string()))?;
        reject_inline_body(tail, "a for loop")?;
        let (start, end) = split_once_outside_strings(range, "..")
            .ok_or_else(|| Error::Parse("Invalid for range".to_string()))?;
        let var = var.trim();
        validate_identifier(var, "loop variable")?;
        self.pos += 1;
        let body = self.read_block(kind)?;
        Ok(Some(Stmt::For(
            var.to_string(),
            Box::new(self.parse_expr(start.trim())?),
            Box::new(self.parse_expr(end.trim())?),
            body,
        )))
    }

    fn parse_parfor(&mut self, line: &str, kind: BlockKind) -> Result<Option<Stmt>> {
        let after = line.strip_prefix("parfor ").unwrap_or(line).trim();
        let (var, rest) = after
            .split_once(" in ")
            .ok_or_else(|| Error::Parse("Invalid parfor statement".to_string()))?;
        let (range, tail) = split_once_outside_strings(rest, " {")
            .ok_or_else(|| Error::Parse("Expected '{' in parfor statement".to_string()))?;
        reject_inline_body(tail, "a parfor loop")?;
        let (start, end) = split_once_outside_strings(range, "..")
            .ok_or_else(|| Error::Parse("Invalid parfor range".to_string()))?;
        let var = var.trim();
        validate_identifier(var, "loop variable")?;
        self.pos += 1;
        let body = self.read_block(kind)?;
        Ok(Some(Stmt::ParFor(
            var.to_string(),
            Box::new(self.parse_expr(start.trim())?),
            Box::new(self.parse_expr(end.trim())?),
            body,
        )))
    }

    fn parse_while(&mut self, line: &str, kind: BlockKind) -> Result<Option<Stmt>> {
        let after = line.strip_prefix("while ").unwrap_or(line).trim();
        let (cond, tail) = split_once_outside_strings(after, " {")
            .ok_or_else(|| Error::Parse("Invalid while statement".to_string()))?;
        reject_inline_body(tail, "a while loop")?;
        self.pos += 1;
        let body = self.read_block(kind)?;
        Ok(Some(Stmt::While(Box::new(self.parse_expr(cond.trim())?), body)))
    }

    fn parse_if(&mut self, line: &str, kind: BlockKind) -> Result<Option<Stmt>> {
        let after = line.strip_prefix("if ").unwrap_or(line).trim();
        let (cond, tail) = split_once_outside_strings(after, " {")
            .ok_or_else(|| Error::Parse("Invalid if statement".to_string()))?;
        reject_inline_body(tail, "an if block")?;
        self.pos += 1;
        let body = self.read_block(kind)?;
        Ok(Some(Stmt::If(Box::new(self.parse_expr(cond.trim())?), body)))
    }

    fn parse_send(&self, line: &str) -> Result<Option<Stmt>> {
        let rest = line.strip_prefix("send ").unwrap_or(line).trim();
        // rsplit: the channel operand is always a bare name (identifier or tcp://
        // URL, no spaces), so the LAST " to " is the true separator; the payload is
        // an expression whose string literals may legitimately contain " to ".
        let (value, channel) = rest
            .rsplit_once(" to ")
            .ok_or_else(|| Error::Parse("Invalid send statement".to_string()))?;
        Ok(Some(Stmt::Send(
            channel.trim().to_string(),
            self.parse_expr(value.trim())?,
        )))
    }

    fn parse_receive(&self, line: &str) -> Result<Option<Stmt>> {
        let rest = line.strip_prefix("receive ").unwrap_or(line).trim();
        let (var, channel) = rest
            .split_once(" from ")
            .ok_or_else(|| Error::Parse("Invalid receive statement".to_string()))?;
        let var = var.trim();
        validate_identifier(var, "receive target")?;
        Ok(Some(Stmt::Receive(
            var.to_string(),
            channel.trim().to_string(),
        )))
    }

    fn parse_meta(&mut self, line: &str, kind: BlockKind) -> Result<Option<Stmt>> {
        let rest = line.strip_prefix("meta when ").unwrap_or(line).trim();
        let (cond, tail) = split_once_outside_strings(rest, " rewrite {")
            .ok_or_else(|| Error::Parse("Invalid meta statement".to_string()))?;
        reject_inline_body(tail, "a meta block")?;
        self.pos += 1;
        let body = self.read_block(kind)?;
        Ok(Some(Stmt::Meta(Box::new(self.parse_expr(cond.trim())?), body)))
    }

    fn parse_set_period(&self, line: &str) -> Result<Option<Stmt>> {
        Ok(Some(Stmt::SetPeriod(self.parse_expr(
            line.strip_prefix("set_period ").unwrap_or(line).trim(),
        )?)))
    }

    fn parse_gpu_kernel(&self, line: &str) -> Result<Option<Stmt>> {
        let rest = line.strip_prefix("gpu_kernel ").unwrap_or(line).trim();
        // Quote-aware: the kernel name is itself a quoted string, so a name
        // containing '(' (unusual, but not rejected anywhere else) must not
        // be confused with the argument list's opening paren.
        let (kernel_name, args_part) = split_once_outside_strings(rest, "(")
            .ok_or_else(|| Error::Parse("Invalid gpu_kernel statement".to_string()))?;
        let kernel_name = kernel_name.trim().trim_matches('"').to_string();
        // Use the real call-argument parser: the old trim-all-parens + split-on-comma
        // approach rejected or misparsed nested calls like k(a, g(b, c)).
        let (args, end_pos) = self.parse_call_args(args_part, 0)?;
        let trailing = args_part[end_pos..].trim();
        if !trailing.is_empty() && !trailing.starts_with("//") {
            return Err(Error::Parse(format!(
                "Unexpected trailing tokens after gpu_kernel arguments: {}",
                trailing
            )));
        }
        Ok(Some(Stmt::GpuKernel(kernel_name, args)))
    }

    fn parse_function_stmt(&mut self, line: &str) -> Result<Option<Stmt>> {
        let rest = line.strip_prefix("fn ").unwrap_or(line).trim();
        let (name_and_params, ret_and_body) = rest
            .split_once(" -> ")
            .ok_or_else(|| Error::Parse("Invalid function definition".to_string()))?;
        let (name, params_str) = name_and_params
            .split_once('(')
            .ok_or_else(|| Error::Parse("Invalid function signature".to_string()))?;
        let name = name.trim();
        // Unlike let/assign/receive/loop-variable names, a function name was
        // never run through validate_identifier — `fn my func(...)` parsed
        // cleanly with the name "my func" (a space inside it), silently
        // producing a function that no call site can ever reference (call
        // parsing can't produce a name containing a space).
        validate_identifier(name, "function")?;

        let params_str = params_str.trim_end_matches(')').trim();
        let mut seen_params: std::collections::HashSet<String> = std::collections::HashSet::new();
        let params = if params_str.is_empty() {
            Vec::new()
        } else {
            params_str
                .split(',')
                .map(|param| {
                    let (param_name, ty) = param.split_once(':').ok_or_else(|| {
                        Error::Parse(format!("Invalid parameter declaration: {}", param))
                    })?;
                    let param_name = param_name.trim();
                    validate_identifier(param_name, "parameter")?;
                    if !seen_params.insert(param_name.to_string()) {
                        return Err(Error::Parse(format!(
                            "Duplicate parameter name '{}' in function '{}'",
                            param_name, name
                        )));
                    }
                    Ok((param_name.to_string(), self.parse_type_name(ty.trim())?))
                })
                .collect::<Result<Vec<_>>>()?
        };

        let (ret_type_str, body_inline) = if let Some((ret_type, tail)) = ret_and_body.split_once('{') {
            reject_inline_body(tail, "a function body")?;
            (ret_type.trim(), true)
        } else {
            (ret_and_body.trim(), false)
        };
        let ret_type = self.parse_type_name(ret_type_str)?;

        if !body_inline {
            return Err(Error::Parse("Expected '{' after function signature".to_string()));
        }

        self.pos += 1;
        let body = self.read_block(BlockKind::Function)?;
        Ok(Some(Stmt::Function(
            name.trim().to_string(),
            params,
            ret_type,
            body,
        )))
    }

    fn parse_struct(&mut self, line: &str) -> Result<Option<Stmt>> {
        let rest = line.strip_prefix("struct ").unwrap_or(line).trim();
        let (name, after_brace) = rest
            .split_once('{')
            .ok_or_else(|| Error::Parse("Invalid struct definition".to_string()))?;
        let name = name.trim();
        validate_identifier(name, "struct")?;
        reject_inline_body(after_brace, "a struct definition")?;
        self.pos += 1;
        let mut fields = Vec::new();
        let mut closed = false;
        let mut seen_fields: std::collections::HashSet<String> = std::collections::HashSet::new();

        while self.pos < self.lines.len() {
            let line = self.current_trimmed();
            if line == "}" {
                self.pos += 1;
                closed = true;
                break;
            }
            if line.is_empty() || line.starts_with("//") {
                self.pos += 1;
                continue;
            }
            let line = line.trim_end_matches(',');
            let (field_name, field_ty) = line
                .split_once(':')
                .ok_or_else(|| Error::Parse(format!("Invalid field declaration: {}", line)))?;
            let field_name = field_name.trim();
            validate_identifier(field_name, "field")?;
            if !seen_fields.insert(field_name.to_string()) {
                return Err(Error::Parse(format!(
                    "Duplicate field name '{}' in struct '{}'",
                    field_name, name
                )));
            }
            fields.push((field_name.to_string(), self.parse_type_name(field_ty.trim())?));
            self.pos += 1;
        }

        if !closed {
            return Err(Error::Parse(format!(
                "Unterminated struct '{}': missing '}}'",
                name
            )));
        }
        Ok(Some(Stmt::Struct(name.to_string(), fields)))
    }

    fn parse_try(&mut self, line: &str, kind: BlockKind) -> Result<Option<Stmt>> {
        let after_try = line.strip_prefix("try ").unwrap_or(line).trim();
        // Quote-aware, not a plain split_once: try_expr can be an arbitrary
        // expression, so a string literal inside it (e.g. `try " catch " catch
        // h finally { }`) must not be mistaken for the real ` catch `
        // separator. The first occurrence *outside* any string is the real one
        // (try_expr can't legally contain a bare, unquoted ` catch `).
        let catch_idx = *occurrences_outside_strings(after_try, " catch ")
            .first()
            .ok_or_else(|| Error::Parse("Invalid try/catch/finally statement".to_string()))?;
        let try_expr = &after_try[..catch_idx];
        let rest = &after_try[catch_idx + " catch ".len()..];
        // Same reasoning for catch_expr vs. ` finally `, but the LAST occurrence
        // outside any string — mirroring the old rsplit_once's intent.
        let finally_idx = *occurrences_outside_strings(rest, " finally ")
            .last()
            .ok_or_else(|| Error::Parse("Invalid try/catch/finally statement".to_string()))?;
        let catch_expr = &rest[..finally_idx];
        let finally_tail = &rest[finally_idx + " finally ".len()..];
        let finally_tail = finally_tail.trim();
        let after_brace = finally_tail
            .strip_prefix('{')
            .ok_or_else(|| Error::Parse("Expected '{' after 'finally'".to_string()))?;
        reject_inline_body(after_brace, "a finally block")?;
        self.pos += 1;
        let body = self.read_block(kind)?;
        Ok(Some(Stmt::TryCatch(
            Box::new(self.parse_expr(try_expr.trim())?),
            Box::new(self.parse_expr(catch_expr.trim())?),
            body,
        )))
    }

    fn parse_set_target(&self, line: &str) -> Result<Option<Stmt>> {
        Ok(Some(Stmt::SetTarget(self.parse_target_word(
            line.strip_prefix("set_target ").unwrap_or(line).trim(),
        )?)))
    }

    fn parse_spawn(&mut self, line: &str, kind: BlockKind) -> Result<Option<Stmt>> {
        let (_, tail) = line
            .split_once('{')
            .ok_or_else(|| Error::Parse("Invalid spawn block".to_string()))?;
        reject_inline_body(tail, "a spawn block")?;
        self.pos += 1;
        let body = self.read_block(kind)?;
        Ok(Some(Stmt::Spawn(body)))
    }

    fn parse_quantum(&mut self, line: &str, kind: BlockKind) -> Result<Option<Stmt>> {
        let (_, tail) = line
            .split_once('{')
            .ok_or_else(|| Error::Parse("Invalid quantum block".to_string()))?;
        reject_inline_body(tail, "a quantum block")?;
        self.pos += 1;
        let body = self.read_block(kind)?;
        Ok(Some(Stmt::QuantumCircuit(body)))
    }

    fn read_block(&mut self, kind: BlockKind) -> Result<Vec<Stmt>> {
        self.block_depth += 1;
        if self.block_depth > MAX_BLOCK_DEPTH {
            self.block_depth -= 1;
            return Err(Error::Parse(format!(
                "Blocks nested too deeply (limit {})",
                MAX_BLOCK_DEPTH
            )));
        }
        let result = self.read_block_inner(kind);
        self.block_depth -= 1;
        result
    }

    fn read_block_inner(&mut self, kind: BlockKind) -> Result<Vec<Stmt>> {
        let mut body = Vec::new();
        // A bare expression in a function block is an implicit return, but only in
        // tail position: `log(x)` mid-body used to silently become a Return that
        // skipped the rest of the function. Track the pending implicit return and
        // reject anything that follows it in the same block. Nested if/while bodies
        // get their own read_block call, so `if cond { value }` keeps working.
        let mut implicit_return_line: Option<String> = None;
        while self.pos < self.lines.len() {
            let line = self.current_trimmed();
            if line == "}" {
                self.pos += 1;
                return Ok(body);
            }

            let start_pos = self.pos;
            if let Some(stmt) = self.parse_statement(&line, kind)? {
                if let Some(previous) = implicit_return_line.take() {
                    return Err(Error::Parse(format!(
                        "Bare expression is only valid as the final statement of a block (implicit return): {}",
                        previous
                    )));
                }
                if kind == BlockKind::Function
                    && matches!(stmt, Stmt::Return(_))
                    && !line.starts_with("return ")
                    && line != "return"
                {
                    implicit_return_line = Some(line.clone());
                }
                body.push(stmt);
            }

            if self.pos == start_pos {
                self.pos += 1;
            }
        }
        // Reaching EOF without the closing '}' used to be silently accepted.
        Err(Error::Parse("Missing '}' before end of file".to_string()))
    }

    fn parse_expr(&self, s: &str) -> Result<Expr> {
        let (expr, pos) = self.parse_expr_with_pos(s, 0)?;
        let rest = s[pos..].trim();
        if !rest.is_empty() && !rest.starts_with("//") {
            return Err(Error::Parse(format!(
                "Unexpected trailing tokens in expression: {}",
                rest
            )));
        }
        Ok(expr)
    }

    fn parse_expr_with_pos(&self, s: &str, pos: usize) -> Result<(Expr, usize)> {
        let depth = self.expr_depth.get() + 1;
        if depth > MAX_EXPR_DEPTH {
            return Err(Error::Parse(format!(
                "Expression nested too deeply (limit {})",
                MAX_EXPR_DEPTH
            )));
        }
        self.expr_depth.set(depth);
        let result = self.parse_comparison_with_pos(s, self.skip_ws(s, pos));
        self.expr_depth.set(depth - 1);
        result
    }

    fn parse_comparison_with_pos(&self, s: &str, pos: usize) -> Result<(Expr, usize)> {
        let (left, pos) = self.parse_additive_with_pos(s, pos)?;
        let pos = self.skip_ws(s, pos);
        let rest = &s[pos..];
        let op = if rest.starts_with(">=") {
            Some((BinOp::Ge, 2))
        } else if rest.starts_with("<=") {
            Some((BinOp::Le, 2))
        } else if rest.starts_with("==") {
            Some((BinOp::Eq, 2))
        } else if rest.starts_with("!=") {
            Some((BinOp::Ne, 2))
        } else if rest.starts_with('>') {
            Some((BinOp::Gt, 1))
        } else if rest.starts_with('<') {
            Some((BinOp::Lt, 1))
        } else {
            None
        };

        if let Some((op, len)) = op {
            let (right, new_pos) = self.parse_additive_with_pos(s, pos + len)?;
            Ok((Expr::BinaryOp(Box::new(left), op, Box::new(right)), new_pos))
        } else {
            Ok((left, pos))
        }
    }

    fn parse_additive_with_pos(&self, s: &str, pos: usize) -> Result<(Expr, usize)> {
        let (mut left, mut pos) = self.parse_multiplicative_with_pos(s, pos)?;
        loop {
            pos = self.skip_ws(s, pos);
            let next = s[pos..].chars().next();
            match next {
                Some('+') => {
                    let (right, new_pos) = self.parse_multiplicative_with_pos(s, pos + 1)?;
                    left = Expr::BinaryOp(Box::new(left), BinOp::Add, Box::new(right));
                    pos = new_pos;
                }
                Some('-') => {
                    let (right, new_pos) = self.parse_multiplicative_with_pos(s, pos + 1)?;
                    left = Expr::BinaryOp(Box::new(left), BinOp::Sub, Box::new(right));
                    pos = new_pos;
                }
                _ => break,
            }
        }
        Ok((left, pos))
    }

    fn parse_multiplicative_with_pos(&self, s: &str, pos: usize) -> Result<(Expr, usize)> {
        let (mut left, mut pos) = self.parse_unary_with_pos(s, pos)?;
        loop {
            pos = self.skip_ws(s, pos);
            let next = s[pos..].chars().next();
            match next {
                Some('*') => {
                    let (right, new_pos) = self.parse_unary_with_pos(s, pos + 1)?;
                    left = Expr::BinaryOp(Box::new(left), BinOp::Mul, Box::new(right));
                    pos = new_pos;
                }
                // A '//' here is a trailing comment, not division: SPEC.md itself
                // shows `let count = 0        // initialized once`, which used to
                // fail with a baffling "Unexpected character: /".
                Some('/') if !s[pos..].starts_with("//") => {
                    let (right, new_pos) = self.parse_unary_with_pos(s, pos + 1)?;
                    left = Expr::BinaryOp(Box::new(left), BinOp::Div, Box::new(right));
                    pos = new_pos;
                }
                _ => break,
            }
        }
        Ok((left, pos))
    }

    /// `-`/`!` bind tighter than `*`/`/` and can stack (`--x`, `!!flag`) or
    /// combine (`-!x`, though that only type-checks if `x` is a number after
    /// negation of a bool — the type checker rejects the nonsensical
    /// combinations, this level is purely syntactic). Only reachable while
    /// parsing an operand (start of an expression, or right after a binary
    /// operator), so a leading `!` here can never be mistaken for the `!=`
    /// comparison operator — that token only ever appears once a left operand
    /// has already been parsed, a different call site entirely.
    fn parse_unary_with_pos(&self, s: &str, pos: usize) -> Result<(Expr, usize)> {
        let pos = self.skip_ws(s, pos);
        match s[pos..].chars().next() {
            Some('-') => self.parse_unary_prefixed(s, pos, Expr::Neg),
            Some('!') if !s[pos..].starts_with("!=") => self.parse_unary_prefixed(s, pos, Expr::Not),
            _ => self.parse_primary_with_postfix(s, pos),
        }
    }

    /// Shares `expr_depth`/`MAX_EXPR_DEPTH` with `parse_expr_with_pos` rather
    /// than recursing unchecked: found by a fresh adversarial audit the same
    /// day unary operators were added — `-` repeated ~1000 times in a single
    /// expression crashed the release binary with a real stack overflow,
    /// since this function used to recurse directly into itself without ever
    /// consulting the parser's existing recursion-depth guard (the same class
    /// of bug already hardened for nested parens/lists/blocks, see
    /// FUZZING.md).
    fn parse_unary_prefixed(
        &self,
        s: &str,
        pos: usize,
        wrap: fn(Box<Expr>) -> Expr,
    ) -> Result<(Expr, usize)> {
        let depth = self.expr_depth.get() + 1;
        if depth > MAX_EXPR_DEPTH {
            return Err(Error::Parse(format!(
                "Expression nested too deeply (limit {})",
                MAX_EXPR_DEPTH
            )));
        }
        self.expr_depth.set(depth);
        let result = self.parse_unary_with_pos(s, pos + 1);
        self.expr_depth.set(depth - 1);
        let (inner, new_pos) = result?;
        Ok((wrap(Box::new(inner)), new_pos))
    }

    fn parse_primary_with_postfix(&self, s: &str, pos: usize) -> Result<(Expr, usize)> {
        let (mut expr, mut pos) = self.parse_primary_expr(s, pos)?;
        loop {
            pos = self.skip_ws(s, pos);
            let next = s[pos..].chars().next();
            match next {
                Some('[') => {
                    let (index, new_pos) = self.parse_expr_with_pos(s, pos + 1)?;
                    let end = self.skip_ws(s, new_pos);
                    if !s[end..].starts_with(']') {
                        return Err(Error::Parse("Missing ']'".to_string()));
                    }
                    expr = Expr::Index(Box::new(expr), Box::new(index));
                    pos = end + 1;
                }
                Some('.') => {
                    let start = pos + 1;
                    let mut end = start;
                    // First character must follow identifier rules (alphabetic or
                    // `_`), not just any alphanumeric — otherwise a malformed
                    // decimal like `1.2.3` silently parsed as FieldAccess(1.2,
                    // "3") instead of erroring: the number scanner stops at the
                    // second '.' (only one decimal point is consumed per
                    // number), and this postfix parser happily accepted a
                    // digit-led "field name" right after it. The real error only
                    // surfaced later, confusingly, as "field 3 not found on
                    // number" from the type checker — or not at all if the
                    // digits happened to match an existing field.
                    let mut first = true;
                    while let Some(ch) = s[end..].chars().next() {
                        let is_ident_char = if first {
                            ch.is_alphabetic() || ch == '_'
                        } else {
                            ch.is_alphanumeric() || ch == '_'
                        };
                        if is_ident_char {
                            end += ch.len_utf8();
                            first = false;
                        } else {
                            break;
                        }
                    }
                    if end == start {
                        return Err(Error::Parse("Expected field name after '.'".to_string()));
                    }
                    expr = Expr::FieldAccess(Box::new(expr), s[start..end].to_string());
                    pos = end;
                }
                _ => break,
            }
        }
        Ok((expr, pos))
    }

    fn parse_primary_expr(&self, s: &str, pos: usize) -> Result<(Expr, usize)> {
        let mut pos = self.skip_ws(s, pos);
        if pos >= s.len() {
            return Err(Error::Parse("Unexpected end of expression".to_string()));
        }

        let c = s[pos..].chars().next().unwrap();
        if c.is_ascii_digit() || c == '.' {
            let start = pos;
            let mut has_dot = false;
            while pos < s.len() {
                let ch = s[pos..].chars().next().unwrap();
                if ch.is_ascii_digit() {
                    pos += ch.len_utf8();
                } else if ch == '.' && !has_dot {
                    has_dot = true;
                    pos += 1;
                } else {
                    break;
                }
            }
            let n = s[start..pos]
                .parse::<f64>()
                .map_err(|_| Error::Parse("Invalid number".to_string()))?;
            return Ok((Expr::Number(n), pos));
        }

        if c == '"' {
            pos += 1;
            // No escape mechanism at all used to mean a `"` could never appear
            // inside a string literal — `"she said \"hi\""` terminated the
            // literal at the first embedded quote, then failed later with an
            // unrelated "Unexpected trailing tokens" error that never pointed
            // at the real cause. Supports \" \\ \n \t \r; anything else is a
            // clear parse error rather than a silently-kept stray backslash.
            let mut value = String::new();
            loop {
                if pos >= s.len() {
                    return Err(Error::Parse("Unterminated string".to_string()));
                }
                let ch = s[pos..].chars().next().unwrap();
                if ch == '"' {
                    pos += 1;
                    break;
                }
                if ch == '\\' {
                    pos += 1;
                    let escaped = s[pos..]
                        .chars()
                        .next()
                        .ok_or_else(|| Error::Parse("Unterminated string".to_string()))?;
                    let resolved = match escaped {
                        '"' => '"',
                        '\\' => '\\',
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        other => {
                            return Err(Error::Parse(format!(
                                "Unknown escape sequence '\\{}' in string literal",
                                other
                            )))
                        }
                    };
                    value.push(resolved);
                    pos += escaped.len_utf8();
                    continue;
                }
                value.push(ch);
                pos += ch.len_utf8();
            }
            return Ok((Expr::StringLit(value), pos));
        }

        if c == '(' {
            let (inner, new_pos) = self.parse_expr_with_pos(s, pos + 1)?;
            let new_pos = self.skip_ws(s, new_pos);
            if !s[new_pos..].starts_with(')') {
                return Err(Error::Parse("Missing ')'".to_string()));
            }
            return Ok((inner, new_pos + 1));
        }

        if c == '[' {
            return self.parse_list_literal(s, pos + 1);
        }

        if c == '{' {
            return Err(Error::Parse(
                "anonymous struct literals ('{ field: value }') are not supported; declare a struct type and write 'Name { field: value }'"
                    .to_string(),
            ));
        }

        if c.is_alphabetic() || c == '_' {
            return self.parse_identifier_expr(s, pos);
        }

        Err(Error::Parse(format!(
            "Unexpected character at position {}: {}",
            pos, c
        )))
    }

    fn parse_list_literal(&self, s: &str, mut pos: usize) -> Result<(Expr, usize)> {
        let mut elements = Vec::new();
        loop {
            pos = self.skip_ws_and_commas(s, pos);
            if s[pos..].starts_with(']') {
                return Ok((Expr::ListLiteral(elements), pos + 1));
            }
            let (expr, new_pos) = self.parse_expr_with_pos(s, pos)?;
            elements.push(expr);
            pos = new_pos;
        }
    }


    fn parse_identifier_expr(&self, s: &str, pos: usize) -> Result<(Expr, usize)> {
        let (ident, mut pos) = self.parse_identifier_token(s, pos)?;
        pos = self.skip_ws(s, pos);

        match ident.as_str() {
            "true" => return Ok((Expr::Bool(true), pos)),
            "false" => return Ok((Expr::Bool(false), pos)),
            "qubit" => return self.parse_unary_keyword_call(s, pos, "qubit", |arg| match arg {
                None => Ok(Expr::Qubit),
                Some(_) => Err(Error::Parse("qubit() takes no argument".to_string())),
            }),
            "h" => return self.parse_unary_keyword_call(s, pos, "h", |arg| {
                Ok(Expr::H(Box::new(arg.ok_or_else(|| Error::Parse("h() expects one argument".to_string()))?)))
            }),
            "measure" => return self.parse_unary_keyword_call(s, pos, "measure", |arg| {
                Ok(Expr::Measure(Box::new(arg.ok_or_else(|| Error::Parse("measure() expects one argument".to_string()))?)))
            }),
            "try" => return self.parse_unary_keyword_call(s, pos, "try", |arg| {
                Ok(Expr::Try(Box::new(arg.ok_or_else(|| Error::Parse("try() expects one argument".to_string()))?)))
            }),
            "cnot" => {
                if s[pos..].starts_with('(') {
                    let (args, end_pos) = self.parse_call_args(s, pos + 1)?;
                    if args.len() != 2 {
                        return Err(Error::Parse("cnot() expects two arguments".to_string()));
                    }
                    let mut it = args.into_iter();
                    return Ok((
                        Expr::CNOT(
                            Box::new(it.next().unwrap()),
                            Box::new(it.next().unwrap()),
                        ),
                        end_pos,
                    ));
                }
                return Err(Error::Parse("Expected '(' after cnot".to_string()));
            }
            _ => {}
        }

        if s[pos..].starts_with('(') {
            let (args, end_pos) = self.parse_call_args(s, pos + 1)?;
            return Ok((Expr::Call(ident, args), end_pos));
        }
        if s[pos..].starts_with('{') {
            let (fields, end_pos) = self.parse_named_struct_fields(s, pos + 1)?;
            return Ok((Expr::StructLiteral(ident, fields), end_pos));
        }

        Ok((Expr::Variable(ident), pos))
    }

    fn parse_unary_keyword_call<F>(&self, s: &str, pos: usize, keyword: &str, build: F) -> Result<(Expr, usize)>
    where
        F: FnOnce(Option<Expr>) -> Result<Expr>,
    {
        if !s[pos..].starts_with('(') {
            return Err(Error::Parse(format!("Expected '(' after '{}'", keyword)));
        }
        let (args, end_pos) = self.parse_call_args(s, pos + 1)?;
        let expr = match args.len() {
            0 => build(None)?,
            1 => build(Some(args.into_iter().next().unwrap()))?,
            _ => return Err(Error::Parse(format!("Too many arguments for {}()", keyword))),
        };
        Ok((expr, end_pos))
    }

    fn parse_call_args(&self, s: &str, mut pos: usize) -> Result<(Vec<Expr>, usize)> {
        let mut args = Vec::new();
        loop {
            pos = self.skip_ws_and_commas(s, pos);
            if s[pos..].starts_with(')') {
                return Ok((args, pos + 1));
            }
            let (expr, new_pos) = self.parse_expr_with_pos(s, pos)?;
            args.push(expr);
            pos = new_pos;
        }
    }

    fn parse_named_struct_fields(&self, s: &str, mut pos: usize) -> Result<(Vec<(String, Expr)>, usize)> {
        let mut fields = Vec::new();
        loop {
            pos = self.skip_ws_and_commas(s, pos);
            if s[pos..].starts_with('}') {
                return Ok((fields, pos + 1));
            }
            let (field_name, field_pos) = self.parse_identifier_token(s, pos)?;
            let colon_pos = self.skip_ws(s, field_pos);
            if !s[colon_pos..].starts_with(':') {
                return Err(Error::Parse("Expected ':' after field name".to_string()));
            }
            let (field_expr, new_pos) = self.parse_expr_with_pos(s, colon_pos + 1)?;
            fields.push((field_name, field_expr));
            pos = new_pos;
        }
    }

    fn parse_identifier_token(&self, s: &str, mut pos: usize) -> Result<(String, usize)> {
        pos = self.skip_ws(s, pos);
        let start = pos;
        while pos < s.len() {
            let ch = s[pos..].chars().next().unwrap();
            if ch.is_alphanumeric() || ch == '_' {
                pos += ch.len_utf8();
            } else {
                break;
            }
        }
        if pos == start {
            return Err(Error::Parse("Expected identifier".to_string()));
        }
        Ok((s[start..pos].to_string(), pos))
    }

    fn parse_type_name(&self, text: &str) -> Result<Type> {
        let depth = self.type_depth.get() + 1;
        if depth > MAX_TYPE_DEPTH {
            return Err(Error::Parse(format!(
                "Type nested too deeply (limit {})",
                MAX_TYPE_DEPTH
            )));
        }
        self.type_depth.set(depth);
        let result = self.parse_type_name_inner(text);
        self.type_depth.set(depth - 1);
        result
    }

    fn parse_type_name_inner(&self, text: &str) -> Result<Type> {
        let text = text.trim();
        if text == "number" {
            return Ok(Type::Number);
        }
        if text == "bool" {
            return Ok(Type::Bool);
        }
        if text == "string" {
            return Ok(Type::String);
        }
        if text == "void" {
            return Ok(Type::Void);
        }
        if text == "qubit" {
            return Ok(Type::Qubit);
        }
        if let Some(inner) = text.strip_prefix("list<").and_then(|v| v.strip_suffix('>')) {
            return Ok(Type::List(Box::new(self.parse_type_name(inner)?)));
        }
        // The fallback used to accept anything as a struct name, so `list<number`
        // (missing '>') silently became a bogus struct type named "list<number".
        if text.starts_with("list<") {
            return Err(Error::Parse(format!("Unterminated list type: {}", text)));
        }
        let mut chars = text.chars();
        let valid = matches!(chars.next(), Some(c) if c.is_alphabetic() || c == '_')
            && chars.all(|c| c.is_alphanumeric() || c == '_');
        if !valid {
            return Err(Error::Parse(format!("Invalid type name: {}", text)));
        }
        Ok(Type::Struct(text.to_string()))
    }

    fn parse_channel_decl(&self, text: &str) -> Result<(String, Type, Option<MailboxPolicy>)> {
        // rsplit on the *last* colon, not the first: a `tcp://host:port/path` channel
        // name legitimately contains a colon before the type annotation's own colon
        // (e.g. `tcp://0.0.0.0:7001/tasks: number`) — splitting on the first one used
        // to silently truncate the channel name to "tcp" and stuff the rest into a
        // bogus struct-type name.
        let (name, ty) = text
            .rsplit_once(':')
            .ok_or_else(|| Error::Parse("Invalid channel declaration".to_string()))?;
        let ty = ty.trim();
        // An optional trailing policy keyword: `output c: number keep_latest`. Only
        // stripped when it is one of the three recognized words, so a plain
        // `list<number>` (no space) or a struct type name is unaffected.
        let (ty, policy) = match ty.rsplit_once(' ') {
            Some((rest, "fifo")) => (rest.trim(), Some(MailboxPolicy::Fifo)),
            Some((rest, "keep_latest")) => (rest.trim(), Some(MailboxPolicy::KeepLatest)),
            Some((rest, "drop_oldest")) => (rest.trim(), Some(MailboxPolicy::DropOldest)),
            _ => (ty, None),
        };
        // A tcp:// URL declared WITHOUT a type annotation would otherwise split at
        // the port colon: `input tcp://host:7001/tasks` -> name "tcp://host" and
        // garbage type "7001/tasks". No legal type contains '/' or starts with a
        // digit, so reject those shapes with a message naming the real problem.
        if ty.is_empty() || ty.contains('/') || ty.starts_with(|c: char| c.is_ascii_digit()) {
            return Err(Error::Parse(format!(
                "Invalid channel declaration '{}': expected `name: type`",
                text
            )));
        }
        Ok((name.trim().to_string(), self.parse_type_name(ty)?, policy))
    }

    fn parse_target_word(&self, word: &str) -> Result<Target> {
        let word = word.trim();
        if word == "cpu" {
            return Ok(Target::Cpu);
        }
        if word == "quantum" {
            return Ok(Target::Quantum);
        }
        if word == "distributed" {
            return Ok(Target::Distributed);
        }
        if let Some(dev) = word.strip_prefix("gpu") {
            let dev = dev.trim();
            if dev.is_empty() {
                return Ok(Target::Gpu(0));
            }
            if let Ok(n) = dev.parse::<u32>() {
                // gpu.rs's own free functions (run_vector_add/run_saxpy/...) are
                // hardcoded to `GpuBackend::detect(0)` regardless of which
                // Target::Gpu(n) a stratum declares, and `execute_gpu_kernel` in
                // runtime.rs never reads the stratum's target at all when routing
                // a gpu_kernel call — so `with target gpu 1` (or `set_target gpu
                // 1`) used to type-check and run cleanly while silently executing
                // on device 0 the whole time, with zero diagnostic anywhere.
                // `gpu::init_cuda` already refuses any device other than 0 for
                // exactly this reason ("claiming success for another id while
                // silently running on 0 was a lie") — but that check only ever
                // runs from `axiom bench`'s hardcoded `init_cuda(0)` call, never
                // from a stratum's actual declared target. Confirmed by
                // execution: `with target gpu 1` compiled, passed `axiom check`,
                // and ran a gpu_kernel statement to completion with no error,
                // silently on device 0. Rejecting the same unsupported device
                // numbers here, at the one place every target is already
                // validated, closes the gap for real `.ax` programs the same
                // way `init_cuda` already closes it for `axiom bench`.
                if n != 0 {
                    return Err(Error::Parse(format!(
                        "Invalid target: gpu {} (only device 0 is supported in this build; \
                         gpu.rs always runs on device 0 regardless of the number given here)",
                        n
                    )));
                }
                return Ok(Target::Gpu(n));
            }
            // `gpuxyz` / `gpu -1` used to silently coerce to device 0 via
            // unwrap_or(0); fall through to the same error every other
            // malformed target gets.
        }
        Err(Error::Parse(format!("Invalid target: {}", word)))
    }

    fn parse_period_value(&self, line: &str) -> Result<u64> {
        let rest = line.strip_prefix("with period ").unwrap_or(line).trim();
        let mut tokens = rest.split_whitespace();
        let value = tokens
            .next()
            .ok_or_else(|| Error::Parse("Invalid period declaration".to_string()))?;
        let period = value
            .parse::<u64>()
            .map_err(|_| Error::Parse("Invalid period value".to_string()))?;
        // `with period 5 s` used to silently mean 5 *milliseconds* (everything after
        // the number was discarded). Only `ms` — the one unit SPEC.md defines — or a
        // bare number are accepted.
        let unit_tokens: Vec<&str> = tokens.collect();
        match unit_tokens.as_slice() {
            [] | ["ms"] => Ok(period),
            [unit, ..] => Err(Error::Parse(format!(
                "Unsupported period unit '{}': only 'ms' is supported",
                unit
            ))),
        }
    }

    fn current_trimmed(&self) -> String {
        self.lines[self.pos].trim().to_string()
    }

    fn skip_ws(&self, s: &str, mut pos: usize) -> usize {
        while pos < s.len() {
            let ch = s[pos..].chars().next().unwrap();
            if ch.is_whitespace() {
                pos += ch.len_utf8();
            } else {
                break;
            }
        }
        pos
    }

    fn skip_ws_and_commas(&self, s: &str, mut pos: usize) -> usize {
        while pos < s.len() {
            let ch = s[pos..].chars().next().unwrap();
            if ch.is_whitespace() || ch == ',' {
                pos += ch.len_utf8();
            } else {
                break;
            }
        }
        pos
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockKind {
    Normal,
    Function,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_operator_precedence_correctly() {
        let compiler = Compiler::new("");
        let expr = compiler.parse_expr("1 + 2 * 3 > 6").unwrap();
        assert_eq!(
            expr,
            Expr::BinaryOp(
                Box::new(Expr::BinaryOp(
                    Box::new(Expr::Number(1.0)),
                    BinOp::Add,
                    Box::new(Expr::BinaryOp(
                        Box::new(Expr::Number(2.0)),
                        BinOp::Mul,
                        Box::new(Expr::Number(3.0)),
                    )),
                )),
                BinOp::Gt,
                Box::new(Expr::Number(6.0)),
            )
        );
    }

    #[test]
    fn function_block_promotes_final_expression_to_return() {
        let source = r#"
            fn add(a: number, b: number) -> number {
                let c = a + b
                c
            }
        "#;
        let mut compiler = Compiler::new(source);
        let (_, globals) = compiler.compile().unwrap();
        let Stmt::Function(_, _, _, body) = &globals[0] else {
            panic!("expected function");
        };
        assert!(matches!(body.last(), Some(Stmt::Return(Expr::Variable(name))) if name == "c"));
    }

    #[test]
    fn malformed_decimal_with_two_dots_is_a_parse_error() {
        // Used to silently parse as FieldAccess(Number(1.2), "3") instead of a
        // clear error, since the number scanner stops at the second '.' and the
        // FieldAccess postfix parser accepted a digit-led "field name" right
        // after it.
        let compiler = Compiler::new("");
        let err = compiler.parse_expr("1.2.3").unwrap_err();
        assert!(err.to_string().contains("Expected field name after '.'"));
    }

    #[test]
    fn field_access_after_a_normal_decimal_still_requires_an_identifier() {
        let compiler = Compiler::new("");
        let err = compiler.parse_expr("point.5x").unwrap_err();
        assert!(err.to_string().contains("Expected field name after '.'"));
    }

    #[test]
    fn try_expr_containing_the_word_catch_in_a_string_literal_parses_correctly() {
        // A plain split_once(" catch ") used to split inside the string literal
        // itself, leaving try_expr as a lone unterminated quote.
        let source = r#"
            stratum S {
                with period 1000 ms
                {
                    try " catch " catch " fallback " finally {
                    }
                }
            }
        "#;
        let mut compiler = Compiler::new(source);
        let (strata, _) = compiler.compile().unwrap();
        let Stmt::TryCatch(try_expr, catch_expr, finally_body) = &strata[0].body[0] else {
            panic!("expected try/catch");
        };
        assert_eq!(**try_expr, Expr::StringLit(" catch ".to_string()));
        assert_eq!(**catch_expr, Expr::StringLit(" fallback ".to_string()));
        assert!(finally_body.is_empty());
    }

    #[test]
    fn if_condition_containing_a_brace_in_a_string_literal_parses_correctly() {
        // Same string-literal-confusion bug already fixed for try/catch,
        // never propagated to if/while/for/parfor/meta's own header split —
        // found by a fresh, complete re-read of this file. A plain
        // split_once(" {") split inside the string literal itself instead of
        // at the real block-opening brace.
        let source = r#"
            stratum S {
                with period 1000 ms
                {
                    if "a" == " { " {
                        print "matched"
                    }
                }
            }
        "#;
        let mut compiler = Compiler::new(source);
        let (strata, _) = compiler.compile().unwrap();
        let Stmt::If(cond, body) = &strata[0].body[0] else {
            panic!("expected if");
        };
        assert_eq!(
            **cond,
            Expr::BinaryOp(
                Box::new(Expr::StringLit("a".to_string())),
                BinOp::Eq,
                Box::new(Expr::StringLit(" { ".to_string())),
            )
        );
        assert_eq!(body.len(), 1);
    }

    #[test]
    fn while_condition_containing_a_brace_in_a_string_literal_parses_correctly() {
        let source = r#"
            stratum S {
                with period 1000 ms
                {
                    while "x" == " { " {
                        print "unreachable"
                    }
                }
            }
        "#;
        let mut compiler = Compiler::new(source);
        let (strata, _) = compiler.compile().unwrap();
        let Stmt::While(cond, body) = &strata[0].body[0] else {
            panic!("expected while");
        };
        assert_eq!(
            **cond,
            Expr::BinaryOp(
                Box::new(Expr::StringLit("x".to_string())),
                BinOp::Eq,
                Box::new(Expr::StringLit(" { ".to_string())),
            )
        );
        assert_eq!(body.len(), 1);
    }

    #[test]
    fn meta_condition_containing_rewrite_in_a_string_literal_parses_correctly() {
        let source = r#"
            stratum S {
                with period 1000 ms
                {
                    meta when "a" == " rewrite { " rewrite {
                        print "ok"
                    }
                }
            }
        "#;
        let mut compiler = Compiler::new(source);
        let (strata, _) = compiler.compile().unwrap();
        let Stmt::Meta(cond, body) = &strata[0].body[0] else {
            panic!("expected meta");
        };
        assert_eq!(
            **cond,
            Expr::BinaryOp(
                Box::new(Expr::StringLit("a".to_string())),
                BinOp::Eq,
                Box::new(Expr::StringLit(" rewrite { ".to_string())),
            )
        );
        assert_eq!(body.len(), 1);
    }

    #[test]
    fn for_range_containing_dots_in_a_string_literal_parses_correctly() {
        let source = r#"
            fn f(s: string) -> number {
                return 0
            }

            stratum S {
                with period 1000 ms
                {
                    let total = 0
                    for i in f("a..b")..5 {
                        total = total + i
                    }
                }
            }
        "#;
        let mut compiler = Compiler::new(source);
        let (strata, _) = compiler.compile().unwrap();
        let Stmt::For(_, start, end, _) = &strata[0].body[1] else {
            panic!("expected for, got {:?}", strata[0].body[1]);
        };
        assert_eq!(**start, Expr::Call("f".to_string(), vec![Expr::StringLit("a..b".to_string())]));
        assert_eq!(**end, Expr::Number(5.0));
    }

    #[test]
    fn gpu_kernel_name_split_is_quote_aware() {
        // A first version of this test called parse_call_args directly —
        // an unrelated, pre-existing function — instead of exercising
        // split_once_outside_strings via parse_gpu_kernel itself, so it
        // would have passed identically even if the gpu_kernel fix had
        // never been written. Found by a fresh audit of this exact commit.
        // The kernel name is a quoted string; splitting on the first '('
        // must not be fooled by one appearing before the string closes
        // (kernel names don't contain '(' in practice, but the split
        // itself should still be quote-aware like every other header
        // split in this file).
        let source = r#"
            stratum S {
                with period 1000 ms
                with target gpu
                {
                    let a = 1
                    let b = 2
                    let c = 3
                    gpu_kernel "add(vectors"(a, b, c)
                }
            }
        "#;
        let mut compiler = Compiler::new(source);
        let (strata, _) = compiler.compile().unwrap();
        let Stmt::GpuKernel(name, args) = &strata[0].body[3] else {
            panic!("expected gpu_kernel, got {:?}", strata[0].body[3]);
        };
        assert_eq!(name, "add(vectors");
        assert_eq!(
            args,
            &vec![
                Expr::Variable("a".to_string()),
                Expr::Variable("b".to_string()),
                Expr::Variable("c".to_string()),
            ]
        );
    }

    #[test]
    fn function_named_after_a_reserved_builtin_keyword_is_rejected() {
        // "h" is intercepted unconditionally by parse_identifier_expr's builtin
        // match arms — a function named "h" used to parse cleanly but every
        // call site `h(x)` still parsed as the Hadamard gate expression, never
        // as a call to the user's function.
        let source = "fn h(x: number) -> number { return x }";
        let mut compiler = Compiler::new(source);
        let err = compiler.compile().unwrap_err();
        assert!(err.to_string().contains("reserved word"));
    }

    #[test]
    fn struct_named_after_a_reserved_builtin_keyword_is_rejected() {
        let source = "struct qubit { n: number }";
        let mut compiler = Compiler::new(source);
        let err = compiler.compile().unwrap_err();
        assert!(err.to_string().contains("reserved word"));
    }

    #[test]
    fn function_with_a_space_in_its_name_is_rejected() {
        let source = "fn my func(x: number) -> number { return x }";
        let mut compiler = Compiler::new(source);
        let err = compiler.compile().unwrap_err();
        assert!(err.to_string().contains("Invalid function name"));
    }

    #[test]
    fn duplicate_parameter_names_are_rejected() {
        let source = "fn f(a: number, a: number) -> number { return a }";
        let mut compiler = Compiler::new(source);
        let err = compiler.compile().unwrap_err();
        assert!(err.to_string().contains("Duplicate parameter name"));
    }

    #[test]
    fn unary_minus_parses_and_binds_tighter_than_binary_minus() {
        // -5 used to be a flat parse error (no unary operator support at all;
        // "Unexpected character at position 0: -"), forcing a `0 - 5` workaround.
        let compiler = Compiler::new("");
        assert_eq!(
            compiler.parse_expr("-5").unwrap(),
            Expr::Neg(Box::new(Expr::Number(5.0)))
        );
        // `3 - -2` must parse as Sub(3, Neg(2)), not stop at the second '-'.
        assert_eq!(
            compiler.parse_expr("3 - -2").unwrap(),
            Expr::BinaryOp(
                Box::new(Expr::Number(3.0)),
                BinOp::Sub,
                Box::new(Expr::Neg(Box::new(Expr::Number(2.0)))),
            )
        );
        // Unary binds tighter than multiplication: -2 * 3 == (-2) * 3.
        assert_eq!(
            compiler.parse_expr("-2 * 3").unwrap(),
            Expr::BinaryOp(
                Box::new(Expr::Neg(Box::new(Expr::Number(2.0)))),
                BinOp::Mul,
                Box::new(Expr::Number(3.0)),
            )
        );
    }

    #[test]
    fn logical_not_parses_and_is_distinct_from_not_equal() {
        // There was no boolean negation operator anywhere in the language.
        let compiler = Compiler::new("");
        assert_eq!(
            compiler.parse_expr("!flag").unwrap(),
            Expr::Not(Box::new(Expr::Variable("flag".to_string())))
        );
        // `!=` must still parse as the Ne comparison operator, not Not(=...).
        assert_eq!(
            compiler.parse_expr("a != b").unwrap(),
            Expr::BinaryOp(
                Box::new(Expr::Variable("a".to_string())),
                BinOp::Ne,
                Box::new(Expr::Variable("b".to_string())),
            )
        );
    }

    #[test]
    fn unary_operators_stack() {
        let compiler = Compiler::new("");
        assert_eq!(
            compiler.parse_expr("--5").unwrap(),
            Expr::Neg(Box::new(Expr::Neg(Box::new(Expr::Number(5.0)))))
        );
        assert_eq!(
            compiler.parse_expr("!!flag").unwrap(),
            Expr::Not(Box::new(Expr::Not(Box::new(Expr::Variable("flag".to_string())))))
        );
    }

    #[test]
    fn string_literal_supports_escaped_quote_and_backslash() {
        let compiler = Compiler::new("");
        let expr = compiler.parse_expr(r#""she said \"hi\"""#).unwrap();
        assert_eq!(expr, Expr::StringLit("she said \"hi\"".to_string()));
        let expr = compiler.parse_expr(r#""a\\b""#).unwrap();
        assert_eq!(expr, Expr::StringLit("a\\b".to_string()));
    }

    #[test]
    fn string_literal_supports_newline_and_tab_escapes() {
        let compiler = Compiler::new("");
        let expr = compiler.parse_expr(r#""line1\nline2\tend""#).unwrap();
        assert_eq!(expr, Expr::StringLit("line1\nline2\tend".to_string()));
    }

    #[test]
    fn unknown_escape_sequence_is_a_parse_error() {
        let compiler = Compiler::new("");
        let err = compiler.parse_expr(r#""bad \q escape""#).unwrap_err();
        assert!(err.to_string().contains("Unknown escape sequence"));
    }

    #[test]
    fn function_body_tail_string_literal_containing_bare_equals_is_an_implicit_return() {
        // find_assign_eq used to scan raw bytes with no notion of string
        // literals, so `parse_statement`'s own "is this line an assignment?"
        // check misfired on a bare expression statement whose text merely
        // *contained* an unescaped `=` inside a string, well before any real
        // assignment operator existed on the line. A function ending in the
        // single line `"status = ok"` — a plain string meant as its implicit
        // return value, the same construct
        // function_block_promotes_final_expression_to_return already covers
        // for a non-string expression — was misrouted into parse_assign,
        // which took everything up to that `=` (including the opening quote)
        // as the assignment target and failed validate_identifier with a
        // confusing "Invalid assignment target name: '\"status'" instead of
        // compiling.
        let source = r#"
            fn describe() -> string {
                "status = ok"
            }
        "#;
        let mut compiler = Compiler::new(source);
        let (_, globals) = compiler.compile().unwrap();
        let Stmt::Function(_, _, _, body) = &globals[0] else {
            panic!("expected function");
        };
        assert!(matches!(
            body.last(),
            Some(Stmt::Return(Expr::StringLit(s))) if s == "status = ok"
        ));
    }

    #[test]
    fn statement_that_is_a_bare_call_with_equals_inside_a_string_argument_is_unrecognized_not_a_bad_assignment() {
        // Same misdetection as above, exercised in a stratum body (kind ==
        // Normal, so a bare expression is never a valid statement at all —
        // unlike the function-body case, this one is correctly rejected
        // either way). What must not happen is the parser blaming a
        // nonexistent assignment: the fix must produce the real
        // "Unrecognized statement" error, not a misleading
        // "Invalid assignment target name" pointing at a quote-mangled
        // fragment of the actual call expression.
        let source = r#"
            fn log(s: string) -> number {
                return 0
            }

            stratum S {
                with period 1000 ms
                {
                    log("key = value")
                }
            }
        "#;
        let mut compiler = Compiler::new(source);
        let err = compiler.compile().unwrap_err();
        assert!(err.to_string().contains("Unrecognized statement"), "{}", err);
    }

    #[test]
    fn duplicate_struct_field_names_are_rejected() {
        let source = "struct Point {\n    x: number,\n    x: number\n}";
        let mut compiler = Compiler::new(source);
        let err = compiler.compile().unwrap_err();
        assert!(err.to_string().contains("Duplicate field name"));
    }
}
