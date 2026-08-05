# Axiom Language Spec

## Core model
An Axiom program is built from:
- **global items**: functions and structs
- **strata**: reactive execution units that run periodically
- **typed channels**: named connections between strata

## Stratum
A stratum may declare:
- `with period <n> ms`
- `with target <cpu|gpu|quantum|distributed>`
- `input <name>: <type>`
- `output <name>: <type>`

A stratum body is executed on each cycle.

## State model
- top-level `let` inside a stratum body is treated as persistent state
- nested `let` inside control-flow executes normally at runtime

Persistent means **evaluated once, at startup, and never again**. That is what you
want for an accumulator:

```
let count = 0        // initialized once
count = count + 1    // updated every cycle
```

but it also means a top-level `let` whose value is *computed* stays frozen on the
value it had during the first cycle:

```
receive latest from ticks
let bounded = max(latest, 0)   // WRONG: frozen at cycle 1, prints 0 forever
```

Declare it with a constant and re-assign it in the body instead:

```
let bounded = 0
receive latest from ticks
bounded = max(latest, 0)       // recomputed every cycle
```

`axiom doctor` reports this, including transitively.
- top-level `let` inside a `spawn` block executes normally, like a nested one: a
  detached block has no persistent state to pre-initialize, so its declarations run
  on every execution

## Scheduling model
- each stratum runs as an async task on one shared runtime, not on its own OS thread,
  so the number of strata is not bounded by how many kernel threads the OS will
  schedule
- `spawn { ... }` starts a detached task on that same runtime
- `while` / `for` loops yield to the scheduler periodically, so a compute-heavy
  stratum cannot starve the others sharing a worker
- `parfor` runs its iterations on `rayon`'s bounded thread pool (sized to the CPU
  core count, reused across every `parfor` in the process) rather than one OS
  thread per iteration, and the call itself runs on tokio's separate blocking
  thread pool so it cannot starve other strata sharing the async worker pool
  either
- **a `parfor` body is checked and executed as a pure function body**, exactly
  like a global `fn`'s: `send`, `receive`, `set_period`, `set_target`, and
  nested `spawn` are all rejected by `axiom check` inside one, regardless of
  whether the `parfor` itself is written directly in a stratum body or inside
  a `fn` — each iteration runs on its own snapshot of the environment with no
  path back to channels or scheduling state.

## Pure functions (`fn`)
A global `fn` body is checked and executed as a *pure* function: it may use
`let`/`if`/`while`/`for`/`try`/`catch`/`finally` and call other functions, but
`send`, `receive`, `set_period`, `set_target`, and `spawn` are all rejected —
the runtime has no channel, period, target, or spawn budget to apply them to
from inside a function call. `quantum { ... }` (a `QuantumCircuit` block) is
the one exception: unlike `if`/`while`/`for`/`spawn`, its body isn't
conditional or repeated — it always runs exactly once, inline, the moment
execution reaches it — so it's allowed inside a pure function body, and a
`return` as its last statement satisfies the "must return on every path"
check the same way a `try`/`catch`'s `finally` block does.

