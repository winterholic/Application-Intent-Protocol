// Pure helpers of the long soak harness (statistics, error classification, end-of-run assertions). No I/O, so the verdict logic is
// unit-tested in product/tests/long-soak-lib.test.mjs, including negative controls (a leak, a duplicate effect and an unexpected
// code must each fail the run).

export const percentile = (values, p, presorted = false) => {
  if (!values.length) return null;
  const sorted = presorted ? values : [...values].sort((a, b) => a - b);
  return sorted[Math.min(sorted.length, Math.max(1, Math.ceil(sorted.length * p))) - 1];
};
export const median = (values) => percentile(values, 0.5);
export const round = (value, digits = 1) => (value === null || value === undefined || Number.isNaN(value) ? null : Math.round(value * 10 ** digits) / 10 ** digits);

/** Least-squares slope of `v` per minute over `[{ tS, v }]`; null below three points. */
export function slopePerMinute(points) {
  if (points.length < 3) return null;
  const n = points.length;
  const mx = points.reduce((s, p) => s + p.tS, 0) / n;
  const my = points.reduce((s, p) => s + p.v, 0) / n;
  let num = 0, den = 0;
  for (const p of points) { num += (p.tS - mx) * (p.v - my); den += (p.tS - mx) ** 2; }
  return den === 0 ? 0 : (num / den) * 60;
}

/** Growth of a series: median of the last `k` values minus median of the first `k` (after the caller removed warmup). */
export function growth(values, k = 5) {
  if (values.length < 2 * Math.min(k, 3)) return null;
  const take = Math.min(k, Math.floor(values.length / 2));
  return median(values.slice(-take)) - median(values.slice(0, take));
}

/** Failure classes. Fault windows are intervals in which a failing attempt is expected; outside them only the tolerated set is allowed. */
export const WINDOW_CODES = new Set([
  "WIRE.DB_UNAVAILABLE", "WIRE.DEADLINE_EXCEEDED", "WIRE.COMMIT_UNKNOWN", "WIRE.UNAVAILABLE", "WIRE.CONFLICT", "WIRE.WORKER_BUSY",
]);
/** Designed, retryable and idempotent-safe outcomes that may also happen outside a window (bounded by `tolerated_max_ratio`). */
export const ALWAYS_TOLERATED = new Set(["WIRE.CONFLICT"]);
export const isTransport = (code) => typeof code === "string" && (code.startsWith("transport:") || /^http:5\d\d$/u.test(code));
export const RETRYABLE = (code) => isTransport(code) || ["WIRE.DB_UNAVAILABLE", "WIRE.CONFLICT", "WIRE.COMMIT_UNKNOWN", "WIRE.UNAVAILABLE"].includes(code);

export function classify(code, inWindow) {
  if (code === "ok") return "ok";
  if (ALWAYS_TOLERATED.has(code)) return "tolerated";
  if (inWindow && (WINDOW_CODES.has(code) || isTransport(code))) return "expected";
  return "unexpected";
}

/** A fault window `[startMs - 1000, endMs + graceMs]`; an attempt overlapping it counts as "in window". */
export function overlapsWindow(windows, startMs, endMs) {
  return windows.some((w) => startMs <= (w.endMs ?? Infinity) + w.graceMs && endMs >= w.startMs - 1000);
}

export const PROFILES = {
  full: {
    durationMinDefault: 190, sampleS: 60, warmupS: 20 * 60, segmentWarmupS: 5 * 60, faultPeriodS: 300, burstEveryS: 20 * 60, burstSize: 30,
    apiLanes: 4, thinkMs: 150, jobRatePerS: 2, jobDeadlineS: 180, drainS: 600, minSamplesFactor: 0.9,
    bounds: {
      rssGrowthKiB: 64 * 1024, segmentRssGrowthKiB: 48 * 1024, fdGrowth: 32, dbConnectionsMax: 48, dbConnectionsQuiesceMax: 40, queueDepthMax: 300, queueDepthMedianMax: 25,
      latencyP99Ms: { read: 1500, bob_read: 1500, write: 2500, bundle: 3000, enqueue: 3000, events_read: 3000 }, jobSettleP99Ms: 45_000,
      latencyTrendFactor: 2, latencyTrendSlackMs: 50, failureInWindowRatio: 0.05, toleratedRatio: 0.01, jobFailedInWindowRatio: 0.02,
    },
    minFaults: { worker_kill: 3, db_kill: 3, partition: 3, restart_graceful: 2, restart_crash: 2 },
  },
  selfTest: {
    durationMinDefault: 5, sampleS: 10, warmupS: 45, segmentWarmupS: 15, faultPeriodS: 25, burstEveryS: 100, burstSize: 20,
    apiLanes: 3, thinkMs: 200, jobRatePerS: 2, jobDeadlineS: 120, drainS: 240, minSamplesFactor: 0.8,
    bounds: {
      rssGrowthKiB: 64 * 1024, segmentRssGrowthKiB: 48 * 1024, fdGrowth: 32, dbConnectionsMax: 48, dbConnectionsQuiesceMax: 40, queueDepthMax: 300, queueDepthMedianMax: 40,
      latencyP99Ms: { read: 3000, bob_read: 3000, write: 4000, bundle: 4000, enqueue: 4000, events_read: 4000 }, jobSettleP99Ms: 60_000,
      latencyTrendFactor: 3, latencyTrendSlackMs: 200, failureInWindowRatio: 0.1, toleratedRatio: 0.02, jobFailedInWindowRatio: 0.05,
    },
    minFaults: { worker_kill: 1, db_kill: 1, partition: 1, restart_graceful: 1, restart_crash: 1 },
  },
};

