// OPS-09 long soak: unit tests of the verdict logic (product/tools/long-soak/lib.mjs). The harness only has value if it can fail, so each
// control below corrupts one property of an otherwise passing synthetic run and expects exactly that check to fail.
//   node --test product/tests/long-soak-lib.test.mjs
import assert from "node:assert/strict";
import test from "node:test";
import { FAULT_CYCLE, PROFILES, classify, evaluate, growth, overlapsWindow, percentile, slopePerMinute } from "../tools/long-soak/lib.mjs";

const profile = PROFILES.full;
const DURATION_S = 3 * 3600;

function passingRun() {
  const samples = [];
  for (let tS = 60; tS <= DURATION_S; tS += 60) {
    const instance = (rss) => ({ up: true, epoch: 1, sinceStartS: tS, rssKiB: rss, fds: 40, workers: 1 });
    samples.push({ tS, instances: { A: instance(90_000 + (tS < 1200 ? tS * 10 : 12_000)), B: instance(80_000), C: instance(70_000 + (tS < 1200 ? tS * 5 : 6_000)) }, dbConnections: 12, queueDepth: 2 });
  }
  const segment = Array.from({ length: 30 }, (_, i) => ({ sinceStartS: 300 + i * 60, rssKiB: 80_000 + (i % 3) * 100 }));
  const latency = (p50, p99) => ({ n: 5000, p50, p95: (p50 + p99) / 2, p99 });
  return {
    profile,
    config: { mode: "full", backend: "postgres-17", durationS: DURATION_S, elapsedS: DURATION_S, host: "test", binaryVersion: "aip test", faultPeriodS: 300, firstFaultS: 180, poolMax: 8 },
    samples,
    faults: Array.from({ length: 36 }, (_, i) => {
      const spec = FAULT_CYCLE[i % FAULT_CYCLE.length];
      return { ...spec, startS: 180 + i * 300, endS: 190 + i * 300, killed: spec.type === "worker_kill" ? 1 : undefined, terminated: spec.type === "db_kill" ? 4 : undefined, orphansAfter: 0 };
    }),
    segments: { 1: segment, 2: segment },
    harnessRss: samples.map((s, i) => ({ v: 60_000 + (i % 5) * 100 })),
    attempts: {
      total: 200_000, tolerated: 3, windowAttempts: 20_000, windowFailures: 90, logicalTotal: 190_000, logicalFailuresOutside: 0, isolationViolations: 0, unexpected: [],
      byKind: {}, codes: [],
    },
    latency: { read: latency(12, 120), bob_read: latency(12, 120), write: latency(20, 200), bundle: latency(30, 300), enqueue: latency(25, 250), events_read: latency(15, 150) },
    latencyTrend: { read: { firstN: 9000, lastN: 9000, firstP50: 12, lastP50: 13 }, write: { firstN: 4000, lastN: 4000, firstP50: 20, lastP50: 21 } },
    jobs: { enqueued: 20_000, settle: latency(900, 6000) },
    journal: {
      keysWithoutRow: { acked: 0, unknown: 0 }, keysWithDuplicateRows: 0, unsettled: 0, states: { SUCCEEDED: 19_990, FAILED: 10 }, failedTolerated: 10, failedUnexpected: 0,
      failedExamples: [], stampJobsSucceeded: 8000, stampDuplicates: 0, stampMissing: 0, eventDuplicates: 0, eventMissing: 0, bundleDuplicates: 0, bundleMissingAcked: 0,
      bundlesAcked: 30_000, bundlesUnknown: 0, orphanStampTags: 0, effectStates: { SUCCEEDED: 16_000 }, effectsUnresolved: 0, eventsExpired: 0, eventsRead: 8000,
    },
    leaks: {
      workersAtQuiesce: { A: 0, B: 0, C: 0 }, fdsIdleBaseline: { A: 14, B: 14, C: 14 }, fdsAtQuiesce: { A: 18, B: 17, C: 18 }, dbConnectionsAtQuiesce: 6,
      processesAfterStop: 0, dbConnectionsAfterStop: 0, stopSignals: [{ instance: "A", exited: true }],
    },
  };
}
const failing = (run) => evaluate(run).checks.filter((c) => !c.ok).map((c) => c.name);

