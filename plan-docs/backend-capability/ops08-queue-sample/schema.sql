CREATE SCHEMA aip_ops08_queue;
CREATE TABLE aip_ops08_queue.aip_jobs (
           id uuid PRIMARY KEY, owner text NOT NULL, actor_id bigint NOT NULL CHECK(actor_id>0), grant_data jsonb NOT NULL, 
           operation text NOT NULL, contract_digest text NOT NULL, deployment_digest text NOT NULL, implementation_digest text NOT NULL, 
           input jsonb NOT NULL, input_digest text NOT NULL, idempotency_key text NOT NULL, 
           state text NOT NULL CHECK(state IN ('QUEUED','RUNNING','CANCEL_REQUESTED','SUCCEEDED','FAILED','CANCELLED')), 
           attempt integer NOT NULL DEFAULT 0 CHECK(attempt>=0), max_attempts integer NOT NULL CHECK(max_attempts>0), 
           lease_epoch bigint NOT NULL DEFAULT 0 CHECK(lease_epoch>=0), lease_owner text, lease_until timestamptz, attempt_deadline timestamptz, 
           timeout_ms bigint NOT NULL CHECK(timeout_ms>0), run_deadline timestamptz NOT NULL, next_run_at timestamptz NOT NULL DEFAULT clock_timestamp(), 
           cancel_requested_at timestamptz, output jsonb, error text, result_ttl_ms bigint NOT NULL CHECK(result_ttl_ms>0), 
           initial_delay_ms bigint NOT NULL CHECK(initial_delay_ms>=0), created_at timestamptz NOT NULL DEFAULT clock_timestamp(), result_expires_at timestamptz, 
           trace_id text, 
           UNIQUE(owner,operation,contract_digest,deployment_digest,idempotency_key));
CREATE VIEW aip_ops08_queue.queue_observation WITH (security_barrier=true) AS
SELECT state,attempt,max_attempts,lease_until,attempt_deadline,run_deadline,next_run_at,
       (lease_owner IS NOT NULL AND lease_owner<>'') AS has_lease_owner
FROM aip_ops08_queue.aip_jobs;
CREATE ROLE sample_reader LOGIN;
ALTER ROLE sample_reader SET default_transaction_read_only=on;
GRANT USAGE ON SCHEMA aip_ops08_queue TO sample_reader;
GRANT SELECT ON aip_ops08_queue.queue_observation TO sample_reader;
