//! Product assembly reuses the validated definition, authorization, SQL and SDK engines.
mod adapter;
mod author_output;
mod brokers;
mod compat_inspect;
mod compensation_cli;
mod config_json;
mod delegation;
mod deployed;
mod diagnostics;
pub mod encryption_runtime;
mod extension_scan;
mod file_scan_config;
mod idp_config;
mod principal_links;
mod infrastructure;
mod oauth_cli;
mod objects_cli;
mod outbox_status;
mod preflight;
mod privacy_cli;
mod rag;
mod rest_openapi;
mod rollout_cli;
mod secrets;
mod tenancy_cli;
mod triggers;
mod user_oauth_config;
mod worker_author_output;
use adapter::Adapter;
use clap::{Subcommand, ValueEnum};
pub use compensation_cli::Compensation;
#[cfg(test)]
use diagnostics::redact_json_reason;
use diagnostics::{check_report, definition_rejected, error, error_with_reason, finish, json_error, output_error, report, server_start_error};
use serde::Deserialize;
use serde_json::{Value, json};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use std::{
    fs,
    future::Future,
    io::{Read, Write},
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Arc,
};

const SOURCE_BYTES: usize = 1 << 20;
const CONFIG_BYTES: usize = 64 << 10;
const INTEGRATION_DNS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Subcommand)]
pub enum Command {
    /// Read OIDC discovery and JWKS metadata without changing provider or application resources
    IdpReadiness {
        /// Expected issuer. If supplied alone, the standard discovery path is derived from it.
        #[arg(long, conflicts_with_all = ["discovery_url", "expected_issuer"])]
        issuer: Option<String>,
        /// Explicit OIDC discovery endpoint; requires --expected-issuer for exact comparison.
        #[arg(long, requires = "expected_issuer", conflicts_with = "issuer")]
        discovery_url: Option<String>,
        /// Exact issuer value expected in discovery metadata when --discovery-url is used.
        #[arg(long, requires = "discovery_url")]
        expected_issuer: Option<String>,
    },
    /// Validate any of the five caller-definition formats; optionally check compatibility with PostgreSQL managed init
    Check {
        file: PathBuf,
        #[arg(long)]
        dev_checks: bool,
        /// Also validate the definition against the PostgreSQL owned-schema init path (no database connection).
        #[arg(long)]
        for_postgres_init: bool,
    },
    /// Deployment pre-flight: report, as one machine-readable document (`aip-preflight/1`), whether this definition, configuration,
    /// binary and database adapter can be served, which feature each part needs and how SUPPORT.md classifies it, what is unmet and
    /// how to fix it. Offline unless `--live`. Exit 0 when nothing blocks, 1 otherwise; the document is on stdout either way.
    Preflight {
        file: PathBuf,
        /// The service configuration to check the definition against. Without it only the definition and the adapter matrix are checked.
        #[arg(long)]
        config: Option<PathBuf>,
        /// The adapter to check when there is no configuration (`postgres`, `mysql` or `mariadb`).
        #[arg(long)]
        adapter: Option<String>,
        /// Also check what only the target environment can answer: the worker launcher of this host, the database, the deployed
        /// marker and the pending migration plan (PostgreSQL). Read only.
        #[arg(long, requires = "config")]
        live: bool,
    },
    /// List caller-facing capabilities declared in a local definition (no database or deployment checks)
    Catalog {
        file: PathBuf,
        #[arg(long, value_enum, default_value = "decimal")]
        wire: Wire,
        /// Print only the caller-visible declarations (`aip-public-declarations/1`) and the feature registry: the exact value
        /// an authenticated `POST /capabilities` returns for the `projection` opt-in and the SDKs expose.
        #[arg(long, conflicts_with = "canonical")]
        public: bool,
        /// Print the language-independent canonical contract model (`aip-canonical-contract/1`) with its fingerprint next to the
        /// legacy public fingerprint for each scope. The legacy value is still the one clients pin (FINAL-01).
        #[arg(long)]
        canonical: bool,
        /// Print a local standalone aggregate request catalog: required typed inputs and declared direct caller filters,
        /// without checking a deployed service or changing its public declaration projection.
        #[arg(long, conflicts_with_all = ["public", "canonical", "write_requests", "compose_requests"])]
        aggregate_requests: bool,
        /// Print local ordinary create requests covered by the opt-in write sidecar: typed fields,
        /// nullable values and declared database-default omission without checking a deployed service.
        #[arg(long, conflicts_with_all = ["public", "canonical", "aggregate_requests", "compose_requests"])]
        write_requests: bool,
        /// Print local declared typed compose requests without execution or adapter checks.
        #[arg(long, conflicts_with_all = ["public", "canonical", "aggregate_requests", "write_requests"])]
        compose_requests: bool,
    },
    /// Generate offline OpenAPI 3.1 for explicitly configured native REST routes (no database, network or secret provider).
    RestOpenapi {
        file: PathBuf,
        #[arg(long)]
        config: PathBuf,
    },
    /// Compare the redacted static effective settings of two local service configurations.
    ConfigDiff {
        #[arg(long)]
        before: PathBuf,
        #[arg(long)]
        after: PathBuf,
    },
    /// Compare two local definitions using normalized execution facts and SDK fingerprints
    Diff {
        file: PathBuf,
        #[arg(long)]
        against: PathBuf,
        #[arg(long, value_enum, default_value = "decimal")]
        wire: Wire,
        /// Also compare the canonical contract model of both definitions: canonical and legacy fingerprints side by side, whether they
        /// agree on changed/unchanged, and the paths where the contract meaning differs.
        #[arg(long)]
        canonical: bool,
    },
    /// Build the operator manifest that lets two adjacent versions of one definition answer each other (OPS-01). Either definition may be
    /// any of the five authoring forms (`.aip`, `.e.ts`, `.e.py`, `.h.ts`, `.h.py`). Refuses a pair whose existing operations, policies or
    /// other facts differ, that adds anything but synchronous effect-none reads and durable jobs, or whose fingerprint does not change.
    /// With only `--allow-read` and Code DSL files it writes the original `/1` manifest; any other flag writes `/2`.
    CompatPlan {
        /// The older definition (any of the five authoring forms)
        #[arg(long)]
        old: PathBuf,
        /// The newer definition (any of the five authoring forms)
        #[arg(long)]
        new: PathBuf,
        #[arg(long, value_enum, default_value = "decimal")]
        wire: Wire,
        /// The contract surface the deployments serve: `apply`, `extensions` or `all-extensions`. Every adapter serves and announces
        /// `all-extensions`, the fingerprint `aip service gen` writes into an SDK; the narrower scopes are for manifests of older deployments.
        #[arg(long, default_value = "all-extensions")]
        scope: String,
        /// A shared synchronous read operation both versions may answer for the other. Repeat for several.
        #[arg(long = "allow-read")]
        allow_read: Vec<String>,
        /// A shared resource read (`Resource`) or aggregate (`Resource.aggregate`) both versions may answer through `/read`.
        #[arg(long = "allow-resource-read")]
        allow_resource_read: Vec<String>,
        /// A shared write action both versions may apply: a transition (`Resource.transition`), `Resource.$create`, `Resource.$upsert`
        /// or `Resource.$compose`. A bundle is allowed only when every step is listed.
        #[arg(long = "allow-write")]
        allow_write: Vec<String>,
        /// A shared public write extension (`Resource.name`)
        #[arg(long = "allow-write-extension")]
        allow_write_extension: Vec<String>,
        /// A shared durable job both versions may enqueue for the other and follow through the job routes
        #[arg(long = "allow-job")]
        allow_job: Vec<String>,
        /// Write the manifest here instead of printing it
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Inspect candidate public compatibility actions between two local definitions without creating a manifest or granting access.
    CompatInspect {
        #[arg(long)]
        old: PathBuf,
        #[arg(long)]
        new: PathBuf,
        #[arg(long, value_enum, default_value = "decimal")]
        wire: Wire,
        #[arg(long, default_value = "all-extensions")]
        scope: String,
    },
    /// Derive exact existing SDK client-selection arguments from an explicit operator manifest and two local definitions.
    /// The supplied server marker digest is not inferred or verified; no deployment or authorization is checked.
    CompatClientSelection {
        #[arg(long)]
        manifest: PathBuf,
        #[arg(long)]
        local: PathBuf,
        #[arg(long)]
        server_definition: PathBuf,
        #[arg(long)]
        peer_fingerprint: String,
        #[arg(long)]
        server_facts_digest: String,
        #[arg(long, value_enum, default_value = "decimal")]
        wire: Wire,
        #[arg(long, default_value = "all-extensions")]
        scope: String,
    },
    /// Plan a PostgreSQL read or aggregate from a JSON request without executing it
    ExplainRead {
        file: PathBuf,
        /// JSON request file
        #[arg(long, required_unless_present = "request_stdin", conflicts_with = "request_stdin")]
        request: Option<PathBuf>,
        /// Read one bounded JSON request from stdin to EOF instead of --request
        #[arg(long)]
        request_stdin: bool,
        #[arg(long, value_enum, default_value = "decimal")]
        wire: Wire,
        /// Hypothetical internal actor id (not an authenticated session)
        #[arg(long)]
        actor: Option<i64>,
        /// Explicit hypothetical RFC3339 clock value
        #[arg(long)]
        now: String,
        /// Include generated SQL for local debugging; bound parameter values are never printed
        #[arg(long)]
        sql: bool,
    },
    /// Check a public SQL write request's structure using the native PostgreSQL validators, without executing it
    ExplainWrite {
        file: PathBuf,
        /// JSON request object file (not the outer idempotency envelope)
        #[arg(long, required_unless_present = "request_stdin", conflicts_with = "request_stdin")]
        request: Option<PathBuf>,
        /// Read one bounded JSON request from stdin to EOF instead of --request
        #[arg(long)]
        request_stdin: bool,
        #[arg(long, value_enum, default_value = "decimal")]
        wire: Wire,
    },
    /// Explain a declared operation's contract without running a worker or accessing a database
    ExplainOperation {
        file: PathBuf,
        #[arg(long)]
        name: String,
        /// Optional JSON input record file; validated locally without invoking the operation.
        #[arg(long, conflicts_with = "input_stdin")]
        input: Option<PathBuf>,
        /// Read one bounded JSON input record from stdin to EOF instead of --input
        #[arg(long)]
        input_stdin: bool,
        #[arg(long, value_enum, default_value = "decimal")]
        wire: Wire,
    },
    /// Explain a public resource extension and optionally validate its input without invoking a worker
    ExplainExtension {
        file: PathBuf,
        /// Public extension name in Resource.name form
        #[arg(long)]
        name: String,
        /// Optional JSON input record file
        #[arg(long, conflicts_with = "input_stdin")]
        input: Option<PathBuf>,
        /// Read one bounded JSON input record from stdin to EOF instead of --input
        #[arg(long)]
        input_stdin: bool,
        #[arg(long, value_enum, default_value = "decimal")]
        wire: Wire,
    },
    /// Generate private local authoring types for one existing Worker ABI1 member (never a client binding or deployment input).
    #[command(hide = true)]
    WorkerAuthor {
        file: PathBuf,
        /// The local operation name or Resource.extension name.
        #[arg(long)]
        member: String,
        #[arg(long, value_enum, default_value = "decimal")]
        wire: Wire,
        #[arg(long, value_enum, default_value = "ts")]
        lang: BindingLanguage,
        /// Fresh .d.ts or .pyi path in a private directory outside the definition directory.
        #[arg(long)]
        out: PathBuf,
    },
    /// Generate caller contract bindings for the shared product SDK (declared read/apply/operation/extensions)
    Gen {
        file: PathBuf,
        /// Integer ID wire format: decimal strings or safe JSON numbers. Match the deployment.
        #[arg(long, value_enum, default_value = "decimal")]
        wire: Wire,
        #[arg(long)]
        out: PathBuf,
        /// TypeScript SDK module specifier. Python always imports aip_sdk.
        #[arg(long, default_value = "@aip/sdk")]
        sdk_import: String,
        /// Binding language: TypeScript or Python.
        #[arg(long, value_enum, default_value = "ts")]
        lang: BindingLanguage,
        /// TypeScript legacy binding scope: omit worker write-extension descriptors, retaining ordinary read/apply/operation descriptors. Not an authorization mode.
        #[arg(long)]
        read_only: bool,
        /// Generate a separate local typed aggregate request sidecar, not the normal binding.
        #[arg(long, conflicts_with_all = ["read_only", "write_requests", "window_requests", "compose_requests"], requires = "binding_import", group = "author_sidecar")]
        aggregate_requests: bool,
        /// Generate separate local typed ordinary create requests for Time/Url and database-default omission.
        #[arg(long, conflicts_with_all = ["read_only", "aggregate_requests", "window_requests", "compose_requests"], requires = "binding_import", group = "author_sidecar")]
        write_requests: bool,
        /// Generate a separate local Python typed window request sidecar.
        #[arg(long, conflicts_with_all = ["read_only", "aggregate_requests", "write_requests", "compose_requests"], requires = "binding_import", group = "author_sidecar")]
        window_requests: bool,
        /// Generate separate local typed compose requests with exact declared source compatibility.
        #[arg(long, conflicts_with_all = ["read_only", "aggregate_requests", "write_requests", "window_requests"], requires = "binding_import", group = "author_sidecar")]
        compose_requests: bool,
        /// Generate a separate local typed-refusal sidecar: the declared `error` names each transition and operation can refuse with.
        #[arg(long, conflicts_with_all = ["read_only"], requires = "binding_import", group = "author_sidecar")]
        rule_refusals: bool,
        /// Import path of the normal full generated binding (required for a local authoring sidecar).
        #[arg(long, requires = "author_sidecar")]
        binding_import: Option<String>,
    },
    /// Read an external schema; write a deny-all definition draft and physical mapping.
    Introspect {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        source_schema: String,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        mapping_out: PathBuf,
    },
    /// Adopt external tables through views in a fresh AIP schema, without business DDL.
    AdoptExternal {
        file: PathBuf,
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        apply: Option<String>,
    },
    /// Create a fresh owned schema and its deployment journal
    Init {
        file: PathBuf,
        #[arg(long)]
        config: PathBuf,
    },
    /// Print a deployment plan, or apply exactly the acknowledged plan digest
    Migrate {
        file: PathBuf,
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        migration: Option<PathBuf>,
        #[arg(long)]
        apply: Option<String>,
    },
    /// Review an operator-only PostgreSQL bounded nullable Int backfill and its progress-infrastructure DDL
    BackfillPlan {
        file: PathBuf,
        #[arg(long)]
        config: PathBuf,
        #[command(flatten)]
        request: BackfillRequest,
    },
    /// Start exactly the approved backfill plan (including explicitly reviewed progress metadata, if absent)
    BackfillStart {
        file: PathBuf,
        #[arg(long)]
        config: PathBuf,
        #[command(flatten)]
        request: BackfillRequest,
        #[arg(long)]
        apply: String,
    },
    /// Execute one bounded, idempotently keyed chunk of an approved started backfill
    BackfillStep {
        file: PathBuf,
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        apply: String,
        #[arg(long)]
        step_key: String,
        /// Optional count no larger than the reviewed chunk bound
        #[arg(long)]
        max_rows: Option<i64>,
    },
    /// Read a backfill job and optionally recover one committed step receipt
    BackfillStatus {
        file: PathBuf,
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        apply: String,
        #[arg(long)]
        step_key: Option<String>,
    },
    /// Adopt a verified prototype schema while preserving rows and idempotency records
    Adopt {
        file: PathBuf,
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        apply: Option<String>,
    },
    /// Create the infrastructure tables (rate limits, outbox dispatch, business audit, RAG) with the migration role,
    /// so `serve` can run under a database role that has no CREATE privileges
    Provision {
        #[arg(long)]
        config: PathBuf,
    },
    /// Execute a durable rekey cycle for encrypted fields
    Rekey {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        options: PathBuf,
    },
    /// Serve a previously initialized deployment behind a TLS reverse proxy
    Serve {
        file: PathBuf,
        #[arg(long)]
        config: PathBuf,
    },
    /// Operator-only persistent issuer/subject to actor mapping
    Principal {
        #[arg(long)]
        config: PathBuf,
        #[command(subcommand)]
        command: Principal,
    },
    /// Operator-only administration of built-in accounts (PostgreSQL, `accounts` in service.json): create, show, disable, enable
    Accounts {
        #[arg(long)]
        config: PathBuf,
        #[command(subcommand)]
        command: accounts_cli::AccountsCommand,
    },
    /// Operator-only built-in API keys bound to an existing principal: issue, list, rotate, revoke
    ApiKey {
        #[arg(long)]
        config: PathBuf,
        #[command(subcommand)]
        command: accounts_cli::ApiKeyCommand,
    },
    /// Operator-only durable job inspection and dead-letter redrive across every owner
    Jobs {
        #[arg(long)]
        config: PathBuf,
        #[command(subcommand)]
        command: Jobs,
    },
    /// Operator-only read of the business audit rows (who changed which row, through which path, before and after)
    Audit {
        #[arg(long)]
        config: PathBuf,
        #[command(subcommand)]
        command: Audit,
    },
    /// Operator-only administration of delegated access grants (SEC-07). No wire route creates or extends a grant.
    Delegation {
        #[arg(long)]
        config: PathBuf,
        #[command(subcommand)]
        command: Delegation,
    },
    /// Operator tools for the stored user OAuth links (HTTP-06): list, unlink, re-encrypt after a key rotation
    Oauth {
        #[arg(long)]
        config: PathBuf,
        #[command(subcommand)]
        command: OauthCommand,
    },
    /// Operator checks of the configured S3/GCS object provider (RT-08)
    Objects {
        #[arg(long)]
        config: PathBuf,
        #[command(subcommand)]
        command: ObjectsCommand,
    },
    /// Operator-only administration of identity verification, account lifecycle, consent data and erase requests (SEC-13, SEC-14)
    Privacy {
        #[arg(long)]
        config: PathBuf,
        #[command(subcommand)]
        command: PrivacyCommand,
    },
    /// Operator-only rollout gates (OPS-11): versioned, append-only restrict-only switches for operations and extensions
    Rollout {
        #[arg(long)]
        config: PathBuf,
        #[command(subcommand)]
        command: Rollout,
    },
    /// Check the secret provider: re-read every mapped secret and print the KV version it resolves to (never a value).
    Secrets {
        #[arg(long)]
        config: PathBuf,
        #[command(subcommand)]
        command: SecretsCommand,
    },
    /// Operator-only installation of the automatic tenant isolation fence (SEC-02)
    Tenancy {
        #[arg(long)]
        config: PathBuf,
        #[command(subcommand)]
        command: TenancyCommand,
    },
}

#[derive(Subcommand)]
pub enum SecretsCommand {
    /// Resolve every mapped secret against the provider and report versions. Exits with an error when the provider cannot answer.
    Check,
}

#[derive(Subcommand)]
pub enum TenancyCommand {
    /// Install the row-level-security fence on every scoped table (migration role). A server configured with `tenancy` refuses to start
    /// without it, and refuses a database role that could bypass it. Run again after changing the declaration.
    Enable,
    /// Check the installed fence against the declaration, as the role of the configured connection
    Status,
    /// Remove the fence and the owner-immutability triggers; rows are untouched
    Disable,
}

#[derive(Subcommand)]
pub enum PrivacyCommand {
    /// Install the privacy tables and the audit redaction columns (migration role). A server configured with `privacy` refuses to start without them.
    Enable,
    /// Set an account state: PENDING, ACTIVE, SUSPENDED or CLOSED (SUSPENDED and CLOSED disable the actor's principals and end live sessions)
    AccountState {
        #[arg(long)]
        actor: i64,
        #[arg(long)]
        state: String,
        #[arg(long)]
        reason: String,
    },
    /// List verification deliveries (never shows codes or destinations)
    Deliveries {
        #[arg(long, default_value_t = 50)]
        limit: i64,
    },
    /// Resolve a delivery whose outcome is unknown: requeue it (the gateway deduplicates on the message id) or abandon it
    ResolveDelivery {
        #[arg(long)]
        id: i64,
        #[arg(long)]
        abandon: bool,
    },
    /// Require the acting account's current consent to a purpose before a transition (or `$create`) of a resource may run.
    /// The write transaction refuses with WIRE.CONSENT_REQUIRED otherwise. `--remove` lifts the requirement.
    RequireConsent {
        #[arg(long)]
        resource: String,
        /// A transition name, or `$create`
        #[arg(long)]
        operation: String,
        /// A purpose declared in the `privacy.consent.purposes` of service.json
        #[arg(long)]
        purpose: String,
        /// Accept only this consent version (default: any version that was given and not withdrawn)
        #[arg(long)]
        version: Option<String>,
        #[arg(long)]
        remove: bool,
    },
    /// Show an erase request with the state of every target
    EraseStatus {
        #[arg(long)]
        request: i64,
    },
    /// Run the erase targets that are not DONE again
    EraseRetry {
        #[arg(long)]
        request: i64,
    },
    /// Remove expired challenges and exports now
    Purge,
}

#[derive(Subcommand)]
pub enum OauthCommand {
    /// List stored links, one page ordered by owner and provider. Prints owner digests, scopes, expiry and which key sealed the
    /// tokens; never a token. `next` is the cursor for `--after-owner` and `--after-provider`.
    List {
        #[arg(long)]
        provider: Option<String>,
        /// The stored owner digest as printed by `list`
        #[arg(long)]
        owner: Option<String>,
        /// Alternatively the principal: `--subject` with `--actor` (and `--issuer`, default the configured issuer)
        #[arg(long)]
        subject: Option<String>,
        #[arg(long)]
        actor: Option<String>,
        #[arg(long)]
        issuer: Option<String>,
        #[arg(long, default_value_t = 100)]
        limit: usize,
        #[arg(long)]
        after_owner: Option<String>,
        #[arg(long)]
        after_provider: Option<String>,
    },
    /// Delete one user's link and revoke it at the provider (RFC 7009) when the provider has a revocation endpoint
    Unlink {
        #[arg(long)]
        provider: String,
        #[arg(long)]
        owner: Option<String>,
        #[arg(long)]
        subject: Option<String>,
        #[arg(long)]
        actor: Option<String>,
        #[arg(long)]
        issuer: Option<String>,
        /// Delete the stored row only; do not contact the provider
        #[arg(long)]
        no_revoke: bool,
    },
    /// Re-encrypt every stored token under the active key (`encryption_key_env`), reading old frames with `previous_keys`.
    /// Safe to repeat and to run while the service serves; exit status is non-zero when a row was unreadable or raced.
    Rekey {
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand)]
pub enum ObjectsCommand {
    /// Run every provider-facing step once under a throwaway owner prefix (presigned PUT/GET/HEAD, tamper and size binding,
    /// URL expiry, multipart round trip and interruption, listing, IAM negative, browser CORS) and remove what it created.
    /// Exit status is non-zero when any check fails. The report never contains a URL, credential or response body.
    Probe {
        /// A browser origin that must be allowed to PUT parts and read `ETag` (repeatable). Without any origin the CORS check is skipped.
        #[arg(long)]
        origin: Vec<String>,
        /// An origin that must NOT receive a CORS grant
        #[arg(long)]
        denied_origin: Option<String>,
        /// Environment variables holding credentials that must be refused writes on this bucket (an identity with no grants)
        #[arg(long)]
        unprivileged_access_key_env: Option<String>,
        #[arg(long)]
        unprivileged_secret_key_env: Option<String>,
        /// Skip the check that waits about 3 seconds for a 1 second presigned URL to expire
        #[arg(long)]
        no_expiry_check: bool,
    },
}

#[derive(Subcommand)]
pub enum Rollout {
    /// Create the rollout tables (migration role). A server configured with `rollout` refuses to start without them.
    Enable,
    /// Append a new generation from a JSON document (`aip-rollout/1`). The document is validated and its gates are checked against
    /// the deployed definition. `--expect-generation` refuses the write when someone else appended first.
    Apply {
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        expect_generation: Option<i64>,
        #[arg(long, default_value = "operator")]
        actor: String,
        #[arg(long, default_value = "")]
        note: String,
    },
    /// Append a new generation that repeats an older one. History is never edited or removed.
    Rollback {
        #[arg(long)]
        to: i64,
        #[arg(long)]
        expect_generation: Option<i64>,
        #[arg(long, default_value = "operator")]
        actor: String,
        #[arg(long, default_value = "")]
        note: String,
    },
    /// Print one generation's document (default: the newest)
    Show {
        #[arg(long)]
        generation: Option<i64>,
    },
    /// List generations newest first (who, when, digest, note)
    History {
        #[arg(long, default_value_t = 50)]
        limit: i64,
    },
    /// The newest generation, the instances that reported recently and whether they all run it
    Status {
        #[arg(long, default_value_t = 120)]
        within_secs: i64,
    },
}

#[derive(Subcommand)]
pub enum Delegation {
    /// Install the delegation tables and the audit columns (migration role). Without this, a request naming a subject is refused.
    Enable,
    /// Grant `grantee` the right to act on `subject` for exactly one audience/resource/operation, for a bounded time
    Grant(DelegationGrant),
    /// Revoke a grant. Takes effect for the next transaction; a transaction already holding the grant finishes first
    Revoke {
        #[arg(long)]
        id: i64,
    },
    /// Mark (or with --remove unmark) a transition/create as delegation-only: a request naming no subject is refused
    Require {
        #[arg(long)]
        resource: String,
        /// Transition name, or `$create`
        #[arg(long)]
        operation: String,
        #[arg(long)]
        remove: bool,
    },
    /// Bind (or with --remove unbind) a transition or `$create` to row ownership: a delegated request may then only change, or create,
    /// rows whose --field references the subject. The field must reference the actor resource.
    Owner {
        #[arg(long)]
        resource: String,
        /// Transition name, or `$create`
        #[arg(long)]
        operation: String,
        /// The field that holds the owner, a reference to the actor resource (`id` on the actor resource itself)
        #[arg(long)]
        field: String,
        #[arg(long)]
        remove: bool,
    },
    /// List grants newest first
    List {
        #[arg(long, default_value_t = 50)]
        limit: i64,
    },
}

#[derive(clap::Args)]
pub struct DelegationGrant {
    /// The acting administrator (actor id). Audit rows keep this as the original actor.
    #[arg(long)]
    pub grantee: i64,
    /// The actor whose data the grantee may act on (an actor id or UUID)
    #[arg(long)]
    pub subject: String,
    /// apply, read, extension or job
    #[arg(long)]
    pub audience: String,
    #[arg(long)]
    pub resource: String,
    /// Transition or extension name; `$create` for a create; `$read` for a read; `$job` for a job enqueue
    #[arg(long)]
    pub operation: String,
    /// Validity in seconds (at most 30 days)
    #[arg(long)]
    pub valid_for_secs: i64,
    #[arg(long, default_value_t = 0)]
    pub not_before_in_secs: i64,
    /// Who approved this grant, for the record
    #[arg(long, default_value = "operator")]
    pub created_by: String,
}

#[derive(clap::Args)]
pub struct BackfillRequest {
    #[arg(long)]
    resource: String,
    #[arg(long)]
    field: String,
    #[arg(long, allow_negative_numbers = true)]
    value: i64,
    #[arg(long, default_value_t = 1000)]
    max_rows: i64,
}

impl From<BackfillRequest> for aip_migrate::backfill_chunks::Request {
    fn from(request: BackfillRequest) -> Self {
        Self { resource: request.resource, field: request.field, value: request.value, max_rows: request.max_rows }
    }
}

#[derive(Subcommand)]
pub enum Audit {
    /// List audit rows newest first; every filter narrows the result
    List(AuditQuery),
}

#[derive(clap::Args)]
pub struct AuditQuery {
    /// Resource name, for example Order
    #[arg(long)]
    pub resource: Option<String>,
    /// The changed row, with --resource for one row's history
    #[arg(long)]
    pub target_id: Option<String>,
    /// The actor that ran the transition
    #[arg(long)]
    pub actor: Option<i64>,
    /// apply, extension, job or operator (a maintenance command such as rekey or backfill)
    #[arg(long)]
    pub via: Option<String>,
    /// The 32-hex W3C trace id of the request or job that made the change (SEC-11); the same id the OTLP spans carry
    #[arg(long)]
    pub trace_id: Option<String>,
    /// The caller's idempotency key, or `<run id>:<effect key>` for a job
    #[arg(long)]
    pub request_key: Option<String>,
    /// The subject a delegated write acted for (SEC-07)
    #[arg(long)]
    pub subject: Option<String>,
    /// Only rows recorded at or after this RFC 3339 time
    #[arg(long)]
    pub since: Option<String>,
    /// Continue after a page: only rows with a smaller id (the `nextBeforeId` of the previous page)
    #[arg(long)]
    pub before_id: Option<i64>,
    #[arg(long, default_value_t = 50)]
    pub limit: i64,
}

impl Default for AuditQuery {
    fn default() -> Self {
        Self {
            resource: None,
            target_id: None,
            actor: None,
            via: None,
            trace_id: None,
            request_key: None,
            subject: None,
            since: None,
            before_id: None,
            limit: 50,
        }
    }
}

#[derive(Subcommand)]
pub enum Jobs {
    /// List runs newest first without input, output or grant payloads
    List {
        #[arg(long)]
        state: Option<String>,
        #[arg(long)]
        operation: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: i64,
    },
    /// Requeue a FAILED run as the same run; recorded effects replay instead of repeating
    Retry {
        #[arg(long)]
        id: String,
    },
    /// Inspect and settle external effects whose outcome is unknown (audited, operator-only)
    Effects {
        #[command(subcommand)]
        command: Effects,
    },
    /// Inspect and resume the undo (saga compensation) of a workflow that ended without success (audited, operator-only)
    Compensation {
        #[command(subcommand)]
        command: Compensation,
    },
    /// Read-only: per outbox topic, the rows still waiting and the age of the oldest; a topic whose oldest row waited too long is
    /// `stalled` (a row whose job cannot be accepted blocks its topic). Changes nothing.
    Outbox {
        #[arg(long, default_value_t = outbox_status::DEFAULT_STALLED_AFTER_SECONDS)]
        stalled_after_seconds: i64,
    },
}

#[derive(Subcommand)]
pub enum Effects {
    /// Unresolved outbound HTTP effects of FAILED runs, without payloads
    List {
        #[arg(long)]
        run: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: i64,
        /// Explicit read-only provider status observations; never settles or resends an effect.
        #[arg(long, default_value_t = false)]
        lookup: bool,
    },
    /// The append-only settlement ledger, newest first
    History {
        #[arg(long)]
        run: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: i64,
    },
    /// Record that an unknown effect was applied or not applied. Never resends anything; run `jobs retry` afterwards.
    Settle(SettleEffect),
}

#[derive(clap::Args, Clone)]
pub struct SettleEffect {
    /// The run that owns the effect
    #[arg(long)]
    pub run: String,
    /// The effect journal key, as printed by `effects list`
    #[arg(long)]
    pub key: String,
    /// `applied` (the provider did the work) or `not-applied` (it did not; a retry may resend under the same provider key).
    /// Omit with --lookup to let the integration's declared provider status lookup decide.
    #[arg(long)]
    pub outcome: Option<String>,
    /// Ask the provider through the integration's `status_lookup`; refuses unless the answer is conclusive
    #[arg(long, default_value_t = false)]
    pub lookup: bool,
    /// Who is recording this. Stored in the ledger as asserted by the invoking operator.
    #[arg(long)]
    pub operator: String,
    /// The evidence behind the decision, free text up to 1000 characters
    #[arg(long)]
    pub reason: Option<String>,
    /// For `applied`: the provider's HTTP status the job will replay
    #[arg(long)]
    pub status: Option<u16>,
    /// For `applied`: the provider's JSON body the job will replay (default null)
    #[arg(long)]
    pub body: Option<String>,
    /// MySQL only. The integration name of the effect. The MySQL journal stores a hash of the effect path, so the operator
    /// proves which HTTP effect the printed key is by naming the endpoint and the extension's own key.
    #[arg(long)]
    pub endpoint: Option<String>,
    /// MySQL only. The `key` the extension passed to `ctx.http.call` (not the printed hash).
    #[arg(long)]
    pub effect_name: Option<String>,
    /// MySQL only. The step prefix of a nested job's effects (default none).
    #[arg(long)]
    pub prefix: Option<String>,
}

#[derive(Subcommand)]
pub enum Principal {
    Bind {
        #[arg(long)]
        subject: String,
        #[arg(long)]
        actor: String,
        #[arg(long, default_value_t = 0)]
        not_before: i64,
        /// The identity provider the subject belongs to: `default` (`auth.issuer`, also the default when omitted), an `auth.issuers[].name`
        /// or an exact issuer value. Several `(issuer, subject)` pairs may be bound to one actor; nothing links them automatically.
        #[arg(long)]
        issuer: Option<String>,
    },
    Revoke {
        #[arg(long)]
        subject: String,
        /// The identity provider of the subject, as for `bind`.
        #[arg(long)]
        issuer: Option<String>,
    },
}

impl Principal {
    fn subject(&self) -> &str {
        match self {
            Principal::Bind { subject, .. } | Principal::Revoke { subject, .. } => subject,
        }
    }

    /// The `--issuer` the operator named, if any.
    fn issuer(&self) -> Option<&str> {
        match self {
            Self::Bind { issuer, .. } | Self::Revoke { issuer, .. } => issuer.as_deref(),
        }
    }
}

#[derive(Clone, Copy, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Wire {
    Safe,
    Decimal,
}
#[derive(Clone, Copy, ValueEnum)]
pub enum BindingLanguage {
    Ts,
    Python,
}
impl Wire {
    fn deployment_label(self) -> &'static str {
        match self {
            Self::Safe => "safe",
            Self::Decimal => "decimal",
        }
    }
    fn id_wire(self) -> IdWire {
        match self {
            Self::Safe => IdWire::SafeNumber,
            Self::Decimal => IdWire::DecimalString,
        }
    }
}
fn default_wire() -> Wire {
    Wire::Decimal
}
fn default_listen() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 8080))
}
fn default_object_transfer_lifetime_ms() -> u64 {
    15 * 60 * 1_000
}
fn default_env() -> String {
    "AIP_DATABASE_URL".into()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub schema: String,
    /// JSON physical table/column mapping for external business storage.
    #[serde(default)]
    pub external_mapping: Option<PathBuf>,
    #[serde(default = "default_env")]
    pub database_url_env: String,
    /// Name of the environment variable that holds the DB URL of the migration role, used by `init`, `migrate`, `adopt` and
    /// `provision`. When absent those commands use `database_url_env`, so a single owner role keeps working. Setting it lets
    /// `serve`, `principal`, `jobs` and `audit` run under a role that cannot alter or drop the application tables (O-22).
    #[serde(default)]
    pub migrate_database_url_env: Option<String>,
    /// Optional database adapter selection ("postgres", "mysql", "mariadb").
    #[serde(default)]
    pub database_adapter: Option<String>,
    /// Environment variable name to select the database adapter without putting it in config files.
    #[serde(default)]
    pub database_adapter_env: Option<String>,
    #[serde(default)]
    pub db_pool: infrastructure::DbPoolConfig,
    #[serde(default = "default_listen")]
    pub listen: SocketAddr,
    #[serde(default = "default_wire")]
    pub wire: Wire,
    pub auth: aip_auth::Config,
    #[serde(default)]
    pub allowed_origins: Vec<String>,
    /// Development only. A failed write or read extension then also answers with `cause` (the class of its first failure) and `detail`,
    /// and a refused token answers `WIRE.UNAUTHENTICATED` with the `cause` (`auth.*`) and a static `detail`. The request log line names
    /// the `cause` in every mode. Leave it off in production: the responses then say no more than `WIRE.EXTENSION_ERROR` or
    /// `WIRE.UNAUTHENTICATED`. A top-level key of the service config (not under `workers`).
    #[serde(default)]
    pub developer_diagnostics: bool,
    pub workers: Option<Workers>,
    #[serde(default)]
    pub static_mounts: Vec<infrastructure::MountConfig>,
    #[serde(default)]
    pub file_mounts: Vec<infrastructure::FileMountConfig>,
    /// Optional static REST aliases for existing declared native operations.
    #[serde(default)]
    pub rest_routes: Vec<spike_v6_transport::rest_transport::RestRoute>,
    pub objects: Option<infrastructure::ObjectsConfig>,
    #[serde(default)]
    pub realtime: infrastructure::RealtimeConfig,
    /// The Socket.IO-compatible `watch_frame` endpoint (WBS 7.2.6). Absent means off.
    #[serde(default)]
    pub socketio: Option<infrastructure::SocketIoConfig>,
    #[serde(default)]
    pub messaging: infrastructure::MessagingConfig,
    #[serde(default)]
    pub broker: Option<brokers::BrokerConfig>,
    /// Absent means the safe default (`infrastructure::default_rate_limit`); an explicit `null` turns the limiter off.
    #[serde(default = "infrastructure::default_rate_limit")]
    pub rate_limit: Option<infrastructure::RateLimitConfig>,
    /// Named secrets answered by a Vault-compatible provider instead of the environment (SEC-10).
    #[serde(default)]
    pub secrets: Option<secrets::SecretsConfig>,
    /// Tenant, action, global and cost limits in addition to `rate_limit` (SEC-12). PostgreSQL only.
    #[serde(default)]
    pub rate_policies: Vec<spike_v6_transport::admission::RatePolicy>,
    #[serde(default)]
    pub limits: Option<infrastructure::ResourceLimitsConfig>,
    /// Worker pools by queue (JOB-12): `{"payments": 4, "default": 2}` makes this instance serve only those queues, each with its own cap
    /// on concurrent jobs. Absent: one pool over every queue with `limits.jobs` slots. The caps add up to at most 32.
    #[serde(default)]
    pub job_pools: Option<std::collections::BTreeMap<String, usize>>,
    #[serde(default = "default_object_transfer_lifetime_ms")]
    pub object_transfer_lifetime_ms: u64,
    pub database_ca_file: Option<PathBuf>,
    pub rag: Option<rag::Config>,
    #[serde(default)]
    pub encryption: Option<encryption_runtime::KekConfig>,
    /// Blind-index keys for equality search on `lookup: eq` encrypted fields. Required exactly when such a field is declared.
    #[serde(default)]
    pub encryption_index: Option<encryption_runtime::IndexConfig>,
    #[serde(default)]
    pub schedules: Vec<triggers::ScheduleConfig>,
    #[serde(default)]
    pub webhooks: Vec<triggers::WebhookConfig>,
    #[serde(default)]
    pub outbox_handlers: Vec<triggers::OutboxHandlerConfig>,
    #[serde(default)]
    pub job_policies: Vec<triggers::JobPolicyConfig>,
    /// Content policy per managed-file bucket (RT-05); a bucket without an entry keeps accepting any well-formed bytes.
    #[serde(default)]
    pub file_policies: Vec<aip_execution::file_policy::FilePolicy>,
    /// Opt-in bounded browser multipart encoding of the existing managed-file put.
    #[serde(default)]
    pub multipart_file_ingress: bool,
    /// Quarantine and asynchronous malware scanning of managed-file buckets (RT-05). Off unless configured.
    #[serde(default)]
    pub file_scan: Option<file_scan_config::FileScanConfig>,
    /// Authorization-code (PKCE) links to users' accounts at external providers (HTTP-06). Integrations opt in with `user_oauth`.
    #[serde(default)]
    pub user_oauth: Option<user_oauth_config::UserOAuthConfig>,
    #[serde(default)]
    pub message_handlers: Vec<triggers::MessageHandlerConfig>,
    pub metrics: Option<infrastructure::MetricsConfig>,
    /// Password login served by the service itself under the `/auth/*` paths (MySQL adapter only).
    #[serde(default)]
    pub credentials: Option<credentials::CredentialsConfig>,
    /// The service's own account provider: signup, login, refresh, mailbox proof and API keys (PostgreSQL only). Independent of `credentials`.
    #[serde(default)]
    pub accounts: Option<accounts_config::AccountsConfig>,
    #[serde(default)]
    pub otlp: Option<infrastructure::OtlpServiceConfig>,
    /// How long history that nothing else removes is kept (outbox rows, events). See `RetentionConfig`.
    #[serde(default)]
    pub retention: infrastructure::RetentionConfig,
    /// Identity verification, consent, export and erase routes (PostgreSQL only). See `spike_v6_transport::privacy::PrivacyConfig`.
    #[serde(default)]
    pub privacy: Option<spike_v6_transport::privacy::PrivacyConfig>,
    /// Automatic tenant isolation (PostgreSQL only). See `spike_v6_transport::tenancy`.
    #[serde(default)]
    pub tenancy: Option<spike_v6_transport::tenancy::TenancyConfig>,
    /// Operator rollout gates (OPS-11, PostgreSQL and MySQL). Absent means no gate is evaluated and no table is read.
    #[serde(default)]
    pub rollout: Option<infrastructure::RolloutConfig>,
    /// Cross-version coexistence (OPS-01, PostgreSQL and MySQL): the reads, writes and jobs an operator-approved adjacent version may call.
    /// Absent means a client pinned to another contract is refused as before.
    #[serde(default)]
    pub compatibility: Option<CompatibilityConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompatibilityConfig {
    /// Manifest made by `aip service compat-plan` (`aip-operation-compatibility/1` or `/2`, at most 2 MiB).
    pub manifest: PathBuf,
}

/// What the worker settings hand to the transport: where the extension code lives and which runtime runs it. Both adapters start
/// workers from the same settings, so they cannot differ in how a `language` is read.
pub(crate) fn read_extensions(workers: &Workers) -> spike_v6_transport::server::ReadExtensions {
    spike_v6_transport::server::ReadExtensions {
        dir: workers.directory.clone(),
        lang: match workers.language {
            Language::Node => spike_v6_transport::server::WorkerLang::Node,
            Language::Python => spike_v6_transport::server::WorkerLang::Python,
        },
    }
}

/// The contract surface every adapter's listener serves and announces: the all-extensions fingerprint, the one `aip service gen` writes
/// into a generated SDK. A client carries it, so an operator manifest (OPS-01) must be pinned to it too. PostgreSQL always served it;
/// the MySQL listener chose a narrower one by configuration until FINAL-11 made it announce this one, and its manifest pin followed
/// the old rule (FINAL-03), which left a deployment without workers unable to load any manifest planned at the default scope.
pub(crate) const SERVED_SCOPE: spike_v5_sdk::compatibility::Scope = spike_v5_sdk::compatibility::Scope::AllExtensions;

/// OPS-01: the operator's manifest, accepted only against this database's own verified marker (`receipt`) and the contract surface
/// this deployment serves (`serving`). `Ok(None)` when no manifest is configured.
pub(crate) fn build_compatibility(
    compatibility: Option<&CompatibilityConfig>,
    schema: &str,
    wire: spike_v2_read::id_wire::IdWire,
    definition_facts: &Value,
    deployed_facts: &Value,
    receipt: &Value,
    serving: spike_v5_sdk::compatibility::Scope,
) -> Result<Option<Arc<spike_v5_sdk::compatibility_manifest::CompatibilityAdmission>>, Value> {
    let Some(compatibility) = compatibility else { return Ok(None) };
    let meta = std::fs::metadata(&compatibility.manifest).map_err(|_| error("COMPAT_CONFIG", "compatibility manifest를 읽을 수 없음"))?;
    if meta.len() > 2 * 1024 * 1024 {
        return Err(error("COMPAT_CONFIG", "compatibility manifest가 2 MiB를 넘음"));
    }
    let text = std::fs::read_to_string(&compatibility.manifest).map_err(|_| error("COMPAT_CONFIG", "compatibility manifest를 읽을 수 없음"))?;
    let served = serving.fingerprint(deployed_facts, wire);
    spike_v5_sdk::compatibility_manifest::CompatibilityAdmission::from_operator_json_for_deployment(
        &text,
        schema,
        definition_facts,
        deployed_facts,
        receipt,
        wire,
        serving,
        Some(&served),
    )
    .map(|admission| Some(Arc::new(admission)))
    .map_err(|reason| error("COMPAT_CONFIG", &format!("compatibility manifest 거부: {reason:?}")))
}

struct CompatRequest<'a> {
    old: &'a Path,
    new: &'a Path,
    wire: Wire,
    scope: &'a str,
    allow_read: &'a [String],
    allow_resource_read: &'a [String],
    allow_write: &'a [String],
    allow_write_extension: &'a [String],
    allow_job: &'a [String],
    out: Option<&'a Path>,
}

fn compat_plan(request: CompatRequest<'_>) -> Result<Value, Value> {
    use spike_v5_sdk::compatibility_manifest::{MANIFEST_VERSION, MANIFEST_VERSION_2, form_label};
    let read = |path: &Path| -> Result<(String, spike_v1_fixture::Form), Value> {
        if let Some(diagnostics) = path.to_str().and_then(spike_v1_fixture::wrong_language) {
            return Err(definition_rejected(&diagnostics));
        }
        let form = path.to_str().and_then(spike_v1_fixture::form_of).ok_or_else(|| error("UNSUPPORTED_FORM", "지원하는 작성 형식이 아님"))?;
        let meta = std::fs::metadata(path).map_err(|_| error("SOURCE_IO", "정의 파일을 읽을 수 없음"))?;
        if meta.len() > 2 * 1024 * 1024 {
            return Err(error("COMPAT_PLAN", "정의 파일이 너무 큼"));
        }
        Ok((std::fs::read_to_string(path).map_err(|_| error("SOURCE_IO", "정의 파일을 읽을 수 없음"))?, form))
    };
    let ((old_text, old_form), (new_text, new_form)) = (read(request.old)?, read(request.new)?);
    let scope = spike_v5_sdk::compatibility::Scope::parse(request.scope)
        .ok_or_else(|| error("COMPAT_PLAN", "scope는 apply, extensions, all-extensions 중 하나여야 함"))?;
    let pair =
        spike_v5_sdk::compatibility::additive_operation_pair_scoped((&old_text, old_form), (&new_text, new_form), request.wire.id_wire(), scope)
            .map_err(|reason| error("COMPAT_INELIGIBLE", &format!("두 정의는 호환 쌍이 될 수 없음: {reason:?}")))?;
    let unique = |names: &[String], known: &dyn Fn(&str) -> bool, what: &str| -> Result<(), Value> {
        let mut seen = std::collections::BTreeSet::new();
        for name in names {
            if !known(name) || !seen.insert(name.as_str()) {
                return Err(error("COMPAT_PLAN", &format!("`{name}`은 두 버전이 변경 없이 공유하는 {what}가 아니거나 중복됨")));
            }
        }
        Ok(())
    };
    unique(request.allow_read, &|name| pair.shared_reads().iter().any(|shared| shared == name), "동기 read operation")?;
    unique(request.allow_write, &|name| pair.shared_writes().contains(name), "write 동작")?;
    unique(request.allow_write_extension, &|name| pair.shared_write_extensions().contains(name), "공개 write 확장")?;
    unique(request.allow_job, &|name| pair.shared_jobs().iter().any(|shared| shared == name), "job")?;
    let facts = spike_v1_fixture::load_str(&new_text, new_form).map_err(|_| error("COMPAT_PLAN", "새 정의를 읽을 수 없음"))?.execution;
    unique(
        request.allow_resource_read,
        &|name| match name.split_once('.') {
            None => facts["resources"][name].is_object(),
            Some((resource, aggregate)) => facts["resources"][resource]["aggregates"][aggregate].is_object(),
        },
        "resource read",
    )?;
    if request.allow_read.is_empty()
        && request.allow_resource_read.is_empty()
        && request.allow_write.is_empty()
        && request.allow_write_extension.is_empty()
        && request.allow_job.is_empty()
    {
        return Err(error(
            "COMPAT_PLAN",
            "승인할 호출이 하나도 없음(--allow-read, --allow-resource-read, --allow-write, --allow-write-extension, --allow-job)",
        ));
    }
    let legacy = old_form == spike_v1_fixture::Form::A
        && new_form == spike_v1_fixture::Form::A
        && scope == spike_v5_sdk::compatibility::Scope::AllExtensions
        && request.allow_resource_read.is_empty()
        && request.allow_write.is_empty()
        && request.allow_write_extension.is_empty()
        && request.allow_job.is_empty();
    let mut entry = json!({
        "oldDefinition": old_text, "newDefinition": new_text,
        "oldFactsDigest": pair.old_digest(), "newFactsDigest": pair.new_digest(),
        "oldFingerprint": pair.old_fingerprint(), "newFingerprint": pair.new_fingerprint(),
        "idWire": request.wire.id_wire().label(), "allowSharedReads": request.allow_read,
    });
    if !legacy {
        entry["oldForm"] = json!(form_label(old_form));
        entry["newForm"] = json!(form_label(new_form));
        entry["scope"] = json!(scope.label());
        entry["allowResourceReads"] = json!(request.allow_resource_read);
        entry["allowWrites"] = json!(request.allow_write);
        entry["allowWriteExtensions"] = json!(request.allow_write_extension);
        entry["allowJobs"] = json!(request.allow_job);
    }
    let manifest = json!({"manifestVersion": if legacy { MANIFEST_VERSION } else { MANIFEST_VERSION_2 }, "pairs": [entry]});
    if let Some(out) = request.out {
        std::fs::write(out, serde_json::to_vec_pretty(&manifest).expect("a manifest serializes"))
            .map_err(|_| error("SOURCE_IO", "manifest를 쓸 수 없음"))?;
        return Ok(json!({
            "ok": true, "manifest": out.display().to_string(), "manifestVersion": manifest["manifestVersion"],
            "oldFingerprint": pair.old_fingerprint(), "newFingerprint": pair.new_fingerprint(), "sharedReads": request.allow_read,
            "resourceReads": request.allow_resource_read, "writes": request.allow_write, "writeExtensions": request.allow_write_extension, "jobs": request.allow_job,
        }));
    }
    Ok(json!({"ok":true,"manifest":manifest}))
}
/// Startup check of the bucket content policies: each is valid, names one bucket once, and the bucket is a declared `files` one.
pub(crate) fn build_file_policies(
    policies: &[aip_execution::file_policy::FilePolicy],
) -> Result<std::collections::HashMap<String, aip_execution::file_policy::FilePolicy>, Value> {
    let mut by_bucket = std::collections::HashMap::new();
    for policy in policies {
        policy.validate().map_err(|message| error("FILE_POLICY_CONFIG", message))?;
        if by_bucket.insert(policy.bucket.clone(), policy.clone()).is_some() {
            return Err(error("FILE_POLICY_CONFIG", "file_policies must name each bucket once"));
        }
    }
    Ok(by_bucket)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workers {
    pub directory: PathBuf,
    pub language: Language,
    #[serde(default)]
    pub enable_writes: bool,
    #[serde(default)]
    pub enable_file_uploads: bool,
    #[serde(default)]
    pub integrations: Vec<IntegrationConfig>,
    #[serde(default)]
    pub outbound_webhooks: Vec<OutboundWebhookConfig>,
    /// Typed model calls (`access model.<name>` in an `operation stream`), each bound to its own streaming integration.
    #[serde(default)]
    pub models: Vec<ModelServiceConfig>,
    pub runtime_executable: Option<PathBuf>,
    #[serde(default)]
    pub read_only_paths: Vec<PathBuf>,
    #[serde(default = "infrastructure::empty_environment")]
    pub environment: std::collections::HashMap<String, String>,
    #[serde(default)]
    pub isolation: infrastructure::WorkerIsolation,
    #[serde(default)]
    pub cgroup_root: Option<PathBuf>,
    #[serde(default)]
    pub resource_limits: Option<infrastructure::WorkerResourceLimitsConfig>,
    #[serde(default)]
    pub mongo: Option<MongoStoreConfig>,
    #[serde(default)]
    pub redis: Option<RedisStoreConfig>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MongoStoreConfig {
    pub uri_env: String,
    pub database: String,
    #[serde(default = "default_capability_pool")]
    pub max_pool_size: u32,
    #[serde(default = "default_capability_timeout")]
    pub timeout_ms: u64,
    /// Collections write extensions may write (`youtube_watching_data`, `video_distribution`, `video_timeline_emotion_count`).
    /// Empty (the default) keeps the capability read-only. The saga log `saga_transaction_log` is written whenever this is not empty.
    #[serde(default)]
    pub write_collections: Vec<String>,
    /// Create the unique and lookup indexes the original repositories create, for the write collections and the saga log, at start.
    /// Off by default: it needs a Mongo account that may create indexes.
    #[serde(default)]
    pub ensure_indexes: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RedisStoreConfig {
    pub uri_env: String,
    pub prefixes: Vec<String>,
    #[serde(default = "default_capability_timeout")]
    pub timeout_ms: u64,
    #[serde(default = "default_redis_in_flight")]
    pub max_in_flight: u32,
    /// PEM file of the private CA that signed the server certificate of a `rediss://` address (the only CA trusted then; without it
    /// the platform trust store is used). Relative to the configuration file. Only valid with `rediss://`: TLS verification of the
    /// certificate and host name cannot be switched off, and a TLS address never falls back to plaintext.
    #[serde(default)]
    pub tls_ca_file: Option<PathBuf>,
}
fn default_capability_pool() -> u32 {
    8
}
fn default_capability_timeout() -> u64 {
    2_000
}
fn default_redis_in_flight() -> u32 {
    32
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IntegrationRetryConfig {
    pub statuses: Vec<u16>,
    #[serde(default)]
    pub honor_retry_after: bool,
}

impl IntegrationRetryConfig {
    pub(crate) fn runtime(&self) -> Result<aip_execution::integrations::StatusRetryPolicy, &'static str> {
        aip_execution::integrations::StatusRetryPolicy::new(self.statuses.clone(), self.honor_retry_after)
    }
}

fn non_null_integration_retry<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<IntegrationRetryConfig>, D::Error> {
    IntegrationRetryConfig::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IntegrationConfig {
    pub name: String,
    pub url: String,
    pub method: String,
    pub timeout_ms: u64,
    pub max_request_bytes: usize,
    pub max_response_bytes: usize,
    #[serde(default)]
    pub secret_header_env: Option<SecretHeaderEnv>,
    #[serde(default)]
    pub allow_loopback: bool,
    #[serde(default)]
    pub allow_private_networks: bool,
    #[serde(default)]
    pub circuit_breaker: Option<CircuitBreakerConfig>,
    /// Outbound rate limit shared by every caller of this endpoint on every server instance (HTTP-11). A call over the limit is
    /// not sent (`WIRE.INTEGRATION_RATE_LIMITED`). Not part of the integration fingerprint.
    #[serde(default)]
    pub rate_limit: Option<OutboundRateLimitConfig>,
    /// The same limit counted separately for each principal (a job's owner) that triggers calls to this endpoint.
    #[serde(default)]
    pub principal_rate_limit: Option<OutboundRateLimitConfig>,
    #[serde(default)]
    pub oauth2: Option<OAuthClientCredentialsConfig>,
    /// Calls this endpoint with the calling user's own OAuth token for the named `user_oauth` provider (HTTP-06). A call without
    /// a linked account fails with `WIRE.USER_AUTHORIZATION_REQUIRED`; no server credential is substituted. Exclusive with
    /// `oauth2` and an `authorization` secret header. Part of the integration fingerprint.
    #[serde(default)]
    pub user_oauth: Option<String>,
    /// Makes this a query-string endpoint (method GET): the extension sends only these parameter names, as scalar values.
    #[serde(default)]
    pub query_params: Vec<String>,
    /// A query parameter the server adds to every request, for example an API key. Its value comes from the environment.
    #[serde(default)]
    pub secret_query_env: Option<SecretHeaderEnv>,
    /// Seconds between re-resolutions of the endpoint's DNS name (and its OAuth token endpoint). Every new answer is vetted
    /// exactly like the startup answer, and a rejected or failed answer keeps the last vetted addresses. 0 disables the
    /// refresh (addresses stay as resolved at startup). Not part of the integration fingerprint.
    #[serde(default = "default_dns_refresh_seconds")]
    pub dns_refresh_seconds: u64,
    /// How an operator can ask the provider whether a call of this endpoint was applied (JOB-07). Used only by
    /// `aip service jobs effects settle --lookup`; the server never calls it on its own and never resends because of it.
    #[serde(default)]
    pub status_lookup: Option<StatusLookupConfig>,
    /// Explicit provider-idempotency declaration for selected answered statuses of a fixed managed HTTP effect.
    #[serde(default, deserialize_with = "non_null_integration_retry")]
    pub retry: Option<IntegrationRetryConfig>,
    /// Makes this a streaming endpoint: an `operation stream` with `access http.<name>` reads the provider's response frame by frame
    /// (`ctx.http.stream`). `timeout_ms` bounds connecting and the response headers, `stream.timeout_ms` the whole response, and
    /// `max_response_bytes` all frame bytes together (up to 64 MiB for a stream). A streaming endpoint cannot be called as a fixed one.
    #[serde(default)]
    pub stream: Option<IntegrationStreamConfig>,
}
/// A model an `operation stream` may call. `integration` names a streaming (`sse`) integration that carries the provider URL and
/// credential; the integration is exclusive to this model and cannot also be used as `http.<integration>`. The provider must speak
/// the chat-completions event format.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelServiceConfig {
    pub name: String,
    pub integration: String,
    pub provider_model: String,
    pub max_input_bytes: usize,
    pub max_output_tokens: u32,
    #[serde(default)]
    pub allow_system_messages: bool,
    /// Tokens per principal and window. Without it usage is recorded per day and not limited.
    #[serde(default)]
    pub budget: Option<ModelBudgetConfig>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelBudgetConfig {
    pub tokens: u64,
    pub window_seconds: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IntegrationStreamConfig {
    pub format: IntegrationStreamFormat,
    pub max_frame_bytes: usize,
    pub max_frames: usize,
    pub timeout_ms: u64,
}
#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationStreamFormat {
    Sse,
    Ndjson,
}
/// A sustained window (`limit` calls per `window_ms`) and an optional shorter burst window (`burst` calls per
/// `burst_window_ms`, default 1000). The burst can only be tighter than the sustained rate.
#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutboundRateLimitConfig {
    pub limit: u32,
    pub window_ms: u64,
    #[serde(default)]
    pub burst: Option<u32>,
    #[serde(default)]
    pub burst_window_ms: Option<u64>,
}
const DEFAULT_BURST_WINDOW_MS: u64 = 1_000;
impl OutboundRateLimitConfig {
    fn rate(self) -> aip_execution::egress::EgressRate {
        use aip_execution::egress::{EgressRate, EgressWindow};
        let window = |limit: u32, millis: u64| EgressWindow { limit, window: std::time::Duration::from_millis(millis) };
        EgressRate {
            sustained: window(self.limit, self.window_ms),
            burst: self.burst.map(|burst| window(burst, self.burst_window_ms.unwrap_or(DEFAULT_BURST_WINDOW_MS))),
        }
    }
    fn problem(self, field: &str, name: &str) -> Option<String> {
        use aip_execution::egress as e;
        let max_window = e::MAX_EGRESS_WINDOW.as_millis();
        if self.limit == 0 || self.limit > e::MAX_EGRESS_LIMIT {
            return Some(format!("'{name}': {field}.limit는 1~{}이어야 함(받은 값 {})", e::MAX_EGRESS_LIMIT, self.limit));
        }
        if self.window_ms < e::MIN_EGRESS_WINDOW.as_millis() as u64 || u128::from(self.window_ms) > max_window {
            return Some(format!(
                "'{name}': {field}.window_ms는 {}~{max_window}이어야 함(받은 값 {})",
                e::MIN_EGRESS_WINDOW.as_millis(),
                self.window_ms
            ));
        }
        if self.burst.is_none() && self.burst_window_ms.is_some() {
            return Some(format!("'{name}': {field}.burst_window_ms는 burst와 함께만 쓸 수 있음"));
        }
        if self.burst.is_some() && !self.rate().is_valid() {
            return Some(format!(
                "'{name}': {field}.burst는 1~limit, burst_window_ms는 {}~window_ms(기본 {DEFAULT_BURST_WINDOW_MS})여야 함",
                e::MIN_EGRESS_WINDOW.as_millis()
            ));
        }
        None
    }
}
fn integration_egress_limits(item: &IntegrationConfig) -> Option<aip_execution::egress::EgressLimits> {
    (item.rate_limit.is_some() || item.principal_rate_limit.is_some()).then(|| aip_execution::egress::EgressLimits {
        endpoint: item.rate_limit.map(|limit| limit.rate()),
        principal: item.principal_rate_limit.map(|limit| limit.rate()),
    })
}
/// The provider-side lookup of a prior call, by the idempotency key the provider received. `endpoint` names another
/// integration that is a GET query endpoint accepting `key_param`; the rules read its answer.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusLookupConfig {
    pub endpoint: String,
    pub key_param: String,
    /// The lookup answered one of these statuses (and the JSON pointer check below, when set): the call was applied.
    #[serde(default)]
    pub applied_statuses: Vec<u16>,
    #[serde(default)]
    pub applied_json_pointer: Option<String>,
    #[serde(default)]
    pub applied_values: Vec<Value>,
    /// The provider answered one of these statuses (for example 404): it has no record of the call.
    #[serde(default)]
    pub not_applied_statuses: Vec<u16>,
}
fn default_dns_refresh_seconds() -> u64 {
    300
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OAuthClientCredentialsConfig {
    pub token_url: String,
    pub client_id_env: String,
    pub client_secret_env: String,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub auth_method: OAuthClientAuth,
}
#[derive(Clone, Copy, Default, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum OAuthClientAuth {
    #[default]
    ClientSecretBasic,
    ClientSecretPost,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutboundWebhookConfig {
    pub name: String,
    pub signing_secret_env: String,
    /// Retired signing secrets (at most 2) still used to sign every delivery next to the current one during a rotation, so
    /// subscribers that have not switched keep verifying. Each name must resolve; remove the entry to retire the secret.
    #[serde(default)]
    pub previous_signing_secret_envs: Vec<String>,
    #[serde(default = "default_webhook_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default = "default_webhook_body")]
    pub max_request_bytes: usize,
    #[serde(default)]
    pub allow_loopback: bool,
}
fn default_webhook_timeout_ms() -> u64 {
    10_000
}
fn default_webhook_body() -> usize {
    256 * 1024
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CircuitBreakerConfig {
    pub failure_threshold: u32,
    pub open_ms: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretHeaderEnv {
    pub name: String,
    pub env: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    Node,
    Python,
}

fn read_bounded(path: &Path, limit: usize, code: &str) -> Result<String, Value> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A FIFO must not block before the opened descriptor can be checked.
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|_| error_with_reason(code, "OPEN_FAILED", "파일을 열 수 없음"))?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(error_with_reason(code, "NOT_A_REGULAR_FILE", "일반 파일이 필요함"));
    }
    read_bounded_utf8(file, limit, code, "파일")
}

// Regular file admission stays in read_bounded. The same bounded UTF-8
// reader is used for the explicitly selected stdin stream, to EOF.
fn read_bounded_utf8(reader: impl Read, limit: usize, code: &str, subject: &str) -> Result<String, Value> {
    let mut bytes = Vec::new();
    reader
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| error_with_reason(code, "READ_FAILED", &format!("{subject}을 읽을 수 없음")))?;
    if bytes.len() > limit {
        return Err(error_with_reason("INPUT_TOO_LARGE", "OVER_LIMIT", &format!("{subject}의 제품 입력 상한 초과")));
    }
    String::from_utf8(bytes).map_err(|_| error_with_reason(code, "NOT_UTF8", &format!("UTF-8 {subject}이 필요함")))
}
/// The definition diagnostic registry of the product path, for `aip explain-code` and `aip diagnostics --area def`.
pub use spike_v1_fixture::codes as definition_registry;
mod accounts_cli;
mod accounts_config;
mod accounts_limit;
mod credentials;
mod effective_config;
#[cfg(feature = "mysql")]
mod mysql_auth;
#[cfg(feature = "mysql")]
mod mysql_effects;
#[cfg(feature = "mysql")]
mod mysql_jobs;
/// The codes the SDKs raise themselves, for `aip explain-code`.
#[cfg(feature = "mysql")]
mod mysql_rollout;
#[cfg(feature = "mysql")]
mod mysql_service;
#[cfg(feature = "mysql")]
pub mod mysql_tenancy;
mod pg_accounts;
pub use spike_v6_transport::client_codes as client_registry;
/// The codes of the product HTTP API (retry and fix), for `aip explain-code`.
pub use spike_v6_transport::wire_codes as wire_registry;
pub fn load(file: &Path, dev_checks: bool) -> Result<spike_v11_dev_checks::Checked, Value> {
    if let Some(diagnostics) = file.to_str().and_then(spike_v1_fixture::wrong_language) {
        return Err(definition_rejected(&diagnostics));
    }
    let form = file.to_str().and_then(spike_v1_fixture::form_of).ok_or_else(|| error("UNSUPPORTED_FORM", "지원하는 작성 형식이 아님"))?;
    let source = read_bounded(file, SOURCE_BYTES, "SOURCE_IO")?;
    spike_v11_dev_checks::load_checked(&source, form, &json!({"devChecks":dev_checks})).map_err(|ds| definition_rejected(&ds))
}

/// The encryption boundary a PostgreSQL deployment serves with, or `None` when no field is encrypted. Every configuration
/// problem is a typed refusal before the listener binds.
fn encryption_boundary(
    config: &Config,
    facts: &Value,
    runtime_url: &str,
) -> Result<Option<Arc<aip_execution::encryption_boundary::EncryptionBoundary>>, Value> {
    let need = encryption_runtime::requirements(facts);
    if !need.encrypted {
        return Ok(None);
    }
    if let Some((code, message)) = encryption_runtime::configuration_refusal(facts, config.encryption.as_ref(), config.encryption_index.as_ref()) {
        return Err(error(code, &message));
    }
    let kek = config.encryption.as_ref().expect("configuration_refusal requires encryption");
    encryption_runtime::build_boundary(&config.schema, kek, config.encryption_index.as_ref(), need.lookup_eq, runtime_url)
        .map(Some)
        .map_err(|(code, message)| error(code, &message))
}

/// Before the listener binds: every KEK id that wraps a stored data key must be supplied, with the right key material. A restore next
/// to the wrong or an absent key source stops here with the key ids (labels, not secrets) instead of failing request by request.
/// A database without the encryption tables yet is left to the listener, which installs or rejects them itself.
async fn verify_encryption_ready(db_url: &str, boundary: &aip_execution::encryption_boundary::EncryptionBoundary) -> Result<(), Value> {
    use aip_execution::encryption_boundary::BoundaryError;
    let db = tokio::time::timeout(std::time::Duration::from_secs(5), spike_v2_read::connect_owned_with_url(db_url))
        .await
        .map_err(|_| error("DB_CONNECT", "DB 연결 기한 초과"))?
        .map_err(|_| error("DB_CONNECT", "DB 연결 실패"))?;
    match boundary.verify_ready(&db).await {
        Ok(()) | Err(BoundaryError::NotProvisioned) => Ok(()),
        Err(BoundaryError::MissingKeks(ids)) => Err(error(
            "ENCRYPTION_KEY_MISSING",
            &format!("저장된 데이터 키를 감싼 KEK({})가 키 출처에 없음. 백업 복원은 키 출처도 함께 복원해야 함", ids.join(", ")),
        )),
        Err(BoundaryError::WrongKeks(ids)) => {
            Err(error("ENCRYPTION_KEY_MISMATCH", &format!("KEK({}) 식별자는 있으나 키 값으로 저장된 데이터 키를 열 수 없음", ids.join(", "))))
        }
        Err(_) => Err(error("ENCRYPTION_READINESS_FAILED", "암호화 준비 상태를 확인하지 못함(DB 연결과 권한 확인)")),
    }
}

/// `init`/`migrate` of a deployment with encrypted fields: refuse an incomplete configuration, prove the key source loads, then let
/// the migration library accept the facts. Returns the provider so the caller can create the first data key.
fn allow_encrypted_migration(config: &Config, facts: &Value) -> Result<Option<aip_crypto::provider::LocalProvider>, Value> {
    if !encryption_runtime::requirements(facts).encrypted {
        return Ok(None);
    }
    if let Some((code, message)) = encryption_runtime::configuration_refusal(facts, config.encryption.as_ref(), config.encryption_index.as_ref()) {
        return Err(error(code, &message));
    }
    let kek = config.encryption.as_ref().expect("configuration_refusal requires encryption");
    kek.validate().map_err(|e| error("INVALID_ENCRYPTION_CONFIG", &e.to_string()))?;
    let provider = kek.load_provider().map_err(|e| error("ENCRYPTION_KEY_UNAVAILABLE", &e.to_string()))?;
    if let Some(index) = &config.encryption_index {
        index.validate().map_err(|e| error("INVALID_ENCRYPTION_CONFIG", &e.to_string()))?;
        for id in std::iter::once(&index.key).chain(index.next.as_ref()) {
            if !provider.has_key(id) {
                return Err(error("ENCRYPTION_INDEX_KEY_UNKNOWN", &format!("encryption_index가 가리키는 키 `{id}`가 키 출처에 없음")));
            }
        }
    }
    aip_migrate::allow_encrypted_facts();
    Ok(Some(provider))
}

/// After `init`/`migrate apply`: install the encryption metadata tables and create the service-scope data key under the migration
/// role, so the key source is proven against the database before the first request and the runtime role needs no DDL.
async fn provision_encryption(config: &Config, facts: &Value, provider: &aip_crypto::provider::LocalProvider) -> Result<(), Value> {
    let db_url = migrate_database_url(config)?;
    spike_v6_transport::server::provision_infrastructure_with(&db_url, &config.schema, false)
        .await
        .map_err(|_| error("PROVISION_FAILED", "암호화 메타데이터 테이블 생성 실패(migration 역할의 CREATE 권한과 DB 연결을 확인)"))?;
    let service_scoped = facts["resources"]
        .as_object()
        .into_iter()
        .flatten()
        .flat_map(|(_, resource)| resource["fields"].as_object().into_iter().flatten())
        .any(|(_, field)| field.get("encrypted").is_some_and(|encrypted| encrypted["scope"]["kind"] == "service"));
    if !service_scoped {
        return Ok(());
    }
    let store = aip_execution::encryption::DekStore::new(&config.schema).map_err(|_| error("SCHEMA_CONTEXT", "schema 이름 오류"))?;
    let mut db = spike_v2_read::connect_owned_with_url(&db_url).await.map_err(|_| error("DB_CONNECT", "DB 연결 실패"))?;
    let tx = db.transaction().await.map_err(|_| error("PROVISION_FAILED", "트랜잭션 시작 실패"))?;
    store
        .ensure_active_in(&tx, &aip_execution::encryption::Scope::service(), provider)
        .await
        .map_err(|_| error("ENCRYPTION_KEY_UNAVAILABLE", "service scope 데이터 키를 만들 수 없음"))?;
    tx.commit().await.map_err(|_| error("PROVISION_FAILED", "service scope 데이터 키 커밋 실패"))?;
    Ok(())
}
fn configuration(path: &Path) -> Result<Config, Value> {
    configuration_with_mode(path, Gate::Standard)
}

fn configuration_for_introspection(path: &Path) -> Result<Config, Value> {
    configuration_with_mode(path, Gate::CatalogOnly)
}

/// For `adopt-external`, `principal` and `serve`: the commands the MySQL adapter implements. Everything else keeps the
/// standard gate and refuses MySQL before it connects.
#[cfg(feature = "mysql")]
fn configuration_for_runtime(path: &Path) -> Result<Config, Value> {
    configuration_with_mode(path, Gate::MysqlRuntime)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Gate {
    Standard,
    CatalogOnly,
    /// `preflight` loads the configuration to report on it; the gates are part of what it reports.
    Preflight,
    /// The runtime commands the MySQL adapter implements; the variant only exists in builds that have the adapter.
    #[cfg(feature = "mysql")]
    MysqlRuntime,
}

fn configuration_with_mode(path: &Path, gate: Gate) -> Result<Config, Value> {
    let source = read_bounded(path, CONFIG_BYTES, "CONFIG_IO")?;
    configuration_from_source(&source, path, gate)
}

fn configuration_from_source(source: &str, path: &Path, gate: Gate) -> Result<Config, Value> {
    let mut config = parse_configuration(source)?;
    anchor_paths(&mut config, path.parent().unwrap_or(Path::new(".")));
    validate_configuration(&config)?;
    match gate {
        Gate::CatalogOnly => require_built_features_for_introspection(&config)?,
        Gate::Preflight => {}
        #[cfg(feature = "mysql")]
        Gate::MysqlRuntime => require_built_features_mode(&config, adapter::Surface::Runtime)?,
        Gate::Standard => require_built_features(&config)?,
    }
    Ok(config)
}

/// The file's text as a `Config`; the only step that reads the document's syntax.
fn parse_configuration(source: &str) -> Result<Config, Value> {
    let config = serde_json::from_str(source).map_err(|e| json_error("BAD_CONFIG", "제품 설정 형식 오류", &e))?;
    // Struct fields are checked by serde, but maps and arbitrary JSON input
    // would otherwise accept repeated keys using last-wins semantics.
    config_json::require_unique_keys(source)?;
    Ok(config)
}

/// Relative file settings are relative to the configuration file, not to wherever the command runs.
fn anchor_paths(config: &mut Config, parent: &Path) {
    if let Some(mapping) = &mut config.external_mapping
        && mapping.is_relative()
    {
        *mapping = parent.join(&*mapping);
    }
    if let aip_auth::JwksSource::File { path } = &mut config.auth.jwks
        && !path.as_os_str().is_empty()
        && path.is_relative()
    {
        *path = parent.join(&*path);
    }
    idp_config::anchor_paths(config, parent);
    if let Some(path) = &mut config.database_ca_file
        && path.is_relative()
    {
        *path = parent.join(&*path);
    }
    if let Some(worker) = &mut config.workers
        && worker.directory.is_relative()
    {
        worker.directory = parent.join(&worker.directory);
    }
    if let Some(path) = config.workers.as_mut().and_then(|worker| worker.redis.as_mut()).and_then(|redis| redis.tls_ca_file.as_mut())
        && path.is_relative()
    {
        *path = parent.join(&*path);
    }
    if let Some(credentials) = &mut config.credentials
        && !credentials.signing_key_file.as_os_str().is_empty()
        && credentials.signing_key_file.is_relative()
    {
        credentials.signing_key_file = parent.join(&credentials.signing_key_file);
    }
    if let Some(file) = config.accounts.as_mut().and_then(|accounts| accounts.signing_key_file.as_mut())
        && !file.as_os_str().is_empty()
        && file.is_relative()
    {
        *file = parent.join(&*file);
    }
}

/// Every rule a configuration must satisfy on its own, before any gate asks what this build or adapter supports. It reads nothing but
/// the in-memory `Config`, so a rule is testable without a file, a database or a feature build.
fn validate_configuration(config: &Config) -> Result<(), Value> {
    aip_migrate::configure_schema(&config.schema)?;
    if config.multipart_file_ingress && !config.workers.as_ref().is_some_and(|w| w.enable_file_uploads) {
        return Err(error("FILE_CONFIG", "multipart_file_ingress requires workers.enable_file_uploads"));
    }
    if let Some(credentials) = &config.credentials {
        credentials.checked_refresh_seconds().map_err(|reason| error("CREDENTIALS_CONFIG", reason))?;
    }
    if let Some(accounts) = &config.accounts {
        accounts.check().map_err(|reason| error("ACCOUNTS_CONFIG", reason))?;
    }
    if let Some(oauth) = &config.user_oauth
        && let Some(problem) = user_oauth_config::shape_problem(oauth)
    {
        return Err(error("USER_OAUTH_CONFIG", &problem));
    }
    if !config.listen.ip().is_loopback() {
        return Err(error("BAD_LISTEN", "TLS reverse proxy 뒤의 loopback listener가 필요함"));
    }
    if !plain_env_name(&config.database_url_env) {
        return Err(error("BAD_CONFIG", "database_url_env는 영문자·숫자·'_'로 된 환경 변수 이름이어야 함(DB URL 자체가 아님)"));
    }
    if config.migrate_database_url_env.as_deref().is_some_and(|name| !plain_env_name(name)) {
        return Err(error("BAD_CONFIG", "migrate_database_url_env는 영문자·숫자·'_'로 된 환경 변수 이름이어야 함(DB URL 자체가 아님)"));
    }
    if config.database_adapter_env.as_deref().is_some_and(|name| !plain_env_name(name)) {
        return Err(error("BAD_CONFIG", "database_adapter_env는 영문자·숫자·'_'로 된 환경 변수 이름이어야 함"));
    }
    if config.database_adapter.as_deref().is_some_and(|adapter| Adapter::parse_setting(adapter).is_none()) {
        return Err(error("BAD_CONFIG", "database_adapter는 postgres, mysql 또는 mariadb여야 함"));
    }
    spike_v6_transport::server::ServerOptions { allowed_origins: config.allowed_origins.clone(), ..Default::default() }.validate_product().map_err(
        |_| {
            error(
                "BAD_ORIGIN",
                "allowed_origins는 정규화된 HTTPS origin(또는 로컬 HTTP origin)이어야 함: 경로·끝 슬래시·와일드카드 없이 scheme://host[:port]",
            )
        },
    )?;
    if let Some(worker) = &config.workers {
        validate_integrations_shape(&worker.integrations)?;
        validate_models_shape(&worker.models, &worker.integrations)?;
        if let Some(mongo) = &worker.mongo
            && (!valid_env_name(&mongo.uri_env)
                || mongo.database.is_empty()
                || mongo.database.len() > 63
                || !mongo.database.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                || !(1..=64).contains(&mongo.max_pool_size)
                || !(1..=30_000).contains(&mongo.timeout_ms)
                || mongo.write_collections.len() > 3
                || mongo.write_collections.iter().any(|name| spike_v4_worker::capability::write_fields(name).is_empty())
                || (mongo.ensure_indexes && mongo.write_collections.is_empty())
                || worker.environment.contains_key(&mongo.uri_env))
        {
            return Err(error("MONGO_CAPABILITY_CONFIG", "Mongo capability 설정 또는 worker 환경 전달 경로가 유효하지 않음"));
        }
        if let Some(redis) = &worker.redis
            && (!valid_env_name(&redis.uri_env)
                || !(1..=30_000).contains(&redis.timeout_ms)
                || redis.prefixes.is_empty()
                || redis.prefixes.len() > 32
                || redis.prefixes.iter().any(|p| p.is_empty() || p.len() > 128 || p.to_ascii_lowercase().contains("session"))
                || !(1..=256).contains(&redis.max_in_flight)
                || worker.environment.contains_key(&redis.uri_env))
        {
            return Err(error("REDIS_CAPABILITY_CONFIG", "Redis capability 설정 또는 worker 환경 전달 경로가 유효하지 않음"));
        }
        if worker.environment.keys().any(|key| {
            let key = key.to_ascii_uppercase();
            ["DATABASE", "DB_URL", "DSN", "MONGO", "REDIS", "PASSWORD", "SECRET", "TOKEN", "CREDENTIAL", "API_KEY"]
                .iter()
                .any(|needle| key.contains(needle))
        }) {
            return Err(error("WORKER_ENVIRONMENT", "worker subprocess 환경에는 DB 주소·자격증명·secret을 전달할 수 없음"));
        }
    }
    Ok(())
}

/// A name that can be an environment variable: letters, digits and `_`. The stricter rule for names the workers read is `valid_env_name`.
fn plain_env_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn valid_env_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && (name.as_bytes()[0].is_ascii_uppercase() || name.as_bytes()[0] == b'_')
        && name.bytes().all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
}

/// The first rule an integration breaks, in words: which setting and what is allowed. Names and limits are
/// not secrets; the URL and secret values are never part of the text.
fn integration_shape_problem(item: &IntegrationConfig) -> Option<String> {
    use aip_execution::integrations as http;
    let max_body = http::MAX_BODY_BYTES;
    let name = &item.name;
    if !http::valid_endpoint_name(name) {
        return Some("name은 1~128자의 영문자·숫자·'.'·'_'·'-'여야 함".to_string());
    }
    let limits = http::EndpointLimits {
        timeout: std::time::Duration::from_millis(item.timeout_ms),
        request_bytes: item.max_request_bytes,
        response_bytes: item.max_response_bytes,
    };
    let max_response = if item.stream.is_some() { http::MAX_STREAM_BYTES } else { max_body };
    match limits.problem(item.stream.is_some()) {
        Some("timeout_ms") => return Some(format!("'{name}': timeout_ms는 1~30000이어야 함(받은 값 {})", item.timeout_ms)),
        Some("max_request_bytes") => return Some(format!("'{name}': max_request_bytes는 1~{max_body}이어야 함(받은 값 {})", item.max_request_bytes)),
        Some("max_response_bytes") => {
            return Some(format!("'{name}': max_response_bytes는 1~{max_response}이어야 함(받은 값 {})", item.max_response_bytes));
        }
        Some(field) => return Some(format!("'{name}': {field} 설정이 올바르지 않음")),
        None => {}
    }
    if !http::valid_endpoint_method(&item.method) {
        return Some(format!("'{name}': method는 GET·POST·PUT·PATCH·DELETE여야 함"));
    }
    if let Some(stream) = &item.stream {
        let stream_limits = http::StreamLimits {
            frame_bytes: stream.max_frame_bytes,
            frames: stream.max_frames,
            timeout: std::time::Duration::from_millis(stream.timeout_ms),
        };
        if let Some(field) = stream_limits.problem(&limits) {
            return Some(format!("'{name}': {field} 설정이 허용 범위를 벗어남"));
        }
        if !item.query_params.is_empty() || item.secret_query_env.is_some() || item.status_lookup.is_some() {
            return Some(format!("'{name}': stream endpoint는 query_params·secret_query_env·status_lookup을 쓸 수 없음"));
        }
    }
    if let Some(retry) = &item.retry {
        if item.stream.is_some() || !item.query_params.is_empty() || item.secret_query_env.is_some() {
            return Some(format!("'{name}': retry is only for fixed non-query managed HTTP effects"));
        }
        if let Err(problem)=retry.runtime() {
            return Some(format!("'{name}': {problem}"));
        }
    }
    if item.dns_refresh_seconds > 86_400 {
        return Some(format!("'{name}': dns_refresh_seconds는 0(끔) 또는 1~86400이어야 함(받은 값 {})", item.dns_refresh_seconds));
    }
    if item.secret_header_env.as_ref().is_some_and(|secret| !valid_env_name(&secret.env)) {
        return Some(format!("'{name}': secret_header_env.env는 대문자·숫자·'_'로 된 환경 변수 이름이어야 함"));
    }
    if item.secret_query_env.as_ref().is_some_and(|secret| !valid_env_name(&secret.env)) {
        return Some(format!("'{name}': secret_query_env.env는 대문자·숫자·'_'로 된 환경 변수 이름이어야 함"));
    }
    if let Some(field) =
        http::query_policy_problem(&item.method, &item.query_params, item.secret_query_env.as_ref().map(|secret| secret.name.as_str()))
    {
        return Some(format!("'{name}': {field} 설정이 올바르지 않음"));
    }
    if let Some(breaker) = &item.circuit_breaker {
        let policy =
            http::CircuitBreaker { failure_threshold: breaker.failure_threshold, open_for: std::time::Duration::from_millis(breaker.open_ms) };
        if let Some(field) = policy.policy_problem() {
            return Some(format!("'{name}': circuit_breaker.{field} 설정이 허용 범위를 벗어남"));
        }
    }
    for (field, limit) in [("rate_limit", item.rate_limit), ("principal_rate_limit", item.principal_rate_limit)] {
        if let Some(problem) = limit.and_then(|limit| limit.problem(field, name)) {
            return Some(problem);
        }
    }
    if let Some(oauth) = &item.oauth2 {
        if !valid_env_name(&oauth.client_id_env) || !valid_env_name(&oauth.client_secret_env) {
            return Some(format!("'{name}': oauth2.client_id_env·client_secret_env는 대문자·숫자·'_'로 된 환경 변수 이름이어야 함"));
        }
        if oauth.scope.as_ref().is_some_and(|scope| scope.is_empty() || scope.len() > 1024 || scope.chars().any(char::is_control)) {
            return Some(format!("'{name}': oauth2.scope는 1~1024자이고 제어 문자가 없어야 함"));
        }
        if item.secret_header_env.as_ref().is_some_and(|secret| secret.name.eq_ignore_ascii_case("authorization")) {
            return Some(format!("'{name}': oauth2를 쓰면 secret_header_env로 authorization 헤더를 설정할 수 없음"));
        }
    }
    if let Some(provider) = &item.user_oauth {
        if !aip_execution::user_oauth::valid_provider_name(provider) {
            return Some(format!("'{name}': user_oauth는 [A-Za-z0-9_-] 64자 이하의 provider 이름이어야 함"));
        }
        if item.oauth2.is_some()
            || item.stream.is_some()
            || item.secret_header_env.as_ref().is_some_and(|secret| secret.name.eq_ignore_ascii_case("authorization"))
        {
            return Some(format!("'{name}': user_oauth는 oauth2·stream·authorization secret 헤더와 함께 쓸 수 없음"));
        }
    }
    None
}

fn model_config(item: &ModelServiceConfig) -> aip_execution::integrations::ModelConfig {
    aip_execution::integrations::ModelConfig {
        name: item.name.clone(),
        endpoint: item.integration.clone(),
        protocol: aip_execution::integrations::ModelProtocol::ChatCompletions,
        provider_model: item.provider_model.clone(),
        max_input_bytes: item.max_input_bytes,
        max_output_tokens: item.max_output_tokens,
        allow_system_messages: item.allow_system_messages,
        budget: item.budget.as_ref().map(|budget| aip_execution::integrations::ModelBudget {
            tokens: budget.tokens,
            window: std::time::Duration::from_secs(budget.window_seconds),
        }),
    }
}

/// Model settings are checked before anything is resolved: names, limits and that every model has its own streaming endpoint.
fn validate_models_shape(models: &[ModelServiceConfig], integrations: &[IntegrationConfig]) -> Result<(), Value> {
    let fail = |problem: String| Err(error("MODEL_CONFIG", &format!("model 설정 형식 오류: {problem}")));
    if models.len() > 32 {
        return fail(format!("models는 32개 이하여야 함(받은 수 {})", models.len()));
    }
    for (index, item) in models.iter().enumerate() {
        let name = &item.name;
        if models[..index].iter().any(|other| other.name == item.name || other.integration == item.integration) {
            return fail(format!("'{name}': name과 integration은 model마다 달라야 함(integration은 한 model 전용)"));
        }
        let backing = integrations.iter().find(|integration| integration.name == item.integration);
        if !backing.is_some_and(|integration| integration.stream.as_ref().is_some_and(|stream| stream.format == IntegrationStreamFormat::Sse)) {
            return fail(format!("'{name}': integration은 stream.format이 sse인 integration이어야 함"));
        }
        if !model_config(item).valid_for_service() {
            return fail(format!(
                "'{name}': name·provider_model, max_input_bytes(1~{}), max_output_tokens(1~{}), budget(window 60초~31일, tokens는 max_output_tokens 이상)를 확인",
                aip_execution::integrations::MAX_MODEL_INPUT_BYTES,
                aip_execution::integrations::MAX_MODEL_OUTPUT_TOKENS
            ));
        }
    }
    Ok(())
}

fn validate_integrations_shape(configs: &[IntegrationConfig]) -> Result<(), Value> {
    if configs.len() > 64 {
        return Err(error("INTEGRATION_CONFIG", &format!("외부 연동 설정 형식 오류: integrations는 64개 이하여야 함(받은 수 {})", configs.len())));
    }
    let mut names = std::collections::HashSet::new();
    for item in configs {
        if !names.insert(item.name.as_str()) {
            return Err(error("INTEGRATION_CONFIG", "외부 연동 name은 중복될 수 없음"));
        }
    }
    match configs.iter().find_map(integration_shape_problem).or_else(|| configs.iter().find_map(|item| status_lookup_problem(item, configs))) {
        Some(problem) => Err(error("INTEGRATION_CONFIG", &format!("외부 연동 설정 형식 오류: {problem}"))),
        None => Ok(()),
    }
}

/// The lookup an integration declares must point at a different, existing GET query endpoint that accepts its key
/// parameter, and its rules must be able to decide something.
fn status_lookup_problem(item: &IntegrationConfig, all: &[IntegrationConfig]) -> Option<String> {
    let lookup = item.status_lookup.as_ref()?;
    let name = &item.name;
    let target = all.iter().find(|candidate| candidate.name == lookup.endpoint);
    if lookup.endpoint == item.name || target.is_none_or(|target| target.query_params.is_empty() || !target.method.eq_ignore_ascii_case("GET")) {
        return Some(format!("'{name}': status_lookup.endpoint는 다른 integration이고 query_params를 가진 GET endpoint여야 함"));
    }
    if target.is_some_and(|target| !target.query_params.contains(&lookup.key_param)) {
        return Some(format!("'{name}': status_lookup.key_param은 조회 endpoint의 query_params에 있어야 함"));
    }
    let valid_status = |status: &u16| (100..=599).contains(status);
    if lookup.applied_statuses.is_empty() && lookup.not_applied_statuses.is_empty()
        || !lookup.applied_statuses.iter().chain(&lookup.not_applied_statuses).all(valid_status)
        || lookup.applied_json_pointer.as_deref().is_some_and(|pointer| !pointer.starts_with('/') || pointer.len() > 256)
        || lookup.applied_json_pointer.is_some() != !lookup.applied_values.is_empty()
        || lookup.applied_json_pointer.is_some() && lookup.applied_statuses.is_empty()
        || lookup.applied_values.len() > 32
    {
        return Some(format!("'{name}': status_lookup 규칙은 유효한 상태 코드와, 함께 쓰는 applied_json_pointer·applied_values를 가져야 함"));
    }
    None
}

/// An integration that cannot be resolved, named by its configured name (never by its URL, which may carry a
/// credential) and with the step that failed.
fn integration_resolution_error(name: &str, step: &str) -> Value {
    error("INTEGRATION_CONFIG", &format!("외부 연동 '{name}' 검증 실패: {step}"))
}

async fn resolve_integrations(configs: &[IntegrationConfig]) -> Result<Vec<aip_execution::integrations::EndpointConfig>, Value> {
    validate_integrations_shape(configs)?;
    let mut endpoints = Vec::with_capacity(configs.len());
    for config in configs {
        let resolved = resolve_destination(&config.name, "url", &config.url).await?;
        let oauth = match &config.oauth2 {
            Some(oauth) => {
                let secret = |env: &str, field: &str| {
                    secrets::var(env).ok().filter(|value| !value.is_empty() && value.len() <= 8192).ok_or_else(|| {
                        integration_resolution_error(
                            &config.name,
                            &format!("oauth2.{field}가 가리키는 환경 변수가 없거나 1~8192바이트가 아님(값은 출력하지 않음)"),
                        )
                    })
                };
                Some(aip_execution::integrations::OAuthConfig {
                    resolved: resolve_destination(&config.name, "oauth2.token_url", &oauth.token_url).await?,
                    token_url: oauth.token_url.clone(),
                    client_id: secret(&oauth.client_id_env, "client_id_env")?,
                    client_secret: secret(&oauth.client_secret_env, "client_secret_env")?,
                    scope: oauth.scope.clone(),
                    basic_auth: oauth.auth_method == OAuthClientAuth::ClientSecretBasic,
                })
            }
            None => None,
        };
        let secret_header = config
            .secret_header_env
            .as_ref()
            .map(|secret| {
                secrets::var(&secret.env).map(|value| (secret.name.clone(), value)).map_err(|_| {
                    integration_resolution_error(
                        &config.name,
                        "secret_header_env가 가리키는 환경 변수가 설정되어 있지 않음(변수 이름은 출력하지 않음)",
                    )
                })
            })
            .transpose()?;
        if secret_header.as_ref().is_some_and(|(_, value)| value.is_empty() || value.len() > 8192) {
            return Err(integration_resolution_error(&config.name, "secret_header_env의 값은 1~8192바이트여야 함(값은 출력하지 않음)"));
        }
        let secret_query = config
            .secret_query_env
            .as_ref()
            .map(|secret| {
                secrets::var(&secret.env).map(|value| (secret.name.clone(), value)).map_err(|_| {
                    integration_resolution_error(
                        &config.name,
                        "secret_query_env가 가리키는 환경 변수가 설정되어 있지 않음(변수 이름은 출력하지 않음)",
                    )
                })
            })
            .transpose()?;
        if secret_query.as_ref().is_some_and(|(_, value)| value.is_empty() || value.len() > 8192) {
            return Err(integration_resolution_error(&config.name, "secret_query_env의 값은 1~8192바이트여야 함(값은 출력하지 않음)"));
        }
        let query = (!config.query_params.is_empty() || secret_query.is_some())
            .then(|| aip_execution::integrations::QueryConfig { allowed: config.query_params.clone(), secret: secret_query });
        endpoints.push(aip_execution::integrations::EndpointConfig {
            name: config.name.clone(),
            url: config.url.clone(),
            method: config.method.clone(),
            timeout: std::time::Duration::from_millis(config.timeout_ms),
            max_request_bytes: config.max_request_bytes,
            max_response_bytes: config.max_response_bytes,
            secret_header,
            resolved,
            allow_loopback: config.allow_loopback,
            allow_private_networks: config.allow_private_networks,
            circuit_breaker: config.circuit_breaker.as_ref().map(|breaker| aip_execution::integrations::CircuitBreaker {
                failure_threshold: breaker.failure_threshold,
                open_for: std::time::Duration::from_millis(breaker.open_ms),
            }),
            oauth,
            query,
        });
    }
    Ok(endpoints)
}

async fn resolve_destination(name: &str, field: &str, raw: &str) -> Result<Vec<SocketAddr>, Value> {
    let parsed = url::Url::parse(raw).map_err(|_| integration_resolution_error(name, &format!("{field}을 해석할 수 없음(절대 URL이어야 함)")))?;
    let port = parsed
        .port_or_known_default()
        .ok_or_else(|| integration_resolution_error(name, &format!("{field}의 포트를 정할 수 없음(https 또는 명시한 포트가 필요)")))?;
    let mut resolved = match parsed.host().ok_or_else(|| integration_resolution_error(name, &format!("{field}에 호스트가 없음")))? {
        url::Host::Ipv4(ip) => vec![SocketAddr::new(IpAddr::V4(ip), port)],
        url::Host::Ipv6(ip) => vec![SocketAddr::new(IpAddr::V6(ip), port)],
        url::Host::Domain(domain) => tokio::net::lookup_host((domain, port))
            .await
            .map_err(|_| integration_resolution_error(name, &format!("{field} 호스트의 DNS 조회에 실패함(호스트 이름과 서버의 DNS 접근을 확인)")))?
            .collect::<Vec<_>>(),
    };
    resolved.sort_unstable();
    resolved.dedup();
    if resolved.is_empty() || resolved.len() > 32 {
        return Err(integration_resolution_error(name, &format!("{field} 호스트가 1~32개의 주소로 해석되어야 함")));
    }
    Ok(resolved)
}

#[cfg(test)]
async fn build_broker(configs: &[IntegrationConfig]) -> Result<Option<Arc<aip_execution::integrations::Broker>>, Value> {
    build_broker_with_webhooks(configs, &[], &[]).await
}

async fn build_broker_with_webhooks(
    configs: &[IntegrationConfig],
    webhooks: &[OutboundWebhookConfig],
    models: &[ModelServiceConfig],
) -> Result<Option<Arc<aip_execution::integrations::Broker>>, Value> {
    if configs.is_empty() && webhooks.is_empty() {
        return Ok(None);
    }
    let senders = webhooks.iter().map(webhook_sender).collect::<Result<Vec<_>, _>>()?;
    let endpoints =
        if configs.is_empty() { Vec::new() } else { with_resolution_deadline(INTEGRATION_DNS_TIMEOUT, resolve_integrations(configs)).await? };
    // Streaming endpoints are resolved and vetted like every other one, then registered as streams instead of fixed endpoints.
    let (mut fixed, mut streams) = (Vec::new(), Vec::new());
    for (endpoint, config) in endpoints.into_iter().zip(configs) {
        match &config.stream {
            Some(stream) => streams.push(aip_execution::integrations::StreamEndpointConfig {
                endpoint,
                format: match stream.format {
                    IntegrationStreamFormat::Sse => aip_execution::integrations::StreamFormat::Sse,
                    IntegrationStreamFormat::Ndjson => aip_execution::integrations::StreamFormat::Ndjson,
                },
                max_frame_bytes: stream.max_frame_bytes,
                max_frames: stream.max_frames,
                stream_timeout: std::time::Duration::from_millis(stream.timeout_ms),
            }),
            None => fixed.push(endpoint),
        }
    }
    let endpoints = fixed;
    let broker = aip_execution::integrations::Broker::new(endpoints).map_err(|_| {
        error(
            "INTEGRATION_CONFIG",
            "외부 연동 설정 검증 실패: url은 자격 증명·fragment가 없는 https여야 하고(http는 allow_loopback과 loopback 주소일 때만), method는 GET·POST·PUT·PATCH·DELETE이며, \
             해석된 주소는 공개 주소여야 하고(사설 주소는 allow_private_networks, loopback은 allow_loopback), secret 헤더 이름은 예약어가 아니고, name은 중복되지 않아야 함",
        )
    })?;
    let broker = broker.with_streams(streams).map_err(|_| {
        error("INTEGRATION_CONFIG", "외부 연동 설정 검증 실패: stream endpoint의 이름·한도(max_frame_bytes, max_frames, timeout_ms, max_response_bytes)가 올바르지 않거나 다른 endpoint와 겹침")
    })?;
    let broker = broker.with_models(models.iter().map(model_config).collect()).map_err(|_| {
        error("MODEL_CONFIG", "model 설정 검증 실패: integration은 sse stream endpoint이고 model마다 달라야 하며 name·한도·budget이 올바라야 함")
    })?;
    let limits =
        configs.iter().filter_map(|config| integration_egress_limits(config).map(|limits| (config.name.clone(), limits))).collect::<Vec<_>>();
    let broker = broker
        .with_egress_limits(limits)
        .map_err(|_| error("INTEGRATION_CONFIG", "외부 연동 설정 검증 실패: rate_limit·principal_rate_limit 값이 올바르지 않음"))?;
    let user_endpoints =
        configs.iter().filter_map(|config| config.user_oauth.clone().map(|provider| (config.name.clone(), provider))).collect::<Vec<_>>();
    let broker = broker.with_user_oauth(user_endpoints).map_err(|_| {
        error(
            "INTEGRATION_CONFIG",
            "외부 연동 설정 검증 실패: user_oauth는 고정 endpoint에만 쓸 수 있고 oauth2·authorization secret 헤더와 함께 쓸 수 없음",
        )
    })?;
    let broker = broker.with_webhooks(senders).map_err(|_| {
        error("WEBHOOK_CONFIG", "발신 webhook 설정 검증 실패: name은 외부 연동과 겹치지 않는 1~128자, 서명 secret은 16바이트 이상, timeout_ms는 1~30000, max_request_bytes는 1~1048576이어야 함")
    })?;
    // SEC-10 hot reload: a secret the provider answers is read when a request is made, so a rotation applies without a restart.
    let live = configs
        .iter()
        .filter_map(|config| {
            let sources = aip_execution::integrations::EndpointSecretSources {
                header: config.secret_header_env.as_ref().and_then(|secret| secrets::live_source(&secret.env)),
                query: config.secret_query_env.as_ref().and_then(|secret| secrets::live_source(&secret.env)),
                oauth_client_secret: config.oauth2.as_ref().and_then(|oauth| secrets::live_source(&oauth.client_secret_env)),
            };
            (sources.header.is_some() || sources.query.is_some() || sources.oauth_client_secret.is_some()).then(|| (config.name.clone(), sources))
        })
        .collect::<Vec<_>>();
    let broker =
        broker.with_secret_sources(live).map_err(|_| error("INTEGRATION_CONFIG", "외부 연동 설정 검증 실패: secret 갱신 소스를 연결하지 못함"))?;
    let status_retries = configs.iter().filter_map(|config| config.retry.as_ref().map(|retry| {
        retry.runtime().map(|policy| (config.name.clone(), policy))
    })).collect::<Result<Vec<_>,_>>().map_err(|message| error("INTEGRATION_CONFIG", message))?;
    let broker = broker.with_status_retries(status_retries).map_err(|_| error("INTEGRATION_CONFIG", "retry requires a distinct fixed non-query integration"))?;
    let broker = Arc::new(broker);
    // One periodic re-resolution per hostname endpoint. The system resolver's answers pass the same vetting as startup.
    let resolver: Arc<dyn aip_execution::integrations::Resolver> = Arc::new(aip_execution::integrations::SystemResolver);
    for config in configs.iter().filter(|config| config.dns_refresh_seconds > 0) {
        broker.start_dns_refresh(&config.name, std::time::Duration::from_secs(config.dns_refresh_seconds), resolver.clone());
    }
    Ok(Some(broker))
}

fn webhook_sender(config: &OutboundWebhookConfig) -> Result<aip_execution::integrations::WebhookSenderConfig, Value> {
    use base64::Engine;
    let fail = |step: &str| error("WEBHOOK_CONFIG", &format!("발신 webhook '{}' 검증 실패: {step}", config.name));
    if !valid_env_name(&config.signing_secret_env) {
        return Err(fail("signing_secret_env는 대문자·숫자·'_'로 된 환경 변수 이름이어야 함"));
    }
    let raw =
        secrets::var(&config.signing_secret_env).map_err(|_| fail("signing_secret_env가 가리키는 환경 변수가 없음(변수 이름은 출력하지 않음)"))?;
    // Standard Webhooks secrets are written whsec_<base64>; anything else is used as raw key bytes.
    let decode = |raw: String| match raw.strip_prefix("whsec_") {
        Some(encoded) => base64::engine::general_purpose::STANDARD.decode(encoded).map_err(|_| fail("whsec_ secret의 base64가 올바르지 않음")),
        None => Ok(raw.into_bytes()),
    };
    let secret = decode(raw)?;
    let mut previous_secrets = Vec::new();
    for name in &config.previous_signing_secret_envs {
        if !valid_env_name(name) {
            return Err(fail("previous_signing_secret_envs는 대문자·숫자·'_'로 된 환경 변수 이름이어야 함"));
        }
        let old = secrets::var(name).map_err(|_| fail("previous_signing_secret_envs가 가리키는 환경 변수가 없음(변수 이름은 출력하지 않음)"))?;
        previous_secrets.push(decode(old)?);
    }
    Ok(aip_execution::integrations::WebhookSenderConfig {
        name: config.name.clone(),
        secret,
        previous_secrets,
        timeout: std::time::Duration::from_millis(config.timeout_ms),
        max_request_bytes: config.max_request_bytes,
        allow_loopback: config.allow_loopback,
    })
}

async fn with_resolution_deadline<T, F>(deadline: std::time::Duration, future: F) -> Result<T, Value>
where
    F: Future<Output = Result<T, Value>>,
{
    tokio::time::timeout(deadline, future)
        .await
        .map_err(|_| error("INTEGRATION_CONFIG", "외부 연동 DNS 조회가 기한 안에 끝나지 않음(호스트 이름과 서버의 DNS 접근을 확인)"))?
}
fn install_database_ca(config: &Config) -> Result<(), Value> {
    if let Some(path) = &config.database_ca_file {
        let pem = read_bounded(path, CONFIG_BYTES, "DB_CA_IO")?;
        spike_v2_read::install_ca_bundle(pem.as_bytes()).map_err(|_| error("DB_CA_CONFIG", "DB CA bundle 형식 또는 프로세스 설정 충돌"))?;
    }
    Ok(())
}
/// The runtime role's URL: `serve`, `principal`, `jobs`, `audit`.
fn database_url(config: &Config) -> Result<String, Value> {
    install_database_ca(config)?;
    secrets::var(&config.database_url_env)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| error("DB_CONFIG", "설정에 지정한 DB 환경 변수가 필요함"))
}
/// The migration role's URL: `init`, `migrate`, `adopt`, `provision`. Falls back to the runtime URL when no separate role is
/// configured.
fn migrate_database_url(config: &Config) -> Result<String, Value> {
    let Some(name) = &config.migrate_database_url_env else { return database_url(config) };
    install_database_ca(config)?;
    secrets::var(name).ok().filter(|v| !v.trim().is_empty()).ok_or_else(|| error("DB_CONFIG", "설정에 지정한 migration DB 환경 변수가 필요함"))
}

fn write_binding(file: &Path, out: &Path, content: &str) -> Result<(), Value> {
    publish_binding(file, out, content, false)
}

fn publish_binding(file: &Path, out: &Path, content: &str, new_only: bool) -> Result<(), Value> {
    let source = file.canonicalize().map_err(|_| error("SOURCE_IO", "정의 경로 확인 실패"))?;
    if let Ok(target) = out.canonicalize() {
        let mut conflict = source == target;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if let (Ok(a), Ok(b)) = (fs::metadata(file), fs::metadata(out)) {
                conflict |= a.dev() == b.dev() && a.ino() == b.ino();
            }
        }
        if conflict {
            return Err(error("OUTPUT_CONFLICT", "정의 원본에 생성 계약을 쓸 수 없음"));
        }
    }
    let directory = out.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|_| error("OUTPUT_IO", "시계 오류"))?.as_nanos();
    let tmp = directory.join(format!(".aip-gen-{}-{nonce}.tmp", std::process::id()));
    let mut f = fs::OpenOptions::new().write(true).create_new(true).open(&tmp).map_err(|_| error("OUTPUT_IO", "출력 임시 파일 생성 실패"))?;
    let result = f.write_all(content.as_bytes()).and_then(|_| f.sync_all());
    drop(f);
    let result = result.and_then(|_| {
        if new_only {
            // Atomic no-clobber publication on the same filesystem. A file
            // created after preflight must never be replaced by introspect.
            fs::hard_link(&tmp, out)
        } else {
            fs::rename(&tmp, out)
        }
    });
    if new_only || result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(|e| {
        if new_only && e.kind() == std::io::ErrorKind::AlreadyExists {
            error("OUTPUT_EXISTS", "introspect 출력 파일은 새 경로여야 함")
        } else {
            error("OUTPUT_IO", "생성 계약 교체 실패")
        }
    })
}

/// Resolve the parent (including aliases) and reject any existing directory
/// entry, even a dangling symlink. No database access is needed for this check.
fn new_output_path(path: &Path) -> Result<PathBuf, Value> {
    let name = path.file_name().ok_or_else(|| error("OUTPUT_IO", "출력 파일 이름이 필요함"))?;
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let parent = parent.canonicalize().map_err(|_| error("OUTPUT_IO", "출력 디렉터리 확인 실패"))?;
    let target = parent.join(name);
    match fs::symlink_metadata(&target) {
        Ok(_) => Err(error("OUTPUT_EXISTS", "introspect 출력 파일은 새 경로여야 함")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(target),
        Err(_) => Err(error("OUTPUT_IO", "출력 경로 확인 실패")),
    }
}

/// The extensions and operations the definition implements in a Node or Python worker. A packager reads this to refuse an app
/// whose manifest has no `extensions` section; it holds contract names and module names only, never paths or values.
fn worker_extensions(facts: &Value) -> Vec<Value> {
    let resource_extensions = facts["resources"].as_object().into_iter().flatten().flat_map(|(resource, body)| {
        body["extensions"].as_object().into_iter().flatten().map(move |(name, extension)| (format!("{resource}.{name}"), extension))
    });
    let operations = facts["operations"].as_object().into_iter().flatten().map(|(name, operation)| (name.clone(), operation));
    resource_extensions
        .chain(operations)
        .filter_map(|(name, extension)| {
            // A workflow has no worker code; its steps list their own implementations.
            if extension.get("workflow").is_some_and(|workflow| !workflow.is_null()) {
                return None;
            }
            let implementation = extension["implementation"].as_str()?;
            Some(json!({"name": name, "kind": extension["kind"], "implementation": implementation}))
        })
        .collect()
}

fn generate_binding(facts: &Value, sdk_import: &str, wire: Wire, lang: BindingLanguage, read_only: bool) -> Result<(String, String), Value> {
    let id_wire = wire.id_wire();
    match (lang, read_only) {
        (BindingLanguage::Ts, true) => Ok((
            spike_v5_sdk::contract_module_with_extensions(facts, sdk_import, id_wire),
            spike_v5_sdk::contract_fingerprint_with_extensions(facts, id_wire),
        )),
        (BindingLanguage::Ts, false) => Ok((
            spike_v5_sdk::contract_module_with_all_extensions(facts, sdk_import, id_wire),
            spike_v5_sdk::contract_fingerprint_with_all_extensions(facts, id_wire),
        )),
        (BindingLanguage::Python, true) => Err(error("BINDING_SCOPE", "--read-only는 TypeScript 생성에만 지원됨")),
        (BindingLanguage::Python, false) => {
            Ok((spike_v5_sdk::contract_module_python(facts, id_wire), spike_v5_sdk::contract_fingerprint_with_all_extensions(facts, id_wire)))
        }
    }
}

// Local author tools only. These reports neither expand /capabilities nor change the SDK fingerprint.
fn definition_catalog(facts: &Value, wire: Wire) -> Value {
    let mut reads = serde_json::Map::new();
    let mut applies = Vec::new();
    let mut creates = Vec::new();
    let mut composes = Vec::new();
    let mut upserts = Vec::new();
    let mut aggregates = Vec::new();
    let mut extensions = Vec::new();
    for (resource, body) in facts["resources"].as_object().into_iter().flatten() {
        let read = &body["exposeRead"];
        if read.is_object() {
            let mut entry = json!({
                "root": read["rootQueryable"],
                "select": read["select"].as_object().into_iter().flatten().map(|(name, _)| name).collect::<Vec<_>>(),
                "filter": read["filter"],
                "sort": read["sort"],
                "budget": read["budget"],
                "traverse": read["traverse"].as_object().into_iter().flatten().map(|(name, _)| name).collect::<Vec<_>>(),
                "traverseMany": read["traverseMany"].as_object().into_iter().flatten().map(|(name, _)| name).collect::<Vec<_>>(),
            });
            if read["report"].is_object() {
                entry["report"] = read["report"].clone();
            }
            if read["windows"].is_object() {
                entry["windows"] = read["windows"].clone();
            }
            reads.insert(resource.clone(), entry);
        }
        for (name, exposure) in body["exposeApply"].as_object().into_iter().flatten() {
            if exposure["internal"] != true {
                applies.push(format!("{resource}.{name}"));
            }
        }
        if body["exposeCreate"].is_object() {
            creates.push(resource);
        }
        if body["exposeCompose"].is_object() {
            composes.push(resource);
        }
        if body["exposeUpsert"].is_object() {
            upserts.push(json!({"name":resource,"key":body["exposeUpsert"]["key"],"onConflict":body["exposeUpsert"]["onConflict"]}));
        }
        for name in body["exposeAggregates"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            aggregates.push(format!("{resource}.{name}"));
        }
        for (name, extension) in body["extensions"].as_object().into_iter().flatten() {
            if extension["internal"] != true
                && ((extension["kind"] == "read" && extension["effect"] == "none") || (extension["kind"] == "write" && extension["effect"] == "db"))
            {
                extensions.push(json!({"name":format!("{resource}.{name}"),"kind":extension["kind"],"deadlineMs":extension["deadlineMs"]}));
            }
        }
    }
    let mut catalog = json!({
        "ok":true, "catalogVersion":"aip-definition-catalog/1", "scope":"local-definition",
        "authorization":"checked-at-runtime", "deploymentChecked":false,
        "availabilityScope":"declared-only", "adapterChecked":false, "dependenciesChecked":false,
        "idWire":wire.id_wire().label(),
        "executionDigest":spike_v1_fixture::digest(facts),
        "contractFingerprint":spike_v5_sdk::contract_fingerprint_with_all_extensions(facts, wire.id_wire()),
        "readOnlyContractFingerprint":spike_v5_sdk::contract_fingerprint_with_extensions(facts, wire.id_wire()),
        "read":reads,"apply":applies,"create":creates,"compose":composes,"aggregate":aggregates,"extensions":extensions,
        "readDescriptors":spike_v5_sdk::read_descriptors(facts),
        "applyInputDescriptors":spike_v5_sdk::apply_input_descriptors(facts),
        "createContractDescriptors":spike_v5_sdk::create_contract_descriptors(facts, wire.id_wire()),
        "composeContractDescriptors":spike_v5_sdk::compose_contract_descriptors(facts, wire.id_wire()),
        "aggregateContractDescriptors":spike_v5_sdk::aggregate_contract_descriptors(facts),
        "extensionDescriptors":spike_v5_sdk::extension_descriptors(facts),
        "writeExtensionDescriptors":spike_v5_sdk::write_extension_descriptors(facts),
        "operations":spike_v5_sdk::operation_descriptors(facts),
        "publicDeclarations":spike_v5_sdk::public_catalog::public_declarations(facts, wire.id_wire()),
        "featureCatalog":{"version":spike_v5_sdk::public_catalog::FEATURE_VERSION,"features":spike_v5_sdk::public_catalog::feature_registry()}
    });
    // Present only for definitions that declare `expose upsert`, so every other catalog keeps its exact shape.
    if !upserts.is_empty() {
        catalog["upsert"] = json!(upserts);
    }
    catalog
}

/// DX-01/DX-02: the author-side twin of the opt-in `/capabilities` projection. Same projector, same bytes.
fn public_catalog(facts: &Value, wire: Wire) -> Value {
    json!({
        "ok":true,"catalogVersion":"aip-public-catalog/1","scope":"local-definition","availabilityScope":"declared-only",
        "idWire":wire.id_wire().label(),
        "contractFingerprint":spike_v5_sdk::contract_fingerprint_with_all_extensions(facts, wire.id_wire()),
        "declarations":spike_v5_sdk::public_catalog::public_declarations(facts, wire.id_wire()),
        "featureCatalog":{"version":spike_v5_sdk::public_catalog::FEATURE_VERSION,"features":spike_v5_sdk::public_catalog::feature_registry()}
    })
}

/// Local request discovery; independent of the deployed public projection.
fn aggregate_request_catalog(facts: &Value, wire: Wire) -> Value {
    json!({
        "ok":true,"catalogVersion":spike_v5_sdk::aggregate_requests::VERSION,"scope":"local-definition","availabilityScope":"declared-only",
        "idWire":wire.id_wire().label(),"executed":false,"authorizationChecked":false,"deploymentChecked":false,"adapterChecked":false,
        "executionDigest":spike_v1_fixture::digest(facts),
        "contractFingerprint":spike_v5_sdk::contract_fingerprint_with_all_extensions(facts, wire.id_wire()),
        "aggregateRequests":spike_v5_sdk::aggregate_requests::descriptors(facts, wire.id_wire()),
        "filterLimits":spike_v2_read::plan::flat_filter_request_limits()
    })
}

/// Local ordinary write request discovery from exactly the same pure source as
/// the explicitly selected write sidecar, not the frozen/public catalog.
fn ordinary_write_request_catalog(facts: &Value, wire: Wire) -> Result<Value, Value> {
    let requests = spike_v5_sdk::write_sidecar::request_descriptors(facts, wire.id_wire()).map_err(|reason| error("BINDING_SCOPE", reason))?;
    Ok(json!({
        "ok":true,"catalogVersion":spike_v5_sdk::write_sidecar::REQUEST_CATALOG_VERSION,"sidecarVersion":spike_v5_sdk::write_sidecar::VERSION,
        "scope":"local-definition","availabilityScope":"declared-only","idWire":wire.id_wire().label(),
        "executed":false,"authorizationChecked":false,"deploymentChecked":false,"adapterChecked":false,
        "executionDigest":spike_v1_fixture::digest(facts),
        "contractFingerprint":spike_v5_sdk::contract_fingerprint_with_all_extensions(facts, wire.id_wire()),
        "writeRequests":requests
    }))
}

/// Local composition discovery shares the existing opt-in generator projection.
fn compose_request_catalog(facts: &Value, wire: Wire) -> Result<Value, Value> {
    let requests = spike_v5_sdk::compose_sidecar::request_descriptors(facts, wire.id_wire()).map_err(|reason| error("BINDING_SCOPE", reason))?;
    Ok(json!({
        "ok":true,"catalogVersion":spike_v5_sdk::compose_sidecar::REQUEST_CATALOG_VERSION,"sidecarVersion":spike_v5_sdk::compose_sidecar::VERSION,
        "scope":"local-definition","availabilityScope":"declared-only","idWire":wire.id_wire().label(),
        "executed":false,"authorizationChecked":false,"deploymentChecked":false,"adapterChecked":false,
        "executionDigest":spike_v1_fixture::digest(facts),
        "contractFingerprint":spike_v5_sdk::contract_fingerprint_with_all_extensions(facts, wire.id_wire()),
        "composeRequests":requests
    }))
}

/// FINAL-01: the canonical contract next to the legacy fingerprint, per deployment scope. Local author tool; nothing is pinned to it yet.
fn canonical_catalog(facts: &Value, wire: Wire) -> Value {
    use spike_v5_sdk::compatibility::Scope;
    let id_wire = wire.id_wire();
    let scopes = [Scope::Apply, Scope::Extensions, Scope::AllExtensions];
    let legacy: serde_json::Map<String, Value> =
        scopes.iter().map(|scope| (scope.label().to_owned(), json!(scope.fingerprint(facts, id_wire)))).collect();
    let canonical: serde_json::Map<String, Value> =
        scopes.iter().map(|scope| (scope.label().to_owned(), json!(spike_v5_sdk::canonical::fingerprint(facts, id_wire, *scope)))).collect();
    json!({
        "ok":true,"catalogVersion":"aip-canonical-catalog/1","scope":"local-definition","deploymentChecked":false,
        "canonicalVersion":spike_v5_sdk::canonical::VERSION,
        "idWire":id_wire.label(),
        "pinnedFingerprint":"legacy",
        "legacyFingerprints":legacy,
        "canonicalFingerprints":canonical,
        "executionDigest":spike_v1_fixture::digest(facts),
        "model":spike_v5_sdk::canonical::model(facts, id_wire, Scope::AllExtensions)
    })
}

fn canonical_diff(before: &Value, after: &Value, wire: Wire) -> Value {
    use spike_v5_sdk::compatibility::Scope;
    let id_wire = wire.id_wire();
    json!({
        "version":spike_v5_sdk::canonical::VERSION,
        "pinnedFingerprint":"legacy",
        "allExtensions":spike_v5_sdk::canonical::compare(before, after, id_wire, Scope::AllExtensions),
        "readOnly":spike_v5_sdk::canonical::compare(before, after, id_wire, Scope::Extensions)
    })
}

fn named_changes(before: &Value, after: &Value) -> Value {
    named_changes_except(before, after, &[])
}

// Excluding top-level sections does not require copying their entire facts
// trees (which include all policy expressions and operation definitions).
fn named_changes_except(before: &Value, after: &Value, excluded: &[&str]) -> Value {
    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut changed = Vec::new();
    for (name, value) in before.as_object().into_iter().flatten() {
        if excluded.contains(&name.as_str()) {
            continue;
        }
        match after.get(name) {
            None => removed.push(name),
            Some(other) if value != other => changed.push(name),
            _ => {}
        }
    }
    for (name, _) in after.as_object().into_iter().flatten() {
        if !excluded.contains(&name.as_str()) && before.get(name).is_none() {
            added.push(name);
        }
    }
    json!({"added":added,"removed":removed,"changed":changed})
}

// Report names and changed sections without embedding policy expressions, default
// values, or implementation details. A local diff is not a migration decision.
fn resource_change_details(before: &Value, after: &Value) -> Value {
    let mut details = serde_json::Map::new();
    for (name, old) in before.as_object().into_iter().flatten() {
        let Some(new) = after.get(name) else { continue };
        if old == new {
            continue;
        }
        let sections = ["fields", "aggregates", "transitions", "extensions", "invariants", "exposeApply"];
        let mut members = serde_json::Map::new();
        for section in sections {
            if old[section] != new[section] {
                members.insert(section.to_string(), named_changes(&old[section], &new[section]));
            }
        }
        let exposure_changed =
            ["exposeRead", "exposeApply", "exposeCreate", "exposeCompose", "exposeAggregates"].iter().any(|section| old[*section] != new[*section]);
        details.insert(
            name.clone(),
            json!({
                "sections":named_changes(old, new),
                "members":members,
                "identityChanged":old["idKind"] != new["idKind"]
                    || old["fields"]["id"] != new["fields"]["id"]
                    || old["sharedPrimaryKey"] != new["sharedPrimaryKey"],
                "rowPolicyChanged":old["rowRead"] != new["rowRead"],
                "fieldPolicyChanged":old["fieldRead"] != new["fieldRead"],
                "exposureChanged":exposure_changed,
            }),
        );
    }
    Value::Object(details)
}

// Compare normalized generated descriptors, not source-order or implementation
// names. Values (including ranges and policy expressions) are deliberately omitted.
fn descriptor_change_details(before: &Value, after: &Value, sections: &[&str]) -> Value {
    let mut details = serde_json::Map::new();
    for (name, old) in before.as_object().into_iter().flatten() {
        let Some(new) = after.get(name) else { continue };
        if old == new {
            continue;
        }
        let mut members = serde_json::Map::new();
        for section in sections {
            if old[*section] != new[*section] {
                members.insert((*section).to_owned(), named_changes(&old[*section], &new[*section]));
            }
        }
        details.insert(name.clone(), json!({"sections":named_changes(old, new),"members":members}));
    }
    Value::Object(details)
}

// List changes to an exposed name set without treating a reorder as a removal.
// These are offline declaration observations, not compatibility judgments.
// Compose descriptors have a second resource level. Report nested field and
// source names without returning type definitions or values.
fn compose_change_details(before: &Value, after: &Value) -> Value {
    let mut details = descriptor_change_details(before, after, &["creates"]);
    for (resource, detail) in details.as_object_mut().into_iter().flatten() {
        detail["createDetails"] = descriptor_change_details(&before[resource]["creates"], &after[resource]["creates"], &["fields", "sources"]);
    }
    details
}

fn surface_name_changes(before: &Value, after: &Value) -> Value {
    let names = |value: &Value| {
        Value::Object(
            value
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|item| {
                    let name = item.as_str().or_else(|| item["name"].as_str())?;
                    Some((name.to_owned(), if item.is_object() { item.clone() } else { Value::Null }))
                })
                .collect(),
        )
    };
    named_changes(&names(before), &names(after))
}

fn public_surface_changes(before: &Value, after: &Value) -> Value {
    let mut changes = serde_json::Map::new();
    for section in ["apply", "create", "compose", "aggregate", "extensions"] {
        changes.insert(section.to_owned(), surface_name_changes(&before[section], &after[section]));
    }
    if before["upsert"].is_array() || after["upsert"].is_array() {
        changes.insert("upsert".to_owned(), surface_name_changes(&before["upsert"], &after["upsert"]));
    }
    for section in [
        "read",
        "readDescriptors",
        "applyInputDescriptors",
        "createContractDescriptors",
        "composeContractDescriptors",
        "aggregateContractDescriptors",
        "extensionDescriptors",
        "writeExtensionDescriptors",
        "operations",
    ] {
        changes.insert(section.to_owned(), named_changes(&before[section], &after[section]));
    }
    Value::Object(changes)
}

fn definition_diff(before: &Value, after: &Value, wire: Wire) -> Value {
    let before_catalog = definition_catalog(before, wire);
    let after_catalog = definition_catalog(after, wire);
    let before_digest = &before_catalog["executionDigest"];
    let after_digest = &after_catalog["executionDigest"];
    let before_fingerprint = &before_catalog["contractFingerprint"];
    let after_fingerprint = &after_catalog["contractFingerprint"];
    let before_read_only = &before_catalog["readOnlyContractFingerprint"];
    let after_read_only = &after_catalog["readOnlyContractFingerprint"];
    json!({
        "ok":true,"reportVersion":"aip-definition-diff/1","idWire":wire.id_wire().label(),
        "executionChanged":before_digest != after_digest,
        "contractChanged":before_fingerprint != after_fingerprint,
        "before":{"executionDigest":before_digest,"contractFingerprint":before_fingerprint,"readOnlyContractFingerprint":before_read_only},
        "after":{"executionDigest":after_digest,"contractFingerprint":after_fingerprint,"readOnlyContractFingerprint":after_read_only},
        "readOnlyContractChanged":before_read_only != after_read_only,
        "impact":if before_digest == after_digest && before_fingerprint == after_fingerprint && before_read_only == after_read_only { "identical-definition" } else { "requires-review" },
        "resources":named_changes(&before["resources"], &after["resources"]),
        "resourceDetails":resource_change_details(&before["resources"], &after["resources"]),
        "operations":named_changes(&before["operations"], &after["operations"]),
        "publicSurface":public_surface_changes(&before_catalog, &after_catalog),
        "operationContractDetails":descriptor_change_details(&before_catalog["operations"], &after_catalog["operations"], &["input", "output"]),
        "readContractDetails":descriptor_change_details(&before_catalog["readDescriptors"], &after_catalog["readDescriptors"], &["fields", "traverse", "traverseMany"]),
        "readExposureDetails":descriptor_change_details(&before_catalog["read"], &after_catalog["read"], &[]),
        "applyInputDetails":descriptor_change_details(&before_catalog["applyInputDescriptors"], &after_catalog["applyInputDescriptors"], &["patch", "expect", "input"]),
        "createContractDetails":descriptor_change_details(&before_catalog["createContractDescriptors"], &after_catalog["createContractDescriptors"], &["fields"]),
        "composeContractDetails":compose_change_details(&before_catalog["composeContractDescriptors"], &after_catalog["composeContractDescriptors"]),
        "aggregateContractDetails":descriptor_change_details(&before_catalog["aggregateContractDescriptors"], &after_catalog["aggregateContractDescriptors"], &["output"]),
        "extensionContractDetails":descriptor_change_details(&before_catalog["extensionDescriptors"], &after_catalog["extensionDescriptors"], &["input", "output"]),
        "writeExtensionContractDetails":descriptor_change_details(&before_catalog["writeExtensionDescriptors"], &after_catalog["writeExtensionDescriptors"], &["input", "output"]),
        "otherSections":named_changes_except(before, after, &["resources", "operations"]),
        "compatibilityAssessed":false,"migrationAssessed":false,
        "deploymentChecked":false
    })
}

// The planner validates the request before diagnostics run. Collect positive
// root predicate leaves only; NOT and sameChild need different index analysis.
fn positive_index_filters(request: &Value) -> Vec<&Value> {
    let mut pending = Vec::new();
    if let Some(tree) = request.get("filterTree") {
        pending.push(tree);
    } else if let Some(filters) = request["filter"].as_array() {
        pending.extend(filters.iter().rev());
    }
    let mut leaves = Vec::new();
    while let Some(node) = pending.pop() {
        if node.get("not").is_some() || node.get("sameChild").is_some() {
            continue;
        }
        if let Some(children) = node.get("and").or_else(|| node.get("or")).and_then(Value::as_array) {
            pending.extend(children.iter().rev());
        } else {
            leaves.push(node);
        }
    }
    leaves
}

// Definition-only evidence, not catalog inspection or a database execution plan.
fn read_index_diagnostics(facts: &Value, request: &Value) -> Value {
    let mut candidates = Vec::new();
    if let Some(resource) = request["read"].as_str() {
        let rf = &facts["resources"][resource];
        if request.get("report").is_none() && request.get("window").is_none() {
            let eligible_type = |field: &str| {
                if field.contains('.')
                    || field == "id"
                    || rf["exposeRead"]["select"][field] != "field"
                    || rf["fields"][field].get("encrypted").is_some()
                    || !rf["fieldRead"][field].is_null()
                {
                    return None;
                }
                let ty = rf["fields"][field]["ty"].as_str()?.trim_end_matches('?');
                if matches!(ty, "Text" | "Email" | "Url" | "Int" | "Bool" | "Date" | "Time")
                    || spike_v2_read::scalar::decimal_type(ty).is_some()
                    || ty.starts_with("Enum<")
                {
                    Some(ty)
                } else {
                    None
                }
            };
            let mut suggest = |field: &str, kind: &str, reason: &str| {
                // A unique btree prefix does not cover a full-text GIN expression.
                let declared_prefix = rf["unique"].as_array().into_iter().flatten().any(|cols| cols.get(0).and_then(Value::as_str) == Some(field));
                if (kind != "btree" || !declared_prefix)
                    && !candidates.iter().any(|candidate: &Value| candidate["field"] == field && candidate["kind"] == kind)
                {
                    candidates.push(json!({"resource":resource,"field":field,"kind":kind,"reason":reason,"requiresMeasurement":true}));
                }
            };
            for filter in positive_index_filters(request) {
                let Some(field) = filter["field"].as_str() else { continue };
                let Some(op) = filter["op"].as_str() else { continue };
                let Some(ty) = eligible_type(field) else { continue };
                if matches!(op, "eq" | "in" | "isNull" | "gte" | "lte" | "gt" | "lt") {
                    suggest(field, "btree", "root scalar predicate");
                } else if op == "fullText" && ty == "Text" && request.get("filterTree").is_none() {
                    suggest(field, "gin", "root full-text expression (pg_catalog.simple)");
                }
            }
            for sort in request["sort"].as_array().into_iter().flatten() {
                let Some(field) = sort["field"].as_str() else { continue };
                if eligible_type(field).is_some() {
                    suggest(field, "btree", "root scalar sort");
                }
            }
        }
    }
    json!({"source":"definition-only","catalogChecked":false,"measured":false,"candidates":candidates})
}

fn explain_read(facts: &Value, request: &Value, wire: Wire, actor: Option<i64>, now: &str, sql: bool) -> Result<Value, Value> {
    let (now, _) = spike_v2_read::scalar::parse(facts, "Time", &json!(now)).map_err(|_| error("WIRE.BAD_VALUE", "--now must be an RFC3339 Time"))?;
    let caller = spike_v2_read::plan::Caller { actor_id: actor, now };
    let plan = spike_v2_read::plan::plan_read_with_wire(facts, request, &caller, wire.id_wire())
        .map_err(|reject| error(reject.code, "Read planning rejected the request"))?;
    let mut report = json!({
        "ok":true,"reportVersion":"aip-read-plan/1","dialect":"postgres",
        "idWire":wire.id_wire().label(),"executed":false,"authorizationChecked":false,
        "costEstimate":plan.cost,"deadlineMs":plan.deadline_ms,"dependencies":plan.deps,
        "contractFingerprint":spike_v5_sdk::contract_fingerprint_with_all_extensions(facts, wire.id_wire()),
        "executionDigest":spike_v1_fixture::digest(facts),
        "deploymentChecked":false,"adapterChecked":false,"costMeasured":false,
        "runtimePreparationChecked":false,
        "parameterCount":plan.params.len(),"outputType":plan.output_type,"nullIsDenied":plan.null_is_denied,
        "indexDiagnostics":read_index_diagnostics(facts, request),
    });
    if sql {
        report["sql"] = json!(plan.sql);
    }
    Ok(report)
}

fn explain_write(facts: &Value, request: &Value, wire: Wire) -> Result<Value, Value> {
    let summary = spike_v6_transport::public_write_preflight(facts, request, wire.id_wire())
        .map_err(|reject| error(reject.code, "SQL write structural preflight rejected the request"))?;
    Ok(json!({
        "ok":true,"reportVersion":"aip-write-plan/1","scope":"local-definition","dialect":"postgres",
        "idWire":wire.id_wire().label(),
        "contractFingerprint":spike_v5_sdk::contract_fingerprint_with_all_extensions(facts, wire.id_wire()),
        "executionDigest":spike_v1_fixture::digest(facts),
        "structuralPreflightPassed":true,"plan":summary,
        "executed":false,"authorizationChecked":false,"deploymentChecked":false,"adapterChecked":false,
        "runtimePreparationChecked":false,"requestEnvelopeChecked":false,"idempotencyKeyChecked":false,
        "rowStateChecked":false,"constraintsChecked":false,"costMeasured":false
    }))
}

// Author request files can contain private values. Never print a parser's raw
// error text, which may include an unexpected field or value.
fn read_author_request(path: &Path) -> Result<Value, Value> {
    let source = read_bounded(path, spike_v6_transport::MAX_BODY, "REQUEST_IO")?;
    parse_author_request(&source)
}

fn read_author_input(path: Option<&Path>, from_stdin: bool) -> Result<Option<Value>, Value> {
    match (path, from_stdin) {
        (Some(path), false) => read_author_request(path).map(Some),
        (None, true) => {
            let source = read_bounded_utf8(std::io::stdin().lock(), spike_v6_transport::MAX_BODY, "REQUEST_IO", "표준 입력")?;
            parse_author_request(&source).map(Some)
        }
        (None, false) => Ok(None),
        (Some(_), true) => Err(error("BAD_REQUEST", "Choose either a JSON file or explicit stdin input")),
    }
}

fn parse_author_request(source: &str) -> Result<Value, Value> {
    serde_json::from_str(source).map_err(|e| {
        // Class and coordinates are sufficient to locate malformed JSON.
        // Never format the parser's message: it can contain caller data.
        let reason = match e.classify() {
            serde_json::error::Category::Io => "IO",
            serde_json::error::Category::Syntax => "SYNTAX",
            serde_json::error::Category::Data => "DATA",
            serde_json::error::Category::Eof => "EOF",
        };
        error_with_reason("BAD_REQUEST", reason, &format!("Request JSON is invalid (line {}, column {})", e.line(), e.column()))
    })
}

fn explain_operation(facts: &Value, name: &str, wire: Wire, input: Option<&Value>) -> Result<Value, Value> {
    let descriptors = spike_v5_sdk::operation_descriptors(facts);
    let descriptor = descriptors.get(name).ok_or_else(|| error("WIRE.NOT_EXPOSED", "Operation is not declared in this definition"))?;
    let durable = descriptor["lifetime"] == "durable";
    if let Some(input) = input {
        let validated = match descriptor["lifetime"].as_str() {
            Some("durable") => spike_v4_worker::validate_job(facts, name, input, wire.id_wire()),
            Some("stream") => spike_v4_worker::validate_stream(facts, name, input, wire.id_wire()),
            _ => spike_v4_worker::validate_operation(facts, name, input, wire.id_wire()),
        };
        validated.map_err(|reject| error(reject.code, "Operation input validation rejected the record"))?;
    }
    Ok(json!({
        "ok":true,"reportVersion":"aip-operation-plan/1","scope":"local-definition",
        "name":name,"idWire":wire.id_wire().label(),
        "contractFingerprint":spike_v5_sdk::contract_fingerprint_with_all_extensions(facts, wire.id_wire()),
        "executionDigest":spike_v1_fixture::digest(facts),
        "contract":descriptor,
        "executed":false,"authorizationChecked":false,"deploymentChecked":false,
        "inputValidated":input.is_some(),"costMeasured":false,
        "outputValidated":false,"workerChecked":false,"requestEnvelopeChecked":false,
        "availabilityScope":"declared-only","adapterChecked":false,"dependenciesChecked":false,
        "idempotencyKeyRequired":durable
    }))
}

fn explain_extension(facts: &Value, name: &str, wire: Wire, input: Option<&Value>) -> Result<Value, Value> {
    let read = spike_v5_sdk::extension_descriptors(facts);
    let write = spike_v5_sdk::write_extension_descriptors(facts);
    // Membership in the generated public contract is required even without input.
    // The worker validators alone also serve trusted internal invocation paths.
    let (kind, descriptor) = if let Some(descriptor) = read.get(name) {
        ("read", descriptor)
    } else if let Some(descriptor) = write.get(name) {
        ("write", descriptor)
    } else {
        return Err(error("WIRE.NOT_EXPOSED", "Extension is not declared in the public contract"));
    };
    let (resource, extension) = name.split_once('.').ok_or_else(|| error("WIRE.NOT_EXPOSED", "Extension is not declared in the public contract"))?;
    let declaration = &facts["resources"][resource]["extensions"][extension];
    if let Some(input) = input {
        let validated = if kind == "write" {
            spike_v4_worker::write::validate_write(facts, name, input, wire.id_wire()).map(|_| ())
        } else {
            spike_v4_worker::validate_read(facts, name, input, wire.id_wire())
        };
        validated.map_err(|reject| error(reject.code, "Extension input validation rejected the record"))?;
    }
    let mut result = json!({
        "ok":true,"reportVersion":"aip-extension-plan/1","scope":"local-definition",
        "name":name,"kind":kind,"idWire":wire.id_wire().label(),
        "contractFingerprint":spike_v5_sdk::contract_fingerprint_with_all_extensions(facts, wire.id_wire()),
        "executionDigest":spike_v1_fixture::digest(facts),
        "contract":descriptor,"effect":declaration["effect"],
        "deadlineMs":declaration["deadlineMs"].as_u64().unwrap_or(1000),
        "inputValidated":input.is_some(),"idempotencyKeyRequired":kind == "write",
        "executed":false,"authorizationChecked":false,"deploymentChecked":false,"adapterChecked":false,
        "workerChecked":false,"outputValidated":false,"requestEnvelopeChecked":false,"idempotencyKeyChecked":false,
        "dependenciesChecked":false,"costMeasured":false,"availabilityScope":"declared-only"
    });
    if kind == "write" {
        let serializable = spike_v4_worker::write::write_needs_serializable(facts, name);
        result["postgresIsolation"] = json!(if serializable { "serializable" } else { "read committed" });
    }
    Ok(result)
}

pub async fn run(command: Command) -> Result<Value, Value> {
    // SEC-10: named secrets come from the provider when `service.json` maps them; nothing below reads a mapped name elsewhere.
    secrets::prepare(&command).await?;
    // The dispatcher's state is large; keep it off the caller's stack (a debug-build test thread has 2 MiB).
    Box::pin(run_command(command)).await
}

async fn run_command(command: Command) -> Result<Value, Value> {
    // `/capabilities` reports the protocol this engine speaks, so a caller can warn when its SDK speaks another major.
    spike_v6_transport::set_protocol_version(aip_protocol::PROTOCOL_VERSION);
    match command {
        Command::IdpReadiness { issuer, discovery_url, expected_issuer } => {
            let (issuer, endpoint) = match (issuer, discovery_url, expected_issuer) {
                (Some(issuer), None, None) => (issuer, None),
                (None, Some(endpoint), Some(issuer)) => (issuer, Some(endpoint)),
                _ => {
                    return Err(
                        json!({"ok":false,"code":"OIDC_READINESS_INPUT","stage":"input","message":"--issuer 또는 --discovery-url와 --expected-issuer가 필요함"}),
                    );
                }
            };
            let result = aip_auth::oidc_readiness(&issuer, endpoint.as_deref())
                .await
                .map_err(|failure| json!({"ok":false,"code":"OIDC_READINESS_FAILED","stage":failure.stage,"message":"OIDC readiness 확인 실패"}))?;
            Ok(
                json!({"ok":true,"stages":{"discovery":"passed","issuer":"matched","jwks":"valid","tls":"verified"},"metadata":{"keyCount":result.key_count,"algorithms":result.algorithms}}),
            )
        }
        Command::Check { file, dev_checks, for_postgres_init } => {
            let checked = load(&file, dev_checks)?;
            if for_postgres_init {
                aip_migrate::creation("aip_check", &checked.output.execution)?;
            }
            let worker_extensions = worker_extensions(&checked.output.execution);
            Ok(check_report(&checked, worker_extensions))
        }
        Command::Preflight { file, config, adapter, live } => preflight::run(preflight::Request { file, config, adapter, live }).await,
        Command::Catalog { file, wire, public, canonical, aggregate_requests, write_requests, compose_requests } => {
            let facts = load(&file, false)?.output.execution;
            if public {
                return Ok(public_catalog(&facts, wire));
            }
            if canonical {
                return Ok(canonical_catalog(&facts, wire));
            }
            if aggregate_requests {
                return Ok(aggregate_request_catalog(&facts, wire));
            }
            if write_requests {
                return ordinary_write_request_catalog(&facts, wire);
            }
            if compose_requests {
                return compose_request_catalog(&facts, wire);
            }
            Ok(definition_catalog(&facts, wire))
        }
        Command::RestOpenapi { file, config } => rest_openapi::generate(&file, &config),
        Command::ConfigDiff { before, after } => effective_config::diff(&before, &after),
        Command::CompatPlan { old, new, wire, scope, allow_read, allow_resource_read, allow_write, allow_write_extension, allow_job, out } => {
            compat_plan(CompatRequest {
                old: &old,
                new: &new,
                wire,
                scope: &scope,
                allow_read: &allow_read,
                allow_resource_read: &allow_resource_read,
                allow_write: &allow_write,
                allow_write_extension: &allow_write_extension,
                allow_job: &allow_job,
                out: out.as_deref(),
            })
        }
        Command::CompatInspect { old, new, wire, scope } => compat_inspect::run(&old, &new, wire, &scope),
        Command::CompatClientSelection { manifest, local, server_definition, peer_fingerprint, server_facts_digest, wire, scope } => {
            let scope = spike_v5_sdk::compatibility::Scope::parse(&scope)
                .ok_or_else(|| error("COMPAT_SELECTION", "scope must be apply, extensions or all-extensions"))?;
            let manifest = read_bounded(&manifest, 2 * 1024 * 1024, "COMPAT_SELECTION")?;
            let local = load(&local, false).map_err(|_| error("COMPAT_SELECTION", "Local definition validation failed"))?.output.execution;
            let server =
                load(&server_definition, false).map_err(|_| error("COMPAT_SELECTION", "Server definition validation failed"))?.output.execution;
            spike_v5_sdk::compatibility_manifest::client_selection(
                &manifest,
                &local,
                &server,
                wire.id_wire(),
                scope,
                &peer_fingerprint,
                &server_facts_digest,
            )
            .map_err(|reason| error("COMPAT_SELECTION", &format!("Declared manifest selection rejected: {reason:?}")))
        }
        Command::Diff { file, against, wire, canonical } => {
            let before = load(&against, false)?.output.execution;
            let after = load(&file, false)?.output.execution;
            let mut report = definition_diff(&before, &after, wire);
            if canonical {
                report["canonicalContract"] = canonical_diff(&before, &after, wire);
            }
            Ok(report)
        }
        Command::ExplainRead { file, request, request_stdin, wire, actor, now, sql } => {
            let facts = load(&file, false)?.output.execution;
            let request =
                read_author_input(request.as_deref(), request_stdin)?.ok_or_else(|| error("BAD_REQUEST", "Read request input is required"))?;
            explain_read(&facts, &request, wire, actor, &now, sql)
        }
        Command::ExplainWrite { file, request, request_stdin, wire } => {
            let facts = load(&file, false)?.output.execution;
            let request =
                read_author_input(request.as_deref(), request_stdin)?.ok_or_else(|| error("BAD_REQUEST", "Write request input is required"))?;
            explain_write(&facts, &request, wire)
        }
        Command::ExplainOperation { file, name, input, input_stdin, wire } => {
            let facts = load(&file, false)?.output.execution;
            let record = read_author_input(input.as_deref(), input_stdin)?;
            explain_operation(&facts, &name, wire, record.as_ref())
        }
        Command::ExplainExtension { file, name, input, input_stdin, wire } => {
            let facts = load(&file, false)?.output.execution;
            let record = read_author_input(input.as_deref(), input_stdin)?;
            explain_extension(&facts, &name, wire, record.as_ref())
        }
        Command::WorkerAuthor { file, member, wire, lang, out } => worker_author_output::run(&file, &member, &out, wire, lang),
        Command::Gen {
            file,
            wire,
            out,
            sdk_import,
            lang,
            read_only,
            aggregate_requests,
            write_requests,
            window_requests,
            compose_requests,
            rule_refusals,
            binding_import,
        } => {
            let facts = load(&file, false)?.output.execution;
            if sdk_import.trim().is_empty() {
                return Err(error("BAD_SDK_IMPORT", "SDK import 경로가 필요함"));
            }
            if aggregate_requests {
                use spike_v5_sdk::aggregate_sidecar::{Language, VERSION, generate};
                let language = match lang {
                    BindingLanguage::Ts => Language::Ts,
                    BindingLanguage::Python => Language::Python,
                };
                let module = binding_import.as_deref().ok_or_else(|| error("BAD_SDK_IMPORT", "aggregate sidecar binding import is required"))?;
                let content = generate(&facts, wire.id_wire(), module, language)
                    .map_err(|reason| error(if reason == "BAD_AGGREGATE_BINDING_IMPORT" { "BAD_SDK_IMPORT" } else { "BINDING_SCOPE" }, reason))?;
                author_output::ensure_sidecar_output(&out, module, lang)?;
                write_binding(&file, &out, &content)?;
                return Ok(
                    json!({"ok":true,"fingerprint":spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, wire.id_wire()),"idWire":wire.id_wire().label(),"aggregateSidecarVersion":VERSION,"scope":"local-definition"}),
                );
            }
            if write_requests {
                use spike_v5_sdk::aggregate_sidecar::Language;
                use spike_v5_sdk::write_sidecar::{VERSION, generate};
                let language = match lang {
                    BindingLanguage::Ts => Language::Ts,
                    BindingLanguage::Python => Language::Python,
                };
                let module = binding_import.as_deref().ok_or_else(|| error("BAD_SDK_IMPORT", "write sidecar binding import is required"))?;
                let content = generate(&facts, wire.id_wire(), module, &sdk_import, language)
                    .map_err(|reason| error(if reason == "BAD_WRITE_BINDING_IMPORT" { "BAD_SDK_IMPORT" } else { "BINDING_SCOPE" }, reason))?;
                author_output::ensure_sidecar_output(&out, module, lang)?;
                write_binding(&file, &out, &content)?;
                return Ok(
                    json!({"ok":true,"fingerprint":spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, wire.id_wire()),"idWire":wire.id_wire().label(),"writeSidecarVersion":VERSION,"scope":"local-definition"}),
                );
            }
            if window_requests {
                use spike_v5_sdk::window_sidecar::{VERSION, generate};
                if !matches!(lang, BindingLanguage::Python) {
                    return Err(error("BINDING_SCOPE", "window request sidecar supports Python; TypeScript already declares typed window requests"));
                }
                let module = binding_import.as_deref().ok_or_else(|| error("BAD_SDK_IMPORT", "window sidecar binding import is required"))?;
                let content = generate(&facts, wire.id_wire(), module)
                    .map_err(|reason| error(if reason == "BAD_WINDOW_BINDING_IMPORT" { "BAD_SDK_IMPORT" } else { "BINDING_SCOPE" }, reason))?;
                author_output::ensure_sidecar_output(&out, module, lang)?;
                write_binding(&file, &out, &content)?;
                return Ok(
                    json!({"ok":true,"fingerprint":spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, wire.id_wire()),"idWire":wire.id_wire().label(),"windowSidecarVersion":VERSION,"scope":"local-definition"}),
                );
            }
            if rule_refusals {
                use spike_v5_sdk::aggregate_sidecar::Language;
                use spike_v5_sdk::refusal_sidecar::{VERSION, generate};
                let language = match lang {
                    BindingLanguage::Ts => Language::Ts,
                    BindingLanguage::Python => Language::Python,
                };
                let module = binding_import.as_deref().ok_or_else(|| error("BAD_SDK_IMPORT", "rule-refusal sidecar binding import is required"))?;
                let content = generate(&facts, wire.id_wire(), module, &sdk_import, language)
                    .map_err(|reason| error(if reason == "BAD_REFUSAL_BINDING_IMPORT" { "BAD_SDK_IMPORT" } else { "BINDING_SCOPE" }, reason))?;
                author_output::ensure_sidecar_output(&out, module, lang)?;
                write_binding(&file, &out, &content)?;
                return Ok(
                    json!({"ok":true,"fingerprint":spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, wire.id_wire()),"idWire":wire.id_wire().label(),"ruleRefusalSidecarVersion":VERSION,"ruleContractDigest":spike_v5_sdk::refusal_sidecar::digest(&facts),"scope":"local-definition"}),
                );
            }
            if compose_requests {
                use spike_v5_sdk::aggregate_sidecar::Language;
                use spike_v5_sdk::compose_sidecar::{VERSION, generate};
                let language = match lang {
                    BindingLanguage::Ts => Language::Ts,
                    BindingLanguage::Python => Language::Python,
                };
                let module = binding_import.as_deref().ok_or_else(|| error("BAD_SDK_IMPORT", "compose sidecar binding import is required"))?;
                let content = generate(&facts, wire.id_wire(), module, &sdk_import, language)
                    .map_err(|reason| error(if reason == "BAD_COMPOSE_BINDING_IMPORT" { "BAD_SDK_IMPORT" } else { "BINDING_SCOPE" }, reason))?;
                author_output::ensure_sidecar_output(&out, module, lang)?;
                write_binding(&file, &out, &content)?;
                return Ok(
                    json!({"ok":true,"fingerprint":spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, wire.id_wire()),"idWire":wire.id_wire().label(),"composeSidecarVersion":VERSION,"scope":"local-definition"}),
                );
            }
            let (content, fingerprint) = generate_binding(&facts, &sdk_import, wire, lang, read_only)?;
            write_binding(&file, &out, &content)?;
            Ok(json!({"ok":true,"fingerprint":fingerprint,"idWire":wire.id_wire().label()}))
        }
        Command::Introspect { config, source_schema, out, mapping_out } => {
            let c = configuration_for_introspection(&config)?;
            let definition_path = new_output_path(&out)?;
            let mapping_path = new_output_path(&mapping_out)?;
            if definition_path == mapping_path {
                return Err(error("OUTPUT_EXISTS", "introspect 출력 파일은 서로 다른 새 경로여야 함"));
            }
            let url = database_url(&c)?;
            let discovered = aip_migrate::external::introspect_with_ca(&url, &source_schema, c.database_ca_file.as_deref()).await?;
            let mapping = serde_json::to_string_pretty(&discovered["mapping"]).map_err(|_| error("OUTPUT_IO", "mapping 직렬화 실패"))?;
            let definition = discovered["definition"].as_str().ok_or_else(|| error("OUTPUT_IO", "introspect 정의 결과 누락"))?;
            publish_binding(&config, &mapping_path, &mapping, true)?;
            if let Err(mut failure) = publish_binding(&config, &definition_path, definition, true) {
                // Two separate directory entries are not a single atomic
                // transaction. Never remove a potentially replaced file.
                failure["reason"] = json!("MAPPING_ALREADY_PUBLISHED");
                return Err(failure);
            }
            Ok(
                json!({"ok":true,"structureDigest":discovered["structureDigest"],"definition":out,"mapping":mapping_out,"authorization":"deny-all; review before exposing read/write"}),
            )
        }
        #[cfg(feature = "mysql")]
        Command::AdoptExternal { file, config, apply } if mysql_selected(&config)? => mysql_service::adopt_external(&file, &config, apply).await,
        Command::AdoptExternal { file, config, apply } => {
            let c = configuration(&config)?;
            let facts = load(&file, false)?.output.execution;
            let mapping = adapter::required_mapping(&c)?;
            match apply {
                Some(hash) => {
                    aip_migrate::external::adopt_external(&migrate_database_url(&c)?, &c.schema, &facts, &mapping, c.wire.deployment_label(), &hash)
                        .await
                }
                None => {
                    aip_migrate::external::plan_external(&migrate_database_url(&c)?, &c.schema, &facts, &mapping, c.wire.deployment_label()).await
                }
            }
        }
        Command::Init { file, config } => {
            let c = configuration(&config)?;
            reject_external_ddl(&c)?;
            let facts = load(&file, false)?.output.execution;
            let provider = allow_encrypted_migration(&c, &facts)?;
            let report = aip_migrate::init_with_wire(&migrate_database_url(&c)?, &c.schema, &facts, c.wire.deployment_label()).await?;
            if let Some(provider) = &provider {
                provision_encryption(&c, &facts, provider).await?;
            }
            Ok(report)
        }
        Command::Migrate { file, config, migration, apply } => {
            let c = configuration(&config)?;
            reject_external_ddl(&c)?;
            let facts = load(&file, false)?.output.execution;
            let migration = migration
                .map(|p| {
                    read_bounded(&p, SOURCE_BYTES, "MIGRATION_IO")
                        .and_then(|text| serde_json::from_str(&text).map_err(|e| json_error("BAD_MIGRATION", "이행 선언 JSON 형식 오류", &e)))
                })
                .transpose()?;
            let provider = allow_encrypted_migration(&c, &facts)?;
            match apply {
                Some(hash) => {
                    let report = aip_migrate::apply(&migrate_database_url(&c)?, &c.schema, &facts, &migration, &hash).await?;
                    if let Some(provider) = &provider {
                        provision_encryption(&c, &facts, provider).await?;
                    }
                    Ok(report)
                }
                None => aip_migrate::plan(&migrate_database_url(&c)?, &c.schema, &facts, &migration).await,
            }
        }
        Command::BackfillPlan { file, config, request } => {
            let c = configuration(&config)?;
            reject_external_ddl(&c)?;
            let facts = load(&file, false)?.output.execution;
            aip_migrate::backfill_chunks::plan(&migrate_database_url(&c)?, &c.schema, &facts, &request.into()).await
        }
        Command::BackfillStart { file, config, request, apply } => {
            let c = configuration(&config)?;
            reject_external_ddl(&c)?;
            let facts = load(&file, false)?.output.execution;
            aip_migrate::backfill_chunks::start(&migrate_database_url(&c)?, &c.schema, &facts, &request.into(), &apply).await
        }
        Command::BackfillStep { file, config, apply, step_key, max_rows } => {
            let c = configuration(&config)?;
            reject_external_ddl(&c)?;
            let facts = load(&file, false)?.output.execution;
            aip_migrate::backfill_chunks::step(&migrate_database_url(&c)?, &c.schema, &facts, &apply, &step_key, max_rows).await
        }
        Command::BackfillStatus { file, config, apply, step_key } => {
            let c = configuration(&config)?;
            reject_external_ddl(&c)?;
            let facts = load(&file, false)?.output.execution;
            aip_migrate::backfill_chunks::status(&migrate_database_url(&c)?, &c.schema, &facts, &apply, step_key.as_deref()).await
        }
        Command::Adopt { file, config, apply } => {
            let c = configuration(&config)?;
            reject_external_ddl(&c)?;
            let facts = load(&file, false)?.output.execution;
            match apply {
                Some(hash) => {
                    aip_migrate::adopt::apply_with_wire(&migrate_database_url(&c)?, &c.schema, &facts, &hash, c.wire.deployment_label()).await
                }
                None => aip_migrate::adopt::plan_with_wire(&migrate_database_url(&c)?, &c.schema, &facts, c.wire.deployment_label()).await,
            }
        }
        Command::Provision { config } => provision(configuration(&config)?).await,
        Command::Rekey { config, options } => rekey_cli(configuration(&config)?, options).await,
        #[cfg(feature = "mysql")]
        Command::Serve { file, config } if mysql_selected(&config)? => mysql_service::serve(&file, configuration_for_runtime(&config)?).await,
        Command::Serve { file, config } => serve(&file, configuration(&config)?).await,
        #[cfg(feature = "mysql")]
        Command::Principal { config, command } if mysql_selected(&config)? => {
            mysql_service::principal(configuration_for_runtime(&config)?, command).await
        }
        Command::Principal { config, command } => principal(configuration(&config)?, command).await,
        Command::Accounts { config, command } => accounts_cli::run_accounts(configuration(&config)?, command).await,
        Command::ApiKey { config, command } => accounts_cli::run_api_key(configuration(&config)?, command).await,
        #[cfg(feature = "mysql")]
        Command::Jobs { config, command } if mysql_selected(&config)? => mysql_effects::jobs(configuration_for_runtime(&config)?, command).await,
        Command::Jobs { config, command: Jobs::Effects { command } } => job_effects(configuration(&config)?, command).await,
        Command::Jobs { config, command: Jobs::Compensation { command } } => compensation_cli::run(configuration(&config)?, command).await,
        Command::Jobs { config, command: Jobs::Outbox { stalled_after_seconds } } => {
            outbox_status::run(configuration(&config)?, stalled_after_seconds).await
        }
        Command::Jobs { config, command } => jobs(configuration(&config)?, command).await,
        Command::Audit { config, command } => audit(configuration(&config)?, command).await,
        Command::Delegation { config, command } => delegation::run(configuration(&config)?, command).await,
        #[cfg(feature = "mysql")]
        Command::Oauth { config, command } if mysql_selected(&config)? => oauth_cli::run_mysql(configuration_for_runtime(&config)?, command).await,
        Command::Oauth { config, command } => oauth_cli::run(configuration(&config)?, command).await,
        Command::Objects { config, command } => objects_cli::run(configuration(&config)?, command).await,
        Command::Privacy { config, command } => privacy_cli::run(configuration(&config)?, command).await,
        #[cfg(feature = "mysql")]
        Command::Rollout { config, command } if mysql_selected(&config)? => mysql_rollout::run(configuration_for_runtime(&config)?, command).await,
        Command::Rollout { config, command } => rollout_cli::run(configuration(&config)?, command).await,
        #[cfg(feature = "mysql")]
        Command::Tenancy { config, command } if mysql_selected(&config)? => mysql_tenancy::run(configuration_for_runtime(&config)?, command).await,
        Command::Tenancy { config, command } => tenancy_cli::run(configuration(&config)?, command).await,
        Command::Secrets { config, command: SecretsCommand::Check } => secrets::report(&configuration(&config)?),
    }
}

/// Whether this configuration selects the MySQL adapter. The check runs on the runtime-capable gate so that a MySQL
/// configuration is recognized (and a MariaDB one refused with its own diagnostic) before the standard gate would reject it.
#[cfg(feature = "mysql")]
fn mysql_selected(path: &Path) -> Result<bool, Value> {
    let config = configuration_for_runtime(path)?;
    mysql_service::selected(&config)
}

/// Installs the infrastructure objects under the migration role. Idempotent; run it again after enabling rate limiting,
/// outbox handlers or RAG.
async fn provision(config: Config) -> Result<Value, Value> {
    let db_url = migrate_database_url(&config)?;
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        spike_v6_transport::server::provision_infrastructure_with(&db_url, &config.schema, config.file_scan.is_some())
            .await
            .map_err(|_| error("PROVISION_FAILED", "인프라 테이블 생성 실패(migration 역할의 CREATE 권한과 DB 연결을 확인)"))?;
        if config.accounts.is_some() {
            let infra = aip_execution::infrastructure_schema(&config.schema).map_err(|_| error("PROVISION_FAILED", "schema 이름 오류"))?;
            let db = spike_v2_read::connect_owned_with_url(&db_url).await.map_err(|_| error("PROVISION_FAILED", "DB 연결 실패"))?;
            db.batch_execute(&aip_migrate::pg_auth::ddl(&infra))
                .await
                .map_err(|_| error("PROVISION_FAILED", "계정 테이블 생성 실패(migration 역할의 CREATE 권한을 확인)"))?;
        }
        let rag = config.rag.is_some();
        if let Some(rag_config) = &config.rag {
            rag::provision(rag_config, &db_url, &config.schema, config.db_pool.build()?)
                .await
                .map_err(|_| error("PROVISION_FAILED", "RAG 테이블 생성 실패(migration 역할의 CREATE 권한과 pgvector 사용 여부를 확인)"))?;
        }
        Ok(json!({"ok":true,"schema":config.schema,"infrastructureSchema":aip_execution::infrastructure_schema(&config.schema).map_err(|_| error("PROVISION_FAILED", "schema 이름 오류"))?,"rag":rag}))
    })
    .await
    .map_err(|_| error("PROVISION_FAILED", "인프라 생성이 기한 안에 끝나지 않음"))?
}

async fn rekey_cli(config: Config, options_path: PathBuf) -> Result<Value, Value> {
    let kek_config = config
        .encryption
        .as_ref()
        .ok_or_else(|| error("ENCRYPTION_CONFIG_REQUIRED", "rekey를 실행하려면 service.json에 encryption 설정이 필요함"))?;
    kek_config.validate().map_err(|e| error("INVALID_ENCRYPTION_CONFIG", &e.to_string()))?;

    let options_data = read_bounded(&options_path, SOURCE_BYTES, "INVALID_OPTIONS")?;
    let options: encryption_runtime::RekeyOptions =
        serde_json::from_str(&options_data).map_err(|e| json_error("INVALID_OPTIONS", "rekey options JSON 형식 오류", &e))?;

    // 1. Validate options structure BEFORE any database connection. Index rotation takes no scope.
    if options.action.needs_scope_public() {
        options.validate().map_err(|e| error("INVALID_OPTIONS", &e.to_string()))?;
    }

    let db_url = migrate_database_url(&config)?;
    let mut db = tokio::time::timeout(std::time::Duration::from_secs(5), spike_v2_read::connect_owned_with_url(&db_url))
        .await
        .map_err(|_| error("DB_CONNECT", "DB 연결 기한 초과"))?
        .map_err(|e| error("DB_CONNECT", &format!("DB 연결 실패: {e}")))?;

    let mut budget = tokio::time::timeout(std::time::Duration::from_secs(5), spike_v2_read::connect_owned_with_url(&db_url))
        .await
        .map_err(|_| error("DB_CONNECT", "예산 DB 연결 기한 초과"))?
        .map_err(|e| error("DB_CONNECT", &format!("예산 DB 연결 실패: {e}")))?;

    // SEC-11: the command is recorded before it runs (a deployment whose audit cannot be written is not touched) and again with its
    // outcome, both under the operator identity and one trace id.
    let trace = aip_execution::operator_audit::command_trace();
    let trace_id = trace.trace_id().to_string();
    let resource = options.scope_resource.clone().unwrap_or_else(|| "$encryption".to_string());
    let action = options.action.label();
    let audit_error = |what: String| error("AUDIT_FAILED", &format!("감사 기록 실패: {what}"));
    let audited = aip_execution::operator_audit::record(
        &*db,
        &config.schema,
        &resource,
        "$rekey.begin",
        None,
        &json!({"action": action, "scopeKind": options.scope_kind}),
        &trace_id,
    )
    .await
    .map_err(audit_error)?;
    if !options.action.needs_scope_public() {
        let result =
            encryption_runtime::execute_index_rotation(&mut db, &config.schema, kek_config, config.encryption_index.as_ref(), options.action).await;
        let detail = match &result {
            Ok(outcome) => {
                json!({"action": action, "result": "ok", "columns": outcome.columns.iter().map(|c| json!({"table": c.table, "column": c.column, "rows": c.rows})).collect::<Vec<_>>()})
            }
            Err(_) => json!({"action": action, "result": "failed"}),
        };
        if audited {
            aip_execution::operator_audit::record(&*db, &config.schema, &resource, "$rekey.end", None, &detail, &trace_id)
                .await
                .map_err(audit_error)?;
        }
        let outcome = result.map_err(|e| error("REKEY_FAILED", &e.to_string()))?;
        return Ok(json!({"ok": true, "schema": config.schema, "outcome": outcome, "audited": audited, "traceId": trace_id}));
    }
    let result = encryption_runtime::execute_rekey(&mut db, &mut budget, &config.schema, kek_config, &options).await;
    let detail = match &result {
        Ok(outcome) => json!({
            "action": action, "result": "ok", "scopeKind": options.scope_kind, "scopes": outcome.scopes.len(),
            "promoted": outcome.promoted, "rewrapped": outcome.rewrapped, "reports": outcome.reports.len(),
            "fullyRetired": outcome.reports.iter().all(|r| r.fully_retired),
        }),
        Err(_) => json!({"action": action, "result": "failed", "scopeKind": options.scope_kind}),
    };
    if audited {
        aip_execution::operator_audit::record(&*db, &config.schema, &resource, "$rekey.end", None, &detail, &trace_id).await.map_err(audit_error)?;
    }
    let outcome = result.map_err(|e| error("REKEY_FAILED", &e.to_string()))?;

    Ok(json!({
        "ok": true,
        "schema": config.schema,
        "scope_kind": options.scope_kind,
        "outcome": outcome,
        "audited": audited,
        "traceId": trace_id,
    }))
}

const AUDIT_BAD_QUERY: &str = "via는 apply·extension·job·operator, trace-id는 32자리 소문자 16진수, limit은 1에서 500, since는 RFC 3339 시각(예: 2026-10-01T00:00:00Z)이어야 함";

/// The shape `YYYY-MM-DDTHH:MM:SS[.fraction](Z|+HH:MM|-HH:MM)`. PostgreSQL also accepts words such as `yesterday`, and a
/// filter whose meaning depends on the server's clock and settings is not one an operator can reproduce; the ranges of
/// the fields are left to the database.
fn looks_like_rfc3339(value: &str) -> bool {
    let b = value.as_bytes();
    let digits = |range: std::ops::Range<usize>| b.get(range).is_some_and(|part| part.iter().all(u8::is_ascii_digit));
    if b.len() < 20 || b.len() > 35 || !digits(0..4) || !digits(5..7) || !digits(8..10) || !digits(11..13) || !digits(14..16) || !digits(17..19) {
        return false;
    }
    if b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't') || b[13] != b':' || b[16] != b':' {
        return false;
    }
    let mut at = 19;
    if b[at] == b'.' {
        let start = at + 1;
        at = start + b[start..].iter().take_while(|c| c.is_ascii_digit()).count();
        if at == start {
            return false;
        }
    }
    match b.get(at) {
        Some(b'Z' | b'z') => at + 1 == b.len(),
        Some(b'+' | b'-') => b.len() == at + 6 && digits(at + 1..at + 3) && b[at + 3] == b':' && digits(at + 4..at + 6),
        _ => false,
    }
}

/// Reads the business audit table the server installs in the infrastructure schema. The table only grows, so the
/// read needs no lock; a page is cut by id so that rows recorded while the operator pages are never repeated.
async fn audit(config: Config, command: Audit) -> Result<Value, Value> {
    let Audit::List(AuditQuery { resource, target_id, actor, via, trace_id, request_key, subject, since, before_id, limit }) = command;
    if !(1..=500).contains(&limit)
        || via.as_deref().is_some_and(|v| !["apply", "extension", "job", "operator"].contains(&v))
        || trace_id.as_deref().is_some_and(|v| v.len() != 32 || !v.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
        || since.as_deref().is_some_and(|v| !looks_like_rfc3339(v))
    {
        return Err(error("BAD_AUDIT_QUERY", AUDIT_BAD_QUERY));
    }
    let infra = aip_execution::infrastructure_schema(&config.schema).map_err(|_| error("AUDIT_FAILED", "schema 이름 오류"))?;
    let db = tokio::time::timeout(std::time::Duration::from_secs(5), spike_v2_read::connect_owned_with_url(&database_url(&config)?))
        .await
        .map_err(|_| error("DB_CONNECT", "DB 연결 기한 초과"))?
        .map_err(|_| error("DB_CONNECT", "DB 연결 실패"))?;
    let present: bool =
        tokio::time::timeout(std::time::Duration::from_secs(5), db.query_one("SELECT to_regclass($1) IS NOT NULL", &[&format!("{infra}.aip_audit")]))
            .await
            .map_err(|_| error("AUDIT_FAILED", "감사 테이블 확인 기한 초과"))?
            .map_err(|_| error("AUDIT_FAILED", "감사 테이블 확인 실패"))?
            .try_get(0)
            .map_err(|_| error("AUDIT_FAILED", "감사 테이블 확인 결과 오류"))?;
    if !present {
        return Err(error("AUDIT_UNAVAILABLE", "감사 기록이 없음: 이 배포 schema로 서버(aip service run)가 한 번도 시작되지 않았음"));
    }
    let mut clauses: Vec<String> = Vec::new();
    let mut params: Vec<Box<dyn tokio_postgres::types::ToSql + Sync + Send>> = Vec::new();
    let mut add = |clause: &str, value: Box<dyn tokio_postgres::types::ToSql + Sync + Send>| {
        params.push(value);
        clauses.push(clause.replace('?', &format!("${}", params.len())));
    };
    if let Some(value) = resource {
        add("resource = ?", Box::new(value));
    }
    if let Some(value) = target_id {
        add("target_id::text = ?", Box::new(value));
    }
    if let Some(value) = actor {
        add("actor_id = ?", Box::new(value));
    }
    if let Some(value) = via {
        add("via = ?", Box::new(value));
    }
    if let Some(value) = request_key {
        add("request_key = ?", Box::new(value));
    }
    if let Some(value) = trace_id {
        // Rows recorded before the trace column existed have none; before the column is added no row can match.
        add("to_jsonb(aip_audit) ->> 'trace_id' = ?", Box::new(value));
    }
    if let Some(value) = subject {
        // The column exists only after `delegation enable`; before that no row has a subject, so a filter matches nothing.
        add("to_jsonb(aip_audit) ->> 'subject_id' = ?", Box::new(value));
    }
    if let Some(value) = since {
        add("recorded_at >= ?::text::timestamptz", Box::new(value));
    }
    if let Some(value) = before_id {
        add("id < ?", Box::new(value));
    }
    let filter = if clauses.is_empty() { String::new() } else { format!("WHERE {}", clauses.join(" AND ")) };
    // One more row than the page tells whether another page exists.
    // Tables installed before SEC-07 have no delegation columns: read them only when present.
    let delegated: bool = db
        .query_one(
            "SELECT count(*) = 2 FROM pg_catalog.pg_attribute WHERE attrelid = $1::text::regclass AND attname IN ('subject_id','delegation_id') AND NOT attisdropped",
            &[&format!("{infra}.aip_audit")],
        )
        .await
        .map_err(|_| error("AUDIT_FAILED", "감사 테이블 확인 실패"))?
        .get(0);
    let subject_select = if delegated { ", subject_id, delegation_id" } else { ", NULL::text, NULL::bigint" };
    let traced: bool = db
        .query_one(
            "SELECT count(*) = 2 FROM pg_catalog.pg_attribute WHERE attrelid = $1::text::regclass AND attname IN ('trace_id','operator') AND NOT attisdropped",
            &[&format!("{infra}.aip_audit")],
        )
        .await
        .map_err(|_| error("AUDIT_FAILED", "감사 테이블 확인 실패"))?
        .get(0);
    let subject_select = if traced { format!("{subject_select}, trace_id, operator") } else { format!("{subject_select}, NULL::text, NULL::text") };
    let sql = format!(
        "SELECT id, to_char(recorded_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), actor_id, via, request_key, resource, transition, target_id::text, before, after{subject_select} \
         FROM {infra}.aip_audit {filter} ORDER BY id DESC LIMIT {}",
        limit + 1
    );

    let refs: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = params.iter().map(|p| &**p as &(dyn tokio_postgres::types::ToSql + Sync)).collect();
    let rows = tokio::time::timeout(std::time::Duration::from_secs(10), db.query(&sql, &refs))
        .await
        .map_err(|_| error("AUDIT_FAILED", "감사 기록 조회 기한 초과"))?
        .map_err(|e| {
            // 22007 and 22008 are PostgreSQL's invalid datetime format and field value: the caller's `since`.
            if e.code().is_some_and(|c| c.code().starts_with("2200")) {
                error("BAD_AUDIT_QUERY", AUDIT_BAD_QUERY)
            } else {
                error("AUDIT_FAILED", "감사 기록 조회 실패")
            }
        })?;
    let more = rows.len() as i64 > limit;
    let page: Vec<Value> = rows
        .iter()
        .take(limit as usize)
        .map(|row| {
            let invalid = |_| error("AUDIT_FAILED", "감사 기록 형식 오류");
            let id: Option<String> = row.try_get(7).map_err(invalid)?;
            Ok(json!({
                "id": row.try_get::<_, i64>(0).map_err(invalid)?,
                "recordedAt": row.try_get::<_, String>(1).map_err(invalid)?,
                "actorId": row.try_get::<_, Option<i64>>(2).map_err(invalid)?,
                "via": row.try_get::<_, String>(3).map_err(invalid)?,
                "requestKey": row.try_get::<_, Option<String>>(4).map_err(invalid)?,
                "resource": row.try_get::<_, String>(5).map_err(invalid)?,
                "transition": row.try_get::<_, String>(6).map_err(invalid)?,
                "targetId": id.map_or(Value::Null, |id| id.parse::<i64>().map_or_else(|_| json!(id), |id| json!(id))),
                "before": row.try_get::<_, Value>(8).map_err(invalid)?,
                "after": row.try_get::<_, Value>(9).map_err(invalid)?,
                "subjectId": row.try_get::<_, Option<String>>(10).map_err(invalid)?,
                "delegationId": row.try_get::<_, Option<i64>>(11).map_err(invalid)?,
                "traceId": row.try_get::<_, Option<String>>(12).map_err(invalid)?,
                "operator": row.try_get::<_, Option<String>>(13).map_err(invalid)?,
            }))
        })
        .collect::<Result<Vec<_>, Value>>()?;
    let next = if more { page.last().and_then(|row| row["id"].as_i64()) } else { None };
    Ok(json!({"ok":true,"audit":page,"nextBeforeId":next}))
}

fn operator_job_summary(run: &aip_execution::RunSummary, pending: i64, same_deployment: bool) -> Result<Value, Value> {
    if pending < 0 {
        return Err(error("JOBS_FAILED", "effect 집계 결과 오류"));
    }
    let mut value = serde_json::to_value(run).map_err(|_| error("JOBS_FAILED", "결과 직렬화 실패"))?;
    value["unsettledEffects"] = json!(pending);
    // A retained FAILED row is not enough: retry refuses both an unresolved
    // effect and a different deployment. This is an observation, not a lock
    // or a promise that a later retry will succeed.
    value["redrivable"] = json!(run.redrivable && pending == 0 && same_deployment);
    Ok(value)
}

async fn jobs(config: Config, command: Jobs) -> Result<Value, Value> {
    let mut db = tokio::time::timeout(std::time::Duration::from_secs(5), spike_v2_read::connect_owned_with_url(&database_url(&config)?))
        .await
        .map_err(|_| error("DB_CONNECT", "DB 연결 기한 초과"))?
        .map_err(|_| error("DB_CONNECT", "DB 연결 실패"))?;
    let schema = config.schema.clone();
    let store = aip_execution::Store::new(&schema).map_err(|_| error("JOBS_FAILED", "schema 이름 오류"))?;
    let mutating = matches!(&command, Jobs::Retry { .. });
    let operation = async {
        let tx = db.transaction().await.map_err(|_| error("JOBS_FAILED", "트랜잭션 시작 실패"))?;
        // The shared deployment lock keeps a concurrent migrate from changing the digest mid-command.
        tx.execute("SELECT pg_advisory_xact_lock_shared(1095323725, hashtext($1))", &[&schema])
            .await
            .map_err(|_| error("JOBS_FAILED", "배포 잠금 실패"))?;
        let facts = deployed::read(&tx, &schema, true, deployed::Caller { code: "JOBS_FAILED", unreadable: "배포 정의 조회 실패" }).await?;
        let jobs_table: bool = tx
            .query_one(
                "SELECT to_regclass($1) IS NOT NULL AND to_regclass($2) IS NOT NULL",
                &[&format!("{schema}.aip_jobs"), &format!("{schema}.aip_effects")],
            )
            .await
            .map_err(|_| error("JOBS_FAILED", "job 테이블 확인 실패"))?
            .try_get(0)
            .map_err(|_| error("JOBS_FAILED", "job 테이블 확인 결과 오류"))?;
        if !jobs_table {
            return Err(error("JOBS_UNAVAILABLE", "이 배포에는 durable job이 없음"));
        }
        let unsettled = format!(
            "SELECT count(*) FROM {schema}.aip_effects e JOIN {schema}.aip_jobs j ON j.id=e.run_id WHERE e.run_id=$1::text::uuid AND {}",
            spike_v6_transport::relational_jobs::PG_UNSETTLED_EFFECT
        );
        let result = match command {
            Jobs::List { state, operation, limit } => {
                let runs = store.list(&tx, state.as_deref(), operation.as_deref(), limit).await.map_err(|e| match e {
                    aip_execution::Error::InvalidRun => {
                        error("BAD_JOBS_QUERY", "state는 QUEUED·RUNNING·CANCEL_REQUESTED·SUCCEEDED·FAILED·CANCELLED, limit은 1에서 500")
                    }
                    _ => error("JOBS_FAILED", "job 목록 조회 실패"),
                })?;
                // One indexed batch lookup instead of up to 500 sequential
                // round trips; only IDs, counts and deployment equality leave SQL.
                let ids: Vec<String> = runs.iter().map(|run| run.id.clone()).collect();
                let deployment = spike_v1_fixture::digest(&facts);
                let rows = tx.query(
                    &format!("SELECT j.id::text,count(e.run_id),j.deployment_digest=$2 FROM {schema}.aip_jobs j LEFT JOIN {schema}.aip_effects e ON e.run_id=j.id AND {} WHERE j.id=ANY($1::text[]::uuid[]) GROUP BY j.id,j.deployment_digest", spike_v6_transport::relational_jobs::PG_UNSETTLED_EFFECT),
                    &[&ids, &deployment],
                ).await.map_err(|_| error("JOBS_FAILED", "effect 조회 실패"))?;
                let mut evidence = std::collections::HashMap::<String, (i64, bool)>::with_capacity(rows.len());
                for row in rows {
                    let invalid = |_| error("JOBS_FAILED", "effect 조회 결과 형식 오류");
                    let id: String = row.try_get(0).map_err(invalid)?;
                    let pending: i64 = row.try_get(1).map_err(invalid)?;
                    let same_deployment: bool = row.try_get(2).map_err(invalid)?;
                    if pending < 0 || evidence.insert(id, (pending, same_deployment)).is_some() {
                        return Err(error("JOBS_FAILED", "effect 집계 결과 오류"));
                    }
                }
                if evidence.len() != runs.len() {
                    return Err(error("JOBS_FAILED", "job 목록 조회 중 기록이 변경됨"));
                }
                let mut out = Vec::with_capacity(runs.len());
                for run in runs {
                    let (pending, same_deployment) =
                        evidence.get(&run.id).copied().ok_or_else(|| error("JOBS_FAILED", "job 목록 조회 중 기록이 변경됨"))?;
                    out.push(operator_job_summary(&run, pending, same_deployment)?);
                }
                json!({"ok":true,"jobs":out})
            }
            Jobs::Effects { .. } | Jobs::Compensation { .. } => return Err(error("JOBS_FAILED", "effects·compensation 명령은 별도 경로로 처리됨")),
            Jobs::Outbox { .. } => return Err(error("JOBS_FAILED", "outbox 명령은 별도 경로로 처리됨")),
            Jobs::Retry { id } => {
                // Separate caller validation from database failures. A failed
                // row lock or redrive statement is not an invalid UUID.
                let canonical = uuid::Uuid::parse_str(&id).map_err(|_| error("BAD_JOB_ID", "job id는 UUID여야 함"))?.to_string();
                // Lock the job before reading its journal. A concurrent worker must
                // not create an uncertain effect between this check and redrive.
                let locked = tx
                    .query_opt(&format!("SELECT operation FROM {schema}.aip_jobs WHERE id=$1::text::uuid FOR UPDATE"), &[&canonical])
                    .await
                    .map_err(|_| error("JOBS_FAILED", "job 잠금 실패"))?;
                let Some(locked) = locked else {
                    return Err(error("JOB_NOT_FOUND", "job이 없음"));
                };
                let operation: String = locked.try_get(0).map_err(|_| error("JOBS_FAILED", "job operation 조회 실패"))?;
                // A redrive would hit the same uncertain provider call; the operator reconciles it first.
                let pending: i64 = tx
                    .query_one(&unsettled, &[&canonical])
                    .await
                    .map_err(|_| error("JOBS_FAILED", "effect 조회 실패"))?
                    .try_get(0)
                    .map_err(|_| error("JOBS_FAILED", "effect 집계 결과 오류"))?;
                if pending < 0 {
                    return Err(error("JOBS_FAILED", "effect 집계 결과 오류"));
                }
                if pending > 0 {
                    return Err(error("WIRE.EFFECT_UNKNOWN", "결과를 모르는 외부 효과가 있어 재처리하지 않음; provider에서 결과를 확인해야 함"));
                }
                let policies = triggers::build_job_backoffs(&config.job_policies).map_err(|message| error("JOB_POLICY_CONFIG", message))?;
                let policy = policies.get(&operation).copied().unwrap_or_default();
                let outcome = store
                    .redrive_with_backoff(&tx, &canonical, &spike_v1_fixture::digest(&facts), policy)
                    .await
                    .map_err(|_| error("JOBS_FAILED", "job 재처리 실패"))?;
                match outcome {
                    aip_execution::Redrive::Queued => json!({"ok":true,"id":id,"state":"QUEUED"}),
                    aip_execution::Redrive::NotFound => return Err(error("JOB_NOT_FOUND", "job이 없음")),
                    aip_execution::Redrive::NotFailed => return Err(error("JOB_NOT_FAILED", "FAILED 상태의 job만 재처리할 수 있음")),
                    aip_execution::Redrive::Expired => {
                        return Err(error("JOB_EXPIRED", "입력 보존 기간이 지나 재처리할 수 없음; 새 job으로 제출해야 함"));
                    }
                    aip_execution::Redrive::DeploymentChanged => {
                        return Err(error("WIRE.DEPLOYMENT_CHANGED", "다른 배포에서 수락한 job이라 재처리할 수 없음; 새 job으로 제출해야 함"));
                    }
                    aip_execution::Redrive::UnresolvedEffect => {
                        return Err(error("WIRE.EFFECT_UNKNOWN", "결과를 모르는 외부 효과가 있어 재처리하지 않음; provider에서 결과를 확인해야 함"));
                    }
                }
            }
        };
        tx.commit().await.map_err(|_| {
            if mutating {
                error("JOBS_UNSETTLED", "커밋 결과 불명; 상태 확인 필요")
            } else {
                error("JOBS_FAILED", "job 목록 조회 완료 확인 실패")
            }
        })?;
        Ok(result)
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), operation).await.map_err(|_| {
        if mutating {
            error("JOBS_UNSETTLED", "job 명령 결과 불명; 상태 확인 필요")
        } else {
            error("JOBS_FAILED", "job 목록 조회 기한 초과")
        }
    })?
}

const EFFECT_LEDGER_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);
// One explicitly requested bounded page, sequential provider reads only.
const EFFECT_LOOKUP_BATCH_DEADLINE: std::time::Duration = std::time::Duration::from_secs(60);

fn settle_error(code: aip_execution::effect_settlement::SettleError) -> Value {
    use aip_execution::effect_settlement::SettleError as E;
    match code {
        E::Invalid(field) => error("BAD_EFFECT_SETTLEMENT", &format!("정산 입력 오류: {field}")),
        E::JobNotFound => error("JOB_NOT_FOUND", "job이 없음"),
        E::JobNotFailed => error("JOB_NOT_FAILED", "FAILED 상태의 job의 effect만 정산할 수 있음"),
        E::EffectNotFound => error("EFFECT_NOT_FOUND", "그 job에 해당 effect key가 없음"),
        E::EffectNotUnresolved => error("EFFECT_NOT_UNRESOLVED", "결과가 불명확한(PENDING 또는 UNKNOWN, 결과 없음) effect만 정산할 수 있음"),
        E::NotHttpEffect => error("EFFECT_NOT_SETTLEABLE", "운영자 정산은 외부 HTTP effect(http.<name>:...)에만 쓸 수 있음"),
        E::Database => error("EFFECTS_FAILED", "effect 정산 DB 작업 실패"),
    }
}

/// `jobs effects list|history|settle`. The migration role (or the single configured role) is the operator authority:
/// it alone may write the settlement ledger. Nothing here resends an effect.
async fn job_effects(config: Config, command: Effects) -> Result<Value, Value> {
    use aip_execution::effect_settlement as settlement;
    let schema = config.schema.clone();
    let infra = aip_execution::infrastructure_schema(&schema).map_err(|_| error("EFFECTS_FAILED", "schema 이름 오류"))?;
    let canonical = |run: &Option<String>| -> Result<Option<String>, Value> {
        run.as_ref().map(|id| uuid::Uuid::parse_str(id).map(|id| id.to_string()).map_err(|_| error("BAD_JOB_ID", "job id는 UUID여야 함"))).transpose()
    };
    // The provider lookup runs before any transaction, so no row lock is held across a network call.
    let bulk_lookup = matches!(&command, Effects::List { lookup: true, .. });
    let mut lookup_decision: Option<(settlement::Outcome, u16, Value, Value)> = None;
    let settle_args = match &command {
        Effects::Settle(args) => Some(args.clone()),
        _ => None,
    };
    if let Some(args) = &settle_args {
        if args.endpoint.is_some() || args.effect_name.is_some() || args.prefix.is_some() {
            return Err(error(
                "BAD_EFFECT_SETTLEMENT",
                "--endpoint·--effect-name·--prefix는 MySQL 배포에서만 쓰며 PostgreSQL은 effect key 전체를 그대로 받음",
            ));
        }
        if args.lookup == args.outcome.is_some() {
            return Err(error("BAD_EFFECT_SETTLEMENT", "--outcome 또는 --lookup 중 정확히 하나를 지정해야 함"));
        }
        if args.lookup && (args.status.is_some() || args.body.is_some()) {
            return Err(error("BAD_EFFECT_SETTLEMENT", "--lookup은 제공자 응답을 영수증으로 쓰므로 --status·--body와 함께 쓸 수 없음"));
        }
        if args.lookup {
            lookup_decision = Some(effect_status_lookup(&config, &canonical(&Some(args.run.clone()))?.unwrap_or_default(), &args.key).await?);
        }
    }
    let url = migrate_database_url(&config)?;
    let mut db = tokio::time::timeout(std::time::Duration::from_secs(5), spike_v2_read::connect_owned_with_url(&url))
        .await
        .map_err(|_| error("DB_CONNECT", "DB 연결 기한 초과"))?
        .map_err(|_| error("DB_CONNECT", "DB 연결 실패"))?;
    let mutating = settle_args.is_some();
    let operation = async {
        // The ledger is installed on first use by a role that may create it; a restricted role needs `provision` first.
        // The new observation mode is strictly read-only, even when the
        // optional settlement ledger has not yet been installed.
        if !bulk_lookup && db.batch_execute(&settlement::install_sql(&infra)).await.is_err() {
            let _ = db.batch_execute("ROLLBACK").await;
            let present: bool = db
                .query_one("SELECT to_regclass($1) IS NOT NULL", &[&format!("{infra}.aip_effect_settlements")])
                .await
                .and_then(|row| row.try_get(0))
                .unwrap_or(false);
            if !present {
                return Err(error(
                    "EFFECTS_UNAVAILABLE",
                    "정산 기록 테이블이 없고 이 DB 역할은 만들 수 없음; migration 역할로 `aip service provision`을 실행해야 함",
                ));
            }
        }
        let tx = if bulk_lookup { db.build_transaction().read_only(true).start().await } else { db.transaction().await }
            .map_err(|_| error("EFFECTS_FAILED", "트랜잭션 시작 실패"))?;
        tx.execute("SELECT pg_advisory_xact_lock_shared(1095323725, hashtext($1))", &[&schema])
            .await
            .map_err(|_| error("EFFECTS_FAILED", "배포 잠금 실패"))?;
        let present: bool = tx
            .query_one(
                "SELECT to_regclass($1) IS NOT NULL AND to_regclass($2) IS NOT NULL",
                &[&format!("{schema}.aip_jobs"), &format!("{schema}.aip_effects")],
            )
            .await
            .and_then(|row| row.try_get(0))
            .map_err(|_| error("EFFECTS_FAILED", "job 테이블 확인 실패"))?;
        if !present {
            return Err(error("JOBS_UNAVAILABLE", "이 배포에는 durable job이 없음"));
        }
        let result = match command {
            Effects::List { run, limit, .. } => {
                let effects = settlement::list_unresolved(&tx, &schema, canonical(&run)?.as_deref(), limit).await.map_err(settle_error)?;
                json!({"ok":true,"effects":effects})
            }
            Effects::History { run, limit } => {
                let settlements = settlement::history(&tx, &infra, canonical(&run)?.as_deref(), limit).await.map_err(settle_error)?;
                json!({"ok":true,"settlements":settlements})
            }
            Effects::Settle(args) => {
                let run = canonical(&Some(args.run.clone()))?.unwrap_or_default();
                if let Some(endpoint) = settlement::http_effect_endpoint(&args.key) {
                    refuse_webhook_endpoint(&config, endpoint)?;
                }
                let body = args
                    .body
                    .as_deref()
                    .map(|text| serde_json::from_str::<Value>(text).map_err(|_| error("BAD_EFFECT_SETTLEMENT", "--body는 JSON이어야 함")))
                    .transpose()?;
                let (outcome, status, body, evidence, reason) = match lookup_decision.take() {
                    Some((outcome, status, body, evidence)) => {
                        let reason = format!(
                            "provider status lookup: {}{}",
                            outcome.label(),
                            args.reason.as_deref().map(|r| format!("; {r}")).unwrap_or_default()
                        );
                        (
                            outcome,
                            (outcome == settlement::Outcome::Applied).then_some(status),
                            (outcome == settlement::Outcome::Applied).then_some(body),
                            Some(evidence),
                            reason,
                        )
                    }
                    None => {
                        let outcome = match args.outcome.as_deref() {
                            Some("applied") => settlement::Outcome::Applied,
                            Some("not-applied") => settlement::Outcome::NotApplied,
                            _ => return Err(error("BAD_EFFECT_SETTLEMENT", "--outcome은 applied 또는 not-applied여야 함")),
                        };
                        let Some(reason) = args.reason.clone() else {
                            return Err(error("BAD_EFFECT_SETTLEMENT", "수동 정산에는 --reason(근거)이 필요함"));
                        };
                        (outcome, args.status, body, None, reason)
                    }
                };
                let settled = settlement::settle(
                    &tx,
                    &schema,
                    &infra,
                    &settlement::Settlement {
                        run_id: &run,
                        effect_key: &args.key,
                        outcome,
                        operator: &args.operator,
                        reason: &reason,
                        status,
                        body,
                        evidence,
                    },
                )
                .await
                .map_err(settle_error)?;
                let mut printed = json!({"ok":true,"settlementId":settled.id,"runId":run,"effectKey":args.key,"outcome":outcome.label(),"priorState":settled.prior_state,
                       "next":format!("aip service jobs retry --id {run} (nothing was resent)")});
                if let Some(workflow) = compensation_owner(&tx, &schema, &run).await {
                    printed["nextCompensation"] = json!(format!("aip service jobs compensation resume --id {workflow}"));
                }
                printed
            }
        };
        tx.commit().await.map_err(|_| {
            if mutating {
                error("EFFECTS_UNSETTLED", "커밋 결과 불명; `effects history`로 확인 필요")
            } else {
                error("EFFECTS_FAILED", "조회 완료 확인 실패")
            }
        })?;
        Ok(result)
    };
    let mut result = tokio::time::timeout(EFFECT_LEDGER_DEADLINE, operation).await.map_err(|_| {
        if mutating {
            error("EFFECTS_UNSETTLED", "정산 결과 불명; `effects history`로 확인 필요")
        } else {
            error("EFFECTS_FAILED", "조회 기한 초과")
        }
    })??;
    // The list transaction (and its deployment lock) has completed before
    // any potentially slow external observation. This is advisory snapshot
    // information, not settlement or proof the row is still unresolved.
    if bulk_lookup {
        observe_effect_lookups(&config, &mut result).await;
    }
    Ok(result)
}

/// The workflow run whose undo (saga compensation) involves this job, as its compensating child or as the forward child of an
/// unknown step; `None` when the deployment has no compensation table or the job is not part of one. Advice only.
async fn compensation_owner(tx: &tokio_postgres::Transaction<'_>, schema: &str, job: &str) -> Option<String> {
    let table = format!("{schema}.{}", aip_execution::workflow_compensate::TABLE);
    let present: bool = tx.query_one("SELECT to_regclass($1) IS NOT NULL", &[&table]).await.ok()?.try_get(0).ok()?;
    if !present {
        return None;
    }
    tx.query_opt(&format!("SELECT run_id::text FROM {table} WHERE job_id=$1::text::uuid OR step_job_id=$1::text::uuid LIMIT 1"), &[&job])
        .await
        .ok()?
        .and_then(|row| row.try_get(0).ok())
}

/// Per-effect observations only. Do not return the provider body, evidence,
/// arbitrary provider/config error text, or credentials; settlement remains
/// a separate explicit operator action using the existing validation.
fn lookup_inconclusive(code: &str) -> Value {
    json!({"status":"inconclusive","code":code})
}

/// Bulk observation is intentionally stricter than the historical explicit
/// settle parser: only a real journal-key shape can trigger provider I/O.
/// Host::dispatch uses `<op>.<name>:<digest(json!(key))>` and nested jobs
/// prepend at most eight `jobs.<operation>:<digest>/` segments. Operation
/// identifiers follow the definition lexer; endpoints use broker validation.
fn bulk_http_effect_endpoint(key: &str) -> Option<&str> {
    let valid_digest = |value: &str| value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    let mut segments = key.rsplit('/');
    let (endpoint, digest) = segments.next()?.strip_prefix("http.")?.split_once(':')?;
    if !aip_execution::integrations::valid_endpoint_name(endpoint) || !valid_digest(digest) {
        return None;
    }
    for (depth, segment) in segments.enumerate() {
        if depth >= 8 {
            return None;
        }
        let (name, digest) = segment.strip_prefix("jobs.")?.split_once(':')?;
        let mut chars = name.chars();
        if !chars.next().is_some_and(|ch| ch.is_alphabetic() || ch == '_')
            || !chars.all(|ch| ch.is_alphanumeric() || ch == '_')
            || !valid_digest(digest)
        {
            return None;
        }
    }
    Some(endpoint)
}

#[cfg(test)]
mod bulk_effect_lookup_path_tests {
    use super::bulk_http_effect_endpoint;
    #[test]
    fn only_runtime_journal_http_paths_are_observed() {
        let d = "a".repeat(64);
        let leaf = format!("http.crm.status:{d}");
        assert_eq!(bulk_http_effect_endpoint(&leaf), Some("crm.status"));
        let deep = format!("{}{}", format!("jobs.측정:{d}/").repeat(8), leaf);
        assert_eq!(bulk_http_effect_endpoint(&deep), Some("crm.status"));
        for invalid in [
            format!("{}{}", format!("jobs.child:{d}/").repeat(9), leaf),
            format!("garbage/{leaf}"),
            format!("/{leaf}"),
            format!("jobs.:{d}/{leaf}"),
            format!("jobs.1bad:{d}/{leaf}"),
            format!("jobs.child:short/{leaf}"),
            format!("http.crm:{}", d.to_uppercase()),
            "http.crm:".into(),
            "http.:".into(),
            format!("http.bad name:{d}"),
            format!("{leaf}/"),
        ] {
            assert_eq!(bulk_http_effect_endpoint(&invalid), None, "{invalid}");
        }
    }
}

async fn observe_effect_lookups(config: &Config, result: &mut Value) {
    use aip_execution::effect_settlement as settlement;
    let deadline = tokio::time::Instant::now() + EFFECT_LOOKUP_BATCH_DEADLINE;
    let Some(effects) = result["effects"].as_array_mut() else { return };
    for row in effects {
        let observation = async {
            if row["settleable"] != true || row["jobState"] != "FAILED" || !row["state"].as_str().is_some_and(|s| settlement::is_unresolved(s, false))
            {
                return lookup_inconclusive("EFFECT_NOT_SETTLEABLE");
            }
            let (Some(run), Some(key)) = (row["runId"].as_str(), row["effectKey"].as_str()) else {
                return lookup_inconclusive("EFFECT_NOT_SETTLEABLE");
            };
            let Some(endpoint) = bulk_http_effect_endpoint(key) else {
                return lookup_inconclusive("EFFECT_NOT_SETTLEABLE");
            };
            if row["endpoint"].as_str() != Some(endpoint) || refuse_webhook_endpoint(config, endpoint).is_err() {
                return lookup_inconclusive("EFFECT_NOT_SETTLEABLE");
            }
            if tokio::time::Instant::now() >= deadline {
                return lookup_inconclusive("LOOKUP_INCONCLUSIVE");
            }
            match tokio::time::timeout_at(deadline, effect_status_lookup_for(config, endpoint, run, key)).await {
                Ok(Ok((outcome, status, _, _))) => json!({"status":"conclusive","outcome":outcome.label(),"httpStatus":status}),
                Ok(Err(failure)) => lookup_inconclusive(match failure["code"].as_str() {
                    Some("LOOKUP_NOT_DECLARED") => "LOOKUP_NOT_DECLARED",
                    Some("LOOKUP_INCONCLUSIVE") => "LOOKUP_INCONCLUSIVE",
                    _ => "LOOKUP_UNAVAILABLE",
                }),
                Err(_) => lookup_inconclusive("LOOKUP_INCONCLUSIVE"),
            }
        }
        .await;
        row["lookup"] = observation;
    }
}

/// An operator receipt is the shape of an integration call. An outbound webhook has its own receipt and a stable message id
/// that makes a resend safe, so it is not settled by hand.
fn refuse_webhook_endpoint(config: &Config, endpoint: &str) -> Result<(), Value> {
    let is_webhook = config.workers.as_ref().is_some_and(|workers| workers.outbound_webhooks.iter().any(|hook| hook.name == endpoint));
    if is_webhook {
        return Err(error("EFFECT_NOT_SETTLEABLE", "outbound webhook effect는 안정적인 message id로 재전송이 안전하므로 수동 정산 대상이 아님"));
    }
    Ok(())
}

/// Asks the provider about one effect through the integration's declared `status_lookup`. Anything but a conclusive answer
/// is a refusal that changes nothing.
async fn effect_status_lookup(
    config: &Config,
    run: &str,
    key: &str,
) -> Result<(aip_execution::effect_settlement::Outcome, u16, Value, Value), Value> {
    use aip_execution::effect_settlement as settlement;
    let endpoint = settlement::http_effect_endpoint(key)
        .ok_or_else(|| error("EFFECT_NOT_SETTLEABLE", "운영자 정산은 외부 HTTP effect(http.<name>:...)에만 쓸 수 있음"))?;
    effect_status_lookup_for(config, endpoint, run, key).await
}

/// The lookup once the endpoint and the journal key are known. `key` is the key as the runtime stored it: the whole
/// `http.<name>:<suffix>` path on PostgreSQL, its SHA-256 on MySQL.
pub(crate) async fn effect_status_lookup_for(
    config: &Config,
    endpoint: &str,
    run: &str,
    key: &str,
) -> Result<(aip_execution::effect_settlement::Outcome, u16, Value, Value), Value> {
    use aip_execution::effect_settlement as settlement;
    let integrations = config.workers.as_ref().map(|workers| workers.integrations.as_slice()).unwrap_or_default();
    let lookup = integrations
        .iter()
        .find(|item| item.name == endpoint)
        .and_then(|item| item.status_lookup.as_ref())
        .ok_or_else(|| error("LOOKUP_NOT_DECLARED", "이 integration은 status_lookup을 선언하지 않음; --outcome으로 직접 정산해야 함"))?;
    let rules = settlement::LookupRules {
        applied_statuses: lookup.applied_statuses.clone(),
        applied_json_pointer: lookup.applied_json_pointer.clone(),
        applied_values: lookup.applied_values.clone(),
        not_applied_statuses: lookup.not_applied_statuses.clone(),
    };
    // One call an operator sends by hand: it does not spend the shared outbound quota of a running service.
    let broker =
        build_broker_with_webhooks(integrations, &[], &[]).await?.ok_or_else(|| error("LOOKUP_UNAVAILABLE", "integration이 설정되지 않음"))?;
    broker.bypass_egress_limits();
    // The provider received the digest of this exact key as its Idempotency-Key header; the lookup names the same request.
    let provider_key =
        aip_execution::integrations::provider_idempotency_key(endpoint, &spike_v6_transport::relational_jobs::job_http_provider_key(run, key));
    let response = broker
        .call(&lookup.endpoint, &json!({ lookup.key_param.as_str(): provider_key }))
        .await
        .map_err(|_| error("LOOKUP_INCONCLUSIVE", "provider 상태 조회에 실패함; effect는 그대로 미확정"))?;
    let outcome = rules.classify(response.status, &response.body).ok_or_else(|| {
        error("LOOKUP_INCONCLUSIVE", &format!("provider 응답(HTTP {})으로 결과를 확정할 수 없음; effect는 그대로 미확정", response.status))
    })?;
    let evidence = json!({"lookup":{"endpoint":lookup.endpoint,"status":response.status,"bodySha256":spike_v1_fixture::digest(&response.body)}});
    Ok((outcome, response.status, response.body, evidence))
}

async fn principal(config: Config, command: Principal) -> Result<Value, Value> {
    let mut db = tokio::time::timeout(std::time::Duration::from_secs(5), spike_v2_read::connect_owned_with_url(&database_url(&config)?))
        .await
        .map_err(|_| error("DB_CONNECT", "DB 연결 기한 초과"))?
        .map_err(|_| error("DB_CONNECT", "DB 연결 실패"))?;
    let issuer = &idp_config::resolve_issuer(&config, command.issuer()).map_err(|reason| error("BAD_PRINCIPAL", reason))?;
    let binding = matches!(&command, Principal::Bind { .. });
    let operation = async {
        let tx = db.transaction().await.map_err(|_| error("PRINCIPAL_FAILED", "사용자 연결 트랜잭션 시작 실패"))?;
        tx.execute("SELECT pg_advisory_xact_lock_shared(1095323725, hashtext($1))", &[&config.schema])
            .await
            .map_err(|_| error("PRINCIPAL_FAILED", "배포 신원 계약 잠금 실패"))?;
        let facts =
            deployed::read(&tx, &config.schema, true, deployed::Caller { code: "PRINCIPAL_FAILED", unreadable: "배포 신원 계약 조회 실패" }).await?;
        let stored_wire: Option<String> = tx
            .query_one(&format!("SELECT runtime_wire FROM {}.aip_migrate_meta WHERE singleton=true", config.schema), &[])
            .await
            .map_err(|_| error("PRINCIPAL_FAILED", "배포 신원 계약 조회 실패"))?
            .try_get(0)
            .map_err(|_| error("PRINCIPAL_FAILED", "배포 wire 형식 오류"))?;
        if stored_wire.as_deref().is_some_and(|wire| wire != config.wire.deployment_label()) {
            return Err(error("WIRE_MODE_MISMATCH", "기존 배포 wire와 설정 wire가 다름"));
        }
        let managed = facts["actorMode"] == "principal";
        let subject_for_report = command.subject().to_owned();
        let count=match command {
            Principal::Bind{subject,actor,not_before,..}=>{
                if subject.is_empty()||subject.len()>256||not_before<0{return Err(error("BAD_PRINCIPAL","subject·actor·not-before 값 오류"));}
                let actor_res=facts["actor"].as_str().unwrap_or("principal");
                let actor=if spike_v2_read::id_wire::id_kind(&facts,actor_res)=="uuid" {
                    let id=spike_v2_read::id_wire::parse_uuid(&actor).map_err(|_|error("BAD_PRINCIPAL","actor는 정규 UUID 문자열이어야 함"))?.to_string();
                    let present=tx.query_opt(&format!("SELECT 1 FROM {}.{} WHERE id=$1::text::uuid",config.schema,sqlgen::snake(actor_res)),&[&id]).await.map_err(|_|error("BAD_PRINCIPAL","actor resource 조회 실패"))?;
                    if present.is_none(){return Err(error("BAD_PRINCIPAL","actor resource 행이 없음"));}
                    tx.query_one(&format!("INSERT INTO {}.aip_actor_identities(resource_id) VALUES($1::text::uuid) ON CONFLICT(resource_id) DO UPDATE SET resource_id=EXCLUDED.resource_id RETURNING id",config.schema),&[&id]).await.map_err(|_|error("BAD_PRINCIPAL","UUID 신원 연결 실패"))?.try_get::<_,i64>(0).map_err(|_|error("PRINCIPAL_FAILED","UUID 신원 연결 결과 오류"))?
                } else {spike_v2_read::id_wire::parse_id(&json!(actor),IdWire::DecimalString).map_err(|_|error("BAD_PRINCIPAL","actor 숫자 Id 형식 오류"))?};
                if actor<=0{return Err(error("BAD_PRINCIPAL","actor 숫자 Id는 양수여야 함"));}
                let external_numeric=!managed&&!facts["externalStorage"].is_null()&&spike_v2_read::id_wire::id_kind(&facts,actor_res)!="uuid";
                if external_numeric {
                    let present=tx.query_opt(&format!("SELECT 1 FROM {}.{} WHERE id=$1",config.schema,sqlgen::snake(actor_res)),&[&actor]).await.map_err(|_|error("BAD_PRINCIPAL","actor resource 조회 실패"))?;
                    if present.is_none(){return Err(error("BAD_PRINCIPAL","actor resource 행이 없음"));}
                }
                if managed||external_numeric {
                    if config.wire.id_wire() == IdWire::SafeNumber && actor > spike_v2_read::id_wire::MAX_SAFE_ID {
                        return Err(error("BAD_PRINCIPAL", "safe wire의 actor 안전 정수 상한 초과"));
                    }
                    tx.execute(&format!("INSERT INTO {}.aip_actors(id) VALUES($1) ON CONFLICT DO NOTHING", config.schema), &[&actor])
                        .await.map_err(|_| error("PRINCIPAL_FAILED", "운영 신원 등록 실패"))?;
                }
                tx.execute(&format!("INSERT INTO {}.aip_principals(issuer,subject,actor_id,enabled,min_iat) VALUES($1,$2,$3,true,$4) ON CONFLICT(issuer,subject) DO UPDATE SET enabled=true,min_iat=GREATEST(aip_principals.min_iat,EXCLUDED.min_iat) WHERE aip_principals.actor_id=EXCLUDED.actor_id",config.schema),&[issuer,&subject,&actor,&not_before]).await
            },
            Principal::Revoke{subject,..}=>{
                if subject.is_empty()||subject.len()>256{return Err(error("BAD_PRINCIPAL","subject 값 오류"));}
                tx.execute(&format!("UPDATE {}.aip_principals SET enabled=false,min_iat=GREATEST(min_iat,floor(extract(epoch FROM clock_timestamp()))::bigint+1) WHERE issuer=$1 AND subject=$2",config.schema),&[issuer,&subject]).await
            },
        }.map_err(|_|error("PRINCIPAL_FAILED","actor 존재·매핑 테이블·DB 권한을 확인해야 함"))?;
        if count == 0 && binding {
            return Err(error("PRINCIPAL_CONFLICT", "이미 연결된 신원의 actor를 바꿀 수 없음"));
        }
        if count == 0 {
            return Err(error("PRINCIPAL_NOT_FOUND", "연결된 신원이 없음"));
        }
        // With several issuers a revoke cuts one login of a person who may have others: say which remain, so nobody assumes the person is out.
        let remaining = if binding { None } else { principal_links::remaining(&tx, &config, issuer, &subject_for_report).await? };
        tx.commit().await.map_err(|_| error("PRINCIPAL_UNSETTLED", "사용자 연결 커밋 결과 불명; 상태 확인 필요"))?;
        let mut out = json!({"ok":true,"affected":count});
        if let Some(remaining) = remaining {
            out["remainingPrincipalsOfActor"] = remaining;
        }
        Ok(out)
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), operation)
        .await
        .map_err(|_| error("PRINCIPAL_UNSETTLED", "사용자 연결 변경 결과 불명; 상태 확인 필요"))?
}

/// Rejects configuration that needs an optional package this binary was built without, or that asks the selected adapter for a
/// command surface it does not serve (`adapter::Adapter::refusal_on`), before any connection is made.
pub fn require_built_features(config: &Config) -> Result<(), Value> {
    require_built_features_mode(config, adapter::Surface::PostgresOnly)
}

fn require_built_features_for_introspection(config: &Config) -> Result<(), Value> {
    require_built_features_mode(config, adapter::Surface::Introspection)
}

fn require_built_features_mode(config: &Config, surface: adapter::Surface) -> Result<(), Value> {
    // A section that needs a cargo feature this binary lacks (broker routes) is refused before the adapter is even resolved.
    if let Some(problem) = preflight::build_gate(config, Adapter::Postgres).filter(|p| p.id != "adapter.mysql") {
        return Err(problem.into_error());
    }
    let adapter = adapter::resolve(config)?;
    if adapter.is_mysql_family()
        && let Some(problem) = preflight::build_gate(config, adapter)
    {
        return Err(problem.into_error());
    }
    // The MySQL runtime gate lets MySQL through; MariaDB, also when only a connection string says so, stays refused until its own
    // compatibility gate passes.
    match adapter::effective(config, adapter)?.refusal_on(surface) {
        Some(refusal) => Err(refusal),
        None => Ok(()),
    }
}

async fn serve(file: &Path, config: Config) -> Result<Value, Value> {
    require_built_features(&config)?;
    let adapter = adapter::resolve(&config)?;
    // The adapter table (`preflight::SECTIONS`) is the one place that says which configuration an adapter serves; `preflight` reports the same list.
    if let Some(problem) = preflight::config_gate(&config, adapter).into_iter().next() {
        return Err(problem.into_error());
    }
    if let Some(problem) = preflight::auth_shape_problem(&config) {
        return Err(problem.into_error());
    }
    if let Some(privacy) = &config.privacy {
        privacy.validate().map_err(|e| error("BAD_CONFIG", &format!("privacy 설정 오류: {e}")))?;
    }
    // `require_built_features` refuses a MySQL-family adapter without the feature and `mysql_service::serve` takes it with the feature,
    // so this is only the guard of a caller that skipped both.
    if let Some(refusal) = adapter.refusal_on(adapter::Surface::PostgresOnly) {
        return Err(refusal);
    }
    let mut facts = load(file, false)?.output.execution;
    idp_config::check_against_facts(&config, &facts).map_err(|reason| error("AUTH_CONFIG", &format!("인증 설정 오류: {reason}")))?;
    let boundary = encryption_boundary(&config, &facts, &database_url(&config)?)?;
    if let Some(boundary) = &boundary {
        verify_encryption_ready(&database_url(&config)?, boundary).await?;
    }
    if boundary.is_some() {
        // The boundary exists, so the deployment fence of the migration library no longer needs to refuse its encrypted facts.
        aip_migrate::allow_encrypted_facts();
    }
    let definition_facts = facts.clone();
    let warnings = preflight::startup_warnings(&config, &definition_facts);
    if let Some(mapping) = external_mapping(&config)? {
        facts = aip_migrate::external::deployment_facts(&database_url(&config)?, &config.schema, &facts, &mapping).await?;
    }
    let mut infrastructure = preflight::build_static_infrastructure(&config)?;
    infrastructure.encryption = boundary;
    if config.tenancy.is_some() {
        let model = tenancy_cli::model(&config, &facts)?;
        infrastructure.tenancy = Some(Arc::new(spike_v6_transport::tenancy::TenancyRuntime { model, schema: config.schema.clone() }));
    }
    infrastructure.user_oauth = user_oauth_config::build(config.user_oauth.as_ref(), &config.schema).await?;
    let integrations = config.workers.as_ref().map(|workers| workers.integrations.as_slice()).unwrap_or_default();
    let outbound_webhooks = config.workers.as_ref().map(|workers| workers.outbound_webhooks.as_slice()).unwrap_or_default();
    let models = config.workers.as_ref().map(|workers| workers.models.as_slice()).unwrap_or_default();
    let broker = build_broker_with_webhooks(integrations, outbound_webhooks, models).await?;
    let db_url = database_url(&config)?;
    let receipt = aip_migrate::preflight(&db_url, &config.schema, &facts).await?;
    if let Some(admission) =
        build_compatibility(config.compatibility.as_ref(), &config.schema, config.wire.id_wire(), &definition_facts, &facts, &receipt, SERVED_SCOPE)?
    {
        infrastructure.compatibility = Some(admission);
    }
    aip_migrate::bind_wire(&db_url, &config.schema, config.wire.deployment_label()).await?;
    if let Some(rag_config) = &config.rag {
        let (engine, client_index) =
            tokio::time::timeout(std::time::Duration::from_secs(5), rag::build(rag_config, &db_url, &config.schema, infrastructure.db_pool))
                .await
                .map_err(|_| error("RAG_CONFIG", "RAG 초기화가 5초 안에 끝나지 않음(embedding·answer provider나 DB 응답을 확인)"))?
                .map_err(|failure| error("RAG_CONFIG", &format!("RAG 설정 오류: {failure}")))?;
        infrastructure.rag = Some(engine);
        infrastructure.rag_client_index = client_index;
    }

    #[cfg(feature = "external-brokers")]
    let mut broker_worker = if let Some(broker_config) = config.broker {
        if broker_config.declared_queues().any(|queue| !facts_declare_message_queue(&facts, queue)) {
            return Err(error("BROKER_CAPABILITY", "broker route는 배포에 선언된 messages.<queue> capability여야 함"));
        }
        Some(
            brokers::Worker::start(broker_config, db_url.clone(), config.schema.clone())
                .await
                .map_err(|reason| error("BROKER_CONFIG", &format!("broker 설정 오류: {reason}")))?,
        )
    } else {
        None
    };
    #[cfg(not(feature = "external-brokers"))]
    let mut broker_worker: Option<brokers::Worker> = None;
    let deployment = spike_v6_transport::server::DeploymentFence::new(config.schema.clone(), spike_v1_fixture::digest(&facts))
        .map_err(|_| error("SCHEMA_CONTEXT", "배포 fence 설정 실패"))?;
    sqlgen::try_set_schema(&config.schema).map_err(|_| error("SCHEMA_CONTEXT", "프로세스당 한 schema만 실행할 수 있음"))?;
    // The issuer and audience of built-in account tokens: `auth`'s own unless `accounts.issuer` gives the accounts a namespace of their own.
    let (issuer_name, audience_name, schema_name) =
        (idp_config::accounts_issuer(&config).to_owned(), idp_config::accounts_audience(&config), config.schema.clone());
    let verifier = aip_auth::AuthenticatorImpl::new_explained(config.auth, db_url.clone(), config.schema)
        .await
        .map_err(|failure| error("AUTH_CONFIG", &format!("인증 설정 오류: {}", failure.reason)))?
        .with_resource_actor(&facts);
    // Built-in accounts wrap the unchanged verifier (login-session check, API keys) and serve the `/auth/*` routes.
    let auth: Arc<dyn spike_v6_transport::auth::Authenticator> = match &config.accounts {
        None => Arc::new(verifier),
        Some(accounts) => {
            let inputs = pg_accounts::Inputs {
                config: accounts,
                facts: &facts,
                schema: &schema_name,
                db_url: &db_url,
                id_wire: config.wire.id_wire(),
                issuer: &issuer_name,
                audience: &audience_name,
                broker: broker.clone(),
            };
            let built = pg_accounts::build(inputs, verifier).await?;
            infrastructure.credential_auth = Some(built.runtime);
            built.authenticator
        }
    };
    let enable_writes = config.workers.as_ref().is_some_and(|w| w.enable_writes);
    let enable_file_uploads = config.workers.as_ref().is_some_and(|w| w.enable_file_uploads);
    let extensions = config.workers.as_ref().map(read_extensions);
    let options =
        spike_v6_transport::server::ServerOptions { allowed_origins: config.allowed_origins, developer_diagnostics: config.developer_diagnostics };
    #[cfg(unix)]
    let mut termination =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).map_err(|_| error("SIGNAL_CONFIG", "종료 signal 등록 실패"))?;
    let mut server = spike_v6_transport::server::listen_with_infrastructure(
        facts.clone(),
        config.wire.id_wire(),
        config.listen,
        db_url,
        extensions,
        options,
        enable_writes,
        auth,
        Some(deployment),
        broker,
        enable_file_uploads,
        infrastructure,
    )
    .await
    .map_err(|e| server_start_error(&e))?;
    // The server is bound, so a warning can no longer turn into a refusal; it is written before the listening line so a reader that
    // stops at that line has already received it.
    preflight::emit_startup_warnings(&warnings);
    let event = json!({"ok":true,"event":"listening","address":server.address.to_string(),"fingerprint":spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts,config.wire.id_wire()),"idWire":config.wire.id_wire().label(),"authentication":"jwt-access-token"});
    if report(&event).is_err() {
        server.shutdown().await.map_err(|_| error("SERVER_STOP", "출력 실패 후 종료 실패"))?;
        #[cfg(feature = "external-brokers")]
        if let Some(worker) = broker_worker.as_mut() {
            worker.shutdown().await.map_err(|_| error("BROKER_STOP", "출력 실패 후 broker worker 종료 실패"))?;
        }
        return Err(error("OUTPUT_IO", "기동 결과 출력 실패"));
    }
    #[cfg(unix)]
    tokio::select! {result=tokio::signal::ctrl_c()=>{result.map_err(|_|error("SIGNAL_FAILED","종료 signal 실패"))?;spike_v6_transport::log_line!("{}", json!({"event":"stop_cause","cause":"SIGINT"}));server.shutdown().await.map_err(|_|error("SERVER_STOP","서버 종료 실패"))?;},_=termination.recv()=>{spike_v6_transport::log_line!("{}", json!({"event":"stop_cause","cause":"SIGTERM"}));server.shutdown().await.map_err(|_|error("SERVER_STOP","서버 종료 실패"))?;},result=server.wait()=>{result.map_err(|_|error("SERVER_FAILED","서버 실행 실패"))?;},result=async { match broker_worker.as_mut() { Some(worker)=>worker.wait().await, None=>std::future::pending().await } }=>{server.shutdown().await.map_err(|_|error("SERVER_STOP","broker 종료 후 서버 종료 실패"))?;result.map_err(|_|error("BROKER_FAILED","broker worker 실패"))?;return Err(error("BROKER_FAILED","broker worker가 예기치 않게 종료됨"));}}
    #[cfg(not(unix))]
    tokio::select! {result=tokio::signal::ctrl_c()=>{result.map_err(|_|error("SIGNAL_FAILED","종료 signal 실패"))?;server.shutdown().await.map_err(|_|error("SERVER_STOP","서버 종료 실패"))?;},result=server.wait()=>{result.map_err(|_|error("SERVER_FAILED","서버 실행 실패"))?;},result=async { match broker_worker.as_mut() { Some(worker)=>worker.wait().await, None=>std::future::pending().await } }=>{server.shutdown().await.map_err(|_|error("SERVER_STOP","broker 종료 후 서버 종료 실패"))?;result.map_err(|_|error("BROKER_FAILED","broker worker 실패"))?;return Err(error("BROKER_FAILED","broker worker가 예기치 않게 종료됨"));}}
    #[cfg(feature = "external-brokers")]
    if let Some(worker) = broker_worker.as_mut() {
        worker.shutdown().await.map_err(|_| error("BROKER_STOP", "broker worker bounded 종료 실패"))?;
    }
    Ok(json!({"ok":true,"event":"stopped"}))
}

#[cfg(feature = "external-brokers")]
fn facts_declare_message_queue(facts: &Value, queue: &str) -> bool {
    fn visit(value: &Value, key: &str) -> bool {
        match value {
            Value::Object(object) => {
                object.get("access").and_then(Value::as_object).is_some_and(|access| access.get(key) == Some(&Value::Bool(true)))
                    || object.values().any(|child| visit(child, key))
            }
            Value::Array(array) => array.iter().any(|child| visit(child, key)),
            _ => false,
        }
    }
    visit(facts, &format!("messages.{queue}"))
}

pub fn execute(command: Command) -> ExitCode {
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(_) => {
            output_error(&error("RUNTIME_START", "Rust runtime 기동 실패"));
            return ExitCode::FAILURE;
        }
    };
    // A pre-flight is a report: the document goes to stdout whether or not something blocks, and only the exit code differs.
    let report_command = matches!(command, Command::Preflight { .. });
    let result = runtime.block_on(run(command));
    if report_command
        && let Err(value) = &result
        && value["schema"] == preflight::SCHEMA
    {
        return match self::report(value) {
            Ok(()) | Err(_) => ExitCode::FAILURE,
        };
    }
    finish(result)
}

#[cfg(test)]
mod managed_config_tests {
    use super::*;
    use serde_json::json;

    fn config_error(text: &str) -> String {
        // Tests run in parallel and texts can have equal lengths, so a counter keeps each directory its own.
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir =
            std::env::temp_dir().join(format!("aip-config-error-{}-{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).expect("tmp dir");
        let file = dir.join("service.json");
        std::fs::write(&file, text).expect("write");
        let result = configuration(&file);
        std::fs::remove_dir_all(&dir).ok();
        let error = result.err().expect("the configuration is rejected");
        assert_eq!(error["ok"], false);
        error["message"].as_str().expect("message").to_string()
    }

    /// The reason of a rejected configuration names the key, so that the file can be repaired from the output.
    #[test]
    fn a_rejected_configuration_names_the_key_and_the_position() {
        let unknown = config_error("{\n\"schema\":\"app\",\n\"lissten\":\"127.0.0.1:1\"\n}");
        assert!(unknown.contains("unknown field `lissten`") && unknown.contains("listen"), "{unknown}");
        assert!(unknown.contains("줄 3"), "{unknown}");
        let missing = config_error("{\"auth\":{\"issuer\":\"i\",\"audience\":\"a\",\"jwks\":{\"kind\":\"file\",\"path\":\"j\"}}}");
        assert!(missing.contains("missing field `schema`"), "{missing}");
        let wrong_type = config_error("{\"schema\":5}");
        assert!(wrong_type.contains("invalid type: integer, expected a string"), "{wrong_type}");
        let broken = config_error("{\"schema\":\"app\"");
        assert!(broken.starts_with("제품 설정 형식 오류: EOF while parsing"), "{broken}");
    }

    /// The failed start is logged, and a configuration file may hold a secret: the offending value never appears.
    #[test]
    fn a_rejected_configuration_never_echoes_the_value() {
        let secret = "s3cr3t-VALUE-0123456789";
        for text in [
            format!("{{\"schema\":\"{secret}\",\"database_url_env\":7}}"),
            format!("{{\"schema\":\"app\",\"listen\":\"{secret}\"}}"),
            format!("{{\"schema\":\"app\",\"wire\":\"{secret}\"}}"),
            format!("{{\"schema\":\"app\",\"auth\":\"{secret}\"}}"),
            format!("{{\"schema\":\"app\",\"object_transfer_lifetime_ms\":\"{secret}\"}}"),
            format!("{{\"schema\":\"app\",\"object_transfer_lifetime_ms\":\"wrong, expected {secret}\"}}"),
            format!("{{\"schema\":\"app\",\"wire\":\"wrong, expected {secret}\"}}"),
        ] {
            let message = config_error(&text);
            assert!(!message.contains(secret), "{text}: {message}");
        }
    }

    fn parsed(extra: Value) -> Config {
        let mut config = json!({"schema": "aip_demo", "auth": {"issuer": "i", "audience": "a", "jwks": {"kind": "file", "path": "jwks.json"}}});
        config.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        parse_configuration(&config.to_string()).expect("the document parses")
    }

    fn rejection(extra: Value) -> Option<(String, String)> {
        validate_configuration(&parsed(extra))
            .err()
            .map(|e| (e["code"].as_str().unwrap_or("").to_owned(), e["message"].as_str().unwrap_or("").to_owned()))
    }

    /// FINAL-03: the rules a configuration must satisfy by itself run on an in-memory `Config`, with no file, database or feature build,
    /// so each rule is a one-line test and a new rule cannot hide behind the gate that happens to load the file.
    #[test]
    fn configuration_rules_run_on_an_in_memory_config() {
        assert_eq!(rejection(json!({})), None);
        for (extra, code) in [
            (json!({"schema": "demo"}), "BAD_SCHEMA"),
            (json!({"listen": "0.0.0.0:8080"}), "BAD_LISTEN"),
            (json!({"database_url_env": "DATABASE URL"}), "BAD_CONFIG"),
            (json!({"database_url_env": ""}), "BAD_CONFIG"),
            (json!({"migrate_database_url_env": "A=B"}), "BAD_CONFIG"),
            (json!({"database_adapter_env": ""}), "BAD_CONFIG"),
            (json!({"database_adapter": "oracle"}), "BAD_CONFIG"),
            (json!({"multipart_file_ingress": true}), "FILE_CONFIG"),
            (json!({"allowed_origins": ["https://example.com/"]}), "BAD_ORIGIN"),
            (json!({"workers": {"directory": "w", "language": "node", "environment": {"STRIPE_API_KEY": "x"}}}), "WORKER_ENVIRONMENT"),
            (json!({"workers": {"directory": "w", "language": "node", "mongo": {"uri_env": "lower", "database": "d"}}}), "MONGO_CAPABILITY_CONFIG"),
            (
                json!({"workers": {"directory": "w", "language": "node", "redis": {"uri_env": "REDIS_URI", "prefixes": []}}}),
                "REDIS_CAPABILITY_CONFIG",
            ),
        ] {
            let found = rejection(extra.clone());
            assert_eq!(found.as_ref().map(|(code, _)| code.as_str()), Some(code), "{extra}: {found:?}");
        }
        // The lenient rule of the three database settings, and the stricter one of the names the workers read.
        assert!(plain_env_name("my_Url1") && !plain_env_name("") && !plain_env_name("a-b"));
        assert!(valid_env_name("MONGO_URI") && !valid_env_name("my_Url1"));
    }

    /// The two spellings of the strict environment-variable-name rule accepted the same set; this pins the set the merge kept.
    #[test]
    fn the_strict_env_name_rule_has_one_definition() {
        for (name, ok) in [("A", true), ("_A", true), ("A1_B", true), ("", false), ("1A", false), ("a", false), ("A-B", false), ("A B", false)] {
            assert_eq!(valid_env_name(name), ok, "{name}");
            assert_eq!(crate::secrets::valid_name(name), ok, "{name}");
        }
        assert!(valid_env_name(&"A".repeat(128)) && !valid_env_name(&"A".repeat(129)));
    }

    /// Relative file settings follow the configuration file; an absolute one stays where it is.
    #[test]
    fn relative_file_settings_follow_the_configuration_file() {
        let mut config = parsed(json!({
            "external_mapping": "mapping.json",
            "database_ca_file": "/etc/ssl/ca.pem",
            "workers": {"directory": "workers", "language": "node"}
        }));
        anchor_paths(&mut config, Path::new("/srv/app"));
        assert_eq!(config.external_mapping.as_deref(), Some(Path::new("/srv/app/mapping.json")));
        assert_eq!(config.database_ca_file.as_deref(), Some(Path::new("/etc/ssl/ca.pem")));
        assert_eq!(config.workers.as_ref().map(|w| w.directory.as_path()), Some(Path::new("/srv/app/workers")));
        assert!(matches!(&config.auth.jwks, aip_auth::JwksSource::File { path } if path == Path::new("/srv/app/jwks.json")));
    }

    #[test]
    fn empty_jwks_file_path_is_not_replaced_with_the_config_directory() {
        let mut config = parsed(json!({
            "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":""}}
        }));
        anchor_paths(&mut config, Path::new("/srv/app"));
        assert!(matches!(&config.auth.jwks, aip_auth::JwksSource::File { path } if path.as_os_str().is_empty()));
        assert!(config.auth.validate_shape().is_err());
    }

    #[test]
    fn json_reasons_keep_structure_and_drop_values() {
        assert_eq!(redact_json_reason("invalid type: string \"abc\", expected u64 at line 1 column 9"), "invalid type: string, expected u64");
        assert_eq!(
            redact_json_reason("invalid value: string \"abc\", expected a socket address at line 1 column 9"),
            "invalid value: string, expected a socket address"
        );
        assert_eq!(
            redact_json_reason("invalid type: string \"wrong, expected PRIVATE_VALUE\", expected u64 at line 1 column 9"),
            "invalid type: string, expected u64"
        );
        assert_eq!(
            redact_json_reason("unknown variant `wrong, expected PRIVATE_VALUE`, expected `safe` or `decimal` at line 1 column 9"),
            "unknown variant, expected `safe` or `decimal`"
        );
        assert_eq!(redact_json_reason("missing field `schema` at line 1 column 2"), "missing field `schema`");
        assert_eq!(redact_json_reason("invalid socket address syntax at line 2 column 5"), "a value is not accepted");
    }

    #[tokio::test]
    async fn configured_answered_status_retry_is_strict_and_fences_only_opted_policy() {
        let base=|extra: Value| {
            let mut value=json!({"name":"fixed","url":"http://127.0.0.1:9","method":"POST","timeout_ms":1000,"max_request_bytes":1024,"max_response_bytes":1024,"allow_loopback":true,"dns_refresh_seconds":0});
            value.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            serde_json::from_value::<IntegrationConfig>(value)
        };
        let old=base(json!({})).unwrap();
        let selected=base(json!({"retry":{"statuses":[503,429],"honor_retry_after":true}})).unwrap();
        let reordered=base(json!({"retry":{"statuses":[429,503],"honor_retry_after":true}})).unwrap();
        let different=base(json!({"retry":{"statuses":[429]}})).unwrap();
        let old_broker=build_broker(&[old]).await.unwrap().unwrap();
        let broker=build_broker(&[selected]).await.unwrap().unwrap();
        let reordered=build_broker(&[reordered]).await.unwrap().unwrap();
        let different=build_broker(&[different]).await.unwrap().unwrap();
        assert_ne!(old_broker.fingerprint(),broker.fingerprint());
        assert_eq!(broker.fingerprint(),reordered.fingerprint());
        assert_ne!(broker.fingerprint(),different.fingerprint());
        for retry in [json!(null),json!({"statuses":[429],"honor_retry_after":null}),json!({"statuses":[429],"extra":true})] {
            assert!(base(json!({"retry":retry})).is_err());
        }
        for retry in [json!({"statuses":[]}),json!({"statuses":[429,429]}),json!({"statuses":[200]})] {
            assert!(integration_shape_problem(&base(json!({"retry":retry})).unwrap()).is_some());
        }
        assert!(integration_shape_problem(&base(json!({"method":"GET","query_params":["q"],"retry":{"statuses":[429]}})).unwrap()).is_some());
        assert!(integration_shape_problem(&base(json!({"retry":{"statuses":[429]},"stream":{"format":"sse","max_frame_bytes":1024,"max_frames":2,"timeout_ms":2000}})).unwrap()).is_some());
    }

    #[tokio::test]
    async fn outbound_rate_limits_are_validated_and_reach_the_broker_without_changing_its_fingerprint() {
        let base = |extra: Value| -> IntegrationConfig {
            let mut config = json!({"name":"crm","url":"http://127.0.0.1:9/hook","method":"POST","timeout_ms":1000,"max_request_bytes":1024,
                "max_response_bytes":1024,"allow_loopback":true});
            config.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            serde_json::from_value(config).unwrap()
        };
        let problem =
            |extra: Value| validate_integrations_shape(&[base(extra)]).err().map(|value| value["message"].as_str().unwrap_or_default().to_owned());
        assert!(problem(json!({"rate_limit":{"limit":100,"window_ms":60000,"burst":10}})).is_none());
        assert!(problem(json!({"rate_limit":{"limit":100,"window_ms":60000,"burst":10,"burst_window_ms":500},"principal_rate_limit":{"limit":5,"window_ms":1000}})).is_none());
        for (bad, field) in [
            (json!({"rate_limit":{"limit":0,"window_ms":1000}}), "rate_limit.limit"),
            (json!({"rate_limit":{"limit":1000001,"window_ms":1000}}), "rate_limit.limit"),
            (json!({"rate_limit":{"limit":1,"window_ms":99}}), "rate_limit.window_ms"),
            (json!({"principal_rate_limit":{"limit":1,"window_ms":86400001}}), "principal_rate_limit.window_ms"),
            (json!({"rate_limit":{"limit":10,"window_ms":1000,"burst_window_ms":500}}), "burst_window_ms"),
            (json!({"rate_limit":{"limit":10,"window_ms":1000,"burst":11}}), "rate_limit.burst"),
            (json!({"rate_limit":{"limit":10,"window_ms":1000,"burst":2,"burst_window_ms":2000}}), "rate_limit.burst"),
            (json!({"principal_rate_limit":{"limit":10,"window_ms":1000,"burst":0}}), "principal_rate_limit.burst"),
        ] {
            let message = problem(bad.clone()).unwrap_or_else(|| panic!("accepted {bad}"));
            assert!(message.contains(field) && !message.contains("127.0.0.1"), "{bad}: {message}");
        }
        // Unknown spellings are refused when the file is read, like every other integration setting.
        assert!(
            serde_json::from_value::<IntegrationConfig>(json!({"name":"crm","url":"u","method":"POST","timeout_ms":1,"max_request_bytes":1,
            "max_response_bytes":1,"rate_limit":{"limit":1,"window_ms":1000,"per":"minute"}}))
            .is_err()
        );
        let plain = build_broker(&[base(json!({}))]).await.unwrap().unwrap();
        let limited =
            build_broker(&[base(json!({"rate_limit":{"limit":3,"window_ms":60000,"burst":1},"principal_rate_limit":{"limit":1,"window_ms":1000}}))])
                .await
                .unwrap()
                .unwrap();
        assert!(!plain.has_egress_limits());
        assert!(limited.has_egress_limits(), "the server must then install a shared counter before it serves");
        assert_eq!(plain.fingerprint(), limited.fingerprint());
    }

    #[test]
    fn an_integration_error_names_the_setting_and_never_the_url() {
        let item = |name: &str, timeout_ms: u64| IntegrationConfig {
            name: name.to_string(),
            url: "https://user:pass@api.example/hook?token=hunter2".to_string(),
            method: "POST".to_string(),
            timeout_ms,
            max_request_bytes: 1024,
            max_response_bytes: 1024,
            secret_header_env: None,
            allow_loopback: false,
            allow_private_networks: false,
            circuit_breaker: None,
            rate_limit: None,
            principal_rate_limit: None,
            oauth2: None,
            user_oauth: None,
            query_params: Vec::new(),
            secret_query_env: None,
            dns_refresh_seconds: 300,
            status_lookup: None,
            retry: None,
            stream: None,
        };
        let mut slow_refresh = item("crm", 1000);
        slow_refresh.dns_refresh_seconds = 86_401;
        assert!(validate_integrations_shape(&[slow_refresh]).unwrap_err()["message"].as_str().unwrap().contains("dns_refresh_seconds"));
        let mut disabled = item("crm", 1000);
        disabled.dns_refresh_seconds = 0;
        assert!(validate_integrations_shape(&[disabled]).is_ok());
        let error = validate_integrations_shape(&[item("crm", 90_000)]).unwrap_err();
        let message = error["message"].as_str().expect("message");
        assert!(message.contains("'crm'") && message.contains("timeout_ms") && message.contains("90000"), "{message}");
        assert!(!message.contains("hunter2") && !message.contains("user:pass"), "{message}");
        let error = validate_integrations_shape(&[item("bad name", 1000)]).unwrap_err();
        assert!(error["message"].as_str().expect("message").contains("name은"), "{error}");
        assert!(validate_integrations_shape(&[item("crm", 1000)]).is_ok());
        // A query-string endpoint is a GET endpoint, and its secret names an environment variable.
        let mut query = item("crm", 1000);
        query.query_params = vec!["q".into()];
        let message = validate_integrations_shape(&[query]).unwrap_err()["message"].as_str().unwrap().to_string();
        assert!(message.contains("GET"), "{message}");
        let mut secret = item("crm", 1000);
        secret.method = "GET".into();
        secret.secret_query_env = Some(SecretHeaderEnv { name: "key".into(), env: "lower".into() });
        let message = validate_integrations_shape(&[secret]).unwrap_err()["message"].as_str().unwrap().to_string();
        assert!(message.contains("secret_query_env"), "{message}");
    }

    #[test]
    fn integration_preflight_refuses_ambiguous_names_and_query_configuration() {
        let item = || {
            serde_json::from_value::<IntegrationConfig>(json!({
                "name":"fixture", "url":"https://api.example.test/data", "method":"GET",
                "timeout_ms":1000, "max_request_bytes":1024, "max_response_bytes":1024
            }))
            .unwrap()
        };
        assert!(validate_integrations_shape(&[item()]).is_ok());
        assert!(validate_integrations_shape(&[item(), item()]).is_err());
        let mut duplicate = item();
        duplicate.query_params = vec!["page".into(), "page".into()];
        assert!(validate_integrations_shape(&[duplicate]).is_err());
        let mut method = item();
        method.method = "get".into();
        assert!(validate_integrations_shape(&[method]).is_err());
        let mut query = item();
        query.query_params = vec!["page".into()];
        query.secret_query_env = Some(SecretHeaderEnv { name: "page".into(), env: "FIXTURE_KEY".into() });
        assert!(validate_integrations_shape(&[query]).is_err());
    }

    #[test]
    fn a_model_needs_its_own_sse_stream_integration_and_sane_limits() {
        let integration = |name: &str, format: Option<IntegrationStreamFormat>| IntegrationConfig {
            name: name.into(),
            url: "https://api.example/v1/chat".into(),
            method: "POST".into(),
            timeout_ms: 2000,
            max_request_bytes: 1024,
            max_response_bytes: 1024 * 1024,
            secret_header_env: None,
            allow_loopback: false,
            allow_private_networks: false,
            circuit_breaker: None,
            rate_limit: None,
            principal_rate_limit: None,
            oauth2: None,
            user_oauth: None,
            query_params: Vec::new(),
            secret_query_env: None,
            dns_refresh_seconds: 300,
            status_lookup: None,
            retry: None,
            stream: format.map(|format| IntegrationStreamConfig { format, max_frame_bytes: 4096, max_frames: 1000, timeout_ms: 60_000 }),
        };
        let model = |name: &str, integration: &str| ModelServiceConfig {
            name: name.into(),
            integration: integration.into(),
            provider_model: "m-1".into(),
            max_input_bytes: 4096,
            max_output_tokens: 256,
            allow_system_messages: false,
            budget: Some(ModelBudgetConfig { tokens: 10_000, window_seconds: 3600 }),
        };
        let sse = vec![integration("llm", Some(IntegrationStreamFormat::Sse)), integration("llm2", Some(IntegrationStreamFormat::Sse))];
        assert!(validate_models_shape(&[model("a", "llm")], &sse).is_ok());
        assert!(validate_models_shape(&[model("a", "llm"), model("b", "llm2")], &sse).is_ok());
        for (case, models, integrations) in [
            ("two models share a credential", vec![model("a", "llm"), model("b", "llm")], sse.iter().collect::<Vec<_>>()),
            ("duplicate name", vec![model("a", "llm"), model("a", "llm2")], sse.iter().collect()),
            ("unknown integration", vec![model("a", "missing")], sse.iter().collect()),
        ] {
            let integrations: Vec<IntegrationConfig> =
                integrations.into_iter().map(|i| integration(&i.name, Some(IntegrationStreamFormat::Sse))).collect();
            assert!(validate_models_shape(&models, &integrations).is_err(), "{case}");
        }
        assert!(
            validate_models_shape(&[model("a", "llm")], &[integration("llm", Some(IntegrationStreamFormat::Ndjson))]).is_err(),
            "ndjson is not a chat stream"
        );
        assert!(validate_models_shape(&[model("a", "llm")], &[integration("llm", None)]).is_err(), "a fixed integration is not a stream");
        let mut tiny_budget = model("a", "llm");
        tiny_budget.budget = Some(ModelBudgetConfig { tokens: 100, window_seconds: 3600 });
        assert!(validate_models_shape(&[tiny_budget], &sse).is_err(), "one call must fit the budget");
        let mut fast_window = model("a", "llm");
        fast_window.budget = Some(ModelBudgetConfig { tokens: 10_000, window_seconds: 5 });
        assert!(validate_models_shape(&[fast_window], &sse).is_err());
        let mut zero_input = model("a", "llm");
        zero_input.max_input_bytes = 0;
        assert!(validate_models_shape(&[zero_input], &sse).is_err());
        assert!(
            serde_json::from_value::<ModelServiceConfig>(json!({
                "name":"a","integration":"llm","provider_model":"m","max_input_bytes":10,"max_output_tokens":5,"api_key":"nope"
            }))
            .is_err()
        );
    }

    #[test]
    fn a_streaming_integration_has_its_own_bounded_limits() {
        let stream = |frame_bytes: usize, frames: usize, timeout_ms: u64| IntegrationConfig {
            name: "chat".into(),
            url: "https://api.example/v1/chat".into(),
            method: "POST".into(),
            timeout_ms: 2000,
            max_request_bytes: 1024,
            max_response_bytes: 8 * 1024 * 1024,
            secret_header_env: None,
            allow_loopback: false,
            allow_private_networks: false,
            circuit_breaker: None,
            rate_limit: None,
            principal_rate_limit: None,
            oauth2: None,
            user_oauth: None,
            query_params: Vec::new(),
            secret_query_env: None,
            dns_refresh_seconds: 300,
            status_lookup: None,
            retry: None,
            stream: Some(IntegrationStreamConfig {
                format: IntegrationStreamFormat::Sse,
                max_frame_bytes: frame_bytes,
                max_frames: frames,
                timeout_ms,
            }),
        };
        assert!(validate_integrations_shape(&[stream(4096, 10_000, 120_000)]).is_ok(), "a stream may hold more bytes than a fixed reply");
        for (case, item, expected) in [
            ("frame bytes zero", stream(0, 10, 5000), "max_frame_bytes"),
            ("frame over total", stream(9 * 1024 * 1024, 10, 5000), "max_frame_bytes"),
            ("frames zero", stream(4096, 0, 5000), "max_frames"),
            ("frames over ceiling", stream(4096, aip_execution::integrations::MAX_STREAM_FRAMES + 1, 5000), "max_frames"),
            ("deadline below connect timeout", stream(4096, 10, 1000), "stream.timeout_ms"),
            ("deadline over ceiling", stream(4096, 10, 601_000), "stream.timeout_ms"),
        ] {
            let message = validate_integrations_shape(&[item]).unwrap_err()["message"].as_str().unwrap().to_string();
            assert!(message.contains(expected), "{case}: {message}");
        }
        let mut fixed_too_big = stream(4096, 10, 5000);
        fixed_too_big.stream = None;
        assert!(validate_integrations_shape(&[fixed_too_big]).is_err(), "only a stream may exceed the fixed-reply cap");
        let mut with_query = stream(4096, 10, 5000);
        with_query.method = "GET".into();
        with_query.query_params = vec!["q".into()];
        assert!(validate_integrations_shape(&[with_query]).is_err());
        assert!(
            serde_json::from_value::<IntegrationConfig>(json!({
                "name":"chat","url":"https://api.example/x","method":"POST","timeout_ms":1000,"max_request_bytes":10,"max_response_bytes":10,
                "stream":{"format":"sse","max_frame_bytes":5,"max_frames":2,"timeout_ms":2000,"extra":1}
            }))
            .is_err()
        );
    }

    #[test]
    fn server_infrastructure_accepts_explicit_backends_and_runtime_overrides() {
        let value = json!({
            "schema":"aip_test",
            "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
            "static_mounts":[{"prefix":"/media","directory":"./public","access":"public"}],
            "file_mounts":[{"prefix":"/reports","bucket":"reports"}],
            "objects":{"kind":"local","directory":"./objects","max_bytes":1073741824},
            "realtime":{"enabled":true,"max_connections":12,"max_lifetime_ms":60000,"heartbeat_ms":1000,"poll_ms":100,"query_poll_ms":2000},
            "messaging":{"enabled":true},
            "workers":{"directory":"extensions","language":"python","runtime_executable":"./.venv/bin/python","environment":{"PYTHONPATH":"./plugins"},"isolation":"auto"}
        });
        assert!(serde_json::from_value::<Config>(value).is_ok(), "explicit infrastructure configuration must be supported");
    }

    #[test]
    fn the_read_subscription_poll_defaults_to_five_seconds_and_is_configurable_and_bounded() {
        let build = |realtime: serde_json::Value| {
            let config: Config = serde_json::from_value(json!({
                "schema":"aip_test",
                "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
                "realtime":realtime
            }))
            .unwrap();
            infrastructure::build(&config)
        };
        assert_eq!(build(json!({})).unwrap().realtime.query_poll_interval, std::time::Duration::from_secs(5));
        assert_eq!(build(json!({"query_poll_ms":2000})).unwrap().realtime.query_poll_interval, std::time::Duration::from_secs(2));
        assert_eq!(build(json!({"query_poll_ms":0})).err().unwrap()["code"], "INFRASTRUCTURE_CONFIG");
        assert_eq!(build(json!({"query_poll_ms":3_600_001})).err().unwrap()["code"], "INFRASTRUCTURE_CONFIG");
    }

    #[test]
    fn the_socketio_endpoint_is_off_unless_configured_and_its_limits_are_bounded() {
        let build = |socketio: Option<serde_json::Value>| {
            let mut value = json!({
                "schema":"aip_test",
                "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}}
            });
            if let Some(socketio) = socketio {
                value["socketio"] = socketio;
            }
            let config: Config = serde_json::from_value(value).unwrap();
            infrastructure::build(&config)
        };
        assert!(build(None).unwrap().socketio.is_none());
        assert!(build(Some(json!({"enabled":false}))).unwrap().socketio.is_none());
        let defaults = build(Some(json!({}))).unwrap().socketio.expect("an empty object turns it on with the defaults");
        assert_eq!(defaults.max_packet_bytes, 512 * 1024);
        let tuned = build(Some(
            json!({"max_packet_bytes":65536,"ping_interval_ms":10000,"ping_timeout_ms":5000,"connect_timeout_ms":3000,"max_lifetime_ms":3600000}),
        ))
        .unwrap()
        .socketio
        .unwrap();
        assert_eq!(
            (
                tuned.max_packet_bytes,
                tuned.ping_interval.as_secs(),
                tuned.ping_timeout.as_secs(),
                tuned.connect_timeout.as_secs(),
                tuned.max_lifetime.as_secs()
            ),
            (65536, 10, 5, 3, 3600)
        );
        for bad in [
            json!({"max_packet_bytes":10}),
            json!({"max_packet_bytes":67108864}),
            json!({"ping_interval_ms":0}),
            json!({"connect_timeout_ms":120000}),
        ] {
            assert_eq!(build(Some(bad.clone())).err().unwrap()["code"], "INFRASTRUCTURE_CONFIG", "{bad}");
        }
        assert!(
            serde_json::from_value::<Config>(json!({
                "schema":"aip_test",
                "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
                "socketio":{"unknown_limit":1}
            }))
            .is_err()
        );
    }

    #[test]
    fn managed_file_mount_config_is_built_and_rejects_reserved_routes() {
        let config: Config = serde_json::from_value(json!({
            "schema":"aip_test",
            "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
            "file_mounts":[{"prefix":"/reports","bucket":"reports"}]
        }))
        .unwrap();
        let built = infrastructure::build(&config).unwrap();
        assert_eq!(built.file_mounts.len(), 1);
        assert_eq!(built.file_mounts[0].prefix, "/reports");
        assert_eq!(built.file_mounts[0].bucket, "reports");

        let reserved: Config = serde_json::from_value(json!({
            "schema":"aip_test",
            "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
            "file_mounts":[{"prefix":"/files","bucket":"reports"}]
        }))
        .unwrap();
        assert_eq!(infrastructure::build(&reserved).err().unwrap()["code"], "INFRASTRUCTURE_CONFIG");
    }

    #[test]
    fn db_pool_rate_limit_gcs_and_worker_cgroups_are_configurable() {
        let defaults: Config = serde_json::from_value(json!({
            "schema":"aip_test",
            "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}}
        }))
        .unwrap();
        let baseline = infrastructure::build(&defaults).unwrap();
        assert_eq!(baseline.db_pool, spike_v6_transport::pool::PoolOptions::default());
        // A service that says nothing about rate limiting still gets one (O-05); only an explicit null opts out.
        let default_limit = baseline.rate_limit.expect("rate limiting is on by default");
        assert_eq!((default_limit.limit, default_limit.window), (600, std::time::Duration::from_secs(60)));
        let opted_out: Config = serde_json::from_value(json!({
            "schema":"aip_test",
            "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
            "rate_limit":null
        }))
        .unwrap();
        assert!(infrastructure::build(&opted_out).unwrap().rate_limit.is_none());

        let access_env = format!("AIP_TEST_GCS_ACCESS_{}", std::process::id());
        let secret_env = format!("AIP_TEST_GCS_SECRET_{}", std::process::id());
        let config: Config = serde_json::from_value(json!({
            "schema":"aip_test",
            "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
            "db_pool":{"max_size":24,"acquire_timeout_ms":3500,"idle_timeout_ms":120000},
            "rate_limit":{"limit":70,"window_ms":60000},
            "objects":{"kind":"gcs_hmac","bucket":"reports","access_key_env":access_env,"secret_key_env":secret_env},
            "workers":{
                "directory":"extensions",
                "language":"python",
                "cgroup_root":"/sys/fs/cgroup/aip-workers",
                "resource_limits":{"memory_bytes":67108864,"pids_max":16,"cpu_quota_micros":50000,"cpu_period_micros":100000}
            }
        }))
        .unwrap();
        let built = infrastructure::build_with_environment(&config, &|name| match name {
            n if n == access_env => Some("test-access-id".to_owned()),
            n if n == secret_env => Some("test-secret-key".to_owned()),
            _ => None,
        })
        .unwrap();
        assert_eq!(built.db_pool.max_size, 24);
        assert_eq!(built.db_pool.acquire_timeout, std::time::Duration::from_millis(3500));
        assert_eq!(built.db_pool.idle_timeout, std::time::Duration::from_millis(120000));
        assert_eq!(built.rate_limit.unwrap().limit, 70);
        assert!(matches!(built.objects, Some(spike_v6_transport::infrastructure::ObjectStorage::GcsHmac(_))));
        assert_eq!(built.worker_launch.cgroup_root.as_deref(), Some(std::path::Path::new("/sys/fs/cgroup/aip-workers")));
        let resource_limits = built.worker_launch.resource_limits.unwrap();
        assert_eq!(resource_limits.memory_bytes, 67108864);
        assert_eq!(resource_limits.pids_max, 16);
        assert_eq!(resource_limits.cpu_quota_micros, 50000);
        assert_eq!(resource_limits.cpu_period_micros, 100000);
    }

    #[test]
    fn invalid_db_pool_rate_limit_and_unpaired_cgroup_settings_are_rejected() {
        for invalid in [
            json!({"db_pool":{"max_size":0}}),
            json!({"db_pool":{"acquire_timeout_ms":30001}}),
            json!({"rate_limit":{"limit":0,"window_ms":1000}}),
            json!({"workers":{"directory":"extensions","language":"python","cgroup_root":"/sys/fs/cgroup/aip-workers"}}),
            json!({"workers":{"directory":"extensions","language":"python","resource_limits":{"memory_bytes":64,"pids_max":1,"cpu_quota_micros":1,"cpu_period_micros":1}}}),
        ] {
            let mut value = json!({
                "schema":"aip_test",
                "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}}
            });
            for (key, field) in invalid.as_object().unwrap() {
                value[key] = field.clone();
            }
            let config: Config = serde_json::from_value(value).unwrap();
            assert_eq!(infrastructure::build(&config).err().unwrap()["code"], "INFRASTRUCTURE_CONFIG");
        }
    }

    #[test]
    fn s3_owner_quota_defaults_match_local_objects_and_zero_or_unbounded_values_are_rejected() {
        let build = |objects: Value| {
            let config: Config = serde_json::from_value(json!({
                "schema":"aip_test",
                "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
                "objects":objects
            }))
            .unwrap();
            infrastructure::build_with_environment(&config, &|_| Some("secret".to_owned()))
        };
        let s3 = |extra: Value| {
            let mut value = json!({"kind":"s3","endpoint":"https://objects.example.test","bucket":"b","region":"us-east-1","access_key_env":"A","secret_key_env":"S"});
            for (key, field) in extra.as_object().unwrap() {
                value[key] = field.clone();
            }
            value
        };
        let Some(spike_v6_transport::infrastructure::ObjectStorage::S3(store)) = build(s3(json!({}))).unwrap().objects else { panic!("S3 storage") };
        assert_eq!(store.owner_quota(), (10 * 1024 * 1024 * 1024, 1000), "same defaults as local object storage");
        let Some(spike_v6_transport::infrastructure::ObjectStorage::S3(store)) =
            build(s3(json!({"max_total_bytes":1048576,"max_objects":7}))).unwrap().objects
        else {
            panic!("S3 storage")
        };
        assert_eq!(store.owner_quota(), (1048576, 7));
        for invalid in [json!({"max_total_bytes":0}), json!({"max_objects":0}), json!({"max_objects":100001}), json!({"max_total_bytes":u64::MAX})] {
            assert_eq!(build(s3(invalid)).err().unwrap()["code"], "INFRASTRUCTURE_CONFIG");
        }
        let gcs = build(json!({"kind":"gcs_hmac","bucket":"b","access_key_env":"A","secret_key_env":"S","max_total_bytes":0}));
        assert_eq!(gcs.err().unwrap()["code"], "INFRASTRUCTURE_CONFIG");
    }

    #[test]
    fn object_bucket_scan_is_off_by_default_and_its_cost_bounds_are_validated() {
        let build = |objects: Value| {
            let config: Config = serde_json::from_value(json!({
                "schema":"aip_test",
                "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
                "objects":objects
            }))
            .unwrap();
            infrastructure::build_with_environment(&config, &|_| Some("secret".to_owned()))
        };
        let s3 = |extra: Value| {
            let mut value = json!({"kind":"s3","endpoint":"https://objects.example.test","bucket":"b","region":"us-east-1","access_key_env":"A","secret_key_env":"S"});
            for (key, field) in extra.as_object().unwrap() {
                value[key] = field.clone();
            }
            value
        };
        assert_eq!(build(s3(json!({}))).unwrap().object_scan, None, "a billed request is never made unless asked for");
        assert_eq!(
            build(s3(json!({"scan_page_keys":1000,"scan_max_pages_per_tick":100}))).unwrap().object_scan,
            None,
            "bounds alone do not enable it"
        );
        let scan = build(s3(json!({"scan_interval_secs":3600}))).unwrap().object_scan.unwrap();
        assert_eq!(
            (scan.interval.as_secs(), scan.page_keys, scan.max_pages_per_tick, scan.lease.as_secs()),
            (3600, 250, 4, 300),
            "defaults: 250 keys a page, 4 pages a tick, 5 minute lease"
        );
        let gcs = build(
            json!({"kind":"gcs_hmac","bucket":"b","access_key_env":"A","secret_key_env":"S","scan_interval_secs":60,"scan_page_keys":1000,"scan_max_pages_per_tick":1}),
        );
        let scan = gcs.unwrap().object_scan.unwrap();
        assert_eq!((scan.interval.as_secs(), scan.page_keys, scan.max_pages_per_tick), (60, 1000, 1));
        for invalid in [
            json!({"scan_interval_secs":59}),
            json!({"scan_interval_secs":604801}),
            json!({"scan_interval_secs":3600,"scan_page_keys":0}),
            json!({"scan_interval_secs":3600,"scan_page_keys":1001}),
            json!({"scan_interval_secs":3600,"scan_max_pages_per_tick":0}),
            json!({"scan_interval_secs":3600,"scan_max_pages_per_tick":101}),
            json!({"scan_interval_secs":3600,"scan_lease_secs":0}),
        ] {
            assert_eq!(build(s3(invalid.clone())).err().unwrap()["code"], "INFRASTRUCTURE_CONFIG", "{invalid}");
        }
        let local = serde_json::from_value::<Config>(json!({
            "schema":"aip_test",
            "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
            "objects":{"kind":"local","directory":"/tmp/x","scan_interval_secs":60}
        }));
        assert!(local.is_err(), "local storage has no bucket to list");
    }

    #[test]
    fn retention_defaults_keep_unhandled_history_and_out_of_range_days_are_rejected() {
        let build = |retention: Option<Value>| {
            let mut value = json!({
                "schema":"aip_test",
                "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}}
            });
            if let Some(retention) = retention {
                value["retention"] = retention;
            }
            infrastructure::build(&serde_json::from_value::<Config>(value).unwrap())
        };
        let defaults = build(None).unwrap().retention;
        assert_eq!((defaults.outbox_dispatched_days, defaults.outbox_unhandled_days, defaults.events_days), (30, None, None));
        let custom = build(Some(json!({"outbox_dispatched_days":7,"outbox_unhandled_days":14,"events_days":90}))).unwrap().retention;
        assert_eq!((custom.outbox_dispatched_days, custom.outbox_unhandled_days, custom.events_days), (7, Some(14), Some(90)));
        for invalid in [
            json!({"outbox_dispatched_days":0}),
            json!({"outbox_unhandled_days":0}),
            json!({"events_days":3651}),
            json!({"outbox_dispatched_days":3651}),
        ] {
            assert_eq!(build(Some(invalid)).err().unwrap()["code"], "INFRASTRUCTURE_CONFIG");
        }
        assert!(
            serde_json::from_value::<Config>(json!({
                "schema":"aip_test",
                "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
                "retention":{"unknown":1}
            }))
            .is_err()
        );
    }

    #[test]
    fn resource_limit_overrides_are_honored_and_zero_values_are_rejected() {
        let defaults: Config = serde_json::from_value(json!({
            "schema":"aip_test",
            "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}}
        }))
        .unwrap();
        let defaults = infrastructure::build(&defaults).unwrap();
        assert_eq!(defaults.resource_limits, spike_v6_transport::infrastructure::ResourceLimits::default());

        let config: Config = serde_json::from_value(json!({
            "schema":"aip_test",
            "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
            "limits":{"connections":20,"workers":3,"jobs":5,"uploads":2}
        }))
        .unwrap();
        let built = infrastructure::build(&config).unwrap();
        assert_eq!(built.resource_limits.connections, 20);
        assert_eq!(built.resource_limits.workers, 3);
        assert_eq!(built.resource_limits.jobs, 5);
        assert_eq!(built.resource_limits.uploads, 2);

        let partial: Config = serde_json::from_value(json!({
            "schema":"aip_test",
            "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
            "limits":{"jobs":5}
        }))
        .unwrap();
        let partial = infrastructure::build(&partial).unwrap();
        assert_eq!(
            partial.resource_limits,
            spike_v6_transport::infrastructure::ResourceLimits { jobs: 5, ..spike_v6_transport::infrastructure::ResourceLimits::default() }
        );
        let calls: Config = serde_json::from_value(json!({
            "schema":"aip_test",
            "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
            "limits":{"job_calls":500}
        }))
        .unwrap();
        assert_eq!(infrastructure::build(&calls).unwrap().resource_limits.job_calls, 500);
        assert_eq!(defaults.resource_limits.job_calls, 64, "a job keeps 64 ctx calls unless the operator raises it");
        let write_calls: Config = serde_json::from_value(json!({
            "schema":"aip_test",
            "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
            "limits":{"write_calls":120}
        }))
        .unwrap();
        let raised = infrastructure::build(&write_calls).unwrap();
        assert_eq!((raised.resource_limits.write_calls, raised.worker_launch.max_write_ctx_calls), (120, 120));
        assert_eq!(
            (defaults.resource_limits.write_calls, defaults.worker_launch.max_write_ctx_calls),
            (20, 20),
            "a write extension keeps 20 ctx calls unless the operator raises it"
        );
        let retained: Config = serde_json::from_value(json!({
            "schema":"aip_test",
            "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
            "limits":{"jobs_retained":250000}
        }))
        .unwrap();
        assert_eq!(infrastructure::build(&retained).unwrap().resource_limits.jobs_retained, 250_000);
        assert_eq!(defaults.resource_limits.jobs_retained, 10_000, "10,000 results per principal unless the operator raises it");
        let per_principal: Config = serde_json::from_value(json!({
            "schema":"aip_test",
            "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
            "limits":{"per_principal_realtime":1,"per_principal_workers":1,"per_principal_uploads":3}
        }))
        .unwrap();
        let per_principal = infrastructure::build(&per_principal).unwrap().resource_limits;
        assert_eq!((per_principal.per_principal_realtime, per_principal.per_principal_workers, per_principal.per_principal_uploads), (1, 1, 3));

        for invalid_limits in [
            json!({"connections":0}),
            json!({"workers":0}),
            json!({"jobs":0}),
            json!({"job_calls":0}),
            json!({"job_calls":2001}),
            json!({"write_calls":0}),
            json!({"write_calls":201}),
            json!({"jobs_retained":0}),
            json!({"jobs_retained":10_000_001}),
            json!({"uploads":0}),
            json!({"per_principal_realtime":0}),
            json!({"per_principal_workers":0}),
            json!({"per_principal_uploads":0}),
        ] {
            let invalid: Config = serde_json::from_value(json!({
                "schema":"aip_test",
                "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
                "limits":invalid_limits
            }))
            .unwrap();
            assert_eq!(infrastructure::build(&invalid).err().unwrap()["code"], "INFRASTRUCTURE_CONFIG");
        }
    }

    #[cfg(not(feature = "external-brokers"))]
    #[test]
    fn broker_config_is_rejected_when_the_feature_is_not_built() {
        let config: Config = serde_json::from_value(json!({
            "schema":"aip_test",
            "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
            "broker":{"providers":[],"outbound":[],"inbound":[]}
        }))
        .unwrap();
        let rejected = require_built_features(&config).unwrap_err();
        assert_eq!(rejected["code"], "BROKER_FEATURE_DISABLED");
    }

    #[cfg(not(feature = "mysql"))]
    #[test]
    fn mysql_config_is_rejected_when_the_feature_is_not_built() {
        for adapter in ["mysql", "mariadb"] {
            let config: Config = serde_json::from_value(json!({
                "schema": "aip_test",
                "auth": {"issuer": "https://issuer.example", "audience": "aip", "jwks": {"kind": "file", "path": "jwks.json"}},
                "database_adapter": adapter
            }))
            .unwrap();
            let rejected = require_built_features(&config).unwrap_err();
            assert_eq!(rejected["code"], "DB_ADAPTER_FEATURE_DISABLED");
        }
    }

    #[cfg(feature = "mysql")]
    #[test]
    fn mysql_feature_allows_catalog_and_runtime_gate_but_not_postgres_only_commands() {
        let config: Config = serde_json::from_value(json!({
            "schema": "aip_test",
            "auth": {"issuer": "https://issuer.example", "audience": "aip", "jwks": {"kind": "file", "path": "jwks.json"}},
            "database_adapter": "mysql"
        }))
        .unwrap();
        assert!(require_built_features_for_introspection(&config).is_ok());
        assert!(require_built_features_mode(&config, adapter::Surface::Runtime).is_ok());
        let rejected = require_built_features(&config).unwrap_err();
        assert_eq!(rejected["code"], "DB_ADAPTER_UNSUPPORTED");
        assert!(rejected["message"].as_str().unwrap().contains("adopt-external/principal/serve"));
    }

    #[cfg(not(feature = "mysql"))]
    #[test]
    fn mysql_scheme_in_url_is_rejected_when_the_feature_is_not_built() {
        let env_var = "TEST_AIP_DB_URL_REJECT_TEST";
        for url in ["mysql://baseline:synthetic-secret@127.0.0.1:23306/facereview", "mariadb://baseline:synthetic-secret@127.0.0.1:23306/facereview"]
        {
            unsafe { std::env::set_var(env_var, url) };
            let config: Config = serde_json::from_value(json!({
                "schema": "aip_test",
                "auth": {"issuer": "https://issuer.example", "audience": "aip", "jwks": {"kind": "file", "path": "jwks.json"}},
                "database_url_env": env_var
            }))
            .unwrap();
            let rejected = require_built_features(&config).unwrap_err();
            assert_eq!(rejected["code"], "DB_ADAPTER_FEATURE_DISABLED");
            assert!(!rejected.to_string().contains("synthetic-secret"));
        }
        unsafe { std::env::remove_var(env_var) };
    }

    #[cfg(not(feature = "mysql"))]
    #[test]
    fn mysql_env_adapter_is_rejected_when_the_feature_is_not_built() {
        let env_var = "TEST_AIP_DB_ADAPTER_ENV_TEST";
        for adapter in ["mysql", "mariadb"] {
            unsafe { std::env::set_var(env_var, adapter) };
            let config: Config = serde_json::from_value(json!({
                "schema": "aip_test",
                "auth": {"issuer": "https://issuer.example", "audience": "aip", "jwks": {"kind": "file", "path": "jwks.json"}},
                "database_adapter_env": env_var
            }))
            .unwrap();
            let rejected = require_built_features(&config).unwrap_err();
            assert_eq!(rejected["code"], "DB_ADAPTER_FEATURE_DISABLED");
        }
        unsafe { std::env::remove_var(env_var) };
    }

    #[test]
    fn database_scheme_distinguishes_keyword_dsns_from_urls_without_exposing_secrets() {
        for (raw, expected) in [
            ("host=127.0.0.1 port=5432 user=app password='mysql://secret' dbname=db", "postgres"),
            ("postgresql://app:secret@127.0.0.1/db", "postgresql"),
            ("mysql://app:secret@127.0.0.1/db", "mysql"),
            ("mariadb://app:secret@127.0.0.1/db", "mariadb"),
        ] {
            assert_eq!(adapter::database_scheme(raw).unwrap().as_deref(), Some(expected));
        }
        assert_eq!(adapter::database_scheme(" ").unwrap(), None);
        for raw in ["unknown-secret://host/db", "host='unterminated-secret", "not-a-dsn-secret"] {
            let err = adapter::database_scheme(raw).unwrap_err();
            assert_eq!(err["code"], "DB_CONFIG");
            assert!(!err.to_string().contains("secret"));
        }
    }

    #[test]
    fn keyword_postgres_runtime_cannot_be_routed_to_mysql_migration() {
        let runtime = "TEST_AIP_KEYWORD_RUNTIME_DSN";
        let migration = "TEST_AIP_KEYWORD_MIGRATION_DSN";
        unsafe {
            std::env::set_var(runtime, "host=127.0.0.1 user=app dbname=db password='mysql://secret'");
            std::env::set_var(migration, "mysql://app:secret@127.0.0.1/db");
        }
        let config: Config = serde_json::from_value(json!({
            "schema":"aip_test",
            "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
            "database_url_env":runtime,"migrate_database_url_env":migration
        }))
        .unwrap();
        let err = adapter::resolve(&config).unwrap_err();
        assert_eq!(err["code"], "DB_ADAPTER_MISMATCH");
        assert!(!err.to_string().contains("secret"));
        unsafe {
            std::env::remove_var(runtime);
            std::env::remove_var(migration);
        }
    }

    #[test]
    fn adapter_and_url_scheme_mismatch_is_rejected_without_leaking_secrets() {
        let env_var = "TEST_AIP_MISMATCH_URL_VAR";
        // Case 1: adapter is postgres, URL is mysql
        unsafe { std::env::set_var(env_var, "mysql://app_user:super_secret_pw@127.0.0.1:3306/app_db") };
        let config: Config = serde_json::from_value(json!({
            "schema": "aip_test",
            "auth": {"issuer": "https://issuer.example", "audience": "aip", "jwks": {"kind": "file", "path": "jwks.json"}},
            "database_adapter": "postgres",
            "database_url_env": env_var
        }))
        .unwrap();
        let err = adapter::resolve(&config).unwrap_err();
        assert_eq!(err["code"], "DB_ADAPTER_MISMATCH");
        assert!(!err.to_string().contains("super_secret_pw"));

        // Case 2: adapter is mysql, URL is postgres
        unsafe { std::env::set_var(env_var, "postgres://app_user:another_secret_pw@127.0.0.1:5432/app_db") };
        let config: Config = serde_json::from_value(json!({
            "schema": "aip_test",
            "auth": {"issuer": "https://issuer.example", "audience": "aip", "jwks": {"kind": "file", "path": "jwks.json"}},
            "database_adapter": "mysql",
            "database_url_env": env_var
        }))
        .unwrap();
        let err = adapter::resolve(&config).unwrap_err();
        assert_eq!(err["code"], "DB_ADAPTER_MISMATCH");
        assert!(!err.to_string().contains("another_secret_pw"));
        unsafe { std::env::remove_var(env_var) };
    }

    #[test]
    fn adapter_config_and_adapter_env_conflict_is_rejected() {
        let env_var = "TEST_AIP_CONFLICT_ADAPTER_VAR";
        unsafe { std::env::set_var(env_var, "mysql") };
        let config: Config = serde_json::from_value(json!({
            "schema": "aip_test",
            "auth": {"issuer": "https://issuer.example", "audience": "aip", "jwks": {"kind": "file", "path": "jwks.json"}},
            "database_adapter": "postgres",
            "database_adapter_env": env_var
        }))
        .unwrap();
        let err = adapter::resolve(&config).unwrap_err();
        assert_eq!(err["code"], "BAD_CONFIG");
        unsafe { std::env::remove_var(env_var) };
    }

    #[test]
    fn migrate_database_url_mismatch_with_adapter_or_runtime_is_rejected() {
        let rt_var = "TEST_AIP_RT_URL_VAR";
        let mig_var = "TEST_AIP_MIG_URL_VAR";

        // Case 1: runtime is postgres, migrate URL is mysql
        unsafe {
            std::env::set_var(rt_var, "postgres://app:rt_secret@127.0.0.1:5432/db");
            std::env::set_var(mig_var, "mysql://mig:mig_secret@127.0.0.1:3306/db");
        };
        let config: Config = serde_json::from_value(json!({
            "schema": "aip_test",
            "auth": {"issuer": "https://issuer.example", "audience": "aip", "jwks": {"kind": "file", "path": "jwks.json"}},
            "database_url_env": rt_var,
            "migrate_database_url_env": mig_var
        }))
        .unwrap();
        let err = adapter::resolve(&config).unwrap_err();
        assert_eq!(err["code"], "DB_ADAPTER_MISMATCH");
        assert!(!err.to_string().contains("mig_secret"));
        assert!(!err.to_string().contains("rt_secret"));

        // Case 2: adapter explicitly postgres, migrate URL is mysql
        let config_explicit_pg: Config = serde_json::from_value(json!({
            "schema": "aip_test",
            "auth": {"issuer": "https://issuer.example", "audience": "aip", "jwks": {"kind": "file", "path": "jwks.json"}},
            "database_adapter": "postgres",
            "database_url_env": rt_var,
            "migrate_database_url_env": mig_var
        }))
        .unwrap();
        let err_explicit = adapter::resolve(&config_explicit_pg).unwrap_err();
        assert_eq!(err_explicit["code"], "DB_ADAPTER_MISMATCH");

        unsafe {
            std::env::remove_var(rt_var);
            std::env::remove_var(mig_var);
        };
    }

    #[test]
    fn mysql_url_or_adapter_fails_closed_before_pg_connect() {
        let rt_var = "TEST_AIP_FAIL_CLOSED_URL_VAR";
        unsafe {
            std::env::set_var(rt_var, "mysql://app:secret123@127.0.0.1:3306/db");
        };
        let config: Config = serde_json::from_value(json!({
            "schema": "aip_test",
            "auth": {"issuer": "https://issuer.example", "audience": "aip", "jwks": {"kind": "file", "path": "jwks.json"}},
            "database_adapter": "mysql",
            "database_url_env": rt_var
        }))
        .unwrap();

        let err = require_built_features(&config).unwrap_err();
        #[cfg(not(feature = "mysql"))]
        assert_eq!(err["code"], "DB_ADAPTER_FEATURE_DISABLED");
        #[cfg(feature = "mysql")]
        assert_eq!(err["code"], "DB_ADAPTER_UNSUPPORTED");
        assert!(!err.to_string().contains("secret123"));

        unsafe {
            std::env::remove_var(rt_var);
        };
    }

    #[test]
    fn client_messaging_access_defaults_to_denied_and_can_be_enabled_separately() {
        let config: Config = serde_json::from_value(json!({
            "schema":"aip_test",
            "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
            "messaging":{"enabled":true}
        }))
        .unwrap();
        let built = infrastructure::build(&config).unwrap();
        assert!(built.messaging);
        assert!(!built.client_publish);
        assert!(!built.client_consume);

        let config: Config = serde_json::from_value(json!({
            "schema":"aip_test",
            "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
            "messaging":{"enabled":true,"client_publish":true}
        }))
        .unwrap();
        let built = infrastructure::build(&config).unwrap();
        assert!(built.client_publish);
        assert!(!built.client_consume);

        let config: Config = serde_json::from_value(json!({
            "schema":"aip_test",
            "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
            "messaging":{"enabled":true,"client_consume":true}
        }))
        .unwrap();
        let built = infrastructure::build(&config).unwrap();
        assert!(!built.client_publish);
        assert!(built.client_consume);
    }

    #[test]
    fn object_transfer_lifetime_defaults_and_overrides_are_applied_and_bounded() {
        use std::time::Duration;

        let defaults: Config = serde_json::from_value(json!({
            "schema":"aip_test",
            "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}}
        }))
        .unwrap();
        assert_eq!(defaults.object_transfer_lifetime_ms, 900_000);
        assert_eq!(infrastructure::build(&defaults).unwrap().object_transfer_lifetime, Duration::from_secs(900));

        let custom: Config = serde_json::from_value(json!({
            "schema":"aip_test",
            "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
            "object_transfer_lifetime_ms": 3000
        }))
        .unwrap();
        assert_eq!(infrastructure::build(&custom).unwrap().object_transfer_lifetime, Duration::from_secs(3));

        for invalid_ms in [0, 999, 86_400_001] {
            let invalid: Config = serde_json::from_value(json!({
                "schema":"aip_test",
                "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
                "object_transfer_lifetime_ms": invalid_ms
            }))
            .unwrap();
            assert_eq!(infrastructure::build(&invalid).err().unwrap()["code"], "INFRASTRUCTURE_CONFIG");
        }
    }

    #[test]
    fn old_worker_settings_keep_new_capabilities_disabled_by_default() {
        let workers: Workers = serde_json::from_value(json!({
            "directory": "extensions",
            "language": "node",
            "enable_writes": true
        }))
        .unwrap();
        assert!(workers.enable_writes);
        assert!(!workers.enable_file_uploads);
        assert!(workers.integrations.is_empty());
    }

    #[test]
    fn integration_settings_reject_unknown_fields_and_bad_secret_environment_names() {
        assert!(
            serde_json::from_value::<IntegrationConfig>(json!({
                "name": "crm.lookup",
                "url": "https://crm.example/api",
                "method": "GET",
                "timeout_ms": 1000,
                "max_request_bytes": 1024,
                "max_response_bytes": 1024,
                "arbitrary_header": "not allowed"
            }))
            .is_err()
        );

        let invalid: IntegrationConfig = serde_json::from_value(json!({
            "name": "crm.lookup",
            "url": "https://crm.example/api",
            "method": "GET",
            "timeout_ms": 1000,
            "max_request_bytes": 1024,
            "max_response_bytes": 1024,
            "secret_header_env": {"name":"x-api-key", "env":"bad-name"}
        }))
        .unwrap();
        assert_eq!(validate_integrations_shape(&[invalid]).unwrap_err()["code"], "INTEGRATION_CONFIG");
    }

    #[test]
    fn private_network_access_defaults_to_denied_and_is_endpoint_configurable() {
        let defaulted: IntegrationConfig = serde_json::from_value(json!({
            "name": "internal.billing",
            "url": "https://billing.internal/api",
            "method": "POST",
            "timeout_ms": 1000,
            "max_request_bytes": 1024,
            "max_response_bytes": 1024
        }))
        .unwrap();
        assert!(!defaulted.allow_private_networks);

        let enabled: IntegrationConfig = serde_json::from_value(json!({
            "name": "internal.billing",
            "url": "https://billing.internal/api",
            "method": "POST",
            "timeout_ms": 1000,
            "max_request_bytes": 1024,
            "max_response_bytes": 1024,
            "allow_private_networks": true
        }))
        .unwrap();
        assert!(enabled.allow_private_networks);
    }

    #[tokio::test]
    async fn configured_broker_pins_loopback_only_when_explicitly_enabled() {
        let mut config: IntegrationConfig = serde_json::from_value(json!({
            "name": "local.test",
            "url": "http://127.0.0.1:32123/hook",
            "method": "POST",
            "timeout_ms": 1000,
            "max_request_bytes": 1024,
            "max_response_bytes": 1024
        }))
        .unwrap();
        assert!(build_broker(&[config]).await.is_err());

        config = serde_json::from_value(json!({
            "name": "local.test",
            "url": "http://127.0.0.1:32123/hook",
            "method": "POST",
            "timeout_ms": 1000,
            "max_request_bytes": 1024,
            "max_response_bytes": 1024,
            "allow_loopback": true
        }))
        .unwrap();
        let broker = build_broker(&[config]).await.unwrap().unwrap();
        assert_eq!(broker.fingerprint().len(), 64);
    }

    #[tokio::test]
    async fn private_https_broker_requires_and_honors_endpoint_opt_in() {
        let endpoint = json!({
            "name": "billing.internal",
            "url": "https://10.24.0.8/api",
            "method": "POST",
            "timeout_ms": 1000,
            "max_request_bytes": 1024,
            "max_response_bytes": 1024
        });
        let defaulted: IntegrationConfig = serde_json::from_value(endpoint.clone()).unwrap();
        assert!(build_broker(&[defaulted]).await.is_err());

        let configured: IntegrationConfig = serde_json::from_value(json!({
            "name": "billing.internal",
            "url": "https://10.24.0.8/api",
            "method": "POST",
            "timeout_ms": 1000,
            "max_request_bytes": 1024,
            "max_response_bytes": 1024,
            "allow_private_networks": true
        }))
        .unwrap();
        assert!(build_broker(&[configured]).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn secret_is_loaded_only_from_explicit_environment_reference() {
        let config: IntegrationConfig = serde_json::from_value(json!({
            "name": "local.test",
            "url": "http://127.0.0.1:32124/hook",
            "method": "POST",
            "timeout_ms": 1000,
            "max_request_bytes": 1024,
            "max_response_bytes": 1024,
            "secret_header_env": {"name":"x-api-key", "env":"AIP_TEST_MISSING_INTEGRATION_SECRET_9371"},
            "allow_loopback": true
        }))
        .unwrap();
        let error = build_broker(&[config]).await.err().unwrap();
        assert_eq!(error["code"], "INTEGRATION_CONFIG");
        assert!(!error.to_string().contains("AIP_TEST_MISSING_INTEGRATION_SECRET_9371"));

        let configured_secret: IntegrationConfig = serde_json::from_value(json!({
            "name": "local.test",
            "url": "http://127.0.0.1:32124/hook",
            "method": "POST",
            "timeout_ms": 1000,
            "max_request_bytes": 1024,
            "max_response_bytes": 1024,
            "secret_header_env": {"name":"x-api-key", "env":"PATH"},
            "allow_loopback": true
        }))
        .unwrap();
        assert!(build_broker(&[configured_secret]).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn dns_resolution_deadline_returns_a_generic_configuration_error() {
        let result = with_resolution_deadline(std::time::Duration::from_millis(1), async {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            Ok(())
        })
        .await;
        assert_eq!(result.unwrap_err()["code"], "INTEGRATION_CONFIG");
    }

    #[test]
    fn a_listener_that_did_not_start_says_which_kind_of_failure_and_leaks_no_value() {
        use std::io::{Error, ErrorKind};
        let causes = [
            Error::new(
                ErrorKind::InvalidInput,
                "local extension configuration: extension `stats` needs stats.mjs in the worker directory, which does not exist",
            ),
            Error::new(ErrorKind::AddrInUse, "Address already in use (os error 48) 127.0.0.1:4310"),
            Error::new(ErrorKind::NotFound, "No such file or directory /opt/secret-runtime/node"),
            Error::new(ErrorKind::PermissionDenied, "Permission denied /var/run/secret-socket"),
            Error::other("worker runtime probe exited with exit status: 1; stdout=\"\"; stderr=\"token=abc123\""),
        ];
        let mut sentences = std::collections::HashSet::new();
        for cause in &causes {
            let value = server_start_error(cause);
            assert_eq!(value["code"], "SERVER_CONFIG");
            let message = value["message"].as_str().unwrap().to_owned();
            assert!(!message.contains("secret") && !message.contains("abc123") && !message.contains("4310"), "{message}");
            sentences.insert(message);
        }
        assert_eq!(sentences.len(), causes.len(), "each cause has its own sentence");
        let validation = server_start_error(&causes[0])["message"].as_str().unwrap().to_owned();
        assert!(validation.contains("stats.mjs"), "{validation}");
    }

    #[test]
    fn a_missing_isolation_launcher_is_not_reported_as_a_missing_language_runtime() {
        // `Isolation::validate_available` fails with `NotFound` when bwrap or sandbox-exec is absent.
        let cause = std::io::Error::new(std::io::ErrorKind::NotFound, "required worker isolation executable `bwrap` was not found in PATH");
        let message = server_start_error(&cause)["message"].as_str().unwrap().to_owned();
        assert!(message.contains("bwrap") && message.contains("sandbox-exec"), "{message}");
    }
}

#[cfg(test)]
mod audit_query_tests {
    use super::{looks_like_rfc3339, operator_job_summary};

    #[test]
    fn operator_summary_cannot_offer_an_unresolved_or_other_deployment_retry() {
        let mut run = aip_execution::RunSummary {
            id: "job".into(),
            owner: "owner".into(),
            operation: "op".into(),
            key: "key".into(),
            state: "FAILED".into(),
            attempt: 1,
            max_attempts: 2,
            error: None,
            created_at: "now".into(),
            result_expires_at: Some("later".into()),
            redrivable: true,
        };
        assert_eq!(operator_job_summary(&run, 0, true).unwrap()["redrivable"], true);
        assert_eq!(operator_job_summary(&run, -1, true).unwrap_err()["code"], "JOBS_FAILED");
        assert_eq!(operator_job_summary(&run, 1, true).unwrap()["redrivable"], false);
        assert_eq!(operator_job_summary(&run, 1, true).unwrap()["unsettledEffects"], 1);
        assert_eq!(operator_job_summary(&run, 0, false).unwrap()["redrivable"], false);
        run.redrivable = false;
        assert_eq!(operator_job_summary(&run, 0, true).unwrap()["redrivable"], false);
    }

    #[test]
    fn since_is_an_rfc3339_time_and_not_a_database_word() {
        for good in ["2026-10-01T00:00:00Z", "2026-10-01T09:30:15.123456+09:00", "2026-10-01t00:00:00-05:30"] {
            assert!(looks_like_rfc3339(good), "{good}");
        }
        for bad in
            ["yesterday", "now", "2026-10-01", "2026-10-01 00:00:00Z", "2026-10-01T00:00:00", "2026-10-01T00:00:00.Z", "2026-10-01T00:00:00+0900", ""]
        {
            assert!(!looks_like_rfc3339(bad), "{bad}");
        }
    }
}

#[cfg(test)]
mod binding_generation_tests {
    use super::*;

    fn fixture_facts() -> Value {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../product/tests/fixtures/ordinary-archive-authoring/app.aip");
        load(&path, false).expect("neutral archive authoring fixture loads").output.execution
    }

    // Use disposable paths only; no DB, provider, or service is needed.
    struct OutputFixture(PathBuf);
    impl OutputFixture {
        fn new() -> Self {
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let root =
                std::env::temp_dir().join(format!("aip-output-{}-{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
    }
    impl Drop for OutputFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn introspection_output_preflight_resolves_aliases_and_refuses_existing_entries() {
        let fixture = OutputFixture::new();
        fs::create_dir(fixture.0.join("sub")).unwrap();
        let first = new_output_path(&fixture.0.join("draft.aip")).unwrap();
        let alias = new_output_path(&fixture.0.join("sub/../draft.aip")).unwrap();
        assert_eq!(first, alias);
        fs::write(&first, "keep").unwrap();
        assert_eq!(new_output_path(&first).unwrap_err()["code"], "OUTPUT_EXISTS");
        #[cfg(unix)]
        {
            let dangling = fixture.0.join("dangling");
            std::os::unix::fs::symlink(fixture.0.join("missing"), &dangling).unwrap();
            assert_eq!(new_output_path(&dangling).unwrap_err()["code"], "OUTPUT_EXISTS");
        }
    }

    #[test]
    fn introspection_no_clobber_publication_preserves_concurrent_output_and_gen_can_replace() {
        let fixture = OutputFixture::new();
        let source = fixture.0.join("service.json");
        fs::write(&source, "{}").unwrap();
        let target = new_output_path(&fixture.0.join("draft.aip")).unwrap();
        fs::write(&target, "other writer").unwrap();
        assert_eq!(publish_binding(&source, &target, "generated", true).unwrap_err()["code"], "OUTPUT_EXISTS");
        assert_eq!(fs::read_to_string(&target).unwrap(), "other writer");
        assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 2, "temporary file cleaned up");
        fs::remove_file(&target).unwrap();
        publish_binding(&source, &target, "generated", true).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "generated");
        write_binding(&source, &target, "updated").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "updated");
        assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 2);
    }

    #[test]
    fn rekey_option_input_uses_bounded_regular_utf8_file_reader() {
        let fixture = OutputFixture::new();
        let options = fixture.0.join("options.json");
        fs::write(&options, vec![b'x'; SOURCE_BYTES + 1]).unwrap();
        assert_eq!(read_bounded(&options, SOURCE_BYTES, "INVALID_OPTIONS").unwrap_err()["code"], "INPUT_TOO_LARGE");
        fs::write(&options, [0xff]).unwrap();
        assert_eq!(read_bounded(&options, SOURCE_BYTES, "INVALID_OPTIONS").unwrap_err()["reason"], "NOT_UTF8");
        assert_eq!(read_bounded(&fixture.0, SOURCE_BYTES, "INVALID_OPTIONS").unwrap_err()["reason"], "NOT_A_REGULAR_FILE");
        fs::write(&options, "{}").unwrap();
        assert_eq!(read_bounded(&options, SOURCE_BYTES, "INVALID_OPTIONS").unwrap(), "{}");
    }

    #[test]
    fn local_catalog_excludes_internal_actions_and_uses_sdk_fingerprint() {
        let mut facts = fixture_facts();
        let catalog = definition_catalog(&facts, Wire::Decimal);
        assert_eq!(catalog["contractFingerprint"], spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::DecimalString));
        let resource = facts["resources"].as_object().unwrap().keys().next().unwrap().clone();
        facts["resources"][&resource]["exposeApply"]["private_test"] = json!({"internal":true});
        facts["resources"][&resource]["extensions"]["private_test"] = json!({"kind":"write","effect":"db","internal":true});
        let catalog = definition_catalog(&facts, Wire::Decimal);
        assert!(!catalog.to_string().contains("private_test"));
        assert_eq!(catalog["deploymentChecked"], false);
        assert_eq!(catalog["availabilityScope"], "declared-only");
        assert_eq!(catalog["adapterChecked"], false);
        assert_eq!(catalog["dependenciesChecked"], false);
        assert_eq!(catalog["readOnlyContractFingerprint"], spike_v5_sdk::contract_fingerprint_with_extensions(&facts, IdWire::DecimalString));
        assert_eq!(catalog["readDescriptors"], spike_v5_sdk::read_descriptors(&facts));
        assert_eq!(catalog["applyInputDescriptors"], spike_v5_sdk::apply_input_descriptors(&facts));
        assert_eq!(catalog["extensionDescriptors"], spike_v5_sdk::extension_descriptors(&facts));
        assert_eq!(catalog["writeExtensionDescriptors"], spike_v5_sdk::write_extension_descriptors(&facts));
        let generated = spike_v5_sdk::contract_ts_with_all_extensions(&facts, IdWire::DecimalString);
        for key in ["applyInputDescriptors", "extensionDescriptors", "writeExtensionDescriptors"] {
            if key == "extensionDescriptors" || catalog[key].as_object().is_some_and(|items| !items.is_empty()) {
                assert!(generated.contains(&format!("export const {key} = {} as const;", catalog[key])));
            } else {
                assert!(!generated.contains(&format!("export const {key} = ")));
            }
        }
    }

    #[test]
    fn local_diff_distinguishes_execution_changes_from_sdk_changes() {
        let facts = fixture_facts();
        let same = definition_diff(&facts, &facts, Wire::Decimal);
        assert_eq!(same["executionChanged"], false);
        assert_eq!(same["contractChanged"], false);
        assert_eq!(same["readOnlyContractChanged"], false);
        assert_eq!(same["impact"], "identical-definition");
        let mut changed = facts.clone();
        changed["offline_diff_test"] = json!(true);
        let diff = definition_diff(&facts, &changed, Wire::Decimal);
        assert_eq!(diff["executionChanged"], true);
        assert_eq!(diff["contractChanged"], false);
        assert_eq!(diff["otherSections"]["added"], json!(["offline_diff_test"]));
        assert_eq!(diff["compatibilityAssessed"], false);
        assert_eq!(diff["impact"], "requires-review");
    }

    #[test]
    fn canonical_catalog_and_diff_report_both_fingerprints_without_replacing_the_pinned_one() {
        let facts = fixture_facts();
        let catalog = canonical_catalog(&facts, Wire::Decimal);
        assert_eq!(catalog["pinnedFingerprint"], "legacy");
        assert_eq!(
            catalog["legacyFingerprints"]["all-extensions"],
            spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::DecimalString)
        );
        assert_eq!(catalog["legacyFingerprints"]["extensions"], spike_v5_sdk::contract_fingerprint_with_extensions(&facts, IdWire::DecimalString));
        assert_eq!(catalog["canonicalVersion"], "aip-canonical-contract/1");
        assert_ne!(catalog["canonicalFingerprints"]["all-extensions"], catalog["legacyFingerprints"]["all-extensions"]);
        assert_eq!(catalog["model"]["version"], "aip-canonical-contract/1");
        // The default catalog keeps its exact shape: the canonical view is opt-in.
        assert!(definition_catalog(&facts, Wire::Decimal).get("canonicalFingerprints").is_none());
        let same = canonical_diff(&facts, &facts, Wire::Decimal);
        assert_eq!(same["allExtensions"]["agreement"], "identical");
        assert_eq!(same["readOnly"]["agreement"], "identical");
        assert_eq!(same["pinnedFingerprint"], "legacy");
        assert!(definition_diff(&facts, &facts, Wire::Decimal).get("canonicalContract").is_none());
    }

    #[test]
    fn local_diff_excludes_resource_and_operation_facts_from_other_sections() {
        let before = json!({"resources":{"secret":"old-private"},"operations":{"secret":"old-private"},"actor":"Member","old":true});
        let after = json!({"resources":{"secret":"new-private"},"operations":{"secret":"new-private"},"actor":"Account","new":true});
        let result = named_changes_except(&before, &after, &["resources", "operations"]);
        assert_eq!(result, json!({"added":["new"],"removed":["old"],"changed":["actor"]}));
        assert!(!result.to_string().contains("private"));
        assert_eq!(named_changes_except(&json!({}), &after, &["resources", "operations"])["added"], json!(["actor", "new"]));
        assert_eq!(named_changes_except(&before, &json!({}), &["resources", "operations"])["removed"], json!(["actor", "old"]));
    }

    #[test]
    fn public_surface_diff_separates_name_changes_from_private_definition_changes() {
        let before = json!({
            "apply":["Item.mark","Item.archive"],"create":["Item"],"compose":[],
            "aggregate":["Item.count"],"extensions":[{"name":"Item.inspect","kind":"read","deadlineMs":1000}],
            "read":{"Item":{"filter":["name"],"budget":{"rows":10}}},
            "readDescriptors":{"Item":{"fields":{"id":{"type":"Id"},"name":{"type":"Text"}}}},
            "operations":{"inspect":{"lifetime":"sync","input":{"key":{"type":"Text"}},"output":{"value":{"type":"Text"}}}}
        });
        let mut after = before.clone();
        after["apply"] = json!(["Item.archive", "Item.mark"]);
        after["create"] = json!([]);
        after["compose"] = json!(["Item"]);
        after["extensions"][0]["deadlineMs"] = json!(2000);
        after["read"]["Item"]["budget"]["rows"] = json!(5);
        after["readDescriptors"]["Item"]["fields"]["name"]["nullable"] = json!(true);
        after["operations"]["inspect"]["input"]["key"]["range"] = json!(["private-marker"]);
        after["operations"]["inspect"]["output"]["extra"] = json!({"type":"Bool"});
        let changes = public_surface_changes(&before, &after);
        assert_eq!(changes["apply"], json!({"added":[],"removed":[],"changed":[]}));
        assert_eq!(changes["create"]["removed"], json!(["Item"]));
        assert_eq!(changes["compose"]["added"], json!(["Item"]));
        assert_eq!(changes["extensions"]["changed"], json!(["Item.inspect"]));
        assert_eq!(changes["readDescriptors"]["changed"], json!(["Item"]));
        assert_eq!(changes["read"]["changed"], json!(["Item"]));
        let exposures = descriptor_change_details(&before["read"], &after["read"], &[]);
        assert_eq!(exposures["Item"]["sections"]["changed"], json!(["budget"]));
        assert_eq!(changes["operations"]["changed"], json!(["inspect"]));
        let operations = descriptor_change_details(&before["operations"], &after["operations"], &["input", "output"]);
        assert_eq!(operations["inspect"]["members"]["input"]["changed"], json!(["key"]));
        assert_eq!(operations["inspect"]["members"]["output"]["added"], json!(["extra"]));
        assert!(!operations.to_string().contains("private-marker"));
        let reads = descriptor_change_details(&before["readDescriptors"], &after["readDescriptors"], &["fields"]);
        assert_eq!(reads["Item"]["members"]["fields"]["changed"], json!(["name"]));
    }

    #[test]
    fn apply_input_diff_exposes_changed_member_names_not_values() {
        let mut before = fixture_facts();
        let resource = before["resources"].as_object().unwrap().keys().next().unwrap().clone();
        let field = before["resources"][&resource]["fields"].as_object().unwrap().keys().next().unwrap().clone();
        before["resources"][&resource]["exposeApply"]["public_test"] = json!({"target":["id"]});
        before["resources"][&resource]["transitions"]["public_test"] = json!({"patch":[field],"input":[["delta","Int",[1,5]]]});
        before["resources"][&resource]["exposeApply"]["private_test"] = json!({"internal":true});
        before["resources"][&resource]["transitions"]["private_test"] = json!({"input":[["secret","Text",null]]});
        let mut after = before.clone();
        after["resources"][&resource]["transitions"]["public_test"]["input"] = json!([["delta", "Int", [1, 7]], ["extra", "Text", null]]);
        let old = spike_v5_sdk::apply_input_descriptors(&before);
        let new = spike_v5_sdk::apply_input_descriptors(&after);
        let name = format!("{resource}.public_test");
        let private = format!("{resource}.private_test");
        assert!(old.get(&private).is_none());
        assert!(new.get(&private).is_none());
        let details = descriptor_change_details(&old, &new, &["patch", "expect", "input"]);
        assert_eq!(details[&name]["members"]["input"]["changed"], json!(["delta"]));
        assert_eq!(details[&name]["members"]["input"]["added"], json!(["extra"]));
        assert!(details.get(&private).is_none());
        assert!(!details.to_string().contains("range"));
    }

    #[test]
    fn extension_descriptor_diff_detects_member_and_access_changes() {
        let before = json!({"Item.inspect":{"input":{"id":{"type":"Id"}},"output":{"count":{"type":"Int"}},"access":["Item.read"]}});
        let mut after = before.clone();
        after["Item.inspect"]["output"]["count"]["type"] = json!("Decimal");
        after["Item.inspect"]["access"] = json!(["Item.write"]);
        let details = descriptor_change_details(&before, &after, &["input", "output"]);
        assert_eq!(details["Item.inspect"]["sections"]["changed"], json!(["access", "output"]));
        assert_eq!(details["Item.inspect"]["members"]["output"]["changed"], json!(["count"]));
        assert!(!details.to_string().contains("Item.write"));
        assert!(!details.to_string().contains("Decimal"));
    }

    #[test]
    fn write_and_aggregate_catalog_tracks_declared_members_and_nested_changes() {
        let before = json!({"resources":{
            "Parent":{"fields":{"id":{"ty":"Id<Parent>"}},
                "exposeCompose":{"bulkMaxRows":3,"transitions":["mark"],"creates":{"Child":{"sources":[{"path":{"segs":["id"]},"ty":"Id<Parent>"}]}}},
                "exposeAggregates":["count"],"aggregates":{"count":{"ty":"Int"},"hidden":{"ty":"Int"}}},
            "Child":{"fields":{"id":{"ty":"Id<Child>"},"parent":{"ty":"Ref<Parent>"},"label":{"ty":"Text?"},"private":{"ty":"Text"}},
                "exposeCreate":{"fields":["parent","label"]}}
        }});
        let create = spike_v5_sdk::create_contract_descriptors(&before, IdWire::DecimalString);
        assert_eq!(create["Child"]["fields"]["parent"]["tsType"], "Id<\"Parent\">");
        assert_eq!(create["Child"]["optional"], json!(["label"]));
        assert!(create["Child"]["fields"].get("private").is_none());
        let compose = spike_v5_sdk::compose_contract_descriptors(&before, IdWire::DecimalString);
        assert_eq!(compose["Parent"]["maxRows"], 3);
        assert_eq!(compose["Parent"]["creates"]["Child"]["constants"], json!(["label"]));
        assert_eq!(compose["Parent"]["creates"]["Child"]["sources"]["id"]["tsType"], "Id<\"Parent\">");
        let legacy = spike_v5_sdk::compose_contract_descriptors(&before, IdWire::Legacy);
        assert_eq!(legacy["Parent"]["creates"]["Child"]["sources"]["id"]["tsType"], "string");
        let aggregates = spike_v5_sdk::aggregate_contract_descriptors(&before);
        assert_eq!(aggregates["Parent.count"]["ty"], "Int");
        assert!(aggregates.get("Parent.hidden").is_none());
        let mut after = before.clone();
        after["resources"]["Child"]["fields"]["label"]["ty"] = json!("Text");
        after["resources"]["Parent"]["exposeCompose"]["creates"]["Child"]["sources"][0]["ty"] = json!("Text");
        let next = spike_v5_sdk::compose_contract_descriptors(&after, IdWire::DecimalString);
        let diff = compose_change_details(&compose, &next);
        assert_eq!(diff["Parent"]["createDetails"]["Child"]["members"]["fields"]["changed"], json!(["label"]));
        assert_eq!(diff["Parent"]["createDetails"]["Child"]["members"]["sources"]["changed"], json!(["id"]));
        assert!(!diff.to_string().contains("Id<"));
    }

    #[test]
    fn local_diff_lists_changed_members_without_dumping_policy_values() {
        let before = json!({"Item":{"fields":{"id":{"ty":"Id<Item>"},"name":{"ty":"Text"}},"rowRead":{"lit":false},"transitions":{"mark":{"allow":{"lit":false}}}}});
        let mut after = before.clone();
        after["Item"]["fields"]["name"]["range"] = json!([1, 20]);
        after["Item"]["fields"]["active"] = json!({"ty":"Bool"});
        after["Item"]["rowRead"] = json!({"privateMarker":"not-for-the-report"});
        after["Item"]["fieldRead"] = json!({"name":{"privateMarker":"not-for-the-report"}});
        after["Item"]["exposeRead"] = json!({"rootQueryable":true});
        let report = resource_change_details(&before, &after);
        assert_eq!(report["Item"]["members"]["fields"]["changed"], json!(["name"]));
        assert_eq!(report["Item"]["members"]["fields"]["added"], json!(["active"]));
        assert_eq!(report["Item"]["rowPolicyChanged"], true);
        assert_eq!(report["Item"]["fieldPolicyChanged"], true);
        assert_eq!(report["Item"]["exposureChanged"], true);
        assert_eq!(report["Item"]["identityChanged"], false);
        assert!(!report.to_string().contains("not-for-the-report"));
        after["Item"]["idKind"] = json!("uuid");
        assert_eq!(resource_change_details(&before, &after)["Item"]["identityChanged"], true);
    }

    #[test]
    fn index_diagnostics_only_suggest_uncovered_public_root_scalar_fields() {
        let facts = json!({"resources":{"Item":{"fields":{"id":{"ty":"Id<Item>"},"sku":{"ty":"Text"},"price":{"ty":"Int"},"secret":{"ty":"Text","encrypted":{}}},
            "unique":[[],["sku","price"]],"exposeRead":{"select":{"id":"field","sku":"field","price":"field","secret":"field"}}}}});
        let request = json!({"read":"Item","filter":[{"field":"sku","op":"eq","value":"x"},{"field":"price","op":"gte","value":10},
            {"field":"price","op":"lte","value":20},{"field":"secret","op":"eq","value":"hidden"}]});
        let report = read_index_diagnostics(&facts, &request);
        assert_eq!(report["catalogChecked"], false);
        assert_eq!(report["measured"], false);
        assert_eq!(report["candidates"].as_array().unwrap().len(), 1);
        assert_eq!(report["candidates"][0]["field"], "price");
        assert!(!report.to_string().contains("hidden"));
    }

    #[test]
    fn index_diagnostics_distinguish_full_text_from_btree_and_sort_candidates() {
        let facts = json!({"resources":{"Item":{
            "fields":{"id":{"ty":"Id<Item>"},"body":{"ty":"Text?"},"price":{"ty":"Int"},
                "name":{"ty":"Text"},"secret":{"ty":"Text"},"metadata":{"ty":"Json"}},
            "unique":[["body"]],"fieldRead":{"secret":{}},
            "exposeRead":{"select":{"id":"field","body":"field","price":"field","name":"field","secret":"field","metadata":"field"}}
        }}});
        let request = json!({"read":"Item","filter":[
            {"field":"body","op":"eq","value":"private literal"},
            {"field":"body","op":"fullText","value":"private literal"},
            {"field":"body","op":"fullText","value":"another literal"},
            {"field":"price","op":"gte","value":10},
            {"field":"secret","op":"fullText","value":"hidden"},
            {"field":"metadata","op":"eq","value":{}}
        ],"sort":[{"field":"price"},{"field":"name"},{"field":"body"},{"field":"secret"},{"field":"id"}]});
        let report = read_index_diagnostics(&facts, &request);
        let candidates = report["candidates"].as_array().unwrap();
        assert_eq!(candidates.len(), 3);
        assert_eq!(candidates[0]["kind"], "gin");
        assert_eq!(candidates[0]["field"], "body");
        assert_eq!(candidates[1]["field"], "price");
        assert_eq!(candidates[2]["field"], "name");
        assert_eq!(candidates[2]["reason"], "root scalar sort");
        assert!(!report.to_string().contains("private literal"));
        assert_eq!(report["catalogChecked"], false);
        assert_eq!(report["measured"], false);
    }

    #[test]
    fn index_diagnostics_cover_positive_boolean_leaves_without_suggesting_negated_or_child_fields() {
        let facts = json!({"resources":{"Item":{
            "fields":{"price":{"ty":"Int"},"name":{"ty":"Text"},"state":{"ty":"Text?"},"hidden":{"ty":"Text"},"score":{"ty":"Int"}},
            "fieldRead":{"hidden":{}},
            "exposeRead":{"select":{"price":"field","name":"field","state":"field","hidden":"field","score":"field"}}
        }}});
        let request = json!({"read":"Item","filterTree":{"and":[
            {"field":"price","op":"gte","value":10},
            {"or":[{"field":"name","op":"in","value":["secret literal"]},{"field":"state","op":"isNull","value":true}]},
            {"not":{"field":"score","op":"eq","value":1}},
            {"field":"hidden","op":"eq","value":"hidden literal"}
        ]},"sort":[{"field":"price"}]});
        let report = read_index_diagnostics(&facts, &request);
        let fields: Vec<_> = report["candidates"].as_array().unwrap().iter().map(|item| item["field"].as_str().unwrap()).collect();
        assert_eq!(fields, ["price", "name", "state"]);
        assert!(!report.to_string().contains("secret literal"));
        assert!(!report.to_string().contains("hidden literal"));

        let flat = json!({"read":"Item","filter":[
            {"or":[{"field":"name","op":"eq","value":"a"},{"field":"price","op":"eq","value":2}]},
            {"sameChild":[{"field":"score","op":"eq","value":1}]}
        ],"sort":[{"field":"state"}]});
        let report = read_index_diagnostics(&facts, &flat);
        let fields: Vec<_> = report["candidates"].as_array().unwrap().iter().map(|item| item["field"].as_str().unwrap()).collect();
        assert_eq!(fields, ["name", "price", "state"]);
    }

    #[test]
    fn local_read_explanation_is_not_an_execution_or_authorization_result() {
        // Local plan analysis needs only a neutral, declared read surface.
        let source = "actor principal resource Observatory { \
            fields { id: Id; label: Text(1..60) } rows read when true \
            expose read { select id, label; sort id; budget { rows 8; depth 1; deadline 2s; cost 1000 } } }";
        let facts = spike_v1_fixture::load_str(source, spike_v1_fixture::Form::A).unwrap().execution;
        let request = json!({"read":"Observatory","select":["id"],"limit":1});
        let report = explain_read(&facts, &request, Wire::Decimal, None, "2026-12-06T00:00:00Z", false).unwrap();
        assert_eq!(report["executed"], false);
        assert_eq!(report["authorizationChecked"], false);
        assert_eq!(report["deploymentChecked"], false);
        assert_eq!(report["adapterChecked"], false);
        assert_eq!(report["costMeasured"], false);
        assert_eq!(report["runtimePreparationChecked"], false);
        assert_eq!(report["executionDigest"], spike_v1_fixture::digest(&facts));
        assert_eq!(report["contractFingerprint"], definition_catalog(&facts, Wire::Decimal)["contractFingerprint"]);
        assert!(report.get("sql").is_none());
        assert!(report.get("params").is_none());
        let with_sql = explain_read(&facts, &request, Wire::Decimal, None, "2026-12-06T00:00:00Z", true).unwrap();
        assert!(with_sql["sql"].as_str().is_some_and(|sql| sql.starts_with("SELECT")));
        assert!(explain_read(&facts, &request, Wire::Decimal, None, "now", false).is_err());
    }

    #[test]
    fn local_write_explanation_reuses_public_apply_and_atomic_preflight() {
        let source = "actor principal resource Item { fields { id: Id; n: Int(0..99) } rows read when true \
            expose create { fields n; allow actor != null } \
            transition inc { input { qty: Int(1..9) }; from true; allow actor != null; to n = n + input.qty } \
            expose apply inc { target id; bulk maxRows 3 } }";
        let facts = spike_v1_fixture::load_str(source, spike_v1_fixture::Form::A).unwrap().execution;
        let request = json!({"apply":"Item.inc","target":{"ids":["17293","2"]},"input":{"qty":4}});
        let report = explain_write(&facts, &request, Wire::Decimal).unwrap();
        assert_eq!(report["structuralPreflightPassed"], true);
        assert_eq!(report["plan"]["kind"], "apply");
        assert_eq!(report["plan"]["targetCount"], 2);
        assert_eq!(report["plan"]["targetRowUpperBound"], 2);
        assert_eq!(report["plan"]["targetKind"], "ids");
        assert_eq!(report["plan"]["cacheInvalidationTags"], json!(["Item"]));
        assert_eq!(report["plan"]["effectsObserved"], false);
        assert_eq!(report["plan"]["isolation"], "read committed");
        assert_eq!(report["plan"]["writeDeadlineMs"], 2000);
        assert_eq!(report["contractFingerprint"], definition_catalog(&facts, Wire::Decimal)["contractFingerprint"]);
        assert_eq!(report["executionDigest"], spike_v1_fixture::digest(&facts));
        for key in [
            "executed",
            "authorizationChecked",
            "deploymentChecked",
            "adapterChecked",
            "runtimePreparationChecked",
            "requestEnvelopeChecked",
            "idempotencyKeyChecked",
            "rowStateChecked",
            "constraintsChecked",
            "costMeasured",
        ] {
            assert_eq!(report[key], false, "{key}");
        }
        assert!(!report.to_string().contains("17293"));
        assert!(report.get("sql").is_none());
        assert!(report.get("params").is_none());
        let create = json!({"create":"Item","values":{"n":1}});
        let bundle = json!({"atomic":[create,{"apply":"Item.inc","target":{"created":0},"input":{"qty":1}},request.clone()]});
        let report = explain_write(&facts, &bundle, Wire::Decimal).unwrap();
        assert_eq!(report["plan"]["kind"], "atomic");
        assert_eq!(report["plan"]["operationCount"], 3);
        assert_eq!(report["plan"]["targetRowUpperBound"], 4);
        assert_eq!(report["plan"]["operationKinds"], json!(["create", "apply", "apply"]));
        assert_eq!(report["plan"]["cacheInvalidationTags"], json!(["Item"]));
        assert_eq!(report["plan"]["effectsObserved"], false);
        assert!(!report.to_string().contains("17293"));

        for (invalid, code) in [
            (json!({"apply":"Item.inc","target":{"ids":["1","1"]},"input":{"qty":1}}), "WIRE.DUPLICATE_TARGET"),
            (json!({"apply":"Item.inc","target":{"ids":["1"]},"input":{"qty":0}}), "WIRE.BAD_VALUE"),
            (json!({"apply":"Item.inc","target":{"ids":["1"]}}), "WIRE.BAD_VALUE"),
            (json!({"apply":"Item.inc","target":{"ids":[1]},"input":{"qty":1}}), "WIRE.BAD_VALUE"),
            (json!({"apply":"Item.inc","target":{"ids":["1"]},"input":{"qty":1},"private-marker":true}), "WIRE.UNKNOWN_KEY"),
            (json!({"atomic":[{"apply":"Item.inc","target":{"created":0},"input":{"qty":1}}]}), "WIRE.BAD_VALUE"),
            (json!({"atomic":[{"create":"Item","values":{"n":100}}]}), "WIRE.BAD_VALUE"),
            (json!({"atomic":[]}), "WIRE.BAD_REQUEST"),
        ] {
            let rejected = explain_write(&facts, &invalid, Wire::Decimal).unwrap_err();
            assert_eq!(rejected["code"], code, "{rejected}");
            assert!(!rejected.to_string().contains("private-marker"));
        }
        let mut internal = facts.clone();
        internal["resources"]["Item"]["exposeApply"]["inc"]["internal"] = json!(true);
        assert_eq!(explain_write(&internal, &request, Wire::Decimal).unwrap_err()["code"], "WIRE.NOT_EXPOSED");
    }

    #[test]
    fn local_upsert_explanation_and_catalog_follow_the_declaration() {
        let source = "resource Member { fields { id: Id } } actor Member \
            resource Counter { fields { id: Id; owner: Member; code: Text(1..20); hits: Int(0..100) } rows read when owner = actor unique owner, code \
            expose create { allow owner = actor; fields owner, code, hits } transition bump { from true; allow owner = actor; to hits = hits + 1 } \
            expose apply bump { target id; bulk maxRows 1 } expose upsert { key owner, code; onConflict bump } }";
        let facts = spike_v1_fixture::load_str(source, spike_v1_fixture::Form::A).unwrap().execution;
        let request = json!({"upsert":"Counter","values":{"owner":"1","code":"private-marker","hits":0}});
        let report = explain_write(&facts, &request, Wire::Decimal).unwrap();
        assert_eq!(report["plan"]["kind"], "upsert");
        assert_eq!(report["plan"]["key"], json!(["owner", "code"]));
        assert_eq!(report["plan"]["onConflict"], "bump");
        assert_eq!(report["plan"]["isolation"], "serializable");
        assert_eq!(report["plan"]["cacheInvalidationTags"], json!(["Counter"]));
        assert!(!report.to_string().contains("private-marker"));
        for invalid in [
            json!({"upsert":"Counter","values":{"owner":"1","hits":0}}),
            json!({"upsert":"Counter","values":{"owner":"1","code":"x","hits":0},"key":["code"]}),
            json!({"upsert":"Member","values":{}}),
        ] {
            assert!(explain_write(&facts, &invalid, Wire::Decimal).is_err(), "{invalid}");
        }
        let catalog = definition_catalog(&facts, Wire::Decimal);
        assert_eq!(catalog["upsert"], json!([{"name":"Counter","key":["owner","code"],"onConflict":"bump"}]));
        let plain = spike_v1_fixture::load_str(&source.replace(" expose upsert { key owner, code; onConflict bump }", ""), spike_v1_fixture::Form::A)
            .unwrap()
            .execution;
        assert!(definition_catalog(&plain, Wire::Decimal).get("upsert").is_none());
        let changes = public_surface_changes(&definition_catalog(&plain, Wire::Decimal), &catalog);
        assert_eq!(changes["upsert"]["added"], json!(["Counter"]));
        assert!(
            public_surface_changes(&definition_catalog(&plain, Wire::Decimal), &definition_catalog(&plain, Wire::Decimal)).get("upsert").is_none()
        );
    }

    #[test]
    fn local_compose_explanation_checks_steps_and_source_without_echoing_values() {
        let source = include_str!("../../../plan-docs/expressiveness-1.0/fixtures/s17_compose_copy.aip");
        let facts = spike_v1_fixture::load_str(source, spike_v1_fixture::Form::A).unwrap().execution;
        let request = json!({"compose":"Cart","targets":{"ids":["1","2"]},"steps":[{"transition":"checkout"}]});
        let report = explain_write(&facts, &request, Wire::Decimal).unwrap();
        assert_eq!(report["plan"]["kind"], "compose");
        assert_eq!(report["plan"]["targetCount"], 2);
        assert_eq!(report["plan"]["stepCount"], 1);
        assert_eq!(report["plan"]["targetRowUpperBound"], 2);
        assert_eq!(report["plan"]["stepKinds"], json!(["transition"]));
        assert_eq!(report["plan"]["cacheInvalidationTags"], json!(["Cart"]));
        assert_eq!(report["plan"]["effectsObserved"], false);
        let bundle = json!({"atomic":[request.clone(),request.clone()]});
        let report = explain_write(&facts, &bundle, Wire::Decimal).unwrap();
        assert_eq!(report["plan"]["operationKinds"], json!(["compose", "compose"]));
        assert_eq!(report["plan"]["targetRowUpperBound"], 4);
        assert_eq!(report["plan"]["cacheInvalidationTags"], json!(["Cart"]));
        let request = json!({"compose":"Cart","targets":{"ids":["1","2"]},"steps":[
            {"transition":"checkout"},
            {"create":"OrderItem","values":{"owner":{"item":"owner"},"sku":{"item":"sku"},"qty":{"item":"qty"}}}
        ]});
        let report = explain_write(&facts, &request, Wire::Decimal).unwrap();
        assert_eq!(report["plan"]["stepKinds"], json!(["transition", "create"]));
        assert_eq!(report["plan"]["targetRowUpperBound"], 4);
        assert_eq!(report["plan"]["cacheInvalidationTags"], json!(["Cart", "OrderItem"]));
        assert_eq!(report["plan"]["effectsObserved"], false);
        let report = explain_write(&facts, &json!({"atomic":[request]}), Wire::Decimal).unwrap();
        assert_eq!(report["plan"]["targetRowUpperBound"], 4);
        assert_eq!(report["plan"]["cacheInvalidationTags"], json!(["Cart", "OrderItem"]));
        let invalid = json!({"compose":"Cart","targets":{"ids":["1"]},"steps":[{"transition":"private-marker"}]});
        let rejected = explain_write(&facts, &invalid, Wire::Decimal).unwrap_err();
        assert_eq!(rejected["code"], "WIRE.STEP_NOT_ALLOWED");
        assert!(!rejected.to_string().contains("private-marker"));
        let invalid = json!({"compose":"Cart","targets":{"ids":["1"]},"steps":[
            {"create":"OrderItem","values":{"sku":{"item":"private-marker"}}}
        ]});
        let rejected = explain_write(&facts, &invalid, Wire::Decimal).unwrap_err();
        assert_eq!(rejected["code"], "WIRE.VALUE_SOURCE_NOT_ALLOWED");
        assert!(!rejected.to_string().contains("private-marker"));
    }

    #[test]
    fn author_request_reader_is_bounded_and_redacts_invalid_json() {
        let fixture = OutputFixture::new();
        let path = fixture.0.join("request.json");
        fs::write(&path, "{\"private-marker\":invalid}").unwrap();
        let rejected = read_author_request(&path).unwrap_err();
        assert_eq!(rejected["code"], "BAD_REQUEST");
        assert!(!rejected.to_string().contains("private-marker"));
        assert_eq!(rejected["reason"], "SYNTAX");
        assert!(rejected["message"].as_str().unwrap().contains("line 1, column"));
        fs::write(&path, "{\n  \"private-marker\":").unwrap();
        let rejected = read_author_request(&path).unwrap_err();
        assert_eq!(rejected["code"], "BAD_REQUEST");
        assert_eq!(rejected["reason"], "EOF");
        assert!(rejected["message"].as_str().unwrap().contains("line 2, column"));
        assert!(!rejected.to_string().contains("private-marker"));
        fs::write(&path, vec![b'x'; spike_v6_transport::MAX_BODY + 1]).unwrap();
        assert_eq!(read_author_request(&path).unwrap_err()["code"], "INPUT_TOO_LARGE");
        fs::write(&path, "{}").unwrap();
        assert_eq!(read_author_request(&path).unwrap(), json!({}));
    }

    #[test]
    fn extension_explanation_uses_public_read_descriptor_and_native_input_validation() {
        // A neutral aggregate descriptor exercises the same local read-extension validation.
        let source = r#"actor principal
access visibleInventory = totalOfVisible(Observatory)
resource Observatory {
  fields { id: Id }
  rows read when true
  aggregate instrumentCount: Int {
    source Instrument
    sourceAccess visibleInventory
    groupKey observatory
    callerFilter none
    rowOutput none
    release count
  }
  expose read { select id, instrumentCount; sort id; budget { rows 8; depth 1; deadline 2s; cost 1000 } }
}
resource InstrumentLog {
  fields { id: Id; label: Text(1..40) }
  rows read when true
  extension read inventorySummary {
    input { observatoryId: Observatory.Id }
    output { instrumentCount: Int }
    access Observatory.instrumentCount
    effect none
    deadline 2s
    implementation "instrumentLog.inventorySummary"
  }
}
resource Instrument { fields { id: Id; observatory: Observatory } rows read when true }"#;
        let mut facts = spike_v1_fixture::load_str(source, spike_v1_fixture::Form::A).unwrap().execution;
        let name = "InstrumentLog.inventorySummary";
        let report = explain_extension(&facts, name, Wire::Decimal, None).unwrap();
        assert_eq!(report["kind"], "read");
        assert_eq!(report["effect"], "none");
        assert_eq!(report["deadlineMs"], 2000);
        assert_eq!(report["contract"], definition_catalog(&facts, Wire::Decimal)["extensionDescriptors"][name]);
        assert_eq!(report["inputValidated"], false);
        assert_eq!(report["idempotencyKeyRequired"], false);
        assert!(report.get("postgresIsolation").is_none());
        let valid = json!({"observatoryId":"876543210987654321"});
        let report = explain_extension(&facts, name, Wire::Decimal, Some(&valid)).unwrap();
        assert_eq!(report["inputValidated"], true);
        assert!(!report.to_string().contains("876543210987654321"));
        assert!(!report.to_string().contains("instrumentLog.inventorySummary"));
        for invalid in [Value::Null, json!({}), json!({"observatoryId":1}), json!({"observatoryId":"1","private-marker":true})] {
            let rejected = explain_extension(&facts, name, Wire::Decimal, Some(&invalid)).unwrap_err();
            assert_eq!(rejected["code"], "WIRE.BAD_VALUE");
            assert!(!rejected.to_string().contains("private-marker"));
        }
        facts["resources"]["InstrumentLog"]["extensions"]["inventorySummary"]["internal"] = json!(true);
        for input in [None, Some(&valid)] {
            assert_eq!(explain_extension(&facts, name, Wire::Decimal, input).unwrap_err()["code"], "WIRE.NOT_EXPOSED");
        }
        assert_eq!(explain_extension(&facts, "private-marker", Wire::Decimal, None).unwrap_err()["code"], "WIRE.NOT_EXPOSED");
    }

    #[test]
    fn extension_explanation_reuses_write_validation_and_isolation_without_invocation() {
        let mut facts = fixture_facts();
        let name = "ArchiveRecord.registerBatch";
        let curator = "123e4567-e89b-12d3-a456-426614174000";
        let valid = json!({"curatorId":curator,"inventoryNotes":"private-marker"});
        let report = explain_extension(&facts, name, Wire::Decimal, Some(&valid)).unwrap();
        assert_eq!(report["kind"], "write");
        assert_eq!(report["effect"], "db");
        assert_eq!(report["deadlineMs"], 20000);
        assert_eq!(report["contract"], definition_catalog(&facts, Wire::Decimal)["writeExtensionDescriptors"][name]);
        assert_eq!(report["contractFingerprint"], definition_catalog(&facts, Wire::Decimal)["contractFingerprint"]);
        assert_eq!(report["executionDigest"], spike_v1_fixture::digest(&facts));
        assert_eq!(report["inputValidated"], true);
        assert_eq!(report["idempotencyKeyRequired"], true);
        for key in [
            "executed",
            "authorizationChecked",
            "deploymentChecked",
            "adapterChecked",
            "workerChecked",
            "outputValidated",
            "requestEnvelopeChecked",
            "idempotencyKeyChecked",
            "dependenciesChecked",
            "costMeasured",
        ] {
            assert_eq!(report[key], false, "{key}");
        }
        assert!(!report.to_string().contains("private-marker"));
        assert!(!report.to_string().contains("archiveRegistration"));
        assert_eq!(explain_extension(&facts, name, Wire::Decimal, None).unwrap()["inputValidated"], false);
        for invalid in [json!({}), json!({"curatorId":curator,"inventoryNotes":"x"}), json!({"curatorId":1,"inventoryNotes":"private-marker"})] {
            let rejected = explain_extension(&facts, name, Wire::Decimal, Some(&invalid)).unwrap_err();
            assert_eq!(rejected["code"], "WIRE.BAD_VALUE");
            assert!(!rejected.to_string().contains("private-marker"));
        }
        facts["resources"]["ArchiveRecord"]["exposeCreate"]["isolation"] = json!("serializable");
        assert_eq!(explain_extension(&facts, name, Wire::Decimal, None).unwrap()["postgresIsolation"], "serializable");
        assert_eq!(explain_extension(&facts, "ArchiveRecord.markDraft", Wire::Decimal, None).unwrap_err()["code"], "WIRE.NOT_EXPOSED");
        facts["resources"]["ArchiveRecord"]["extensions"]["registerBatch"]["effect"] = json!("none");
        assert_eq!(explain_extension(&facts, name, Wire::Decimal, Some(&valid)).unwrap_err()["code"], "WIRE.NOT_EXPOSED");
    }

    #[test]
    fn operation_explanation_reuses_public_descriptor_without_claiming_execution() {
        let source = r#"
actor principal
operation read textLength {
  input { text: Text(1..1000) }
  output { length: Int(1..1000) }
  allow actor != null
  effect none
  deadline 2s
  implementation "compute.textLength"
}
"#;
        let facts = spike_v1_fixture::load_str(source, spike_v1_fixture::Form::A).expect("operation fixture").execution;
        let report = explain_operation(&facts, "textLength", Wire::Decimal, None).expect("declared operation");
        let catalog = definition_catalog(&facts, Wire::Decimal);
        assert_eq!(report["contract"], catalog["operations"]["textLength"]);
        assert_eq!(report["contractFingerprint"], catalog["contractFingerprint"]);
        assert_eq!(report["executionDigest"], catalog["executionDigest"]);
        for key in ["executed", "authorizationChecked", "deploymentChecked", "inputValidated", "costMeasured", "idempotencyKeyRequired"] {
            assert_eq!(report[key], false);
        }
        assert!(!report.to_string().contains("compute.textLength"));
        assert_eq!(explain_operation(&facts, "missing", Wire::Decimal, None).expect_err("unknown operation")["code"], "WIRE.NOT_EXPOSED");
        let valid = json!({"text":"private-marker"});
        let report = explain_operation(&facts, "textLength", Wire::Decimal, Some(&valid)).unwrap();
        assert_eq!(report["inputValidated"], true);
        for key in ["executed", "authorizationChecked", "deploymentChecked", "outputValidated", "workerChecked", "requestEnvelopeChecked"] {
            assert_eq!(report[key], false);
        }
        assert!(!report.to_string().contains("private-marker"));
        for invalid in [Value::Null, json!({}), json!({"text":7}), json!({"text":""}), json!({"text":"ok","private-marker":true})] {
            let rejected = explain_operation(&facts, "textLength", Wire::Decimal, Some(&invalid)).unwrap_err();
            assert_eq!(rejected["code"], "WIRE.BAD_VALUE");
            assert!(!rejected.to_string().contains("private-marker"));
        }

        // Synthetic durable facts exercise the actual job validator branch,
        // independently of the definition parser's job syntax.
        let mut durable = facts.clone();
        durable["operations"]["textLength"]["kind"] = json!("job");
        let report = explain_operation(&durable, "textLength", Wire::Decimal, Some(&valid)).unwrap();
        assert_eq!(report["idempotencyKeyRequired"], true);
        assert_eq!(report["inputValidated"], true);
        assert_eq!(report["requestEnvelopeChecked"], false);
        assert_eq!(explain_operation(&durable, "textLength", Wire::Decimal, Some(&json!({}))).unwrap_err()["code"], "WIRE.BAD_VALUE");
    }

    #[test]
    fn read_only_ts_binding_uses_the_runtime_read_extension_fingerprint() {
        let facts = fixture_facts();
        let (module, fingerprint) = generate_binding(&facts, "@aip/sdk", Wire::Decimal, BindingLanguage::Ts, true).unwrap();
        assert_eq!(fingerprint, spike_v5_sdk::contract_fingerprint_with_extensions(&facts, Wire::Decimal.id_wire()));
        assert!(module.contains("ExtensionContract"));
        assert!(!module.contains("WriteExtensionContract"));
        assert!(!module.contains("writeExtensionDescriptors"));
    }

    #[test]
    fn worker_extensions_lists_resource_extensions_and_operations_with_an_implementation() {
        let facts = json!({
            "resources": {"Event": {"extensions": {"confirm": {"kind": "write", "implementation": "event.confirm"}, "none": {"kind": "read"}}}},
            "operations": {"textLength": {"kind": "read", "implementation": "event.textLength"}, "pure": {"kind": "read"}}
        });
        let listed = worker_extensions(&facts);
        let names: Vec<_> = listed.iter().map(|item| item["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["Event.confirm", "textLength"]);
        assert_eq!(listed[0]["implementation"], "event.confirm");
        assert!(worker_extensions(&json!({"resources": {}, "operations": {}})).is_empty());
    }

    #[test]
    fn default_ts_binding_keeps_all_write_extensions() {
        let facts = fixture_facts();
        let (module, fingerprint) = generate_binding(&facts, "@aip/sdk", Wire::Decimal, BindingLanguage::Ts, false).unwrap();
        assert_eq!(fingerprint, spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, Wire::Decimal.id_wire()));
        assert!(module.contains("WriteExtensionContract"));
        assert!(module.contains("writeExtensionDescriptors"));
    }
}

fn external_mapping(config: &Config) -> Result<Option<spike_v2_read::external::Mapping>, Value> {
    config
        .external_mapping
        .as_ref()
        .map(|path| {
            let src = read_bounded(path, SOURCE_BYTES, "EXTERNAL_MAPPING_IO")?;
            serde_json::from_str(&src).map_err(|e| json_error("EXTERNAL_MAPPING", "매핑 JSON 형식 오류", &e))
        })
        .transpose()
}
fn reject_external_ddl(config: &Config) -> Result<(), Value> {
    if config.external_mapping.is_some() {
        Err(error("EXTERNAL_DDL_FORBIDDEN", "외부 업무 테이블에 AIP DDL을 실행하지 않음; adopt-external을 사용"))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod outbound_webhook_rotation_tests {
    use super::{OutboundWebhookConfig, webhook_sender};

    #[test]
    fn previous_signing_secrets_default_to_none_and_a_bad_or_missing_variable_refuses_the_sender() {
        let plain: OutboundWebhookConfig =
            serde_json::from_value(serde_json::json!({"name":"subscribers","signing_secret_env":"AIP_TEST_NO_SUCH_SECRET"})).expect("config");
        assert!(plain.previous_signing_secret_envs.is_empty());
        let rotating: OutboundWebhookConfig = serde_json::from_value(serde_json::json!({
            "name":"subscribers","signing_secret_env":"AIP_TEST_NO_SUCH_SECRET","previous_signing_secret_envs":["lower-case"]
        }))
        .expect("config");
        assert_eq!(rotating.previous_signing_secret_envs, vec!["lower-case".to_string()]);
        // Neither resolves a variable, so both fail closed at startup instead of signing with fewer keys than configured.
        assert!(webhook_sender(&plain).is_err());
        assert!(webhook_sender(&rotating).is_err());
        assert!(
            serde_json::from_value::<OutboundWebhookConfig>(
                serde_json::json!({"name":"s","signing_secret_env":"X","previous_signing_secrets":["a"]})
            )
            .is_err()
        );
    }
}

#[cfg(test)]
mod file_policy_config_tests {
    use super::build_file_policies;
    use serde_json::json;

    fn policy(value: serde_json::Value) -> aip_execution::file_policy::FilePolicy {
        serde_json::from_value(value).expect("policy")
    }

    #[test]
    fn bucket_policies_are_validated_unique_and_reject_unknown_keys() {
        let png = json!({"bucket":"avatars","types":[{"media_type":"image/png","extensions":["png"]}]});
        let built = build_file_policies(&[policy(png.clone())]).expect("valid");
        assert_eq!(built["avatars"].archive.max_entries, 100, "archive limits default");
        assert!(build_file_policies(&[policy(png.clone()), policy(png.clone())]).is_err(), "one policy per bucket");
        assert!(build_file_policies(&[policy(json!({"bucket":"a","types":[{"media_type":"image/png","extensions":["exe"]}]}))]).is_err());
        assert!(build_file_policies(&[policy(json!({"bucket":"a","types":[]}))]).is_err());
        for bad in [
            json!({"bucket":"a","types":[{"media_type":"image/png","extensions":["png"]}],"scan":"clamav"}),
            json!({"bucket":"a","types":[{"media_type":"image/png","extensions":["png"],"sniff":false}]}),
            json!({"bucket":"a","types":[{"media_type":"image/png","extensions":["png"]}],"archive":{"max_entries":1,"trust_headers":true}}),
        ] {
            assert!(serde_json::from_value::<aip_execution::file_policy::FilePolicy>(bad).is_err(), "unknown keys are refused");
        }
    }
}
