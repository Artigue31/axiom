# Supply-chain provenance: SBOM, reproducible builds, and build attestation

Same model as [DETERMINISM.md](DETERMINISM.md) and [FUZZING.md](FUZZING.md):
state the precise claim, show the audit or test behind it, and say exactly
where it stops. Five of the six claims below were verified directly on
this machine before being written down; the build-provenance one is wired
into CI but has not been exercised end-to-end yet, and that gap is stated
plainly rather than glossed over.

## Claim 1 — the dependency tree has a real SBOM, and it's all permissive licenses

`cargo cyclonedx` (CycloneDX 1.3 format) generates a full software bill of
materials from `Cargo.lock`, listing every dependency, its exact version,
and its license. Run across every feature combination that actually builds
without extra hardware (`gpu` needs `cust`, which needs a CUDA toolkit to
link against — not present here, so it wasn't compiled, only its metadata
was inspected):

| Features | Components | Copyleft (GPL/AGPL/LGPL) | Missing license info |
|---|---|---|---|
| (default) | 91 | 0 | 0 |
| `quantum,jit` | 91 | 0 | 0 |
| `gpu` | 107 | 0 | 0 |
| `full` (`jit,gpu,quantum`) | 107 | 0 | 0 |

(`quantum,jit` and `full` now match `default`/`gpu` exactly: `jit` used to
add ~33 components by declaring three `cranelift` crates it never actually
used anywhere in the source — removed once found, see Claim 5's "found
while auditing" note. Before that removal, an earlier pass measured
51/86/70/103, which rose to 91/124/107/139 when `rustls`/`tokio-rustls`/
`rcgen` were added for `tcp://` TLS — re-audited at each point, not assumed
to still hold.)

Every one of the 107 distinct components across the union of all four is
`MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Unlicense`, or
`Zlib`/`Unicode-3.0` — checked by parsing every `licenses` field
cyclonedx-bom emitted, not by eyeballing a dependency list. No dependency
lacked license metadata entirely, and none carried a copyleft license that
`axiom`'s own `MIT OR Apache-2.0` licensing would be incompatible with.

**Reproducing it:**
```powershell
cargo install cargo-cyclonedx
cargo cyclonedx --format json --all --describe binaries
cargo cyclonedx --format json --all --describe binaries --features quantum,jit
```
CI generates this automatically on every tagged release (`.github/workflows/release.yml`,
`sbom` job) and attaches it to the GitHub Release — it is not a one-time
snapshot committed to the repo, which would silently go stale the moment
`Cargo.lock` changes next.

`.github/dependabot.yml` opens a weekly PR for outdated dependencies (both
the main crate and `fuzz/`'s own `Cargo.lock`) — the mechanism that keeps
this claim from quietly rotting as dependencies age, though it doesn't
re-run the license audit itself; that's still a manual re-check on a
dependency-bump PR, the same as it was for adding the TLS dependencies
above.

## Claim 2 — release builds are byte-for-byte reproducible

**Statement:** building `axiom` twice from identical source, from an empty
`target/`, produces bit-for-bit identical binaries — independent of which
absolute path the repository is checked out to.

**Why this is true, not assumed:** it wasn't, on the first attempt. A clean
`cargo build --release`, run twice, produced two different binaries; `cmp`
found the first difference at byte 241, inside the PE header. Comparing the
raw bytes at that offset across both builds showed it was exactly the
COFF header's `TimeDateStamp` field (`a1a5 6f6a` vs. `af a5 6f6a` — after the
`PE\0\0` magic and machine-type/section-count fields) — the MSVC linker
stamps every binary with the real build time by default, which by
construction makes two builds of the same source differ.

