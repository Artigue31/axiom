param(
    [string]$Example = "examples/jit_hotloop.ax"
)

cargo test
cargo test --features quantum,p2p,gpu,jit
cargo run -- examples
cargo run --features gpu,jit -- bench
cargo run --features gpu,jit -- bench $Example
cargo run --features gpu -- inspect examples/perf_vector_pipeline.ax