## Types
Built-in types include:
- `number`
- `string`
- `bool`
- `list<T>` — construction only, via a literal (`[1, 2, 3]`) and indexing
  (`xs[i]`). There is no append/push/concatenation operation: `xs + [4]` is
  rejected the same as any other non-number use of `+` ("Arithmetic
  operations require numbers"), and no `push`/`append` builtin exists
  either. A sliding-window or accumulator pattern that needs to grow or
  shift has to use a fixed set of persistent scalars, shifted by hand
  (`w0 = w1; w1 = w2; w2 = latest`), rather than a real growable list — see
  `examples/monitoring_pipeline.ax` for a worked example of this idiom.
- `qubit`
- `void` — the explicit "no meaningful value" return type. A function's `->
  <type>` is mandatory syntax (there is no way to omit it), so a function
  called only for its side effects still writes `-> void` explicitly:
  `fn log_it(x: number) -> void { print x }`.
- user `struct` — a struct's fields cannot form a cycle of direct struct
  types with no indirection (`struct Node { next: Node }`, or the mutual
  form `struct A { b: B }` / `struct B { a: A }`): rejected by `axiom check`
  with an "infinite size" error naming the exact cycle, since no literal of
  such a type could ever actually be constructed. A `list<T>` field is exempt
  and never counts toward the cycle — `list<Node>` inside `Node` is fine —
  since a list is `Vec`-backed and always defaults to empty regardless of
  its element type, the same indirection that makes `Vec<Self>` constructible
  in Rust while a bare `Self` field is not.

## Expressions
- arithmetic: `+ - * /` (numbers only)
- comparison: `> < >= <= == !=`
- unary `-` (arithmetic negation, numbers only) and unary `!` (logical
  negation, bools only): `-5`, `-x`, `!flag`, `!(a > b)`. Both bind tighter
  than `*`/`/` and stack (`--x` is `-(-x)`, `!!flag` is `!(!flag)`). Before
  these existed there was no way to write a negative literal directly (only
  `0 - 5`) and no boolean negation operator at all.
- string literals support the escape sequences `\"`, `\\`, `\n`, `\t`, `\r` —
  any other character after a backslash is a parse error rather than a
  silently-kept stray backslash.
- **reserved words**: `true`, `false`, `qubit`, `h`, `measure`, `try`, `cnot`
  cannot be used as a variable, function, struct, parameter, or field name —
  they're intercepted unconditionally by the expression parser regardless of
  what's declared under that name, so a declaration using one of them would
  otherwise compile but never be reachable from a call site. Rejected with
  "is a reserved word" wherever any other identifier is validated.

## Error handling (`try`/`catch`)
Two distinct forms exist, and neither lets a failing computation be caught
and replaced with a typed fallback value for further use:

- **`try(<expr>)`, an expression.** Always evaluates to a `string`, on
  *both* success and failure — `try(add(5, 6))` is the string `"11"`, not
  the number `11`, and a failing inner expression gives the error message as
  a string instead. This is deliberate and consistently type-checked
  (`type_checker.rs` types `Expr::Try` as `Type::String` unconditionally,
  exactly matching what the runtime does), but it means `try(...)` is a reporting
  tool, not a way to get a usable value back: `let n = try(risky()) + 1`
  fails to type-check no matter what `risky()` returns, since the left side
  is always a `string`. There is no built-in to parse a `string` back into a
  `number`, so once a value has gone through `try(...)` it can only be
  printed or logged, not computed with further.
- **`try <expr> catch <fallback> finally { <block> }`, a statement.** Runs
  `<expr>` for its side effect, substitutes `<fallback>` on failure, and
  always runs `<block>` afterward regardless of which branch ran — but binds
  no result to any variable. There is no `let x = try <expr> catch
  <fallback>` form.

The practical consequence: recovering a *value* (not just a side effect or
a log line) from a computation that might fail — e.g. a list index that
might be out of bounds — has to be done proactively with an ordinary
`if`/bounds-check guard before the risky operation, not reactively with
`try`/`catch` after it. See `examples/monitoring_pipeline.ax`'s `ServiceA`
for a guard-clause example, and its calibration-probe comment for a case
that's deliberately *not* guarded, to exercise real crash-and-restart
supervision instead.

## Channel semantics
- `send <expr> to <channel>` publishes a typed value
- `receive <var> from <channel>` consumes from a mailbox
- mailboxes can apply policies such as FIFO, KeepLatest, or DropOldest — the
  runtime default is DropOldest unless overridden
- a channel declaration may end with an explicit policy keyword to override the
  default for that one channel: `output ticks: number keep_latest` (also `fifo`,
  `drop_oldest`). This is how to write a correct multi-rate pipeline — a producer
  faster than its consumer, where only the latest value matters — without the
  mailbox growing unbounded. Every stratum that declares the same channel name
  must agree on its policy, exactly like they must agree on its type.

## Supervision model
Runtime configuration may enable:
- restart policies
- cycle timeout
- observability metadata
- bounded mailboxes
- retry / backoff for distributed delivery

## Advanced targets

`with target <cpu|gpu|quantum|distributed>` on a stratum — four values, all
real `Target` enum variants:
- **cpu**: default execution path
- **gpu**: real CUDA kernel execution (compiled via `nvcc` at build time, run via `cust`) for a small fixed set of vector kernels, with automatic CPU fallback when no CUDA toolchain/device is present. `with target gpu` (bare) and `with target gpu 0` are equivalent and the only accepted forms — `gpu.rs`'s backend is hardcoded to device 0, so declaring (or `set_target`-ing) any other device number, e.g. `with target gpu 1`, is rejected at compile time with an explicit "only device 0 is supported" parse error rather than silently running on device 0 while claiming success for the requested one.
- **quantum**: experimental qubit/register operations
- **distributed**: what actually gives a stratum distributed behavior is naming a channel `tcp://host:port/path` in its `input`/`output` declaration — that support (now TLS-wrapped by default; see SECURITY.md) is unconditional in the runtime, no feature flag required

`with target` is a checked contract, not a hint: `axiom check` rejects `gpu_kernel`
statements unless the enclosing stratum declares `with target gpu`; rejects the
quantum expression forms (`qubit()`, `h(...)`, `cnot(...)`, `measure(...)`) unless it
declares `with target quantum`; and rejects a `tcp://` channel declaration unless
the stratum declares `with target distributed`. `set_target` inside a body updates
which target governs the statements that follow it. Plain builtin calls
(`bell_pair()`, `qubit_probabilities()`, ...) are ordinary functions and are not
gated.

The gate reaches through helper functions, not just direct use in a stratum
body: a global `fn` that uses `qubit()`/`h()`/`gpu_kernel` — directly, or by
calling another function that does, at any depth — can only be *called* from
a stratum that declares the matching target; the requirement propagates
transitively through the call graph. This means quantum/GPU logic can be
factored into reusable functions rather than repeated inline in every
stratum body that needs it — the function definition itself type-checks
regardless of the ambient target, and the check happens at each call site
against that caller's actual declared target.

**`jit` is not a `with target` value** — there is no `Target::Jit`, and declaring
`with target jit` is a parse error (`parse_target_word` only recognizes the four
values above). JIT is a separate, `--features jit`-gated mechanism entirely: an
arithmetic-focused bytecode compiler over standalone global `fn` functions
(`src/jit.rs`), invoked only via `axiom bench` — it has nothing to do with a
stratum's declared target.