test("a healthy synthetic run passes every check", () => {
  const verdict = evaluate(passingRun());
  assert.deepEqual(verdict.checks.filter((c) => !c.ok), []);
  assert.equal(verdict.ok, true);
  assert.ok(verdict.checks.length > 40);
});

test("a memory leak on the instance that is never restarted fails the growth bound", () => {
  const run = passingRun();
  run.samples.forEach((s) => { s.instances.A.rssKiB += s.tS * 20; }); // 20 KiB per second, about 216 MiB over three hours
  assert.deepEqual(failing(run), ["rss_growth_instance_A"]);
});

test("a descriptor leak fails the trend and the idle comparison", () => {
  const run = passingRun();
  run.samples.forEach((s) => { s.instances.C.fds += Math.floor(s.tS / 60); });
  run.leaks.fdsAtQuiesce.C = 14 + 180;
  assert.deepEqual(failing(run).sort(), ["fd_growth_instance_C", "no_fd_leak_C"]);
});

test("a restarted instance that grows within one epoch fails its segment check", () => {
  const run = passingRun();
  run.segments[2] = run.segments[2].map((s, i) => ({ ...s, rssKiB: s.rssKiB + i * 4000 }));
  assert.deepEqual(failing(run), ["rss_growth_instance_B_epoch_2"]);
});

test("an unexpected error code, a failure outside every window and an isolation breach each fail", () => {
  const run = passingRun();
  run.attempts.unexpected = [{ kind: "read@N", code: "WIRE.INTERNAL", count: 2, example: "{}" }];
  run.attempts.logicalFailuresOutside = 1;
  run.attempts.isolationViolations = 1;
  assert.deepEqual(failing(run).sort(), ["no_logical_failure_outside_fault_windows", "no_unexpected_error_codes", "tenant_isolation_held"]);
});

test("a duplicated effect, a missing event and an unsettled job fail the journal checks", () => {
  const run = passingRun();
  run.journal.stampDuplicates = 1;
  run.journal.eventMissing = 1;
  run.journal.unsettled = 2;
  run.journal.eventsExpired = 1;
  run.journal.keysWithDuplicateRows = 1;
  run.journal.bundleMissingAcked = 3;
  assert.deepEqual(failing(run).sort(), ["event_stream_followed_without_gaps", "every_job_has_exactly_one_row", "every_job_settled", "job_effects_exactly_once", "job_events_exactly_once", "keyed_writes_exactly_once"]);
});

test("a latency regression and a slow drift fail, a drift below the bound passes", () => {
  const run = passingRun();
  run.latency.read.p99 = 1600;
  run.latencyTrend.write.lastP50 = 20 * 2 + 51;
  assert.deepEqual(failing(run).sort(), ["latency_no_drift_write", "latency_p99_read"]);
  run.latency.read.p99 = 1400;
  run.latencyTrend.write.lastP50 = 20 * 2 + 49;
  assert.deepEqual(failing(run), []);
});

test("leftover workers, processes and connections fail the leak checks", () => {
  const run = passingRun();
  run.leaks.workersAtQuiesce.B = 1;
  run.leaks.processesAfterStop = 2;
  run.leaks.dbConnectionsAfterStop = 1;
  run.leaks.stopSignals = [{ instance: "B", exited: false }];
  assert.deepEqual(failing(run).sort(), ["graceful_stop_within_deadline", "no_db_connections_after_stop", "no_processes_after_stop", "no_worker_processes_at_quiesce"]);
});

test("a run that skipped a fault type, or whose faults hit nothing, fails", () => {
  const run = passingRun();
  run.faults = run.faults.filter((f) => f.type !== "partition");
  run.faults.forEach((f) => { if (f.type === "worker_kill") f.killed = 0; });
  assert.deepEqual(failing(run).sort(), ["fault_partition_exercised", "worker_kill_hit_running_workers"]);
});

test("a run that stopped sampling early fails the metrics check", () => {
  const run = passingRun();
  run.samples = run.samples.slice(0, 50);
  const names = failing(run);
  assert.ok(names.includes("metrics_collected"));
});

