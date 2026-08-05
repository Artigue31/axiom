$examples = @(
  "examples/control_plane.ax",
  "examples/supervised_pipeline.ax",
  "examples/agent_mesh.ax",
  "examples/telemetry_router.ax",
  "examples/flagship_showcase.ax",
  "examples/watchdog_recovery.ax",
  "examples/quantum_watchdog.ax",
  "examples/distributed_loopback.ax"
)

foreach ($example in $examples) {
  Write-Host "`n=== DOCTOR $example ==="
  cargo run -- doctor $example
}
