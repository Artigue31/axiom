# CLI Guide

## Core commands
```powershell
axiom run <file.ax>
axiom run <file.ax> --trace <path>
axiom replay <trace.jsonl> <file.ax>
axiom check <file.ax>
axiom inspect <file.ax>
axiom graph <file.ax>
axiom doctor <file.ax>
axiom bench [file.ax]
axiom examples
axiom version
```

## What each command does
- `run`: compile, type-check, and run a program
- `run --trace <path>`: same as `run`, and additionally records every `receive`, quantum `measure()`, and `now_ms()` value to a JSON-lines trace file
- `replay`: re-runs a program using a recorded trace instead of live input, reproducing the exact same sequence of state changes and prints — see [Deterministic replay](#deterministic-replay)
- `check`: compile and type-check without running
- `inspect`: print a structural summary
- `graph`: print channel producers and consumers
- `doctor`: print structural warnings and hints — including producer/consumer period mismatches that will silently drop messages under the effective mailbox policy (suppressed when the channel explicitly declares `keep_latest` — see [Per-channel mailbox policy](SPEC.md#channel-semantics)), non-deterministic multi-producer channels, and self-feeding channel loops
- `bench`: run the synthetic performance suite, optionally with a program context
- `examples`: list bundled examples
- `version`: print the current version

## Deterministic replay
A stratum is only non-deterministic through three doors: what it `receive`s from a
channel, the outcome of a quantum `measure()`, and `now_ms()`. Everything else it
computes from those inputs is plain, repeatable logic. Recording just those three
things is enough to reproduce a stratum's exact behavior later — independent of the
real thread scheduling and timing that produced it the first time.

```powershell
# Record: runs live, and additionally writes every receive/measure/now_ms to trace.jsonl
axiom run examples/supervised_pipeline.ax --trace trace.jsonl

# (stop it whenever — Ctrl+C, like any normal `run`)

# Replay: re-executes each stratum for exactly as many cycles as were recorded,
# feeding back the recorded values instead of touching real channels/randomness/clock,
# then exits on its own once done.
axiom replay trace.jsonl examples/supervised_pipeline.ax
```

The trace is plain JSON lines (`{"stratum":"Inspector","task":"","cycle":0,"kind":"receive","channel":"ticks","value":{"Number":{"Finite":1.0}}}`),
so it's `grep`/`cat`-able for debugging a specific stratum's cycle without needing
the whole distributed system running. (`value`'s `Number` case is a tagged
`Finite`/`NonFinite` shape rather than a bare JSON float — a deliberate choice
since 0.5.24 so NaN/Infinity round-trip through the trace file instead of
silently becoming JSON `null`; see DETERMINISM.md.)

**Scope**: replay guarantees determinism for `receive`, `measure()`, and `now_ms()`,
including inside `spawn` blocks and `parfor` loops (each spawned task and each
`parfor` iteration gets its own traced identity, so concurrent operations don't
cross-talk on replay). It does not (yet) replay introspection builtins like
`channel_depth()` or `last_cycle_ms()`, which reflect live runtime state rather
than program logic — these are informational only and safe to ignore when
debugging with a trace. See [DETERMINISM.md](DETERMINISM.md) for the full,
precisely-scoped claim (including two more exceptions found by trying to break
it: `spawn` admission near the configured task limit, and interleaving order
across concurrent tasks' output).

## Zero-setup single binary
Axiom ships as one statically-linked-style executable with no runtime, no VM,
no workspace, and no config file to set up first — `cargo build --release`
produces `target/release/axiom(.exe)`, and that one file plus a `.ax` program
is everything you need:

```powershell
# copy just the binary + one program to an empty folder — no Cargo.toml, no src/
cargo build --release
Copy-Item target/release/axiom.exe C:\somewhere\empty\
Copy-Item examples/basic/hello.ax C:\somewhere\empty\
cd C:\somewhere\empty
.\axiom.exe run hello.ax
```

This is deliberate: unlike toolchains that need a JVM warm-up, a workspace build
system, or a cluster config file before the first line of logic runs, an Axiom
binary is ready the moment it's copied somewhere.

## `print` output vs observability logs: two separate streams
A running program's own `print` statements go to stdout. The runtime's own
observability logging (`[Axiom][<stratum>][<phase>] <detail>`, controlled by
`observability_enabled` in `RuntimeConfig`) goes to stderr, via a single
atomic `eprintln!` per event. Each stream is independently buffered and
independently flushed, and each one, read on its own, is always well-formed
— there is no torn or interleaved line within either stream by itself.

The natural instinct to capture everything at once,
`axiom run prog.ax > log.txt 2>&1`, merges the two streams at the shell
level. Because the merge happens after each stream's own buffering, not
before it, the two streams' flushes can land in the middle of each other at
arbitrary byte boundaries — producing genuinely garbled lines in the
combined file (e.g. a stray `][cycle_ok] completed` with no stratum name,
its prefix having been interleaved into the previous line) even though
nothing was lost and neither stream was ever corrupt on its own. If a run
needs to be inspected afterward, redirect the two streams to separate
files instead:

```powershell
axiom run prog.ax > stdout.log 2> stderr.log
```

## Network security for `tcp://` channels
Every `tcp://` channel connection is wrapped in TLS 1.2/1.3 by default — no
flags, no certificate setup required. Precisely scoped: this encrypts
traffic against a passive observer on the network, but the client does not
verify the server's certificate against any trust anchor, so it does not
authenticate against an active man-in-the-middle. See
[SECURITY.md](SECURITY.md) for the full threat model, including what a
`.ax` program can and cannot access on the host it runs on.

## Supply-chain provenance
Every release is backed by a generated SBOM (all dependencies, all
permissive licenses — checked across every feature combination), a
byte-for-byte reproducible build (verified even from a different absolute
checkout path), and a signed build-provenance attestation wired into the
release workflow. See [PROVENANCE.md](PROVENANCE.md) for the exact audit,
the real reproducibility bug it found and fixed, and the one piece honestly
flagged as wired but not yet verified end-to-end.

## How the parser is hardened against malformed input
`axiom check`/`inspect`/`graph`/`run` all reject malformed `.ax` source with a
parse error rather than crashing — including adversarially deep nesting
(`((((...`, `[[[[...`, `if { if { ...`, `list<list<list<...`), which used to
stack-overflow the process before depth guards were added. This is verified
by continuous, coverage-guided fuzzing of the parser and type checker; see
[FUZZING.md](FUZZING.md) for exactly what's covered, what isn't, and the three
real crashes it found.

## Recommended first commands
```powershell
cargo run -- version
cargo run -- examples
cargo run -- inspect examples/supervised_pipeline.ax
cargo run -- graph examples/supervised_pipeline.ax
cargo run -- doctor examples/flagship_showcase.ax
```
