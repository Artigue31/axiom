# Contributing

Same standard as every other claims document in this repo: state a precise
rule, then explain why it exists rather than asserting it by fiat. This one
is about how to change the code without reintroducing a bug class this
project has already paid to find.

## The rule that matters most: a claim without a test is a guess

The single most common bug shape found across this project's iteration
history is not a typo or an off-by-one — it's a comment stating a guarantee
that was never actually verified at the time it was written:

- `default_value_for_type`'s recursion guard carried a comment claiming "the
  type checker rejects" self-referential structs. It didn't — nothing in
  `type_checker.rs` validated struct field cycles at all, so every ordinary
  `.ax` program hit the "defense in depth" fallback the comment described as
  an edge case for embedders bypassing `axiom check` entirely.
- `MAX_CALL_DEPTH`'s own comment said a missing base case "becomes a
  recoverable `Error::Runtime` instead of a native stack overflow." At 256,
  that was false on a plain release build (measured crash at depth 223) —
  and the *first* fix, lowering it to 64, repeated the identical mistake one
  build profile later: a plain `cargo build` (debug, not release) crashes at
  depth 40, discovered only because the regression test for the first fix
  was run through the debug profile `cargo test` actually uses.
- `with target quantum`/`with target gpu`'s enforcement was documented as
  "a real, checked contract." A `set_target` inside a branch the type
  checker could see would never run (`if 0 { set_target quantum }`) still
  satisfied the gate for every statement after it — the contract was real
  for straight-line code and silently absent for anything conditional.

None of these were found by reading the code more carefully. All three were
found by someone actually trying to break the claim: writing the smallest
program that should fail if the claim were true, running it for real, and
treating a clean pass as evidence, not a re-read of the comment as evidence.

**The rule, stated plainly:** if a comment, doc, or commit message asserts
that something is rejected, guaranteed, bounded, or impossible, there must
be a regression test that would fail if that assertion became false. If you
can't point to the test, either write it or soften the claim to what's
actually been checked. `CHANGELOG.md` is full of entries that exist purely
to correct an earlier round's own unverified claim, written in the same
style as this file — that pattern is the discipline working, not a project
in disarray. The failure mode this rule prevents is silent: an unverified
"X is rejected" claim doesn't announce itself as wrong. It just sits there
until someone writes the ten-line program that proves it isn't.

## Before proposing a change

1. Read `CHANGELOG.md`'s most recent entries first. It's the actual audit
   trail of this project, not a changelog in the marketing sense — it
   records what was found, how it was confirmed, and what was *not* fixed
   and why. A change that duplicates an already-fixed bug, or reopens an
   already-documented limitation, wastes a review cycle that reading one
   file would have avoided.
2. If you're fixing a bug shape (not just an isolated bug), check for
   twins: the three examples above all had a structural sibling somewhere
   else in the codebase that took a separate discovery to find (`GpuKernel`
   fixed in the async executor, unprotected in the sync one for a full
   round; `check_struct_recursion`'s non-determinism fix landing in the same
   commit as `check_declared_type_references`, which had the identical bug,
   found only in the *next* round). Fixing one instance and not asking "is
   there another one of these" is how that pattern kept recurring.

## Verifying a change

The full checklist this project runs before every commit (see also
`README.md`'s "Release verification" section, which this expands on):

```powershell
cargo test
cargo test --features quantum,gpu,jit
cargo clippy --all-targets --release -- -D warnings
cargo clippy --all-targets --release --features quantum,gpu,jit -- -D warnings
cargo audit
cargo machete
```

`--all-targets` on the clippy invocations is not optional: `ci.yml` was
missing it for several rounds, meaning a warning in test/bench/example code
could pass CI silently — found only because every round since had been
compensating for the gap by hand, without ever fixing the workflow itself.

If your change touches parsing, type-checking, or the runtime's execution of
program constructs, also run `tests/property_fuzz.rs` on its own and read
what it's testing before assuming it's covered:

```powershell
cargo test --test property_fuzz -- --nocapture
```

It generates several hundred syntactically-varied `.ax` programs from fixed
seeds (0..N, so any failure prints a seed that reproduces it exactly) and
asserts the compiler, type checker, and a bounded real `Runtime` execution
never panic on any of them — not that they succeed; a clean rejection is a
fine outcome, a panic is not. It exists because `cargo fuzz` (real
coverage-guided fuzzing, see `FUZZING.md`) doesn't link reliably on this
project's primary development platform (Windows/MSVC), and because an audit
tool that only exists for the duration of one session can't catch a
regression introduced after that session ends. If you add a new statement
or expression kind, extend the generator in `tests/property_fuzz.rs` to
produce it — an un-generated construct is one this permanent test can never
exercise.

## Writing a regression test

Match the existing style, not a generic Rust testing style:

- The comment explains **why** the bug was possible and **how it was
  confirmed real** (what command was run, what output was observed) — not
  what the test does mechanically. A future reader should be able to tell
  from the comment alone whether this test is still guarding against a real
  risk or has become vestigial.
- Prefer exercising the real production function/entry point over
  reimplementing its logic inline in the test. This project has been bitten
  by the inverse more than once: a test that reimplements the check it's
  meant to verify can drift from the real implementation and pass even
  after the real code regresses.
- If a test is only reliably reproducible via a real compiled binary
  (multiple OS processes racing on a file, a hash-seed-dependent iteration
  order, a native stack-depth crash), say so in the comment and describe
  how it was actually confirmed — `cargo test` runs in one process with one
  hash seed and one thread's stack, so some real bugs are invisible to it
  by construction. Several of this project's most serious bugs (a
  cross-process trace-file race, a non-deterministic error message, the
  debug-vs-release stack-depth gap above) were found only by running the
  compiled CLI repeatedly, not by trusting `cargo test` alone.

## Updating the docs that make claims

`SECURITY.md`, `DETERMINISM.md`, `SPEC.md`, `PERF_GUIDE.md`, and
`PROVENANCE.md` each state precise guarantees and precise limitations. If
your change affects what one of them claims, update it in the same commit —
not as a follow-up. A stale claim in one of these files is exactly the bug
shape this file opened with, just in prose instead of code.
