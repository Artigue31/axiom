# Axiom syntax highlighting for VS Code

A TextMate grammar for `.ax` files: strata, channels, targets, mailbox
policies, control keywords, quantum builtins, and the runtime/observability
stdlib — built directly from what `src/compiler.rs` actually parses, not a
best-effort guess (see the keyword list cross-referenced against
`STDLIB.md` and every `starts_with`/`strip_prefix` pattern in the parser).

**Not published to the VS Code Marketplace.** This is a local-install
extension only — publishing is a separate decision (an account, a publisher
identity, a review process) that hasn't been made.

## Install locally

```powershell
# From this directory:
Copy-Item -Recurse . "$env:USERPROFILE\.vscode\extensions\vscode-axiom-0.1.0"
```

Restart VS Code (or run "Developer: Reload Window" from the command
palette). Opening any `.ax` file should now show syntax highlighting.

## What's covered

- Comments (`//`), strings, numbers, booleans
- `stratum`/`fn`/`struct` declarations and their names
- `with period N ms` / `with target <cpu|gpu|quantum|distributed>`
- Per-channel mailbox policy keywords (`fifo`, `keep_latest`, `drop_oldest`)
- Types (`number`, `bool`, `string`, `void`, `qubit`, `list`)
- Control keywords (`if`, `while`, `for`, `parfor`, `spawn`, `quantum`, `try`/`catch`/`finally`, `meta`/`when`/`rewrite`)
- Channel keywords (`send`/`receive`/`to`/`from`), `tcp://` addresses
- Quantum builtins (`qubit`, `h`, `cnot`, `measure`, `bell_pair`, ...)
- The full runtime/observability/numeric stdlib from `STDLIB.md`

## What isn't

No language server — no autocomplete, no go-to-definition, no inline error
squiggles from `axiom check`. This is highlighting only.