test("a queue that never drains and a connection pool that grows fail", () => {
  const run = passingRun();
  run.samples.forEach((s) => { s.queueDepth = 500; s.dbConnections = 90; });
  assert.deepEqual(failing(run).sort(), ["db_connections_bounded", "queue_depth_bounded"]);
});

test("classification: tolerated outside windows, expected only inside, everything else unexpected", () => {
  assert.equal(classify("ok", false), "ok");
  assert.equal(classify("WIRE.CONFLICT", false), "tolerated");
  assert.equal(classify("WIRE.DB_UNAVAILABLE", false), "unexpected");
  assert.equal(classify("WIRE.DB_UNAVAILABLE", true), "expected");
  assert.equal(classify("transport:ECONNREFUSED", true), "expected");
  assert.equal(classify("transport:ECONNREFUSED", false), "unexpected");
  assert.equal(classify("WIRE.INTERNAL", true), "unexpected");
  assert.equal(classify("http:502", true), "expected");
  assert.equal(classify("invalid:alice rows", true), "unexpected");
});

test("windows: an attempt overlapping the window or its grace period is inside, one well before or after is not", () => {
  const windows = [{ startMs: 10_000, endMs: 20_000, graceMs: 5000 }, { startMs: 100_000, endMs: null, graceMs: 5000 }];
  assert.equal(overlapsWindow(windows, 9_500, 9_900), true, "inside the one second slack before the fault");
  assert.equal(overlapsWindow(windows, 5_000, 8_000), false);
  assert.equal(overlapsWindow(windows, 24_000, 24_500), true, "inside the grace period");
  assert.equal(overlapsWindow(windows, 26_000, 27_000), false);
  assert.equal(overlapsWindow(windows, 200_000, 200_100), true, "an open window has no end");
});

test("statistics: percentile, growth and slope", () => {
  assert.equal(percentile([5, 1, 3, 2, 4], 0.5), 3);
  assert.equal(percentile([1, 2, 3, 4, 5, 6, 7, 8, 9, 10], 0.99), 10);
  assert.equal(percentile([], 0.5), null);
  assert.equal(growth([10, 10, 10, 10, 10, 10, 12, 12, 12, 12, 12, 12], 3), 2);
  assert.equal(growth([1, 2], 5), null, "too few points to claim a trend");
  const points = Array.from({ length: 30 }, (_, i) => ({ tS: i * 60, v: 1000 + i * 25 }));
  assert.ok(Math.abs(slopePerMinute(points) - 25) < 1e-9);
});

test("full mode requires measured latency and job settlement percentiles", () => {
  const invalid = [undefined, null, { n: 19, p99: 99999 }, { n: 0, p99: 0 }, { n: 20.5, p99: 0 }, { n: 20, p99: null }, { n: 20, p99: NaN }, { n: 20, p99: Infinity }, { n: 20, p99: -1 }];
  for (const kind of Object.keys(profile.bounds.latencyP99Ms)) {
    for (const value of invalid) {
      const run = passingRun();
      run.latency[kind] = value;
      assert.deepEqual(failing(run), [`latency_p99_${kind}`], `${kind} must have measured evidence`);
    }
  }
  for (const value of invalid) {
    const run = passingRun();
    run.jobs.settle = value;
    assert.deepEqual(failing(run), ["job_settle_latency_p99"]);
  }
  const run = passingRun();
  for (const [kind, bound] of Object.entries(profile.bounds.latencyP99Ms)) run.latency[kind] = { n: 20, p99: bound };
  run.jobs.settle = { n: 20, p99: profile.bounds.jobSettleP99Ms };
  assert.deepEqual(failing(run), []);
});

