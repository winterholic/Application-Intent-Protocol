# Declarative partial patch compose development candidate

Product scope BIZ-01/DATA-06/LANG-03: select a bounded set of ordinary rows, apply one declared partial patch, copy current values into a related record, and perform a parameterless transition atomically without per-ID client loops or external code. Includes managed and adopted PostgreSQL fixtures, both ID wires, exact SQL oracle, retry/replay and rollback. Old parameterless syntax, requests and metadata remain the compatibility boundary. MySQL explicitly refuses patch compose; no parity claim.

Candidate test source: definition/compiler and compose planner unit modules; existing compose-sidecar suite and new targeted `node --test product/tests/manual/ordinary-compose-patch-native.test.mjs`. Exact old generated/default output corpus differential is required. Actual compiler link, unit, generated SDK, native DB, and old-byte proof: NOT_RUN pending shared build lease. No checklist or release status upgrade.
