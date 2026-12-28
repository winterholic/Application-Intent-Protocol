# DEFAULT-03 — Effective settings visibility: bounded audit and proposal

Status: **IMPLEMENTED_UNVERIFIED is not claimed; DEFAULT-03 remains open.**
This document is nonnormative evidence and an opt-in design proposal, not
a new supported command, schema, authorization change or release decision.

## Existing boundary and actual offline evidence

Exact examined remote candidate: `247a34d6`. The four Git blob preimages
were checked against both the remote ref and the local candidate:

| Path | Git blob |
| --- | --- |
| crates/aip-service/src/preflight.rs | 01c1686717312e644f859cb48b0130b0c8431c5b |
| crates/aip-service/src/lib.rs | 130a505cbdb4cfdc837a1269d022c7bd2db7add1 |
| crates/aip-service/src/infrastructure.rs | 1c46eea539a95df72ce27ccf1f1a312760f19007 |
| product/OPERATIONS.md | e7f216c106902b2cfee7ab86569454fd699aa6e7 |

Source inference: the existing `aip-preflight/1` report is deployment
readiness, not effective settings inspection. `target.source` reports the
adapter selection branch (`default`, `flag`, `config`); it does not
differentiate a property omitted from config, explicit config override,
environment selector or a derived value. `Config` deserializes omitted
`rate_limit` to 600 requests per 60,000ms per principal and route class; explicit null disables this top-level limiter, not any separately configured layered limits.
The SDK fingerprint uses the configured wire and declaration, not a hash of
all effective runtime configuration.

Actual historical CLI receipt: binary SHA-256
`88621bea0a966a6c56d6c20fff64bbdab6c1f6fe883166866c7b6e1146ef85f6`.
This is a preserved earlier CLI binary, **not a claim of a native build at
the exact current candidate**. Six calls on a synthetic neutral Item
definition and disposable config with a public test JWKS, without `--live`,
DB connection, provider calls, consumption of real environment credentials,
or secret inspection. A synthetic connection-string marker was supplied only to check
that the report did not echo it.

| Input | Exit/readiness | target.source | SDK binding fingerprint prefix | Configuration distinction |
| --- | --- | --- | --- | --- |
| definition only | 0 / ok | default | d139f18c9a | configChecked false |
| definition + --adapter postgres | 0 / ok | flag | d139f18c9a | configChecked false |
| config omits adapter/wire/rate_limit | 0 / ok | config | d139f18c9a | configChecked true |
| config explicitly postgres/decimal/600 per 60s | 0 / ok | config | d139f18c9a | JSON value identical to omitted config |
| config safe wire + 300 per 60s | 0 / ok | config | 6d9facafb4 | only sdk field differs vs omitted |
| config explicitly rate_limit null | 0 / ok | config | d139f18c9a | JSON value identical to omitted |

All six had no blocking diagnostics and the synthetic DSN marker appeared in
none of their reports. This is a bounded positive redaction observation,
not full redaction proof; no real secret was used. The null comparison is
the concrete visibility gap: different effective runtime limit semantics,
same readiness report. No actual runtime throttling or DB behavior was
exercised. The default rate value comes from the exact source, not from the
historical report.

No current machine field needs changing to fix this misunderstanding.
Clarify the operational documentation so consumers do not treat an ok
report, target.source or sdk fingerprint as a configuration explanation.

## Proposed separate, additive opt-in output (requires owner review)

Do not alter `aip-preflight/1`, its fields, the readiness exit status,
defaults, override permissions or any validation/security boundary.

Consider a separate offline operator/authoring explanation command or
explicitly opted-in mode, with a distinct versioned schema. Command and
schema names remain proposals, not implemented. Reuse the existing
configuration loader and validators; retain an explicit-property presence
trace at parse time and the validated result of the existing resolver. Do
not build a second independent default engine. Restrict the output to an
audited list of typed, public, non-secret setting values. For each allowed
setting report:
- Stable property path, normalized effective public value, source
  classification (default / explicit config / derived / environment selector
  where applicable), and whether an explicit value overrode the default.
- Distinguish absent, explicit null, explicit concrete value and inherited
  value according to actual setting semantics; do not label equal explicit
  and default values the same origin.
- Mark unsupported or unresolved settings honestly, including any
  resolution that would require live environment/provider state. No guessed
  origin. Validation errors keep existing stable redacted diagnostics.
- For sensitive or unknown values, report only redacted/unavailable status
  and source class where independently safe. Do not emit DSNs, passwords,
  tokens, secret values, arbitrary config text, raw environment values,
  secret paths or sensitive resolver input. Do not invent a secret hash
  fingerprint. Do not connect to a DB or provider to explain config.

Start with allowlisted settings such as wire and ordinary rate-limit
numeric values. Adapter resolution may use typed public enum and source
classification, not the actual database URL. Keep unapproved setting
visibility out of default output. Do not introduce broad raw config dump.
A full setting inventory, security review, origin taxonomy, schema/command
name and compatibility test are required before formal addition.

## Independent acceptance still required

- Compare omitted, explicitly equal default, changed and explicit-null rate
  limit: show exact effective typed value and distinct origin/disabled
  semantics; those four existing readiness reports must remain compatible.
- Compare safe/decimal wire and adapter default/flag/config/environment
  selection separately; verify actual resolution with authoritative current
  configuration loader rather than reimplementing defaults. Do not use a
  mismatched adapter to run a live database.
- Verify fully redacted output using only synthetic marker fixtures for
  configured environment values, paths and errors; arbitrary input strings
  must not appear. Test both success and invalid config.
- Test actual compiled CLI from exact candidate, noninteractive offline,
  strict schema fixture, existing preflight JSON/exit status regression,
  independent reviewer and docs parity. Separate live environment checks
  if future scope needs them. Do not promote DEFAULT-03 until the fixed
  acceptance conditions and independent exact evidence are met.

### Exact current CLI replay (2026-12-28)

Fresh current linked CLI SHA256 `eb38915f0b6cc0a9f2f5c52d026c46fef0c1487d1cba8b0aaa61fdcb0817234d` independently verified before and after the same six offline neutral calls. All six exit 0, ok, zero blocking diagnostics, synthetic username marker absent; no password or actual database/live access. Omitted/default/null reports byte-identical (SHA256 `6501b68bfc5ad9888da64d12724dd0fd8a15bea32695f758e697d3dcd02541cf`), safe wire plus rate override changes only SDK fields. This confirms the current visibility gap, not comprehensive secret redaction or runtime rate-limiter behavior.
