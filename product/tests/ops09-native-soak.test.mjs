// OPS-09 on the native product path: the real `aip service serve` binary with JWT identities, worker-backed operations and direct reads,
// a database fault (every idle backend terminated once) and the server process's own memory and child processes. Bounded for CI.
// Numbers are measurements of the machine that ran them, not a service-level claim; the assertions are structural.
//   AIP_SOAK_SECONDS=20 AIP_BIN=<path to aip> node --test product/tests/ops09-native-soak.test.mjs
import assert from "node:assert/strict";
import { after, test } from "node:test";
import { spawnSync } from "node:child_process";
import { cleanupTemp, psql, startFixture } from "../test-support/service-fixture.mjs";

const seconds = Math.min(300, Math.max(5, Number(process.env.AIP_SOAK_SECONDS ?? 20)));
const lanes = Math.min(8, Math.max(1, Number(process.env.AIP_SOAK_LANES ?? 4)));
const definition = `
resource Member { fields { id: Id } }
actor Member
resource Item { fields { id: Id; owner: Member; label: Text } rows read when owner = actor
  expose read { select id, label; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } } }
operation read measure { input { label: Text } output { n: Int } allow actor != null effect none deadline 2s implementation "s.measure" }
`;
const extension = `export function measure(input) { return { n: input.label.length }; }\n`;
const rss = (pid) => Number(spawnSync("ps", ["-o", "rss=", "-p", String(pid)], { encoding: "utf8" }).stdout.trim()) || 0;
const children = (pid) => spawnSync("pgrep", ["-P", String(pid)], { encoding: "utf8" }).stdout.split("\n").filter(Boolean).length;
const percentile = (sorted, p) => (sorted.length ? sorted[Math.min(sorted.length, Math.max(1, Math.ceil(sorted.length * p))) - 1] : null);
let f;
after(async () => { await f?.stop(); cleanupTemp(); });

test(`native service soak (${seconds}s, ${lanes} lanes) recovers from a database fault and keeps memory and processes bounded`, { timeout: (seconds + 120) * 1000 }, async () => {
  f = await startFixture({
    definition, actors: { alice: 1 }, extensions: { "s.mjs": extension }, python: false,
    seed: "INSERT INTO ${S}.member(id) VALUES (1); INSERT INTO ${S}.item(id, owner_id, label) VALUES (1, 1, 'a'), (2, 1, 'b');",
    // The default per-principal limiter would turn a soak into a 429 test; its behaviour is measured separately (overload phase).
    config: { rate_limit: null },
  });
  const pid = f.child.pid;
  const started = Date.now();
  const total = seconds * 1000, faultAt = total * 0.4, recovered = faultAt + 5000;
  const rows = [];
  const lane = async (index) => {
    let cycle = 0;
    while (Date.now() - started < total) {
      cycle += 1;
      const elapsed = Date.now() - started;
      const window = elapsed < faultAt - 1000 ? "before" : elapsed < recovered ? "fault" : "after";
      const kind = cycle % 3 === 0 ? "read" : "operation";
      const t = performance.now();
      let ok = false, code;
      try {
        const reply = kind === "read"
          ? await f.post("/read", { query: { read: "Item", select: ["id", "label"] } }, { token: "alice" })
          : await f.post("/operation", { operation: "measure", input: { label: `lane ${index} cycle ${cycle}` } }, { token: "alice" });
        ok = reply.body.ok === true; code = reply.body.code;
      } catch (error) { code = String(error.cause?.code ?? error.message); }
      // WORKER_BUSY is the designed, retryable shedding of load past the per-principal worker limit; it is counted as shed, not as a failure.
      const shed = !ok && code === "WIRE.WORKER_BUSY";
      rows.push({ kind, window, ms: performance.now() - t, ok, shed, code });
    }
  };
  const rssStart = rss(pid);
  const work = Array.from({ length: lanes }, (_, index) => lane(index));
  await new Promise((r) => setTimeout(r, faultAt));
  const rssMid = rss(pid);
  const terminated = Number(psql(`SELECT count(*) FROM (SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = current_database() AND pid <> pg_backend_pid() AND state = 'idle') t`));
  await Promise.all(work);
  const elapsedS = (Date.now() - started) / 1000;
  const rssEnd = rss(pid);
  await new Promise((r) => setTimeout(r, 3000));
  const workersLeft = children(pid);
  const connections = Number(psql("SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND pid <> pg_backend_pid()"));
  const completed = rows.filter((r) => r.ok).length;
  const shedCount = rows.filter((r) => r.shed).length;
  const failedRows = rows.filter((r) => !r.ok && !r.shed);
  const windows = [];
  for (const window of ["before", "fault", "after"]) for (const kind of ["operation", "read"]) {
    const ok = rows.filter((r) => r.window === window && r.kind === kind && r.ok).map((r) => r.ms).sort((a, b) => a - b);
    windows.push({ window, kind, ok: ok.length, failed: failedRows.filter((r) => r.window === window && r.kind === kind).length,
      p50_ms: percentile(ok, 0.5), p95_ms: percentile(ok, 0.95), p99_ms: percentile(ok, 0.99) });
  }
  console.log("OPS09_NATIVE_SOAK " + JSON.stringify({ seconds, lanes, elapsed_s: elapsedS, completed, shed_worker_busy: shedCount, failed: failedRows.length,
    throughput_per_s: completed / elapsedS, terminated_idle_backends: terminated, server_rss_kib: { start: rssStart, mid: rssMid, end: rssEnd },
    workers_left: workersLeft, db_connections_left: connections, failure_codes: Object.fromEntries(failedRows.map((r) => r.code ?? "none").reduce((m, c) => m.set(c, (m.get(c) ?? 0) + 1), new Map())), windows }));

  assert.ok(completed > lanes, `the workload made progress: ${completed}`);
  const after = rows.filter((r) => r.window === "after");
  assert.ok(after.some((r) => r.ok), "work continued after the fault");
  assert.deepEqual(after.filter((r) => !r.ok && !r.shed).map((r) => r.code), [], "no request fails after the recovery window");
  assert.deepEqual(rows.filter((r) => r.window === "before" && !r.ok && !r.shed).map((r) => r.code), [], "no request fails before the fault");
  assert.ok(failedRows.length * 20 <= rows.length, `failures during the fault stay within 5%: ${failedRows.length}/${rows.length}`);
  assert.ok(completed > shedCount / 10, "worker admission still serves work while shedding");
  assert.equal(workersLeft, 0, "worker processes left behind");
  assert.ok(connections <= 40, `connections stay within the pool bound: ${connections}`);
  assert.ok(rssEnd - rssMid < 64 * 1024, `server memory after the fault grew by ${rssEnd - rssMid} KiB`);
});
