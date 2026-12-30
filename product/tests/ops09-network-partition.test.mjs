// OPS-09 network partition: the real `aip service serve` binary talks to PostgreSQL through a toxiproxy container, and the link is
// cut three ways (a black hole that drops every packet and never closes, a TCP reset, a closed listener). Asserted: every request ends
// with a typed code within a bounded time (nothing hangs), `/ready` reports the outage, a write that could not commit never
// applies twice, a durable job that lost its database mid-run still settles once the link is back, and nothing is left behind.
//   AIP_TEST_TOXIPROXY_API=http://127.0.0.1:8474 AIP_TEST_TOXIPROXY_UPSTREAM=host.docker.internal:55650 \
//   AIP_TEST_TOXIPROXY_BIND=0.0.0.0:25660 AIP_TEST_TOXIPROXY_LISTEN=127.0.0.1:25660 AIP_BIN=<aip> node --test product/tests/ops09-network-partition.test.mjs
// The proxy container (`ghcr.io/shopify/toxiproxy`) must be run by the caller; it is never started here.
// The proxy port must lie outside the kernel's ephemeral (outgoing source port) range: after the earlier soak steps an idle client
// connection can still hold a port of that range as its source port, and a listener cannot bind it (EADDRINUSE, FINAL-15).
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { cleanupTemp, startFixture, psql } from "../test-support/service-fixture.mjs";

const api = process.env.AIP_TEST_TOXIPROXY_API;
const upstream = process.env.AIP_TEST_TOXIPROXY_UPSTREAM;
const bind = process.env.AIP_TEST_TOXIPROXY_BIND ?? "0.0.0.0:25660";
const listen = process.env.AIP_TEST_TOXIPROXY_LISTEN ?? "127.0.0.1:25660";
const proxyName = `aip_ops09_${process.pid}`;
assert.ok(api && upstream, "set AIP_TEST_TOXIPROXY_API and AIP_TEST_TOXIPROXY_UPSTREAM to a run-owned toxiproxy (see the header)");

// The kernel's range of automatically assigned outgoing source ports (Linux /proc, macOS sysctl); null when it cannot be read.
const ephemeralRange = () => {
  try {
    if (process.platform === "linux") {
      const [low, high] = readFileSync("/proc/sys/net/ipv4/ip_local_port_range", "utf8").trim().split(/\s+/u).map(Number);
      return { low, high };
    }
    const value = (name) => Number(spawnSync("sysctl", ["-n", name], { encoding: "utf8" }).stdout.trim());
    return { low: value("net.inet.ip.portrange.first"), high: value("net.inet.ip.portrange.last") };
  } catch { return null; }
};
const range = ephemeralRange();
for (const address of [bind, listen]) {
  const port = Number(address.slice(address.lastIndexOf(":") + 1));
  assert.ok(!(range && Number.isFinite(range.low) && port >= range.low && port <= range.high),
    `${address}: port ${port} is inside the ephemeral source-port range ${range?.low}-${range?.high}; a client connection can hold it and make the proxy bind fail with EADDRINUSE. Use a port below ${range?.low}.`);
}

const definition = `
resource Member { fields { id: Id } }
actor Member
resource Item { fields { id: Id; owner: Member; n: Int(0..1000000) } rows read when owner = actor
  expose read { select id, n; filter id.eq; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } }
  transition bump { allow owner = actor; from true; patch n }
  expose apply bump { target id; bulk maxRows 1 } }
operation job slow { input {} output { length: Int } allow actor != null effect none deadline 60s implementation "p.slow" }
operation job quick { input { text: Text(1..100) } output { length: Int } allow actor != null effect none deadline 20s implementation "p.quick" }
`;
const extension = `export function quick(input) { return { length: input.text.length }; }
export async function slow() { await new Promise((r) => setTimeout(r, 3000)); return { length: 1 }; }\n`;