test("full mode requires sufficient finite uninterrupted instance trend measurements", () => {
  for (const name of ["A", "C"]) {
    const missing = passingRun();
    missing.samples.forEach((s) => { delete s.instances[name]; });
    assert.deepEqual(failing(missing), [`rss_growth_instance_${name}`, `fd_growth_instance_${name}`]);
    const short = passingRun();
    short.samples.forEach((s, i) => { if (i >= 24) s.instances[name].up = false; });
    assert.deepEqual(failing(short), [`rss_growth_instance_${name}`, `fd_growth_instance_${name}`]);
    for (const value of [null, undefined, NaN, Infinity, -1]) {
      for (const [field, checkName] of [["rssKiB", "rss"], ["fds", "fd"]]) {
        const corrupt = passingRun();
        corrupt.samples[30].instances[name][field] = value;
        assert.deepEqual(failing(corrupt), [`${checkName}_growth_instance_${name}`]);
      }
    }
  }
});

test("self-test retains short-window evidence exemptions and full mode retains optional restarted segments", () => {
  const run = passingRun();
  run.config.mode = "self-test";
  run.profile = PROFILES.selfTest;
  run.config.durationS = run.config.elapsedS = 300;
  run.latency = {};
  run.jobs.settle = null;
  run.samples.forEach((s) => { delete s.instances.A; delete s.instances.C; });
  assert.deepEqual(failing(run), []);
  const full = passingRun();
  full.segments = { 1: [{ sinceStartS: 300, rssKiB: 80000 }] };
  full.harnessRss = undefined;
  assert.deepEqual(failing(full), []);
});

test("full mode rejects absent or malformed required database count series", () => {
  for (const [field, name] of [["dbConnections", "db_connections_bounded"], ["queueDepth", "queue_depth_bounded"]]) {
    const absent = passingRun();
    absent.samples.forEach((s) => { delete s[field]; s.inFaultWindow = true; s.error = "sample unavailable"; });
    assert.deepEqual(failing(absent), [name]);
    const unexplained = passingRun();
    unexplained.samples[30].inFaultWindow = true;
    delete unexplained.samples[30][field];
    assert.deepEqual(failing(unexplained), [name]);
    const missingOutside = passingRun();
    missingOutside.samples[30].inFaultWindow = false;
    missingOutside.samples[30].error = "sample unavailable";
    delete missingOutside.samples[30][field];
    assert.deepEqual(failing(missingOutside), [name]);
    for (const value of [null, NaN, Infinity, -1, 1.5, "0"]) {
      const malformed = passingRun();
      malformed.samples[30].inFaultWindow = true;
      malformed.samples[30][field] = value;
      assert.deepEqual(failing(malformed), [name]);
    }
    const zero = passingRun();
    zero.samples.forEach((s) => { s[field] = 0; });
    assert.deepEqual(failing(zero), []);
  }
});

test("full mode omits genuinely unmeasured fault-window counts rather than inventing zeros", () => {
  const run = passingRun();
  run.samples.forEach((s, i) => {
    s.inFaultWindow = i % 2 === 0;
    if (s.inFaultWindow) { delete s.dbConnections; delete s.queueDepth; s.error = "sample unavailable"; }
    else { s.dbConnections = 12; s.queueDepth = 26; }
  });
  // All observed queue values are above the existing median bound, though
  // the old artificial zeros made the median zero. Connection peak is valid.
  assert.deepEqual(failing(run), ["queue_depth_bounded"]);
  run.samples.forEach((s) => { if (!s.inFaultWindow) s.queueDepth = 25; });
  assert.deepEqual(failing(run), []);
  // The sampler queries connections before queueCounts. If the second
  // query throws, the connection count already stored remains measured.
  const partial = passingRun();
  partial.samples[30].inFaultWindow = true;
  partial.samples[30].error = "queue sample unavailable";
  partial.samples[30].dbConnections = 0;
  delete partial.samples[30].queueDepth;
  assert.deepEqual(failing(partial), []);
  partial.samples[30].dbConnections = profile.bounds.dbConnectionsMax + 1;
  assert.deepEqual(failing(partial), ["db_connections_bounded"]);
  const selfTest = passingRun();
  selfTest.config.mode = "self-test";
  selfTest.profile = PROFILES.selfTest;
  selfTest.config.durationS = selfTest.config.elapsedS = 300;
  selfTest.samples.forEach((s) => { delete s.dbConnections; delete s.queueDepth; });
  assert.deepEqual(failing(selfTest), []);
});