/** Fault cycle: every type runs on a rotating schedule; the instance restart always targets B so that A keeps one uninterrupted trend. */
export const FAULT_CYCLE = [
  { type: "worker_kill", instance: "A" }, { type: "db_kill" }, { type: "partition" }, { type: "restart_graceful", instance: "B" },
  { type: "worker_kill", instance: "C" }, { type: "db_kill" }, { type: "partition" }, { type: "restart_crash", instance: "B" }, { type: "worker_kill", instance: "B" },
];

const check = (name, ok, detail) => ({ name, ok: Boolean(ok), detail });

/**
 * Verdict of a finished run. `r` is the data the harness collected (see soak.mjs `collect`). Every check has a stated bound from the
 * profile; the list is the assertion record that goes into the artifact.
 */
export function evaluate(r) {
  const p = r.profile, b = p.bounds, checks = [];
  const expectedSamples = Math.floor(r.config.durationS / p.sampleS);
  checks.push(check("metrics_collected", r.samples.length >= expectedSamples * p.minSamplesFactor,
    `${r.samples.length} samples of an expected ${expectedSamples} (one per ${p.sampleS} s)`));

  const typeCounts = r.faults.reduce((m, f) => m.set(f.type, (m.get(f.type) ?? 0) + 1), new Map());
  for (const [type, min] of Object.entries(p.minFaults)) {
    checks.push(check(`fault_${type}_exercised`, (typeCounts.get(type) ?? 0) >= min, `${typeCounts.get(type) ?? 0} injected, at least ${min} required`));
  }
  const killed = r.faults.filter((f) => f.type === "worker_kill").reduce((s, f) => s + (f.killed ?? 0), 0);
  checks.push(check("worker_kill_hit_running_workers", killed >= 1, `${killed} worker processes killed in total`));
  const terminated = r.faults.filter((f) => f.type === "db_kill").reduce((s, f) => s + (f.terminated ?? 0), 0);
  checks.push(check("db_kill_hit_connections", terminated >= 1, `${terminated} database connections terminated in total`));
  checks.push(check("faults_executed_cleanly", r.faults.every((f) => !f.error), r.faults.filter((f) => f.error).map((f) => `${f.type}: ${f.error}`).join("; ") || "no fault errored"));
  checks.push(check("restart_left_no_orphans", r.faults.every((f) => !f.orphansAfter), `orphaned processes after restarts: ${r.faults.map((f) => f.orphansAfter ?? 0).reduce((s, n) => s + n, 0)}`));

  const unexpected = r.attempts.unexpected;
  checks.push(check("no_unexpected_error_codes", unexpected.length === 0,
    unexpected.length ? unexpected.map((u) => `${u.kind} ${u.code} x${u.count} (e.g. ${u.example})`).join("; ") : `0 of ${r.attempts.total} attempts`));
  checks.push(check("no_logical_failure_outside_fault_windows", r.attempts.logicalFailuresOutside === 0, `${r.attempts.logicalFailuresOutside} of ${r.attempts.logicalTotal} operations failed outside any window`));
  const inWindowRatio = r.attempts.windowAttempts ? r.attempts.windowFailures / r.attempts.windowAttempts : 0;
  checks.push(check("failures_in_windows_bounded", inWindowRatio <= b.failureInWindowRatio, `${r.attempts.windowFailures}/${r.attempts.windowAttempts} attempts inside fault windows failed (${round(inWindowRatio * 100, 2)}%, bound ${b.failureInWindowRatio * 100}%)`));
  const toleratedRatio = r.attempts.total ? r.attempts.tolerated / r.attempts.total : 0;
  checks.push(check("tolerated_retryable_outcomes_bounded", toleratedRatio <= b.toleratedRatio, `${r.attempts.tolerated}/${r.attempts.total} attempts ended WIRE.CONFLICT and were retried (${round(toleratedRatio * 100, 3)}%, bound ${b.toleratedRatio * 100}%)`));
  checks.push(check("tenant_isolation_held", r.attempts.isolationViolations === 0, `${r.attempts.isolationViolations} reads returned a row of another principal or a wrong row count`));

  // All latency lanes and job settlement are exercised in full mode. The short self-test may lack enough samples.
  const fullEvidence = r.config.mode === "full";
  const measured = (s) => s && Number.isSafeInteger(s.n) && s.n >= 20 && Number.isFinite(s.p99) && s.p99 >= 0;
  const latencyOk = (s, bound) => fullEvidence ? measured(s) && s.p99 <= bound : !s || s.n < 20 || s.p99 <= bound;
  const latencyDetail = (s, detail) => fullEvidence && !measured(s) ? `insufficient full-mode evidence (requires at least 20 samples and finite nonnegative p99): ${detail}` : detail;
  for (const [kind, limit] of Object.entries(b.latencyP99Ms)) {
    const s = r.latency[kind];
    checks.push(check(`latency_p99_${kind}`, latencyOk(s, limit), latencyDetail(s, s ? `n=${s.n} p50=${round(s.p50)} p95=${round(s.p95)} p99=${round(s.p99)} ms (bound ${limit} ms, steady state outside fault windows)` : "no samples")));
    const t = r.latencyTrend[kind];
    if (t && t.firstN >= 50 && t.lastN >= 50) {
      checks.push(check(`latency_no_drift_${kind}`, t.lastP50 <= t.firstP50 * b.latencyTrendFactor + b.latencyTrendSlackMs,
        `p50 first third ${round(t.firstP50)} ms, last third ${round(t.lastP50)} ms (bound ${b.latencyTrendFactor}x + ${b.latencyTrendSlackMs} ms)`));
    }
  }
  checks.push(check("job_settle_latency_p99", latencyOk(r.jobs.settle, b.jobSettleP99Ms),
    latencyDetail(r.jobs.settle, r.jobs.settle ? `n=${r.jobs.settle.n} p50=${round(r.jobs.settle.p50)} p99=${round(r.jobs.settle.p99)} ms (bound ${b.jobSettleP99Ms} ms, enqueue to terminal state, outside windows)` : "no samples")));

  // Memory, descriptors, connections and queue over time.
  const trend = (name, series, bound, unit) => {
    const values = series.map((s) => s.v);
    const g = growth(values);
    if (fullEvidence && (g === null || !values.every((v) => Number.isFinite(v) && v >= 0) || !Number.isFinite(g))) {
      checks.push(check(name, false, "insufficient full-mode evidence: too few or invalid post-warmup measurements"));
      return;
    }
    checks.push(check(name, g === null || g <= bound, g === null ? "too few post-warmup samples" : `${round(g)} ${unit} growth after warmup over ${series.length} samples (bound ${bound} ${unit})`));
  };
  // A (Node workers) and C (Python workers) are never restarted: they carry the uninterrupted trend of the whole run.
  for (const name of ["A", "C"]) {
    const steady = r.samples.filter((s) => s.tS >= p.warmupS && s.instances[name]?.up);
    trend(`rss_growth_instance_${name}`, steady.map((s) => ({ v: s.instances[name].rssKiB })), b.rssGrowthKiB, "KiB");
    trend(`fd_growth_instance_${name}`, steady.map((s) => ({ v: s.instances[name].fds })), b.fdGrowth, "fds");
    const slope = slopePerMinute(steady.map((s) => ({ tS: s.tS, v: s.instances[name].rssKiB })));
    checks.push(check(`rss_slope_instance_${name}_recorded`, true, slope === null ? "n/a" : `least-squares slope ${round(slope, 1)} KiB/min after warmup (informational, the bound is the growth check)`));
  }
  for (const [epoch, series] of Object.entries(r.segments)) {
    const usable = series.filter((s) => s.sinceStartS >= p.segmentWarmupS);
    if (usable.length < 8) continue;
    const g = growth(usable.map((s) => s.rssKiB), 3);
    checks.push(check(`rss_growth_instance_B_epoch_${epoch}`, g === null || g <= b.segmentRssGrowthKiB, `${round(g)} KiB growth over ${usable.length} samples (bound ${b.segmentRssGrowthKiB} KiB)`));
  }
  // sample() records an error and omits unavailable DB readings, rather than measuring zero.
  // A fault window may legitimately leave a reading absent; only actual readings contribute to the full-mode bounds.
  const countSeries = (field) => {
    if (!fullEvidence) return { values: r.samples.map((s) => s[field] ?? 0), complete: true, detail: "" };
    const valid = (v) => Number.isSafeInteger(v) && v >= 0;
    const values = r.samples.map((s) => s[field]).filter(valid);
    const unavailable = r.samples.filter((s) => s[field] === undefined && s.inFaultWindow === true && typeof s.error === "string").length;
    const invalid = r.samples.length - values.length - unavailable;
    return { values, complete: values.length > 0 && invalid === 0, detail: `, ${values.length} measured, ${unavailable} unavailable in fault windows, ${invalid} unexplained missing or malformed` };
  };
  const connections = countSeries("dbConnections");
  const maxConnections = Math.max(0, ...connections.values);
  checks.push(check("db_connections_bounded", connections.complete && maxConnections <= b.dbConnectionsMax, `peak ${connections.values.length || !fullEvidence ? maxConnections : "n/a"} server-side connections of the runtime role (bound ${b.dbConnectionsMax})${connections.detail}`));
  const queue = countSeries("queueDepth"), depths = queue.values;
  checks.push(check("queue_depth_bounded", queue.complete && Math.max(0, ...depths) <= b.queueDepthMax && median(depths) <= b.queueDepthMedianMax, `peak ${depths.length || !fullEvidence ? Math.max(0, ...depths) : "n/a"}, median ${median(depths)} queued or running jobs (bounds ${b.queueDepthMax} / ${b.queueDepthMedianMax})${queue.detail}`));

  // Exactly-once and settlement (journal check against the database).
  const j = r.journal;
  checks.push(check("every_job_has_exactly_one_row", j.keysWithoutRow.acked === 0 && j.keysWithDuplicateRows === 0, `${j.keysWithoutRow.acked} acknowledged keys without a row, ${j.keysWithDuplicateRows} keys with more than one row, ${j.keysWithoutRow.unknown} unacknowledged enqueues without a row (allowed)`));
  checks.push(check("every_job_settled", j.unsettled === 0, `${j.unsettled} jobs still QUEUED/RUNNING after the drain (${j.states ? JSON.stringify(j.states) : "n/a"})`));
  checks.push(check("jobs_succeeded", j.failedUnexpected === 0, `${r.jobs.enqueued} enqueued, ${j.states?.SUCCEEDED ?? 0} succeeded, ${j.failedTolerated} failed with a tolerated fault code inside a window, ${j.failedUnexpected} failed unexpectedly${j.failedExamples.length ? ` (e.g. ${j.failedExamples.join("; ")})` : ""}`));
  checks.push(check("failed_jobs_bounded", r.jobs.enqueued === 0 || j.failedTolerated / r.jobs.enqueued <= b.jobFailedInWindowRatio, `${j.failedTolerated}/${r.jobs.enqueued} (bound ${b.jobFailedInWindowRatio * 100}%)`));
  checks.push(check("job_effects_exactly_once", j.stampDuplicates === 0 && j.stampMissing === 0, `${j.stampDuplicates} stamp rows duplicated, ${j.stampMissing} succeeded stamp jobs without their row (${j.stampJobsSucceeded} succeeded stamp jobs)`));
  checks.push(check("event_stream_followed_without_gaps", (j.eventsExpired ?? 0) === 0, `${j.eventsExpired ?? 0} times the tailing reader fell behind the retained window (${j.eventsRead ?? 0} events read in total)`));
  checks.push(check("job_events_exactly_once", j.eventDuplicates === 0 && j.eventMissing === 0, `${j.eventDuplicates} events duplicated, ${j.eventMissing} succeeded stamp jobs without their event`));
  checks.push(check("keyed_writes_exactly_once", j.bundleDuplicates === 0 && j.bundleMissingAcked === 0, `${j.bundleDuplicates} bundle rows duplicated, ${j.bundleMissingAcked} acknowledged bundles without their row (${j.bundlesAcked} acknowledged, ${j.bundlesUnknown} with an unknown outcome)`));
  checks.push(check("no_foreign_rows", j.orphanStampTags === 0, `${j.orphanStampTags} stamp rows with a tag the harness never issued`));
  checks.push(check("effects_settled", j.effectsUnresolved <= j.failedTolerated, `${j.effectsUnresolved} effect journal rows PENDING or UNKNOWN (at most ${j.failedTolerated}, the tolerated failed jobs; ${JSON.stringify(j.effectStates)})`));

  // Leaks.
  const l = r.leaks;
  checks.push(check("no_worker_processes_at_quiesce", Object.values(l.workersAtQuiesce).every((n) => n === 0), JSON.stringify(l.workersAtQuiesce)));
  for (const name of Object.keys(l.fdsIdleBaseline)) {
    const growthFds = l.fdsAtQuiesce[name] - l.fdsIdleBaseline[name];
    checks.push(check(`no_fd_leak_${name}`, growthFds <= b.fdGrowth, `idle ${l.fdsIdleBaseline[name]} at start, ${l.fdsAtQuiesce[name]} after the run (bound +${b.fdGrowth})`));
  }
  checks.push(check("db_connections_at_quiesce_bounded", l.dbConnectionsAtQuiesce <= b.dbConnectionsQuiesceMax, `${l.dbConnectionsAtQuiesce} (bound ${b.dbConnectionsQuiesceMax})`));
  checks.push(check("no_processes_after_stop", l.processesAfterStop === 0, `${l.processesAfterStop} processes left in the instances' process groups`));
  checks.push(check("no_db_connections_after_stop", l.dbConnectionsAfterStop === 0, `${l.dbConnectionsAfterStop} connections of the runtime role left after both instances stopped`));
  checks.push(check("graceful_stop_within_deadline", l.stopSignals.every((s) => s.exited), JSON.stringify(l.stopSignals)));
  checks.push(check("harness_memory_bounded", !r.harnessRss || growth(r.harnessRss.map((s) => s.v)) === null || growth(r.harnessRss.map((s) => s.v)) <= 128 * 1024, `harness RSS growth ${round(growth((r.harnessRss ?? []).map((s) => s.v)))} KiB (the harness itself is not the leak)`));

  return { ok: checks.every((c) => c.ok), checks };
}

