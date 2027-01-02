// Explicit local build-source projection. Not a product distribution,
// release step, or replacement for the full checkout's integration tests.
import { createHash } from "node:crypto";
import { lstat, mkdir, readFile, realpath, rm, writeFile } from "node:fs/promises";
import { dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { pathToFileURL } from "node:url";

const CLI = "crates/aip-cli/Cargo.toml";
const sha256 = bytes => createHash("sha256").update(bytes).digest("hex");
const utf8 = bytes => new TextDecoder("utf-8", {fatal:true,ignoreBOM:true}).decode(bytes);
const dig = /^[a-f0-9]{64}$/u;
// Exact audited input path sets from the authenticated 524-row author-tools
// SOURCE_SHA256SUMS and 412-row current formal census. New source paths or
// registrations require a deliberate review/update; no broad directory or
// extension pattern silently imports or excludes unreviewed checkout files.
export const REQUIRED_BUILD_INPUTS = Object.freeze([
  "Cargo.lock",
  "Cargo.toml",
  "LICENSE",
  "crates/aip-auth/Cargo.toml",
  "crates/aip-auth/src/idp_tests.rs",
  "crates/aip-auth/src/issuer.rs",
  "crates/aip-auth/src/lib.rs",
  "crates/aip-cli/Cargo.toml",
  "crates/aip-cli/build.rs",
  "crates/aip-cli/src/docs.rs",
  "crates/aip-cli/src/explain.rs",
  "crates/aip-cli/src/main.rs",
  "crates/aip-cli/src/operator_codes.rs",
  "crates/aip-cli/src/registry.rs",
  "crates/aip-contract/Cargo.toml",
  "crates/aip-contract/src/compat.rs",
  "crates/aip-contract/src/forms.rs",
  "crates/aip-contract/src/lib.rs",
  "crates/aip-contract/src/shape.rs",
  "crates/aip-contract/src/tsgen.rs",
  "crates/aip-contract/src/ty.rs",
  "crates/aip-crypto/Cargo.toml",
  "crates/aip-crypto/src/cache.rs",
  "crates/aip-crypto/src/cell.rs",
  "crates/aip-crypto/src/fingerprint.rs",
  "crates/aip-crypto/src/legacy_import.rs",
  "crates/aip-crypto/src/lib.rs",
  "crates/aip-crypto/src/provider.rs",
  "crates/aip-execution/Cargo.toml",
  "crates/aip-execution/src/application_schema.rs",
  "crates/aip-execution/src/blind_index.rs",
  "crates/aip-execution/src/brokers.rs",
  "crates/aip-execution/src/durable_admission.rs",
  "crates/aip-execution/src/durable_admission/tests.rs",
  "crates/aip-execution/src/durable_lifecycle.rs",
  "crates/aip-execution/src/durable_lifecycle/tests.rs",
  "crates/aip-execution/src/effect_settlement.rs",
  "crates/aip-execution/src/egress.rs",
  "crates/aip-execution/src/encrypted_journal.rs",
  "crates/aip-execution/src/encryption.rs",
  "crates/aip-execution/src/encryption_boundary.rs",
  "crates/aip-execution/src/events.rs",
  "crates/aip-execution/src/events/contract.rs",
  "crates/aip-execution/src/file_policy.rs",
  "crates/aip-execution/src/file_policy/tests.rs",
  "crates/aip-execution/src/file_scan.rs",
  "crates/aip-execution/src/file_scan/tests.rs",
  "crates/aip-execution/src/files.rs",
  "crates/aip-execution/src/files/contract.rs",
  "crates/aip-execution/src/gcs.rs",
  "crates/aip-execution/src/integrations.rs",
  "crates/aip-execution/src/integrations/model.rs",
  "crates/aip-execution/src/integrations/policy.rs",
  "crates/aip-execution/src/integrations/stream.rs",
  "crates/aip-execution/src/jobs.rs",
  "crates/aip-execution/src/lib.rs",
  "crates/aip-execution/src/messages.rs",
  "crates/aip-execution/src/model_usage.rs",
  "crates/aip-execution/src/object_ledger.rs",
  "crates/aip-execution/src/objects.rs",
  "crates/aip-execution/src/operator_audit.rs",
  "crates/aip-execution/src/pg_pool_telemetry.rs",
  "crates/aip-execution/src/principal.rs",
  "crates/aip-execution/src/provider_probe.rs",
  "crates/aip-execution/src/rag.rs",
  "crates/aip-execution/src/rate_limit.rs",
  "crates/aip-execution/src/read_opener.rs",
  "crates/aip-execution/src/rekey.rs",
  "crates/aip-execution/src/relational_contract.rs",
  "crates/aip-execution/src/secret_provider.rs",
  "crates/aip-execution/src/storage_identity.rs",
  "crates/aip-execution/src/stream_effects.rs",
  "crates/aip-execution/src/trace_context.rs",
  "crates/aip-execution/src/user_oauth.rs",
  "crates/aip-execution/src/user_oauth/id_token.rs",
  "crates/aip-execution/src/user_oauth/oidc_keys.rs",
  "crates/aip-execution/src/user_oauth/tests.rs",
  "crates/aip-execution/src/user_oauth/tests_oidc.rs",
  "crates/aip-execution/src/workflow.rs",
  "crates/aip-execution/src/workflow_plan.rs",
  "crates/aip-execution/src/write_sealer.rs",
  "crates/aip-ir/Cargo.toml",
  "crates/aip-ir/src/analyze.rs",
  "crates/aip-ir/src/builtin.rs",
  "crates/aip-ir/src/codes.rs",
  "crates/aip-ir/src/diff.rs",
  "crates/aip-ir/src/facts.rs",
  "crates/aip-ir/src/form_intents.rs",
  "crates/aip-ir/src/forms.rs",
  "crates/aip-ir/src/lib.rs",
  "crates/aip-ir/src/tenant.rs",
  "crates/aip-ir/src/validate.rs",
  "crates/aip-migrate/Cargo.toml",
  "crates/aip-migrate/src/adopt.rs",
  "crates/aip-migrate/src/backfill_chunks.rs",
  "crates/aip-migrate/src/external.rs",
  "crates/aip-migrate/src/lib.rs",
  "crates/aip-migrate/src/mysql_adopt.rs",
  "crates/aip-migrate/src/mysql_auth_sessions.rs",
  "crates/aip-migrate/src/mysql_backend.rs",
  "crates/aip-migrate/src/mysql_catalog.rs",
  "crates/aip-migrate/src/mysql_driver.rs",
  "crates/aip-migrate/src/mysql_durable_codec.rs",
  "crates/aip-migrate/src/mysql_egress.rs",
  "crates/aip-migrate/src/mysql_events.rs",
  "crates/aip-migrate/src/mysql_external.rs",
  "crates/aip-migrate/src/mysql_file_scan.rs",
  "crates/aip-migrate/src/mysql_files.rs",
  "crates/aip-migrate/src/mysql_jobs.rs",
  "crates/aip-migrate/src/mysql_messages.rs",
  "crates/aip-migrate/src/mysql_outbox.rs",
  "crates/aip-migrate/src/mysql_rate.rs",
  "crates/aip-migrate/src/mysql_user_oauth.rs",
  "crates/aip-migrate/src/mysql_wire.rs",
  "crates/aip-migrate/src/mysql_workflows.rs",
  "crates/aip-migrate/src/mysql_write.rs",
  "crates/aip-migrate/src/physical_domain.rs",
  "crates/aip-migrate/src/session_policy.rs",
  "crates/aip-migrate/src/verify.rs",
  "crates/aip-migrate/src/write_footprint.rs",
  "crates/aip-pg/Cargo.toml",
  "crates/aip-pg/src/ddl.rs",
  "crates/aip-pg/src/evolve.rs",
  "crates/aip-pg/src/lib.rs",
  "crates/aip-pg/src/names.rs",
  "crates/aip-pg/src/plan.rs",
  "crates/aip-pg/src/plan/approval.rs",
  "crates/aip-pg/src/plan/consent.rs",
  "crates/aip-pg/src/plan/impersonate.rs",
  "crates/aip-pg/src/plan/job.rs",
  "crates/aip-pg/src/plan/outbound.rs",
  "crates/aip-pg/src/plan/publish.rs",
  "crates/aip-pg/src/plan/rule.rs",
  "crates/aip-pg/src/plan/subscribe.rs",
  "crates/aip-pg/src/plan/webhook.rs",
  "crates/aip-pg/src/schema.rs",
  "crates/aip-pg/src/select.rs",
  "crates/aip-pg/src/shape.rs",
  "crates/aip-pg/src/sqlexpr.rs",
  "crates/aip-pg/src/tenant.rs",
  "crates/aip-pg/src/ty.rs",
  "crates/aip-pg/src/writes.rs",
  "crates/aip-plan/Cargo.toml",
  "crates/aip-plan/src/lib.rs",
  "crates/aip-protocol/Cargo.toml",
  "crates/aip-protocol/src/lib.rs",
  "crates/aip-runtime/Cargo.toml",
  "crates/aip-runtime/src/auth.rs",
  "crates/aip-runtime/src/crypto.rs",
  "crates/aip-runtime/src/dispatch.rs",
  "crates/aip-runtime/src/dynamic.rs",
  "crates/aip-runtime/src/engine.rs",
  "crates/aip-runtime/src/error.rs",
  "crates/aip-runtime/src/exec.rs",
  "crates/aip-runtime/src/http.rs",
  "crates/aip-runtime/src/jobs.rs",
  "crates/aip-runtime/src/lib.rs",
  "crates/aip-runtime/src/migration.rs",
  "crates/aip-runtime/src/objects.rs",
  "crates/aip-runtime/src/outbound.rs",
  "crates/aip-runtime/src/rekey.rs",
  "crates/aip-runtime/src/schedule.rs",
  "crates/aip-runtime/src/schema.rs",
  "crates/aip-runtime/src/subscribe.rs",
  "crates/aip-runtime/src/validate.rs",
  "crates/aip-runtime/src/webhook.rs",
  "crates/aip-sema/Cargo.toml",
  "crates/aip-sema/src/check.rs",
  "crates/aip-sema/src/hints.rs",
  "crates/aip-sema/src/lib.rs",
  "crates/aip-sema/src/lower.rs",
  "crates/aip-sema/src/model.rs",
  "crates/aip-sema/src/pipeline.rs",
  "crates/aip-sema/src/to_core.rs",
  "crates/aip-sema/src/ty.rs",
  "crates/aip-service/Cargo.toml",
  "crates/aip-service/src/adapter.rs",
  "crates/aip-service/src/author_output.rs",
  "crates/aip-service/src/brokers.rs",
  "crates/aip-service/src/compat_inspect.rs",
  "crates/aip-service/src/config_json.rs",
  "crates/aip-service/src/credentials.rs",
  "crates/aip-service/src/delegation.rs",
  "crates/aip-service/src/deployed.rs",
  "crates/aip-service/src/diagnostics.rs",
  "crates/aip-service/src/effective_config.rs",
  "crates/aip-service/src/effective_config/compare.rs",
  "crates/aip-service/src/effective_config/defaults_contract.rs",
  "crates/aip-service/src/effective_config/service-defaults-v1.json",
  "crates/aip-service/src/effective_config/tests.rs",
  "crates/aip-service/src/effective_config/workload_budgets.rs",
  "crates/aip-service/src/effective_config/workload_budgets/app.aip",
  "crates/aip-service/src/effective_config/workload_budgets/service-defaults.json",
  "crates/aip-service/src/effective_config/workload_budgets/service-overrides.json",
  "crates/aip-service/src/effective_config/workload_budgets/tests.rs",
  "crates/aip-service/src/encryption_runtime.rs",
  "crates/aip-service/src/extension_scan.rs",
  "crates/aip-service/src/file_scan_config.rs",
  "crates/aip-service/src/infrastructure.rs",
  "crates/aip-service/src/lib.rs",
  "crates/aip-service/src/mysql_auth.rs",
  "crates/aip-service/src/mysql_effects.rs",
  "crates/aip-service/src/mysql_jobs.rs",
  "crates/aip-service/src/mysql_jobs/mysql_job_stores_tests.rs",
  "crates/aip-service/src/mysql_jobs/schedule_catchup_tests.rs",
  "crates/aip-service/src/mysql_jobs/workflows.rs",
  "crates/aip-service/src/mysql_rollout.rs",
  "crates/aip-service/src/mysql_service.rs",
  "crates/aip-service/src/mysql_tenancy.rs",
  "crates/aip-service/src/oauth_cli.rs",
  "crates/aip-service/src/objects_cli.rs",
  "crates/aip-service/src/preflight.rs",
  "crates/aip-service/src/privacy_cli.rs",
  "crates/aip-service/src/rag.rs",
  "crates/aip-service/src/rest_openapi.rs",
  "crates/aip-service/src/rollout_cli.rs",
  "crates/aip-service/src/secrets.rs",
  "crates/aip-service/src/tenancy_cli.rs",
  "crates/aip-service/src/triggers.rs",
  "crates/aip-service/src/user_oauth_config.rs",
  "crates/aip-syntax/Cargo.toml",
  "crates/aip-syntax/src/ast.rs",
  "crates/aip-syntax/src/diag.rs",
  "crates/aip-syntax/src/lexer.rs",
  "crates/aip-syntax/src/lib.rs",
  "crates/aip-syntax/src/parser.rs",
  "crates/aip-test-support/Cargo.toml",
  "crates/aip-test-support/build.rs",
  "crates/aip-test-support/src/lib.rs",
  "engine/aip-codegen/Cargo.toml",
  "engine/aip-codegen/src/aggregate_requests.rs",
  "engine/aip-codegen/src/aggregate_sidecar.rs",
  "engine/aip-codegen/src/canonical.rs",
  "engine/aip-codegen/src/compatibility.rs",
  "engine/aip-codegen/src/compatibility_manifest.rs",
  "engine/aip-codegen/src/compose_sidecar.rs",
  "engine/aip-codegen/src/lib.rs",
  "engine/aip-codegen/src/public_catalog.rs",
  "engine/aip-codegen/src/python.rs",
  "engine/aip-codegen/src/window_sidecar.rs",
  "engine/aip-codegen/src/write_sidecar.rs",
  "engine/aip-definition/Cargo.toml",
  "engine/aip-definition/examples/equipment-maintenance.aip",
  "engine/aip-definition/examples/sensor-network.aip",
  "engine/aip-definition/src/ast.rs",
  "engine/aip-definition/src/codes.rs",
  "engine/aip-definition/src/contract_metadata.rs",
  "engine/aip-definition/src/diag.rs",
  "engine/aip-definition/src/encryption.rs",
  "engine/aip-definition/src/enrich.rs",
  "engine/aip-definition/src/extract.rs",
  "engine/aip-definition/src/hlit.rs",
  "engine/aip-definition/src/hmap.rs",
  "engine/aip-definition/src/host.rs",
  "engine/aip-definition/src/isolation.rs",
  "engine/aip-definition/src/jobs.rs",
  "engine/aip-definition/src/lexer.rs",
  "engine/aip-definition/src/lib.rs",
  "engine/aip-definition/src/limits.rs",
  "engine/aip-definition/src/parser.rs",
  "engine/aip-definition/src/policy_advice.rs",
  "engine/aip-definition/src/sema.rs",
  "engine/aip-definition/src/string_literal.rs",
  "engine/aip-definition/src/syntax_card.rs",
  "engine/aip-definition/src/tenant_model.rs",
  "engine/aip-dev-checks/Cargo.toml",
  "engine/aip-dev-checks/src/lib.rs",
  "engine/aip-read/Cargo.toml",
  "engine/aip-read/src/backend.rs",
  "engine/aip-read/src/blind.rs",
  "engine/aip-read/src/catalog.rs",
  "engine/aip-read/src/external.rs",
  "engine/aip-read/src/id_wire.rs",
  "engine/aip-read/src/lib.rs",
  "engine/aip-read/src/mysql_rows.rs",
  "engine/aip-read/src/opened.rs",
  "engine/aip-read/src/plan.rs",
  "engine/aip-read/src/plan/grouped_report.rs",
  "engine/aip-read/src/plan/query_contract.rs",
  "engine/aip-read/src/plan/query_contract/tests.rs",
  "engine/aip-read/src/plan/window.rs",
  "engine/aip-read/src/result_rows.rs",
  "engine/aip-read/src/scalar.rs",
  "engine/aip-read/src/schema_catalog_v1.sql",
  "engine/aip-read/src/sqlgen.rs",
  "engine/aip-transport/Cargo.toml",
  "engine/aip-transport/src/admission.rs",
  "engine/aip-transport/src/auth.rs",
  "engine/aip-transport/src/budget.rs",
  "engine/aip-transport/src/client_codes.rs",
  "engine/aip-transport/src/cors.rs",
  "engine/aip-transport/src/credential_auth.rs",
  "engine/aip-transport/src/durable.rs",
  "engine/aip-transport/src/durable/schedule_catchup_tests.rs",
  "engine/aip-transport/src/durable/workflows.rs",
  "engine/aip-transport/src/durable/workflows_admission_tests.rs",
  "engine/aip-transport/src/egress.rs",
  "engine/aip-transport/src/encryption.rs",
  "engine/aip-transport/src/file_scan_store.rs",
  "engine/aip-transport/src/health.rs",
  "engine/aip-transport/src/hosting.rs",
  "engine/aip-transport/src/infrastructure.rs",
  "engine/aip-transport/src/job_pools.rs",
  "engine/aip-transport/src/job_spans.rs",
  "engine/aip-transport/src/lib.rs",
  "engine/aip-transport/src/messaging_transport.rs",
  "engine/aip-transport/src/metrics.rs",
  "engine/aip-transport/src/multipart_ingress.rs",
  "engine/aip-transport/src/oauth_transport.rs",
  "engine/aip-transport/src/object_transport.rs",
  "engine/aip-transport/src/operation.rs",
  "engine/aip-transport/src/otlp.rs",
  "engine/aip-transport/src/pool.rs",
  "engine/aip-transport/src/privacy.rs",
  "engine/aip-transport/src/rag_transport.rs",
  "engine/aip-transport/src/realtime.rs",
  "engine/aip-transport/src/relational.rs",
  "engine/aip-transport/src/relational_jobs.rs",
  "engine/aip-transport/src/rest_openapi.rs",
  "engine/aip-transport/src/rest_transport.rs",
  "engine/aip-transport/src/rollout.rs",
  "engine/aip-transport/src/schedule.rs",
  "engine/aip-transport/src/server.rs",
  "engine/aip-transport/src/shutdown.rs",
  "engine/aip-transport/src/slots.rs",
  "engine/aip-transport/src/socketio.rs",
  "engine/aip-transport/src/stream_transport.rs",
  "engine/aip-transport/src/tenancy.rs",
  "engine/aip-transport/src/trace.rs",
  "engine/aip-transport/src/triggers.rs",
  "engine/aip-transport/src/user_oauth_store.rs",
  "engine/aip-transport/src/wire_codes.rs",
  "engine/aip-transport/src/write_extension.rs",
  "engine/aip-worker/Cargo.toml",
  "engine/aip-worker/src/bootstrap.rs",
  "engine/aip-worker/src/capability.rs",
  "engine/aip-worker/src/capability/write.rs",
  "engine/aip-worker/src/cgroup.rs",
  "engine/aip-worker/src/cleanup_tests.rs",
  "engine/aip-worker/src/external.rs",
  "engine/aip-worker/src/frame_tests.rs",
  "engine/aip-worker/src/framing.rs",
  "engine/aip-worker/src/grant_tests.rs",
  "engine/aip-worker/src/host.rs",
  "engine/aip-worker/src/isolation.rs",
  "engine/aip-worker/src/lib.rs",
  "engine/aip-worker/src/outbox.rs",
  "engine/aip-worker/src/reap.rs",
  "engine/aip-worker/src/stream.rs",
  "engine/aip-worker/src/value_tests.rs",
  "engine/aip-worker/src/write.rs",
  "engine/aip-worker/workers/aip_ctx.py",
  "engine/aip-worker/workers/ctx.d.ts",
  "engine/aip-worker/workers/worker.mjs",
  "engine/aip-worker/workers/worker.py",
  "engine/aip-write/Cargo.toml",
  "engine/aip-write/src/composite.rs",
  "engine/aip-write/src/composite/tests.rs",
  "engine/aip-write/src/conflict.rs",
  "engine/aip-write/src/consent_gate.rs",
  "engine/aip-write/src/delegation.rs",
  "engine/aip-write/src/lease.rs",
  "engine/aip-write/src/lib.rs",
  "engine/aip-write/src/sealed.rs",
  "engine/aip-write/src/tenant_ctx.rs",
  "product/examples/default-starter/app.aip",
  "product/examples/default-starter/extensions/event.mjs",
  "product/examples/default-starter/extensions/event.py",
  "product/release.config.json",
  "product/sdk-toolchain/package-lock.json",
  "product/sdk-toolchain/package.json",
  "product/sdk/README.md",
  "product/sdk/compatibility.ts",
  "product/sdk/engine/cache.ts",
  "product/sdk/engine/generic.ts",
  "product/sdk/engine/owned-data.ts",
  "product/sdk/index.ts",
  "product/sdk/transport/declarations.ts",
  "product/sdk/transport/infrastructure.ts",
  "product/sdk/transport/jobs.ts",
  "product/sdk/transport/json-validation.ts",
  "product/sdk/transport/privacy.ts",
  "product/sdk/transport/query-websocket.ts",
  "product/sdk/transport/rag.ts",
  "product/sdk/transport/request-id.ts",
  "product/sdk/transport/session.ts",
  "product/sdk/transport/transport.ts",
  "product/sdk/transport/typed.ts",
  "product/sdk/transport/websocket.ts",
  "product/sdk/version.ts",
  "product/tools/app-manifest.mjs",
  "product/tools/app-package.mjs",
  "product/tools/build-sdk.mjs",
  "product/tools/dev-jwt.mjs",
  "product/tools/embedded-inputs.mjs",
  "product/tools/package.mjs",
  "product/tools/sdk-relocation.mjs",
  "product/tools/smoke.mjs",
  "product/tools/version.mjs",
  "rust-toolchain.toml",
]);
export const OPTIONAL_AUTHOR_BUILD_INPUTS = Object.freeze([
  "product/examples/author-kit/cases-decimal.json",
  "product/examples/author-kit/cases-safe.json",
  "product/examples/author-kit/compose-decimal.json",
  "product/examples/author-kit/compose-safe.json",
  "product/examples/author-kit/count-decimal.json",
  "product/examples/author-kit/count-safe.json",
  "product/examples/author-kit/extension-decimal.json",
  "product/examples/author-kit/extension-safe.json",
  "product/examples/author-kit/list.json",
  "product/examples/author-kit/operation.json",
  "product/examples/calibration-authoring/app.aip",
  "product/tools/author-kit.mjs",
]);
export const HISTORICAL_BUILD_INPUTS = Object.freeze([
  "spikes/spike-v1-fixture/Cargo.lock",
  "spikes/spike-v1-fixture/Cargo.toml",
  "spikes/spike-v1-fixture/src/main.rs",
  "spikes/spike-v11-dev-checks/Cargo.lock",
  "spikes/spike-v11-dev-checks/Cargo.toml",
  "spikes/spike-v2-read/Cargo.lock",
  "spikes/spike-v2-read/Cargo.toml",
  "spikes/spike-v3-write/Cargo.lock",
  "spikes/spike-v3-write/Cargo.toml",
  "spikes/spike-v4-worker/Cargo.lock",
  "spikes/spike-v4-worker/Cargo.toml",
  "spikes/spike-v5-sdk/Cargo.lock",
  "spikes/spike-v5-sdk/Cargo.toml",
  "spikes/spike-v5-sdk/sdk/aip.ts",
  "spikes/spike-v5-sdk/sdk/cache-fixture.json",
  "spikes/spike-v5-sdk/sdk/cache.test.ts",
  "spikes/spike-v5-sdk/sdk/cache.ts",
  "spikes/spike-v5-sdk/sdk/contract.ts",
  "spikes/spike-v5-sdk/sdk/cursor-types.ts",
  "spikes/spike-v5-sdk/sdk/expr-refs-types.ts",
  "spikes/spike-v5-sdk/sdk/filter-op-types.ts",
  "spikes/spike-v5-sdk/sdk/generic.ts",
  "spikes/spike-v5-sdk/sdk/lifetime.test.ts",
  "spikes/spike-v5-sdk/sdk/search-offset-types.ts",
  "spikes/spike-v5-sdk/sdk/traverse-many-types.ts",
  "spikes/spike-v5-sdk/sdk/type-neg.ts",
  "spikes/spike-v5-sdk/sdk/type-tests.ts",
  "spikes/spike-v5-sdk/sdk/variant/aip.ts",
  "spikes/spike-v5-sdk/sdk/variant/contract.ts",
  "spikes/spike-v5-sdk/sdk/variant/filter.ts",
  "spikes/spike-v6-transport/Cargo.lock",
  "spikes/spike-v6-transport/Cargo.toml",
  "spikes/spike-v6-transport/client/aggregate.test.ts",
  "spikes/spike-v6-transport/client/bundle-result-ids.test.ts",
  "spikes/spike-v6-transport/client/declarations.test.ts",
  "spikes/spike-v6-transport/client/declarations.ts",
  "spikes/spike-v6-transport/client/e2e.test.ts",
  "spikes/spike-v6-transport/client/expr-compose-bundle-http.test.ts",
  "spikes/spike-v6-transport/client/expr-refs-http.test.ts",
  "spikes/spike-v6-transport/client/extension-rejection.test.ts",
  "spikes/spike-v6-transport/client/generated-expr-compose.ts",
  "spikes/spike-v6-transport/client/generated-expr-refs.ts",
  "spikes/spike-v6-transport/client/generated-v12.ts",
  "spikes/spike-v6-transport/client/generated-v13-safe.ts",
  "spikes/spike-v6-transport/client/generated-v13-string.ts",
  "spikes/spike-v6-transport/client/generated-v14-safe-stale.ts",
  "spikes/spike-v6-transport/client/generated-v14-safe.ts",
  "spikes/spike-v6-transport/client/generated-v14-string-stale.ts",
  "spikes/spike-v6-transport/client/generated-v14-string.ts",
  "spikes/spike-v6-transport/client/generated-v15-safe-stale.ts",
  "spikes/spike-v6-transport/client/generated-v15-safe.ts",
  "spikes/spike-v6-transport/client/generated-v15-string-stale.ts",
  "spikes/spike-v6-transport/client/generated-v15-string.ts",
  "spikes/spike-v6-transport/client/generated-v16-safe-stale.ts",
  "spikes/spike-v6-transport/client/generated-v16-safe.ts",
  "spikes/spike-v6-transport/client/generated-v16-string-stale.ts",
  "spikes/spike-v6-transport/client/generated-v16-string.ts",
  "spikes/spike-v6-transport/client/grouped-report.test.ts",
  "spikes/spike-v6-transport/client/hardening.test.ts",
  "spikes/spike-v6-transport/client/infrastructure.test.ts",
  "spikes/spike-v6-transport/client/infrastructure.ts",
  "spikes/spike-v6-transport/client/job-cache.test.ts",
  "spikes/spike-v6-transport/client/jobs.test.ts",
  "spikes/spike-v6-transport/client/jobs.ts",
  "spikes/spike-v6-transport/client/json-validation.test.ts",
  "spikes/spike-v6-transport/client/json-validation.ts",
  "spikes/spike-v6-transport/client/lifetime.e2e.test.ts",
  "spikes/spike-v6-transport/client/operation-stream.test.ts",
  "spikes/spike-v6-transport/client/operations.test.ts",
  "spikes/spike-v6-transport/client/ordinary-list-descriptor.test.ts",
  "spikes/spike-v6-transport/client/privacy.test.ts",
  "spikes/spike-v6-transport/client/privacy.ts",
  "spikes/spike-v6-transport/client/query-websocket.test.ts",
  "spikes/spike-v6-transport/client/query-websocket.ts",
  "spikes/spike-v6-transport/client/rag.test.ts",
  "spikes/spike-v6-transport/client/rag.ts",
  "spikes/spike-v6-transport/client/read-sse-refusal.test.ts",
  "spikes/spike-v6-transport/client/recovery.test.ts",
  "spikes/spike-v6-transport/client/request-id.test.ts",
  "spikes/spike-v6-transport/client/request-id.ts",
  "spikes/spike-v6-transport/client/scalar-validation.test.ts",
  "spikes/spike-v6-transport/client/session.e2e.test.ts",
  "spikes/spike-v6-transport/client/session.test.ts",
  "spikes/spike-v6-transport/client/status-wait.test.ts",
  "spikes/spike-v6-transport/client/transport.ts",
  "spikes/spike-v6-transport/client/traverse-many.test.ts",
  "spikes/spike-v6-transport/client/traverse-many.type-tests.ts",
  "spikes/spike-v6-transport/client/typed.ts",
  "spikes/spike-v6-transport/client/unsettled-codes.test.ts",
  "spikes/spike-v6-transport/client/upsert.test.ts",
  "spikes/spike-v6-transport/client/uuid.test.ts",
  "spikes/spike-v6-transport/client/v12-contract.test.ts",
  "spikes/spike-v6-transport/client/v12-type-neg.ts",
  "spikes/spike-v6-transport/client/v12-type-tests.ts",
  "spikes/spike-v6-transport/client/v12.e2e.test.ts",
  "spikes/spike-v6-transport/client/v13-binding.test.ts",
  "spikes/spike-v6-transport/client/v13-type-tests.ts",
  "spikes/spike-v6-transport/client/v13.legacy.test.ts",
  "spikes/spike-v6-transport/client/v13.safe.test.ts",
  "spikes/spike-v6-transport/client/v13.string.test.ts",
  "spikes/spike-v6-transport/client/v14-envelope.test.ts",
  "spikes/spike-v6-transport/client/v14-http.test.ts",
  "spikes/spike-v6-transport/client/v14-type-tests.ts",
  "spikes/spike-v6-transport/client/v15-http.test.ts",
  "spikes/spike-v6-transport/client/v15-type-tests.ts",
  "spikes/spike-v6-transport/client/v16-http.test.ts",
  "spikes/spike-v6-transport/client/v16-type-tests.ts",
  "spikes/spike-v6-transport/client/v16_python_http.py",
  "spikes/spike-v6-transport/client/websocket.test.ts",
  "spikes/spike-v6-transport/client/websocket.ts",
  "spikes/spike-v6-transport/client/window.test.ts",
  "spikes/spike-v6-transport/client/wire-json.test.ts",
]);

const formal = new Set([...REQUIRED_BUILD_INPUTS, ...OPTIONAL_AUTHOR_BUILD_INPUTS]);
const historical = new Set(HISTORICAL_BUILD_INPUTS);
const cliTests = new Map([
  ["mysql_adoption_flow", "mysql"],
  ["adapter_differential", "mysql"],
  ["mysql_managed_jobs", "mysql"],
  ["mysql_rollout_gates", "mysql"],
  ["mysql_ops09_resilience", "mysql"],
  ["mysql_graceful_shutdown", "mysql"],
  ["mysql_job_retention", "mysql"],
  ["mysql_compat_coexistence", "mysql"],
  ["mysql_job_ctx_capabilities", "mysql"],
  ["mysql_facereview_reads", "mysql"],
  ["mysql_facereview_recommend", "mysql"],
  ["mysql_facereview_watch", "mysql"],
  ["mysql_user_oauth_jobs", "mysql"],
  ["mysql_webhooks", "mysql"],
  ["mysql_external_effects", "mysql"],
  ["mysql_facereview_admin", "mysql"],
  ["mysql_facereview_admin_ui", "mysql"],
  ["field_policy_e2e", "poc-runtime"],
  ["ariari_e2e", "poc-runtime"],
  ["core_semantic_fixture", "poc-runtime"],
  ["cms_e2e", "poc-runtime"],
  ["evolve_e2e", "poc-runtime"],
  ["encrypt_e2e", "poc-runtime"],
  ["saas_e2e", "poc-runtime"],
  ["migration_e2e", "poc-runtime"],
  ["outbound_e2e", "poc-runtime"],
  ["search_e2e", "poc-runtime"],
  ["shop_e2e", "poc-runtime"],
  ["subscribe_e2e", "poc-runtime"],
  ["rule_order_e2e", "poc-runtime"],
  ["unavailable", "poc-runtime"],
  ["golden", "poc-runtime"],
]);
function safeName(name) {
  return name.length <= 512 && !isAbsolute(name) && /^[A-Za-z0-9._/-]+$/u.test(name) &&
    name.split("/").every(part => part && ![".", "..", ".git", "target", "node_modules", "__pycache__"].includes(part));
}
export function classifyInput(name) {
  if (!safeName(name)) throw new Error("unsafe source path");
  if (formal.has(name)) return "formal";
  if (historical.has(name)) return "historical";
  throw new Error("unsupported source inventory path: " + name);
}

export function parseInventory(bytes) {
  const text = utf8(bytes);
  if (!text.endsWith("\n") || text.includes("\r")) throw new Error("invalid source checksum format");
  const rows = new Map();
  for (const line of text.slice(0,-1).split("\n")) {
    const match = /^([a-f0-9]{64})  (.+)$/u.exec(line);
    if (!match) throw new Error("invalid source checksum row");
    const [, digest, name] = match;
    const kind = classifyInput(name);
    if (rows.has(name)) throw new Error("duplicate source checksum path: " + name);
    rows.set(name, {digest, kind});
    if (rows.size > 10000) throw new Error("source inventory exceeds bounded input count");
  }
  for (const name of REQUIRED_BUILD_INPUTS) {
    if (rows.get(name)?.kind !== "formal") throw new Error("required formal input missing: " + name);
  }
  if (OPTIONAL_AUTHOR_BUILD_INPUTS.some(name=>rows.has(name))) {
    for(const name of OPTIONAL_AUTHOR_BUILD_INPUTS) {
      if(rows.get(name)?.kind!=="formal")throw new Error("partial optional author-tool source group: "+name);
    }
  }
  if ([...rows.values()].some(row => row.kind === "historical")) {
    for (const name of HISTORICAL_BUILD_INPUTS) {
      if (rows.get(name)?.kind !== "historical") throw new Error("partial historical compatibility group: " + name);
    }
  }
  return rows;
}

// Not a general TOML writer. The canonical CLI manifest uses a deliberately
// strict, line-oriented test registration form. Refuse unfamiliar syntax
// instead of dropping any unknown declaration, comment or target attribute.
// Unlike a rewrite via JSON, every other byte (features, deps, paths, bins,
// lints, comments, test-independent tables) is retained verbatim.
export function projectCliManifest(bytes) {
  const text = utf8(bytes);
  if (!text.endsWith("\n") || /\r|"""|'''/u.test(text)) throw new Error("unsupported CLI manifest syntax");
  const headers = [];
  const pattern = /^[ \t]*(\[\[([^\[\]\n]+)\]\]|\[([^\[\]\n]+)\])[ \t]*(?:#[^\n]*)?\n/gmu;
  for (const match of text.matchAll(pattern)) {
    headers.push({start:match.index, end:match.index+match[0].length, label:(match[2]??match[3]).trim(),
      array:match[2]!==undefined, raw:match[0]});
  }
  const packages = headers.filter(h => !h.array && h.label === "package");
  if (packages.length !== 1 || packages[0].raw !== "[package]\n") throw new Error("unsupported CLI package table");
  const packageIndex = headers.indexOf(packages[0]);
  const packageBody = text.slice(packages[0].end, headers[packageIndex+1]?.start??text.length);
  if (/^[ \t]*(?:autotests|"autotests"|'autotests')[ \t]*=/mu.test(packageBody)) throw new Error("unexpected CLI autotests setting");
  // Unknown array tables (including quoted/noncanonical test headers)
  // require review rather than guessing how Cargo discovers their targets.
  if(headers.some(h=>h.array&&!["bin","test"].includes(h.label)))throw new Error("unsupported CLI array table");
  const remove = [];
  const names = new Set();
  for (let i=0;i<headers.length;i++) {
    const h=headers[i];
    if (!h.array || h.label !== "test") continue;
    if(h.start<packages[0].end)throw new Error("CLI test table precedes package table");
    const end=headers[i+1]?.start??text.length;
    const body=text.slice(h.end,end);
    const fields=/^name = "([A-Za-z0-9_-]+)"\nrequired-features = \["(mysql|poc-runtime)"\]\n\n*$/u.exec(body);
    if (h.raw!=="[[test]]\n" || !fields || cliTests.get(fields[1]) !== fields[2] || names.has(fields[1])) throw new Error("unsupported explicit CLI test registration");
    names.add(fields[1]);
    remove.push({start:h.start,end});
  }
  // A noncanonical test header must not evade the table scanner.
  const candidateHeaderCount=(text.match(/^[ \t]*\[\[[ \t]*test[ \t]*\]\]/gmu)??[]).length;
  if (names.size!==cliTests.size || candidateHeaderCount!==names.size) throw new Error("CLI test registration shape changed");
  let projected=text;
  for (const span of remove.reverse()) projected=projected.slice(0,span.start)+projected.slice(span.end);
  const point=packages[0].end;
  projected=projected.slice(0,point)+"autotests = false\n"+projected.slice(point);
  return {bytes:Buffer.from(projected,"utf8"), removedCount:names.size, names:[...names]};
}

function inside(parent, child) {
  const r=relative(parent,child);
  return r==="" || (!isAbsolute(r) && r!==".." && !r.startsWith(".."+sep));
}

async function normalInput(root,name,digest) {
  const parts=name.split("/");
  let path=root;
  for(let i=0;i<parts.length;i++){
    path=join(path,parts[i]);
    const info=await lstat(path);
    if(info.isSymbolicLink() || (i===parts.length-1 ? !info.isFile() : !info.isDirectory()))
      throw new Error("source must be a normal non-symlink file: "+name);
    if(i===parts.length-1 && info.size>64*1024*1024)throw new Error("source input exceeds bounded file size: "+name);
  }
  if(!inside(root,await realpath(path)))throw new Error("source escapes root: "+name);
  const bytes=await readFile(path);
  if(sha256(bytes)!==digest)throw new Error("source digest mismatch: "+name);
  return bytes;
}

// Capture identity immediately after creating a private, fresh directory.
export async function assertOwnedOutput(path, identity) {
  const info=await lstat(path,{bigint:true});
  if(!info.isDirectory() || info.isSymbolicLink() || info.dev!==identity.dev || info.ino!==identity.ino)
    throw new Error("staging output identity changed; refusing to write or remove it");
}
export async function cleanupOwnedOutput(path, identity) {
  // No claim of safety against an adversarial concurrent parent renaming
  // directories between the check and filesystem operations. Private parent
  // and controlled source are required.
  await assertOwnedOutput(path,identity);
  await rm(path,{recursive:true,force:false});
}

export async function stageBuildSource({root, manifest, expectedSha256, out, formalOnly}) {
  if(formalOnly!==true || !dig.test(expectedSha256??""))throw new Error("explicit --formal-only and trusted --manifest-sha256 are required");
  const source=await realpath(resolve(root));
  if(!(await lstat(source)).isDirectory())throw new Error("source root must be a directory");
  const manifestInfo=await lstat(resolve(manifest));
  if(!manifestInfo.isFile()||manifestInfo.isSymbolicLink()||manifestInfo.size>8*1024*1024)throw new Error("source checksum input must be a normal bounded file");
  const manifestBytes=await readFile(resolve(manifest));
  if(sha256(manifestBytes)!==expectedSha256)throw new Error("source checksum manifest digest mismatch");
  const inventory=parseInventory(manifestBytes);
  const destination=join(await realpath(dirname(resolve(out))), resolve(out).split(sep).at(-1));
  if(inside(source,destination))throw new Error("fresh output must be outside source root");

  // Every original row (including explicitly omitted historical group rows)
  // must verify before the staging directory is even created.
  let originalCli;
  for(const [name,row] of inventory){
    const bytes=await normalInput(source,name,row.digest);
    if(name===CLI)originalCli=bytes;
  }
  const projection=projectCliManifest(originalCli);
  await mkdir(destination,{mode:0o700}); // fresh; never reuse an existing dir
  const identity=await lstat(destination,{bigint:true});
  if(!identity.isDirectory()||identity.isSymbolicLink())throw new Error("staging output identity changed");
  try {
    const original=[], staged=[];
    let historicalCount=0;
    for(const [name,row] of [...inventory].sort(([a],[b])=>a<b?-1:a>b?1:0)){
      if(row.kind==="historical"){historicalCount++;continue;}
      // Recheck while copying as well, so a source mutation after preflight
      // cannot be staged under the already verified input hash.
      const verified=await normalInput(source,name,row.digest);
      const bytes=name===CLI?projection.bytes:verified;
      await assertOwnedOutput(destination,identity);
      const file=join(destination,name);
      await mkdir(dirname(file),{recursive:true});
      await writeFile(file,bytes,{flag:"wx"});
      original.push(row.digest+"  "+name);
      staged.push(sha256(bytes)+"  "+name);
    }
    const originalManifest=original.join("\n")+"\n";
    const stagedManifest=staged.join("\n")+"\n";
    const receipt={
      format:"aip-build-source-projection/1", scope:"formal-product-build-source-only",
      sourceChecksumManifestSha256:expectedSha256, originalFormalInputsSha256:sha256(originalManifest),
      stagedBuildInputsSha256:sha256(stagedManifest), inputRows:inventory.size,
      excludedHistoricalRows:historicalCount, stagedSourceFiles:staged.length,
      cliManifest:{originalSha256:inventory.get(CLI).digest,projectedSha256:sha256(projection.bytes),
        removedExplicitTestTargets:projection.removedCount,autotests:false},
      cargoLockSha256:inventory.get("Cargo.lock").digest,
      testDistribution:"full original checkout and its canonical Cargo test/CI selectors remain unchanged",
    };
    await assertOwnedOutput(destination,identity);
    await writeFile(join(destination,"ORIGINAL_FORMAL_SOURCE_SHA256SUMS"),originalManifest,{flag:"wx"});
    await writeFile(join(destination,"BUILD_SOURCE_SHA256SUMS"),stagedManifest,{flag:"wx"});
    await writeFile(join(destination,"SOURCE_PROJECTION.json"),JSON.stringify(receipt,null,2)+"\n",{flag:"wx"});
    return receipt;
  } catch(error) {
    try { await cleanupOwnedOutput(destination,identity); }
    catch(cleanupError) { throw new Error(error.message+"; "+cleanupError.message,{cause:error}); }
    throw error;
  }
}

function argumentsOf(args){
  const result={};
  const names={"--root":"root","--manifest":"manifest","--manifest-sha256":"expectedSha256","--out":"out","--formal-only":"formalOnly"};
  for(let i=0;i<args.length;i++){
    const key=names[args[i]];
    if(!key || Object.hasOwn(result,key))throw new Error("unknown/repeated build-source argument");
    if(key==="formalOnly"){result[key]=true;continue;}
    const value=args[++i];
    if(!value||value.startsWith("--"))throw new Error("missing build-source argument value");
    result[key]=value;
  }
  if(!["root","manifest","expectedSha256","out","formalOnly"].every(key=>Object.hasOwn(result,key)))
    throw new Error("usage: stage-formal-build-source.mjs --formal-only --root <source> --manifest <SOURCE_SHA256SUMS> --manifest-sha256 <trusted sha256> --out <fresh directory>");
  return result;
}
if(process.argv[1] && import.meta.url===pathToFileURL(resolve(process.argv[1])).href){
  try{const receipt=await stageBuildSource(argumentsOf(process.argv.slice(2)));console.log(JSON.stringify({ok:true,...receipt}));}
  catch(error){console.error(error.message);process.exitCode=1;}
}