const toxi = async (method, path, body) => {
  const response = await fetch(api + path, { method, headers: { "content-type": "application/json" }, body: body ? JSON.stringify(body) : undefined });
  const text = await response.text();
  assert.ok(response.ok || method === "DELETE", `toxiproxy ${method} ${path}: ${response.status} ${text}`);
  return text ? JSON.parse(text) : {};
};
const cut = {
  blackhole: () => Promise.all(["upstream", "downstream"].map((stream) => toxi("POST", `/proxies/${proxyName}/toxics`, { name: `hole_${stream}`, type: "timeout", stream, toxicity: 1, attributes: { timeout: 0 } }))),
  reset: () => Promise.all(["upstream", "downstream"].map((stream) => toxi("POST", `/proxies/${proxyName}/toxics`, { name: `reset_${stream}`, type: "reset_peer", stream, toxicity: 1, attributes: { timeout: 0 } }))),
  closed: () => toxi("POST", `/proxies/${proxyName}`, { enabled: false }),
};
const heal = async () => {
  const toxics = await toxi("GET", `/proxies/${proxyName}/toxics`);
  for (const t of toxics) await toxi("DELETE", `/proxies/${proxyName}/toxics/${t.name}`);
  await toxi("POST", `/proxies/${proxyName}`, { enabled: true });
};

const children = (pid) => spawnSync("pgrep", ["-P", String(pid)], { encoding: "utf8" }).stdout.split("\n").filter(Boolean).length;
const typed = (reply) => reply.body.ok === true || (typeof reply.body.code === "string" && reply.body.code.startsWith("WIRE."));
const timed = async (call) => { const t = Date.now(); const reply = await call(); return { reply, ms: Date.now() - t }; };
const read = (f) => f.post("/read", { query: { read: "Item", select: ["id", "n"] } }, { token: "alice" });
const ready = async (f) => (await fetch(f.base + "/ready")).status;

let f;
before(async () => {
  await toxi("POST", "/proxies", { name: proxyName, listen: bind, upstream, enabled: true });
  const [host, port] = listen.split(":");
  const direct = process.env.AIP_TEST_DATABASE_URL;
  assert.ok(direct, "AIP_TEST_DATABASE_URL names the database behind the proxy");
  process.env.AIP_TOXI_DATABASE = direct.replace(/host=\S+/u, `host=${host}`).replace(/port=\S+/u, `port=${port}`);
  f = await startFixture({
    definition, actors: { alice: 1 }, extensions: { "p.mjs": extension }, python: false,
    seed: "INSERT INTO ${S}.member(id) VALUES (1); INSERT INTO ${S}.item(id, owner_id, n) VALUES (1, 1, 0), (2, 1, 0), (3, 1, 0);",
    config: { rate_limit: null, database_url_env: "AIP_TOXI_DATABASE", db_pool: { max_size: 4, acquire_timeout_ms: 2000, idle_timeout_ms: 60000 } },
  });
});
after(async () => {
  await f?.stop();
  await toxi("DELETE", `/proxies/${proxyName}`).catch(() => {});
  cleanupTemp();
});

