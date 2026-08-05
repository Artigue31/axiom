# Stdlib Guide

## Runtime / observability builtins
Returns numbers:
- `cycle_count()`
- `failure_count()`
- `restart_count()`
- `timeout_count()`
- `period_ms()`
- `last_cycle_ms()`
- `active_spawns()`
- `now_ms()`
- `timeout_ms()`
- `channel_depth(name)`
- `channel_dropped(name)`

Returns strings:
- `stratum_name()`
- `last_error()`
- `restart_policy_name()`
- `mailbox_policy_name()`

Returns booleans:
- `has_error()`
- `is_supervised()`
- `timeout_enabled()`
- `observability_enabled()`
- `channel_has_data(name)`

## Numeric helpers
- `min(a, b)`
- `max(a, b)`
- `clamp(value, low, high)`
- `abs(value)`

## Quantum helpers
- `bell_pair()`
- `qubit_register_size(q)`
- `qubit_probabilities(q)`

## Type checking behavior
The type checker validates stdlib calls. Wrong argument counts or wrong types are rejected before runtime.

## Replay determinism caveat
Most of the above are pure functions of their arguments, or read config fixed at
stratum declaration time (`period_ms`, `stratum_name`, `is_supervised`,
`timeout_enabled`, `timeout_ms`, `restart_policy_name`, `mailbox_policy_name`,
`observability_enabled`) — these replay identically to the original run.
`now_ms()` is also replay-safe: it is one of the three externally-supplied
inputs `axiom replay` records and reproduces exactly (see DETERMINISM.md,
Claim 2).

Eleven builtins instead read *live* runtime state that depends on real
concurrent timing and are **not** covered by `axiom replay`'s determinism
guarantee — a program that branches its logic on one of these can behave
differently on replay than it did live: `channel_depth()`,
`channel_dropped()`, `channel_has_data()`, `last_cycle_ms()`, `cycle_count()`,
`active_spawns()`, `last_error()`, `has_error()`, `restart_count()`,
`timeout_count()`, `failure_count()`. `cycle_count()` is fed by the same
`metrics.cycles_started` counter as `last_cycle_ms()` — incremented once per
stratum cycle actually started, which depends on real scheduling — so it
belongs in this list on the same grounds, a classification gap found while
auditing this document rather than a behavior change. See DETERMINISM.md's
"What replay does not cover" for the full explanation.