Fixed with two settings, both now permanent in the repo (not something a
release engineer has to remember to pass):
- **`.cargo/config.toml`**: `-C link-arg=/Brepro` on Windows targets only —
  the MSVC linker's own deterministic-output flag, which replaces the
  timestamp with a content hash. (Not needed on Linux/macOS — GNU `ld`/`lld`
  don't embed a build timestamp the same way.)
- **`Cargo.toml`**: `[profile.release] codegen-units = 1` — removes
  LLVM's parallel-codegen thread-ordering as a *possible* source of
  functionally-equivalent-but-different machine code. This wasn't observed
  to actually cause a difference in testing, but it also isn't guaranteed
  not to on a different machine or core count, so it's set rather than
  hoped past.

**Verified**, with both settings active and no manual flags: two full
`cargo clean && cargo build --release` cycles on this machine produced
identical SHA-256 hashes; a *third* build, from a completely separate
checkout of the same commit at a different absolute path
(`C:\axiom_repro_test2` vs. this repo's own location), produced the same
hash again. That specifically rules out the most common way "reproducible"
claims break in practice — absolute source paths leaking into debug info or
panic locations.

Re-checked (two full clean-rebuild cycles, hashes compared) after adding
`rustls`/`ring`/`rcgen` for `tcp://` TLS (see SECURITY.md) — `ring` in
particular builds some routines from C/assembly via its own build script,
exactly the kind of thing that can embed a timestamp or absolute path and
break this claim. It didn't: still byte-for-byte identical.

**Scope, stated precisely:** verified on one machine, one Rust toolchain
version (`rustc`/`cargo` as installed here), one target
(`x86_64-pc-windows-msvc`), for the default and `quantum,jit` feature
builds. Not yet verified: a different OS/target, a different Rust toolchain
version, or the `gpu`/`full` builds (same hardware limitation as Claim 1).
`.github/workflows/ci.yml`'s `reproducible-build` job now runs this same
build-twice-and-diff check on every push and pull request, on both
`ubuntu-latest` and `windows-latest` — so the claim is continuously
re-checked on a genuinely different machine from this one, not just
asserted once here and left to rot.

## Claim 3 — signed build provenance for tagged releases (wired, not yet exercised)

`.github/workflows/release.yml`'s `provenance` job runs
`actions/attest-build-provenance` against every binary built for a tagged
release, producing a signed in-toto attestation (via GitHub's Sigstore-backed
attestation service, no secrets to manage) binding each binary's exact hash
to the source repository, commit, and workflow run that produced it —
verifiable independently later with `gh attestation verify`. This is
GitHub's own documented path to meeting the intent of **SLSA v1 Build Level
2** (provenance generated by a hosted build service, not a developer's own
machine) — stated at that precision deliberately: it is not a claim of
formal SLSA certification, no independent audit has reviewed it, and it does
not reach Build Level 3's hermetic/isolated-build guarantees the way the
full `slsa-framework/slsa-github-generator` reusable workflow does.

**Honestly incomplete right now, and said so rather than implied
otherwise:** this repository has no GitHub remote configured on the machine
that wrote it, so `release.yml` has never actually run — it is wired
correctly (verified by parsing/reviewing the workflow, not by execution) but
unverified end-to-end. The first tag push (`git tag v0.5.5 && git push
--tags`, once a remote exists) is what turns this from "should work" into
"produced a real, checkable attestation." Don't cite this claim as proven
until that has happened at least once.

## Claim 4 — the only `unsafe` code in the codebase is audited, not just present

**Statement:** every `unsafe` block in `src/` has been read and checked
against a specific, stated safety argument — not just left as "it compiles."

**Why:** grepping `src/*.rs` for `unsafe` finds exactly two blocks, both in
`gpu.rs`, both `cust::launch!(...)` CUDA kernel-launch macro invocations —
launching a kernel is unsafe in Rust because the compiler can't verify the
kernel binary's own memory-access contract (buffer sizes, no host/device data
races). No raw pointer arithmetic, no `transmute`, no manual memory
management outside `cust`'s own `DeviceBuffer`/`Stream` RAII wrappers.

Checked, not assumed: buffer-length equality between the two input slices is
verified *before* either launch (`runtime.rs::check_same_len`, called from
`gpu_vector_add`/`gpu_vector_mul`/`gpu_saxpy` ahead of the `unsafe` block, not
inside it), and every kernel in `gpu_kernels.cu` bounds-checks its own thread
index against the passed element count (`if (i < n) { ... }`) before reading
or writing device memory — including `sum_reduce`'s grid-stride loop, which
additionally initializes its accumulator buffer to `0.0f32` before any
`atomicAdd`. `launch_grid` also rejects an element count large enough to
overflow the CUDA grid-dimension type rather than truncating it.

**Scope:** this is a source-review argument, not a tool-verified one (no
Miri/ASan run against the CUDA path — Miri can't execute CUDA kernels, and
ASan's own coverage in this repo is via `cargo-fuzz`, which doesn't build
with `gpu` enabled; see FUZZING.md). It also only covers `axiom`'s own code —
not `cust`'s internal `unsafe` usage, which is out of scope for a single
project's own safety audit. (`cranelift` was a dependency at the time this
claim was first written; it no longer is — see Claim 5.)

