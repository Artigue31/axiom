$version = "0.3.8"
$bundle = "axiom-$version-release"
if (Test-Path $bundle) { Remove-Item -Recurse -Force $bundle }
New-Item -ItemType Directory -Path $bundle | Out-Null

Copy-Item Cargo.toml, Cargo.lock, README.md, CHANGELOG.md, SPEC.md, CLI_GUIDE.md, STDLIB.md, PERF_GUIDE.md, LEARNING_GUIDE.md -Destination $bundle
Copy-Item -Recurse src, tests, examples, scripts -Destination $bundle
Write-Host "Release bundle ready in $bundle"