export function renderMarkdown(r, verdict) {
  const lines = [];
  lines.push(`# Long soak ${r.config.mode} on ${r.config.backend}: ${verdict.ok ? "PASS" : "FAIL"}`);
  lines.push("", `Duration of load: ${round(r.config.elapsedS / 60, 1)} min (configured ${round(r.config.durationS / 60, 1)} min), ${r.samples.length} metric samples every ${r.profile.sampleS} s, ${r.faults.length} injected faults.`);
  lines.push(`Runner: ${r.config.host}. Binary: \`${r.config.binaryVersion}\`. Deployment N (Node workers) has instances A (never restarted) and B (restarted by the faults); deployment P (Python workers) has instance C (never restarted).`, "");
  lines.push("| Check | Result | Detail |", "| --- | --- | --- |");
  for (const c of verdict.checks) lines.push(`| ${c.name} | ${c.ok ? "ok" : "**FAIL**"} | ${String(c.detail).replaceAll("|", "\\|")} |`);
  lines.push("", "## Operations", "", "| Kind | Logical ops | Failed (final) | p50 ms | p95 ms | p99 ms |", "| --- | --- | --- | --- | --- | --- |");
  for (const [kind, s] of Object.entries(r.latency)) lines.push(`| ${kind} | ${r.attempts.byKind[kind]?.logical ?? 0} | ${r.attempts.byKind[kind]?.failed ?? 0} | ${round(s?.p50)} | ${round(s?.p95)} | ${round(s?.p99)} |`);
  lines.push("", `Jobs: ${r.jobs.enqueued} enqueued (${JSON.stringify(r.jobs.byKind)}), settle latency p50 ${round(r.jobs.settle?.p50)} ms, p99 ${round(r.jobs.settle?.p99)} ms; attempts histogram ${JSON.stringify(r.jobs.attemptsHistogram)}.`);
  lines.push("", "## Error codes (attempt level)", "", "| Class | Code | Count |", "| --- | --- | --- |");
  for (const e of r.attempts.codes) lines.push(`| ${e.class} | ${e.code} | ${e.count} |`);
  lines.push("", "## Faults", "", "| # | Type | Instance | Start s | Duration s | Detail |", "| --- | --- | --- | --- | --- | --- |");
  r.faults.forEach((f, i) => lines.push(`| ${i + 1} | ${f.type} | ${f.instance ?? "-"} | ${round(f.startS, 0)} | ${round(f.endS - f.startS, 1)} | ${f.detail ?? ""} |`));
  return lines.join("\n") + "\n";
}
