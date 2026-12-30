# OPS-11 collector credentials stay out of the config file (2026-12-26, claude)

Scope: `aip service` configuration. No WBS or DONE change. Feature flags (I06) remain explicitly unsupported; nothing here adds a generic flag mechanism.

## Gap
Every other secret in the service config is an environment variable name (`database_url_env`, `api_key_env`, `access_key_env`, `secret_key_env`, `token_env`, `signing_secret_env`, `uri_env`, `password_env`). The OTLP block was the exception: `otlp.headers` held literal values, so a collector bearer token had to be written into `service.json`. That conflicts with the "비밀 분리" acceptance.

## Change
- `crates/aip-service/src/infrastructure.rs`: `otlp` now deserializes into `OtlpServiceConfig { endpoint, headers, header_envs, timeout_ms }` (`deny_unknown_fields`). `header_envs` maps a header name to an environment variable name. Resolution happens in `build_with_environment` and fails closed with the generic `INFRASTRUCTURE_CONFIG` error.
- Refused: a literal header whose name contains `auth`, `token`, `secret`, `key`, `password`, `credential`, `cookie` or `signature`; a variable name that is not an upper-case env name; a missing or empty variable; a value with leading/trailing whitespace; a header given both as literal and from the environment; any value rejected by the existing `OtlpConfig::validate` (control characters, reserved headers). The error text never carries the variable name, header name or value.
- Existing configs with only `endpoint`, non-secret `headers` and `timeout_ms` are unchanged.
- Docs: `product/OPERATIONS.md`.

## Decision memo (not blocking, for the owner)
This adds one optional config key (`otlp.header_envs`) and turns literal credential-named OTLP headers from accepted to refused. It is an additive config surface that follows the existing `_env` rule, not a DSL, wire, fingerprint or authorization change, so I treated it as inside the approved boundary. If the owner prefers a deprecation period instead of refusal, relax `credential_header_name` to a warning.

## Verification
- `cargo test -p aip-service --lib --locked`: 75 passed (new: `infrastructure::tests::otlp_credentials_come_from_named_variables_and_never_from_the_config_file`, 10 refusal cases plus the positive resolution and unknown-field rejection, with leak checks on the error text).
- `cargo clippy -p aip-service --locked --all-targets -- -D warnings` clean.

## Still open
Authorized distributed configuration publication, dynamic multi-instance policy invariance and durable in-flight configuration pinning remain decision-gated and untouched.
