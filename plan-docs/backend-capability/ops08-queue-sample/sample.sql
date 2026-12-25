-- Read-only, fixed synthetic schema. One database statement clock and one snapshot.
-- Eligible = exact current JobStore::claim predicate; not actual lock-free acquisition.
BEGIN READ ONLY;
WITH clock AS MATERIALIZED (SELECT statement_timestamp() AS t),
classified AS MATERIALIZED (
 SELECT CASE
   WHEN state='QUEUED' AND run_deadline<=t THEN 'queued_expired'
   WHEN state='QUEUED' AND attempt>=max_attempts THEN 'queued_attempt_exhausted'
   WHEN state='QUEUED' AND next_run_at<=t THEN 'queued_ready'
   WHEN state='QUEUED' THEN 'queued_delayed'
   WHEN state='RUNNING' AND run_deadline<=t THEN 'running_expired'
   WHEN state='RUNNING' AND (lease_until<=t OR attempt_deadline<=t) AND attempt>=max_attempts THEN 'running_attempt_exhausted'
   WHEN state='RUNNING' AND attempt<max_attempts AND (lease_until<=t OR attempt_deadline<=t) THEN 'running_reclaimable'
   WHEN state='RUNNING' AND lease_until>t AND attempt_deadline>t AND has_lease_owner THEN 'running_leased'
   WHEN state='RUNNING' THEN 'running_unknown'
   WHEN state='CANCEL_REQUESTED' AND (run_deadline<=t OR lease_until<=t OR attempt_deadline<=t) THEN 'cancel_requested_due_cleanup'
   WHEN state='CANCEL_REQUESTED' AND lease_until>t AND attempt_deadline>t AND has_lease_owner THEN 'cancel_requested_leased'
   WHEN state='CANCEL_REQUESTED' THEN 'cancel_requested_unknown'
   WHEN state='SUCCEEDED' THEN 'succeeded'
   WHEN state='FAILED' THEN 'failed'
   WHEN state='CANCELLED' THEN 'cancelled'
   ELSE 'invalid_state'
 END AS bucket,
 CASE
   WHEN run_deadline>t AND attempt<max_attempts AND state='QUEUED' AND next_run_at<=t THEN next_run_at
   WHEN run_deadline>t AND attempt<max_attempts AND state='RUNNING' AND (lease_until<=t OR attempt_deadline<=t) THEN LEAST(lease_until,attempt_deadline)
 END AS eligible_since
 FROM aip_ops08_queue.queue_observation CROSS JOIN clock
), labels(bucket) AS (VALUES ('queued_ready'),('queued_delayed'),('queued_expired'),('queued_attempt_exhausted'),('running_reclaimable'),('running_leased'),('running_expired'),('running_attempt_exhausted'),('running_unknown'),('cancel_requested_due_cleanup'),('cancel_requested_leased'),('cancel_requested_unknown'),('succeeded'),('failed'),('cancelled'),('invalid_state')),
counts AS (SELECT labels.bucket,count(classified.bucket) AS n FROM labels LEFT JOIN classified USING(bucket) GROUP BY labels.bucket),
summary AS (SELECT count(eligible_since) AS backlog,min(eligible_since) AS oldest FROM classified)
SELECT jsonb_build_object(
 'observed_epoch',extract(epoch FROM t),
 'counts',(SELECT jsonb_object_agg(bucket,n) FROM counts),
 'ready_backlog',backlog,
 'ready_present',CASE WHEN backlog>0 THEN 1 ELSE 0 END,
 'oldest_ready_age_seconds',COALESCE(GREATEST(0,extract(epoch FROM (t-oldest))),0)
) FROM clock CROSS JOIN summary;
COMMIT;
