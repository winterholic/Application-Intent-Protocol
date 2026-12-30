# OPS-11 rollout gates on MySQL

2026-12-27. Authority: founder approval of new public contracts for the OPS gap items (`ops2` brief). Extends `OPS-11-rollout-gates-2026-12-26-claude.md` (PostgreSQL). This file does not change any ledger status.

## Decision

Same document (`aip-rollout/1`), same semantics, same operator commands and same error codes on MySQL 8.4 as on PostgreSQL. Nothing the application author or the caller sees differs.

- Gate evaluation, restrict-only, generation state machine (broken, stale, forked, shrunk generations fail closed only for gated targets), `WIRE.FEATURE_DISABLED` and `WIRE.ROLLOUT_UNAVAILABLE`, `/metrics` series and the target set (`operation:`, `extension:`) are the existing code in `spikes/spike-v6-transport/src/rollout.rs`. The gate sits before the relational branch in the transport, so every MySQL route (`/jobs/enqueue`, write-extension `/apply`, `/extension`) is gated without new request code.
- Storage is behind a small trait `RolloutStore { tables_present, newest, heartbeat }`. The PostgreSQL implementation is the previous code moved behind the trait without behavior change (the PostgreSQL tests still pass); `crates/aip-service/src/mysql_rollout.rs` implements it for MySQL. The refresh and staleness state machine is shared, so the two adapters cannot drift.
- Tables live in the service's meta schema: `aip_rollout_generation` (`generation`, `doc` JSON, `digest` CHAR(64), `parent`, checks tying `generation = parent + 1` and the digest shape) and `aip_rollout_instances` (heartbeats). `BEFORE UPDATE` and `BEFORE DELETE` triggers raise SQLSTATE 45000, so the history is append-only even for the table owner. MySQL has no TRUNCATE trigger: TRUNCATE and DROP are denied to the runtime role by not granting DROP, and a migration-role holder can still do them (an emptied table is detected by the instances that already saw a generation: shrink, fail closed; documented in OPERATIONS.md).
- Appending uses `GET_LOCK('aip_rollout_<digest>')` plus the `--expect-generation` compare, then inserts `max + 1`; two operators racing get one winner and one `BAD_ROLLOUT`.
- `aip service rollout enable|apply|rollback|show|history|status` use the migration role (`migrate_database_url_env`), `apply` validates targets against the facts stored in `aip_migrate_meta`. The runtime role needs SELECT on `aip_rollout_generation` and INSERT/UPDATE on `aip_rollout_instances`.

## Alternatives rejected

- A separate MySQL-only evaluator: it would duplicate the semantics and let the two adapters drift.
- Enforcing append-only with privileges alone: the owner could rewrite history; triggers make rewriting an explicit act of dropping the trigger.
