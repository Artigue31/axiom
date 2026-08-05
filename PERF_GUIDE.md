# Performance Guide

## Fast validation
```powershell
cargo test --features quantum,gpu,jit
cargo run --features gpu,jit -- bench
cargo run --features gpu,jit -- bench examples/jit_hotloop.ax
```

## What the bench command reports
- real CUDA kernel benchmarks (add/mul/saxpy/sum_reduce) side by side with the equivalent CPU timing, when GPU support is enabled and `nvcc` was available at build time
- JIT subset benchmarks for arithmetic-friendly functions
- basic program context such as strata count, global items, and detected kernels/functions

## GPU: real execution — currently slower than CPU at every size tested
`--features gpu` compiles real CUDA kernels (`src/gpu_kernels.cu`) via `nvcc` and runs
them through `cust` — this is not a CPU computation relabeled "gpu". **Re-measured
this round and found stale**: an earlier version of this section (dating to 0.3.10)
claimed "~1.9-2.2x faster than CPU at the default 2M-element bench size, with the
ratio flipping below ~100k elements" — re-running `axiom bench` (release build, real
`cuda-real(device=0)` backend confirmed, not a fallback) on the same RTX 5080 this
project has used throughout, now paired with a Ryzen 7 5800X, shows the opposite:
at the default 2M elements, the GPU path took **~20-24ms per kernel call versus
~8-9ms for the CPU fallback** (add/mul/saxpy; sum_reduce ~12-13ms GPU vs ~3.7-4ms
CPU) — the GPU is roughly **2.3-3x slower**, not faster. A dedicated sweep from
10,000 to 20,000,000 elements (5 iterations each, `axiom::gpu::benchmark_suite` /
`benchmark_suite_cpu_only` called directly) found **no crossover point at all** in
that range — the CPU fallback won at every size tested, from 0.01x (GPU far slower)
at 10,000 elements up to 0.33-0.59x (GPU still 1.7-3x slower) at 20,000,000. These
four kernels do O(1) floating-point work per element, so the fixed cost of a kernel
launch plus a host→device→host round trip over PCIe dominates regardless of size,
while a release-mode, auto-vectorized Rust loop over contiguous `f32` data on a
modern desktop CPU is extremely cheap by comparison. Whether the original
measurement used a different (slower) CPU, a debug build, or an older driver isn't
known — restated here as what's actually true today rather than left uncorrected.
`axiom bench` still prints both numbers side by side specifically so this kind of
tradeoff is visible rather than hidden behind one number.

If `nvcc` isn't on `PATH` at build time (or the machine has no CUDA device at all),
the binary still builds and runs correctly — it just falls back to CPU math for every
call, and `axiom bench` reports the backend as `cuda-context-only` or `cpu-fallback`
instead of `cuda-real` so it's always clear which one actually ran.

## Sustained execution: measured, not assumed
`examples/flagship_showcase.ax` (4 strata, 200ms period, real channel
wiring) run for 180 seconds straight (~900 cycles per stratum) under a
resource-usage sampler taken every 30 seconds: thread count, working-set
memory, and OS handle count were completely flat throughout (17 threads,
6.16 MB, 108 handles at every single sample after initial startup) — no
per-cycle growth in any of the three. 7,046 lines of consistent stdout, zero
errors in `stderr` beyond the normal per-cycle observability log lines. This
is one example, one machine, one 3-minute window — evidence against an
obvious leak in this configuration, not a guarantee for every program or an
indefinitely-long run.

**A longer, heavier run against a different, more demanding example**:
`examples/job_pipeline.ax` (real TLS `tcp://` traffic every 300ms, `spawn`
per job, `parfor` every 600ms, and a genuine runtime failure/restart cycle
roughly every 2 seconds) for 65 minutes straight, sampled every 60 seconds
(65 samples). Memory (working set) fluctuated in a roughly 1 MB band —
9.40 MB to 10.36 MB, ending near where it started (9.93 MB) — consistent
with normal allocator reuse, not unbounded growth. Thread count stayed in a
tight 35-37 band throughout. OS handle count held at 134 for the first ~49
minutes, then stepped up to 136 once and stayed there for the rest of the
run — a small, one-time increase, not a per-cycle leak, but worth stating
precisely rather than rounding down to "flat." Over 42,799 completed
cycles and 1,818 genuine supervised restarts (see SECURITY.md for what
`job_pipeline.ax` deliberately triggers and why), the program never
crashed, never stalled, and never grew without bound. 215 `tcp://` messages
were lost to the connection-reset race SECURITY.md documents (~1.6% of the
~13,000 sends over the run) — expected, not a new finding, and quantified
here for the first time rather than only described qualitatively.

## Recommended demos
- `examples/perf_vector_pipeline.ax`
- `examples/jit_hotloop.ax`

## Important note
JIT remains **experimental** — a capability demonstration and targeted performance
path, not a blanket production optimization layer. GPU now does real device
execution, but the kernel set is intentionally small (4 vector ops); it isn't a
general-purpose GPU compute framework.
