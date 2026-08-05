$commands = @(
  'cargo run -- check examples/flagship_showcase.ax',
  'cargo run -- graph examples/flagship_showcase.ax',
  'cargo run -- doctor examples/flagship_showcase.ax'
)

foreach ($cmd in $commands) {
  Write-Host "
=== $cmd ==="
  Measure-Command { Invoke-Expression $cmd } | Select-Object TotalMilliseconds
}