## Claim 5 — the dependency tree is scanned for known vulnerabilities, and one was found and fixed

**Statement:** `cargo audit` (the RustSec advisory database, 1,186
advisories at the time of this scan) is run against `Cargo.lock`, not just
assumed clean because the SBOM's *license* check passed — a permissively
licensed dependency can still have a real CVE.

**What it found, the first time it was run on this codebase:** one actual
vulnerability — `crossbeam-epoch` 0.9.18 (pulled in transitively through
`rayon`, used for `parfor`), RUSTSEC-2026-0204, an invalid pointer
dereference in its `fmt::Pointer` impl. Fixed with `cargo update
-p crossbeam-epoch`, landing on 0.9.20 — a compatible semver bump requiring
no `Cargo.toml` change. Also bumped `rand` 0.8.5 → 0.8.7 for
RUSTSEC-2026-0097, an unsoundness that only triggers for a custom `log`
implementation that itself calls `rand::rng()`/`thread_rng()` reentrantly —
checked against axiom's actual usage (`env_logger`, a stock logger; `rand`
used only in `QuantumSnapshot::measure`, not from any logging path) and
concluded not reachable here, but patched anyway since a compatible fixed
version existed for free.

**The other two warnings didn't get "documented as accepted" — they got
removed at the root.** `anyhow` (unsound-informational) and `fxhash`
(unmaintained) were both flagged as reachable only through `cranelift`
0.92's own dependency tree. Reading `src/jit.rs` line by line (a follow-up
check, not a dependency audit) found that `cranelift`/`cranelift-module`/
`cranelift-jit` were declared as the `jit` feature's dependencies but never
imported anywhere — `jit.rs` is a hand-rolled stack-based bytecode VM with
zero relationship to cranelift, the exact "looks real, isn't" pattern
already fixed once for `libp2p` and once for `distributed.rs`. Removing the
three unused crates dropped the dependency tree from 166 to 126 crates and
eliminated both warnings outright — not documented as "not ours to fix,"
actually gone, because they never needed to be there.

**What's left, and why it's not fixed here:** one warning — `bincode`
(unmaintained, not vulnerable; axiom's own direct dependency for
channel/network serialization). Migrating serialization formats is a real
change with its own risk, disproportionate to an "unmaintained" severity
finding on its own; not attempted in this pass.

**Continuous, not a one-time check:** `.github/workflows/ci.yml` now runs
`cargo audit` on every push and pull request, failing the job only on a
real vulnerability (`cargo audit`'s own default: "unmaintained"/"unsound"
advisories are reported but don't fail the build on their own) — so a
future CVE in a direct or transitive dependency gets caught the same push
it lands, not discovered by chance the next time someone happens to run
this by hand.

## Claim 6 — the dependency list itself is checked for dead weight, not just licenses and CVEs

A clean SBOM and a clean vulnerability scan both still assume every
declared dependency is one the project actually needs — neither checks
that. `cargo machete` does: it flags declared dependencies with no
detectable usage in the source. Run for the first time this cycle, it
found `log` (the facade crate) declared as a direct dependency with zero
usage anywhere in `src/` — this codebase logs via `println!`/`eprintln!`
throughout, never `log::info!`/`warn!`/etc. Removed; `env_logger::init()`
still works unchanged, since that's `env_logger`'s own transitive
dependency on `log`, not something `axiom`'s own code needs to depend on
directly. The same tool would also have caught the unused `cranelift`
crates in seconds — that one was found by hand, reading `src/jit.rs` line
by line, before this tool was added to the toolchain. `.github/workflows/ci.yml`
now runs `cargo machete` on every push and pull request.

## Reproducing all of this yourself

```powershell
# SBOM
cargo install cargo-cyclonedx
cargo cyclonedx --format json --all --describe binaries

# Reproducible build
cargo clean
cargo build --release
Get-FileHash target\release\axiom.exe -Algorithm SHA256
cargo clean
cargo build --release
Get-FileHash target\release\axiom.exe -Algorithm SHA256   # should match

# Provenance (after pushing a tag to a real GitHub remote)
git tag v0.5.5
git push --tags
gh attestation verify target/release/axiom.exe --owner <your-github-org>

# Vulnerability scan
cargo install cargo-audit
cargo audit

# Unused dependency scan
cargo install cargo-machete
cargo machete
```
