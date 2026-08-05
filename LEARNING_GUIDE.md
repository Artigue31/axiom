# Learning Guide

## Goal
The fastest way to learn Axiom is to use it as a normal user first:
1. list examples
2. inspect one
3. graph one
4. doctor one
5. edit a tiny example

## Day 1 commands
```powershell
cargo run -- version
cargo run -- examples
cargo run -- inspect examples/supervised_pipeline.ax
cargo run -- graph examples/supervised_pipeline.ax
cargo run -- doctor examples/supervised_pipeline.ax
```

## Mental model
- `stratum` = a worker that runs every cycle
- `output` = what it can publish
- `input` = what it can consume
- `send` = publish a value to a channel
- `receive` = read a value from a channel
- `doctor` = static health check
- `graph` = channel topology view
- `inspect` = structural summary

## Learning order
### 1. Basic examples
Read these first:
- `examples/basic/hello.ax`
- `examples/basic/counter.ax`
- `examples/basic/producer_consumer.ax`
- `examples/basic/functions.ax`

### 2. Runtime examples
Then move to:
- `examples/supervised_pipeline.ax`
- `examples/control_plane.ax`
- `examples/agent_mesh.ax`

### 3. Advanced examples
Only after that:
- `examples/quantum_watchdog.ax`
- `examples/distributed_loopback.ax`
- `examples/perf_vector_pipeline.ax`
- `examples/jit_hotloop.ax`

## First exercise
Open `examples/basic/counter.ax` and change the increment amount.
Then run:
```powershell
cargo run -- check examples/basic/counter.ax
```

## Second exercise
Open `examples/supervised_pipeline.ax`.
Run:
```powershell
cargo run -- inspect examples/supervised_pipeline.ax
cargo run -- graph examples/supervised_pipeline.ax
cargo run -- doctor examples/supervised_pipeline.ax
```
Then answer:
- how many strata are there?
- which channel connects them?
- who produces it?
- who consumes it?

## Only later: selling Axiom
Do not try to sell Axiom before you can explain:
- what problem it solves
- what a stratum is
- what a channel is
- when you would choose Axiom instead of plain Rust/Python glue code
