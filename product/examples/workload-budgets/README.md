# Effective workload budgets, without reading implementation defaults

When configuring a managed model, retrieval workload, stream or worker budget, operators and AI authors should be able to distinguish a supplied value from a typed default without reproducing Rust default functions in application tooling or exposing integration identifiers. This example uses purely synthetic sections; it is a **static preflight** example, not a deployable service.

The existing CLI is the entry point; no new command, provider call or external dependency is needed:

```sh
fixture=crates/aip-service/src/effective_config/workload_budgets
aip service preflight "$fixture/app.aip" --config "$fixture/service-defaults.json"
aip service preflight "$fixture/app.aip" --config "$fixture/service-overrides.json"
```

Do not use `--live` for this example. The files contain synthetic placeholder provider references, worker/key paths and names that are never needed by the workload-budget projection. The broader preflight may report unmet runtime prerequisites; inspect `effectiveConfig.workloadBudgets`, not the overall result as a readiness guarantee.

Before this feature, comparing these two configurations required reading the RAG/provider, worker/model and OTLP struct defaults and interpreting each omitted field separately. The existing general effectiveConfig report did not include these workload limits. The new allow-listed local report makes the following distinction explicit:

| Static field path (zero-based index) | Default profile | Partial override profile |
|---|---|---|
| rag.embeddingProviders[0].fields.timeout_ms | 30000, default | 12000, explicit |
| rag.embeddingProviders[0].fields.max_in_flight | 8, default | 2, explicit |
| rag.embeddingProviders[0].fields.max_batch_items | 16, default | 16, default |
| rag.embeddingProviders[1].fields.max_in_flight | 3, explicit | 3, explicit |
| rag.corpora[0].fields.overlap_chars | 0, default | 16, explicit |
| rag.corpora[0].fields.max_owner_chunks | null, default | null, explicit-null |
| workers.models[0].tokenBudget.configured | false, default | true, explicit |
| workers.outboundWebhooks[0].fields.timeout_ms | 10000, default | 4000, explicit |
| otlp.fields.timeout_ms | 5000, default | 2500, explicit |

Each leaf is `{"value":...,"source":"default"|"explicit"|"explicit-null"}`, using the already parsed typed configuration, not a separate source of defaults. These example values are the existing declared defaults/overrides; the permanent preflight tests compare them to the actual typed config before this feature is adopted. Optional sections explicitly set to null are reported as not configured with `source:"explicit-null"`; omitted top-level workload sections remain absent from the projection. An absent nested budget does not imply a newly fabricated numeric cap. Existing static parser refusal on invalid or unknown values is unchanged.

The optional `aip-workload-budgets/1` object has `scope:"static-config-only"` and `readinessChecked:false`. It includes numeric corpus chunk/document/context/token limits, embedding and answer provider timeout/concurrency limits, worker resource caps, integration request/response and stream frame/timeout bounds, model input/output/token budget, outbound webhook timeout/body bound and OTLP timeout.

Lists are indexed in original configuration order so an operator can correlate them locally. No corpus/provider/model/integration names, provider URLs, worker directory/executable paths, key/env names, headers or credential values are copied to this projection. There is no lookup of environment or actual provider behavior. It does not attest quota enforcement, network/worker health, schema/authorization, hardware isolation, deployment readiness or actual spend. Existing runtime config, provider choice and authorization remain the authority.

A focused test runs the real static preflight entrypoint against both fixture configurations, compares its output to typed values, checks partial/default/null cases and demonstrates that old effective-config fields are byte/data-equivalent when this optional report is removed. This is separate from native provider/worker execution and release verification.