const modes = [["blackhole", 20_000], ["reset", 15_000], ["closed", 15_000]];
for (const [mode, budgetMs] of modes) {
  test(`a ${mode} partition ends every request with a typed code in bounded time, the write never applies twice, and the service heals`, { timeout: 180_000 }, async () => {
    const healthy = await read(f);
    assert.equal(healthy.body.ok, true, `healthy before the cut: ${JSON.stringify(healthy.body)}`);
    assert.equal(await ready(f), 200);
    const id = { blackhole: 1, reset: 2, closed: 3 }[mode];
    await cut[mode]();
    const outcomes = await Promise.all([
      ...Array.from({ length: 6 }, () => timed(() => read(f))),
      timed(() => f.post("/apply", { key: `partition-${mode}`, request: { apply: "Item.bump", target: { ids: [String(id)] }, values: { n: 41 } } }, { token: "alice" })),
    ]);
    const codes = [...new Set(outcomes.map(({ reply }) => reply.body.ok === true ? "ok" : reply.body.code))];
    const slowest = Math.max(...outcomes.map(({ ms }) => ms));
    console.log("OPS09_PARTITION " + JSON.stringify({ mode, codes, slowest_ms: slowest, statuses: [...new Set(outcomes.map(({ reply }) => reply.status))] }));
    for (const { reply, ms } of outcomes) {
      assert.ok(typed(reply), `typed outcome: ${JSON.stringify(reply.body)}`);
      assert.ok(ms < budgetMs, `no request outlives its budget (${ms} ms >= ${budgetMs})`);
    }
    assert.ok(outcomes.slice(0, 6).every(({ reply }) => reply.body.ok === false), "a read cannot succeed while the database is unreachable");
    // /ready reports the outage within the probe budget.
    let status = 200;
    for (let i = 0; i < 10 && status === 200; i += 1) status = await ready(f);
    assert.equal(status, 503, "/ready reports an unreachable database");
    // The write either committed before the cut or did not commit; it never committed twice.
    const afterCut = Number(psql(`SELECT n FROM ${f.schema}.item WHERE id = ${id}`));
    assert.ok(afterCut === 0 || afterCut === 41, `row state is old or new, never a mix: ${afterCut}`);

    await heal();
    let recovered = false;
    for (let i = 0; i < 60 && !recovered; i += 1) {
      recovered = (await read(f)).body.ok === true;
      if (!recovered) await new Promise((r) => setTimeout(r, 500));
    }
    assert.ok(recovered, "reads succeed again after the link is restored, with no restart");
    assert.equal(await ready(f), 200);
    // The same key finishes the write exactly once; a second send replays it.
    const resend = await f.post("/apply", { key: `partition-${mode}`, request: { apply: "Item.bump", target: { ids: [String(id)] }, values: { n: 41 } } }, { token: "alice" });
    assert.equal(resend.body.ok, true, JSON.stringify(resend.body));
    assert.equal(Number(psql(`SELECT n FROM ${f.schema}.item WHERE id = ${id}`)), 41);
    const again = await f.post("/apply", { key: `partition-${mode}`, request: { apply: "Item.bump", target: { ids: [String(id)] }, values: { n: 41 } } }, { token: "alice" });
    assert.equal(again.body.ok, true);
    assert.equal(again.body.replayed, true, "the second send is a replay, not another write");
    assert.equal(Number(psql(`SELECT n FROM ${f.schema}.item WHERE id = ${id}`)), 41, "the replay changed nothing");
  });
}

test("a durable job that loses its database mid-run settles once after the partition and runs no extra copy", { timeout: 240_000 }, async () => {
  const queued = await f.post("/jobs/enqueue", { operation: "slow", input: {}, key: "partition-job", delayMs: 0 }, { token: "alice" });
  assert.equal(queued.body.ok, true, JSON.stringify(queued.body));
  const id = queued.body.run.id;
  for (let i = 0; i < 100; i += 1) {
    const status = await f.post("/jobs/status", { id }, { token: "alice" });
    if (status.body.run?.state === "RUNNING") break;
    await new Promise((r) => setTimeout(r, 100));
  }
  await cut.blackhole();
  await new Promise((r) => setTimeout(r, 6000));
  await heal();
  let last;
  for (let i = 0; i < 480; i += 1) {
    last = await f.post("/jobs/status", { id }, { token: "alice" });
    if (last.body.run && !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].includes(last.body.run.state)) break;
    await new Promise((r) => setTimeout(r, 500));
  }
  assert.equal(last.body.run?.state, "SUCCEEDED", `the run settles after the link is back: ${JSON.stringify(last.body)}`);
  assert.ok(last.body.run.attempt <= 3, `bounded retries: ${last.body.run.attempt}`);
  assert.equal(Number(psql(`SELECT count(*) FROM ${f.schema}.aip_jobs WHERE idempotency_key = 'partition-job'`)), 1, "one run row for the key");
  const next = await f.post("/jobs/enqueue", { operation: "quick", input: { text: "after" }, key: "partition-after", delayMs: 0 }, { token: "alice" });
  assert.equal(next.body.ok, true, JSON.stringify(next.body));
  let done;
  for (let i = 0; i < 120; i += 1) {
    done = await f.post("/jobs/status", { id: next.body.run.id }, { token: "alice" });
    if (done.body.run?.state === "SUCCEEDED") break;
    await new Promise((r) => setTimeout(r, 250));
  }
  assert.equal(done.body.run?.state, "SUCCEEDED");
});

test("nothing is left behind: no worker process, bounded database connections", { timeout: 60_000 }, async () => {
  await new Promise((r) => setTimeout(r, 2000));
  assert.equal(children(f.child.pid), 0, "worker processes left behind");
  const connections = Number(psql("SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND pid <> pg_backend_pid()"));
  assert.ok(connections <= 8, `connections stay within the pool bound after the partitions: ${connections}`);
});
