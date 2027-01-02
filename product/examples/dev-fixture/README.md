# Reproducible local developer fixtures

This first-party development helper reduces the manual steps in a native local read/write test. The ordinary repo smoke tool is a fixed starter SDK example; this tool takes an app's own definition and a small structured fixture. It is **not** a release, deployment, production DB tool, or substitute for installed SDK tests.

## Run from a trusted development checkout

Use a built matching AIP CLI and local installed PostgreSQL tools (the directory containing `initdb`, `pg_ctl`, `psql` and the matching postgres executable). No existing database or configuration can be supplied.

```sh
node product/tools/dev-fixture.mjs --aip /absolute/path/to/aip --pg-bin /absolute/path/to/postgresql/bin --definition product/examples/dev-fixture/app.aip --fixture product/examples/dev-fixture/decimal.json --wire decimal
node product/tools/dev-fixture.mjs --aip /absolute/path/to/aip --pg-bin /absolute/path/to/postgresql/bin --definition product/examples/dev-fixture/app.aip --fixture product/examples/dev-fixture/safe.json --wire safe
```

The one command performs the existing check/catalog, fresh managed init, fixture seed, dev-jwt, principal bind, service start, real authenticated HTTP read/write cases and checked process shutdown. Previously an app author had to coordinate these steps, generate private test configuration, track service addresses and keys, and manually arrange the DB lifecycle. The tool uses the same compiler and runtime, not a second execution engine. No time or AI-token reduction is claimed without measurement.

The sample has two subjects, one row visible only to its owner, and five real cases: initial read, invisible row for the other principal, authorized write, read after write, and exact key replay. A second run begins with a new clean cluster; a failed expected result also attempts teardown. The report contains only case names/status/pass, stage/error code and cleanup status, not tokens, keys for signing, DSNs, seed/request values, response bodies, or raw child diagnostics.

## Fixture contract

`version` must equal `aip-dev-fixture/1`. `seed` is an ordered list of up to 64 entries, each a managed physical table name and one `row` object. Table/column identifiers are lowercase ASCII letters/digits/underscore, not beginning with an underscore, and reserved `aip_` prefixes are refused. Use the physical names of the current managed definition (for example, `member_id`). Values are null, boolean, safe integer or bounded string. IDs may be supplied as decimal strings for storage. No arbitrary SQL, expressions, procedures, psql commands or user scripts are admitted. Omitted columns retain actual database defaults; DB type and constraint failure is reported as a local stage failure.

`principals` binds up to 16 distinct local subject names to seeded actor IDs (decimal or UUID string) using the existing principal CLI. `cases` is an ordered list of up to 64 unique names; each selects a known subject, route `read` or `apply`, exact ordinary request envelope (`{query: ...}` or `{key, request: ...}`), and `expect` containing HTTP status and an object with at least the exact `ok` value. Every named top-level expected field is compared exactly including nested values and array order. An ordinary same key intentionally may repeat for replay tests. No retry/automatic execution of other routes, worker/provider operations, or external HTTP target is offered.

The input is unique-key UTF-8 JSON, bounded at 1 MiB and depth 64. Numbers must be exact safe integer JSON literals (not exponent/fraction/negative zero); decimal/large integer domains use their normal string representation. The helper refuses unknown envelope fields before child work. It does not replace server parser, row permissions, typed domains or response ABI.

The tool creates a new private temporary PostgreSQL cluster and a random local-only password, verifies the actual data directory, initializes a fresh generated schema and binds a loopback service. No environment DSN or user-selected server/config is accepted. It strips inherited PG and app connection environment from children. It uses existing RS256 dev-jwt (not a bypass). Only the exact newly initialized cluster and its own service process are controlled. No migration, DROP/reset of another schema, or deletion of a user path. On unconfirmed shutdown, it does not remove the owned cluster and reports failure; use normal local process inspection rather than assuming cleanup. Do not run with untrusted executables/definitions.

## Focused verification

Portable admission and missing-tool behavior: `node --test product/tests/dev-fixture.test.mjs`.
Native local disposable verification: `AIP_BIN=/path/to/aip AIP_PG_BIN=/path/to/postgresql/bin node --test product/tests/dev-fixture-native.test.mjs`. The native test requires the actual installed toolchain; it never silently skips and checks both wires, repeat runs, row policy, failure cleanup and replay. This source-only package awaits actual grouped verification.
