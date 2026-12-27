#!/usr/bin/env node
// OPS-09 long soak: the real `aip service serve` (two instances on one schema, one with Node workers and one with Python workers) over
// PostgreSQL 17 or MySQL 8.4, with mixed reads, keyed writes, bundles, durable jobs and events, under periodic injected faults (worker
// SIGKILL, database backend termination, instance restart by SIGTERM and by SIGKILL of the process group, and a toxiproxy partition).
// It samples bounded metrics, then asserts leak, exactly-once, error-code and latency properties (lib.mjs `evaluate`).
//
//   node product/tools/long-soak/soak.mjs --backend postgres --self-test            # five minutes, validates the harness
//   node product/tools/long-soak/soak.mjs --backend mysql --minutes 190             # the CI soak (.github/workflows/long-soak.yml)
//
// Environment: AIP_BIN (default target/debug/aip); PostgreSQL: AIP_TEST_DATABASE_URL (key=value form, a database the run may own);
// MySQL: AIP_TEST_MYSQL_URL (run-owned loopback server on a dedicated port); both: AIP_SOAK_TOXIPROXY_API, AIP_SOAK_TOXIPROXY_LISTEN
// (host:port the service connects to) and AIP_SOAK_TOXIPROXY_UPSTREAM (host:port of the database as the proxy sees it).
// AIP_SOAK_TOXIPROXY_BIND is the address the proxy listens on inside its container (default: the same as LISTEN).
// The proxy and the database are started by the caller. Numbers describe the machine that ran them; they are not a service level.
import { execFile, spawn } from "node:child_process";
import { generateKeyPairSync, sign } from "node:crypto";
import { appendFileSync, createWriteStream, existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { hostname, tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { MysqlBackend, PgBackend, cli } from "./backends.mjs";
import { FAULT_CYCLE, PROFILES, RETRYABLE, classify, evaluate, median, overlapsWindow, percentile, renderMarkdown, round } from "./lib.mjs";

const execFileAsync = promisify(execFile);
const root = resolve(dirname(fileURLToPath(import.meta.url)), "../../..");
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// ---------------------------------------------------------------------------------------------------------------------------- arguments
const argv = process.argv.slice(2);
const flag = (name) => argv.includes(`--${name}`);
const option = (name, fallback) => { const i = argv.indexOf(`--${name}`); return i >= 0 ? argv[i + 1] : fallback; };
const backendName = option("backend", "postgres");
if (!["postgres", "mysql"].includes(backendName)) throw new Error("--backend postgres|mysql");
const selfTest = flag("self-test");
const profile = selfTest ? PROFILES.selfTest : PROFILES.full;
const durationMin = Math.min(270, Number(option("minutes", profile.durationMinDefault)));
const durationS = Math.round(durationMin * 60);
const outDir = resolve(option("out", join(root, "target", "long-soak")));
const bin = resolve(process.env.AIP_BIN ?? join(root, "target/debug/aip"));
const faultPeriodS = Number(option("fault-period-s", profile.faultPeriodS));
const firstFaultS = Number(option("first-fault-s", selfTest ? 20 : 180));
const stopFaultsBeforeEndS = Number(option("stop-faults-before-end-s", selfTest ? 50 : 300));
const poolMax = 8;
const ISSUER = "https://issuer.example", AUDIENCE = "aip-api";
mkdirSync(outDir, { recursive: true });
const logFile = join(outDir, "harness.log");
const log = (...parts) => { const line = `${new Date().toISOString()} ${parts.join(" ")}`; console.log(line); appendFileSync(logFile, line + "\n"); };

// -------------------------------------------------------------------------------------------------------------------------- deployment
const DEFINITION = `resource Member { fields { id: Id } }
actor Member
resource Item {
  fields { id: Id; owner: Member; n: Int(0..1000000000) }
  rows read when owner = actor
  expose read { select id, n; filter id.eq; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
  transition bump { allow owner = actor; from true; patch n }
  expose apply bump { target id; bulk maxRows 1 }
}
resource Stamp {
  fields { id: Id; owner: Member; tag: Text(1..100) }
  rows read when owner = actor
  expose read { select id, tag; filter id.eq; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
  expose create { allow owner = actor; fields owner, tag }
}
operation job count { input { text: Text(1..100) } output { length: Int } allow actor != null effect none deadline 30s implementation "soak.count" }
operation job hold { input { text: Text(1..100) } output { length: Int } allow actor != null effect none deadline 30s implementation "soak.hold" }
operation job stamp { input { tag: Text(1..100); owner: Int } output { id: Text(0..200) } allow actor != null access create.Stamp, events.notifications effect managed deadline 60s implementation "soak.stamp" }
`;
const NODE_WORKER = `export function count(input) { return { length: [...input.text].length }; }
export async function hold(input) { await new Promise((r) => setTimeout(r, 3000)); return { length: input.text.length }; }
export async function stamp(input, ctx) {
  const id = await ctx.data.create("Stamp", { owner: input.owner, tag: input.tag }, "stamp-row");
  await ctx.events.publish("notifications", "stamped", { tag: input.tag });
  return { id: String(id) };
}
`;
const PYTHON_WORKER = `import asyncio

def count(input, ctx):
    return {"length": len(input["text"])}

async def hold(input, ctx):
    await asyncio.sleep(3)
    return {"length": len(input["text"])}

async def stamp(input, ctx):
    id = await ctx.data.create("Stamp", {"owner": input["owner"], "tag": input["tag"]}, "stamp-row")
    await ctx.events.publish("notifications", "stamped", {"tag": input["tag"]})
    return {"id": str(id)}
`;

const work = mkdtempSync(join(tmpdir(), "aip-soak-"));
const extensionsDir = join(work, "extensions");
mkdirSync(extensionsDir);
writeFileSync(join(extensionsDir, "soak.mjs"), NODE_WORKER);
writeFileSync(join(extensionsDir, "soak.py"), PYTHON_WORKER);
const appPath = join(work, "app.aip");
writeFileSync(appPath, DEFINITION);

const { privateKey, publicKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
const jwk = Object.assign(publicKey.export({ format: "jwk" }), { kid: "soak", use: "sig", alg: "RS256", key_ops: ["verify"] });
const jwksPath = join(work, "jwks.json");
writeFileSync(jwksPath, JSON.stringify({ keys: [jwk] }));
const tokenCache = new Map();
function token(subject) {
  const cached = tokenCache.get(subject);
  const now = Math.floor(Date.now() / 1000);
  if (cached && cached.exp - now > 60) return cached.value;
  const encode = (value) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const exp = now + 300;
  const input = `${encode({ alg: "RS256", kid: jwk.kid, typ: "at+jwt" })}.${encode({ iss: ISSUER, aud: AUDIENCE, sub: subject, iat: now, nbf: now, exp })}`;
  const value = `${input}.${sign("RSA-SHA256", Buffer.from(input), privateKey).toString("base64url")}`;
  tokenCache.set(subject, { value, exp });
  return value;
}

// -------------------------------------------------------------------------------------------------------------------------- toxiproxy
class Toxiproxy {
  constructor(api, listen, upstream, bind) { this.api = api; this.listen = listen; this.bind = bind ?? listen; this.upstream = upstream; this.name = `aip_soak_${process.pid}`; }
  async call(method, path, body) {
    const response = await fetch(this.api + path, { method, headers: { "content-type": "application/json" }, body: body ? JSON.stringify(body) : undefined, signal: AbortSignal.timeout(15_000) });
    const text = await response.text();
    if (!response.ok && method !== "DELETE") throw new Error(`toxiproxy ${method} ${path}: ${response.status} ${text}`);
    return text ? JSON.parse(text) : {};
  }
  create() { return this.call("POST", "/proxies", { name: this.name, listen: this.bind, upstream: this.upstream, enabled: true }); }
  async cut(mode) {
    if (mode === "closed") return this.call("POST", `/proxies/${this.name}`, { enabled: false });
    const type = mode === "blackhole" ? "timeout" : "reset_peer";
    await Promise.all(["upstream", "downstream"].map((stream) => this.call("POST", `/proxies/${this.name}/toxics`, { name: `${mode}_${stream}`, type, stream, toxicity: 1, attributes: { timeout: 0 } })));
  }
  async heal() {
    for (const t of await this.call("GET", `/proxies/${this.name}/toxics`)) await this.call("DELETE", `/proxies/${this.name}/toxics/${t.name}`);
    await this.call("POST", `/proxies/${this.name}`, { enabled: true });
  }
  delete() { return this.call("DELETE", `/proxies/${this.name}`).catch(() => {}); }
}

// ------------------------------------------------------------------------------------------------------------------------- processes
const run = async (file, args) => { try { return (await execFileAsync(file, args, { timeout: 15_000 })).stdout; } catch (error) { return error.stdout ?? ""; } };
const lines = (text) => text.split("\n").map((s) => s.trim()).filter(Boolean);
const childPids = async (pid) => lines(await run("pgrep", ["-P", String(pid)])).map(Number);
const groupMembers = async (pgid) => lines(await run("pgrep", ["-g", String(pgid)])).length;
const processesUnder = async (needle) => lines(await run("pgrep", ["-f", needle])).filter((p) => Number(p) !== process.pid).length;
const rssKiB = async (pid) => Number((await run("ps", ["-o", "rss=", "-p", String(pid)])).trim()) || 0;
async function fdCount(pid) {
  if (existsSync(`/proc/${pid}/fd`)) return readdirSync(`/proc/${pid}/fd`).length;
  return Math.max(0, lines(await run("lsof", ["-p", String(pid)])).length - 1);
}
const liveGroups = new Set();
process.on("exit", () => { for (const pid of liveGroups) { try { process.kill(-pid, "SIGKILL"); } catch { /* already gone */ } } });

class Instance {
  constructor(name, dep) {
    this.name = name; this.dep = dep; this.language = dep.language; this.backend = dep.backend; this.epoch = 0; this.child = null; this.address = null; this.up = false;
    this.logPath = join(outDir, `server-${name}.log`); this.logBytes = 0;
  }
  async writeConfig(base) {
    this.configPath = join(work, `service-${this.name}.json`);
    writeFileSync(this.configPath, JSON.stringify({ ...base, workers: { directory: extensionsDir, language: this.language, enable_writes: true } }));
  }
  async start() {
    const child = spawn(bin, ["service", "serve", appPath, "--config", this.configPath], {
      cwd: root, detached: true, stdio: ["ignore", "pipe", "pipe"], env: { ...process.env, ...this.backend.runtimeEnv, ...(this.backend.adoptEnv ? { AIP_SOAK_ADOPT_URL: this.backend.adoptEnv.AIP_SOAK_ADOPT_URL } : {}) },
    });
    this.child = child; this.pid = child.pid; liveGroups.add(child.pid); this.epoch += 1; this.startedMs = Date.now();
    child.stderr.setEncoding("utf8");
    child.stderr.on("data", (chunk) => {
      // Request lines are volume, not signal; lifecycle and failure events stay, capped so a three-hour run cannot fill the disk.
      for (const line of chunk.split("\n")) {
        if (!line || line.includes('"event":"request"') || this.logBytes > 8 * 1024 * 1024) continue;
        this.logBytes += line.length + 1;
        appendFileSync(this.logPath, `${new Date().toISOString()} ${line}\n`);
      }
    });
    this.exited = new Promise((done) => child.once("exit", (code, signal) => { liveGroups.delete(child.pid); this.up = false; done({ code, signal }); }));
    child.stdout.setEncoding("utf8");
    const listening = await new Promise((resolveListening, reject) => {
      let out = "";
      const timer = setTimeout(() => reject(new Error(`instance ${this.name} did not start within 90 s: ${out}`)), 90_000);
      child.stdout.on("data", (chunk) => {
        out += chunk;
        const line = out.split("\n")[0];
        if (!out.includes("\n")) return;
        clearTimeout(timer);
        try { const message = JSON.parse(line); message.ok && message.event === "listening" ? resolveListening(message) : reject(new Error(`instance ${this.name} refused to start: ${line}`)); } catch (error) { reject(error); }
      });
      child.once("exit", (code) => { clearTimeout(timer); reject(new Error(`instance ${this.name} exited ${code} while starting: ${out}`)); });
    });
    this.address = listening.address; this.fingerprint = listening.fingerprint; this.up = true;
    return listening;
  }
  async stopGraceful(timeoutMs) {
    const t = Date.now();
    this.up = false;
    this.child.kill("SIGTERM");
    const result = await Promise.race([this.exited, sleep(timeoutMs).then(() => null)]);
    if (result === null) { try { process.kill(-this.pid, "SIGKILL"); } catch { /* gone */ } await this.exited; }
    return { instance: this.name, signal: "SIGTERM", exited: result !== null, ms: Date.now() - t, code: result?.code ?? null };
  }
  async crash() {
    this.up = false;
    try { process.kill(-this.pid, "SIGKILL"); } catch { /* gone */ }
    await this.exited;
  }
}

// ------------------------------------------------------------------------------------------------------------------------- recording
const windows = [];
const startedAt = Date.now();
const elapsedS = () => (Date.now() - startedAt) / 1000;
const kinds = ["read", "bob_read", "write", "bundle", "enqueue", "events_read"];
const stats = {
  total: 0, tolerated: 0, windowAttempts: 0, windowFailures: 0, logicalTotal: 0, logicalFailuresOutside: 0, isolationViolations: 0,
  byKind: Object.fromEntries(kinds.map((k) => [k, { logical: 0, failed: 0, steady: [], steadyAt: [] }])),
  codes: new Map(), unexpected: new Map(),
};
let interval = { kinds: {}, codes: {} };
const resetInterval = () => { interval = { kinds: Object.fromEntries(kinds.map((k) => [k, { n: 0, errors: 0, lat: [] }])), codes: {} }; };
resetInterval();
function record(kind, code, a0, a1, body, depName) {
  const inWindow = overlapsWindow(windows, a0, a1);
  const cls = classify(code, inWindow);
  const ms = a1 - a0;
  stats.total += 1;
  if (inWindow) { stats.windowAttempts += 1; if (code !== "ok") stats.windowFailures += 1; }
  if (cls === "tolerated") stats.tolerated += 1;
  const key = `${cls}|${code}`;
  stats.codes.set(key, (stats.codes.get(key) ?? 0) + 1);
  const k = stats.byKind[kind];
  if (code === "ok" && !inWindow) { k.steady.push(ms); k.steadyAt.push((a0 - startedAt) / 1000); }
  if (cls === "unexpected") {
    const id = `${kind}@${depName}|${code}`;
    const entry = stats.unexpected.get(id) ?? { kind: `${kind}@${depName}`, code, count: 0, example: JSON.stringify(body ?? {}).slice(0, 240) };
    entry.count += 1; stats.unexpected.set(id, entry);
  }
  const i = interval.kinds[kind];
  i.n += 1; if (code !== "ok") i.errors += 1; i.lat.push(ms);
  interval.codes[`${kind}:${code}`] = (interval.codes[`${kind}:${code}`] ?? 0) + 1;
  return cls;
}
function finishLogical(kind, ok, l0, l1) {
  stats.logicalTotal += 1; stats.byKind[kind].logical += 1;
  if (!ok) { stats.byKind[kind].failed += 1; if (!overlapsWindow(windows, l0, l1)) stats.logicalFailuresOutside += 1; }
}

const deployments = [];
const instances = [];
let fingerprint = null;
async function http(instance, path, body, subject = "alice") {
  const t = performance.now();
  try {
    const response = await fetch(`http://${instance.address}${path}`, {
      method: "POST", signal: AbortSignal.timeout(40_000), body: JSON.stringify(body),
      headers: { "content-type": "application/json", authorization: `Bearer ${token(subject)}`, "x-aip-contract": fingerprint },
    });
    const text = await response.text();
    let json; try { json = JSON.parse(text); } catch { json = { notJson: text.slice(0, 200) }; }
    return { code: json.ok === true ? "ok" : (typeof json.code === "string" ? json.code : `http:${response.status}`), body: json, status: response.status, ms: performance.now() - t };
  } catch (error) {
    return { code: `transport:${error.cause?.code ?? (error.name === "TimeoutError" ? "timeout" : error.name)}`, body: { error: String(error.cause?.message ?? error.message).slice(0, 120) }, status: 0, ms: performance.now() - t };
  }
}
const BACKOFF = [300, 1000, 2500, 5000, 8000];
let rotate = 0;
/** One logical operation with retries on another instance. Keyed writes and enqueues are safe to repeat: the key makes the replay one effect. */
async function logical(kind, dep, path, body, { subject = "alice", validate } = {}) {
  const l0 = Date.now();
  let last, ok = false;
  const first = rotate++;
  for (let attempt = 0; attempt < BACKOFF.length; attempt += 1) {
    const up = dep.instances.filter((i) => i.up);
    const pool = up.length ? up : dep.instances;
    const instance = pool[(first + attempt) % pool.length];
    const a0 = Date.now();
    const result = await http(instance, path, body, subject);
    let code = result.code;
    if (code === "ok" && validate) {
      const verdict = validate(result.body);
      if (verdict !== true) { code = `invalid:${verdict}`; stats.isolationViolations += 1; }
    }
    record(kind, code, a0, Date.now(), result.body, dep.name);
    last = { ...result, code };
    if (code === "ok") { ok = true; break; }
    if (!RETRYABLE(code)) break;
    await sleep(BACKOFF[attempt]);
  }
  finishLogical(kind, ok, l0, Date.now());
  return { ok, last };
}

// ----------------------------------------------------------------------------------------------------------------------------- load
let seq = 0;
const jobs = new Map();
const bundles = new Map();
let running = true;
const rng = (seed) => () => { seed |= 0; seed = (seed + 0x6d2b79f5) | 0; let t = Math.imul(seed ^ (seed >>> 15), 1 | seed); t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t; return ((t ^ (t >>> 14)) >>> 0) / 4294967296; };
const aliceIds = [1, 2, 3, 4, 5, 6, 7, 8];
// One job principal, like a service account that enqueues everything. A principal may hold `limits.jobs_retained` jobs that still have a
// result (a finished job's result stays 24 hours); the default 10,000 is reached after 10,000 / 2 per second = 83 minutes at this rate, which
// is what the first full run met. The deployments below raise the cap to JOBS_RETAINED, sized from the rate: 2 jobs/s for the whole run
// (at most 270 minutes) is 32,400 jobs, plus margin. Spreading the load over five principals to stay under the default hid this.
const JOB_PRINCIPALS = [["alice", 1]];
const readAlice = (body) => (Array.isArray(body.rows) && body.rows.length === 8 && body.rows.every((r) => aliceIds.includes(Number(r.id))) ? true : `alice rows ${JSON.stringify(body.rows ?? body).slice(0, 120)}`);
const readBob = (body) => (Array.isArray(body.rows) && body.rows.length === 1 && Number(body.rows[0].id) === 9 ? true : `bob rows ${JSON.stringify(body.rows ?? body).slice(0, 120)}`);
const pickDep = (random) => (random() < 0.75 ? deployments[0] : deployments[1]);

async function apiLane(index) {
  const random = rng(1000 + index);
  while (running) {
    const dep = pickDep(random);
    const roll = random();
    const n = Math.floor(random() * 1_000_000_000);
    if (roll < 0.5) await logical("read", dep, "/read", { query: { read: "Item", select: ["id", "n"] } }, { validate: readAlice });
    else if (roll < 0.55) await logical("bob_read", dep, "/read", { query: { read: "Item", select: ["id", "n"] } }, { subject: "bob", validate: readBob });
    else if (roll < 0.75) {
      const key = `soak-w-${dep.name}-${seq += 1}`;
      await logical("write", dep, "/apply", { key, request: { apply: "Item.bump", target: { ids: [aliceIds[Math.floor(random() * 8)]] }, values: { n } } });
    } else if (roll < 0.9) {
      const key = `soak-b-${dep.name}-${seq += 1}`;
      const entry = { tag: `b:${key}`, acked: false, dep };
      bundles.set(key, entry);
      const outcome = await logical("bundle", dep, "/apply", { key, request: { atomic: [{ create: "Stamp", values: { owner: 1, tag: entry.tag } }, { apply: "Item.bump", target: { ids: [aliceIds[Math.floor(random() * 8)]] }, values: { n } }] } });
      entry.acked = outcome.ok;
    } else {
      const outcome = await logical("events_read", dep, "/events/read", { stream: "notifications", after: dep.eventsCursor, limit: 50 }, { validate: (body) => (Array.isArray(body.events) ? true : "no events array") });
      if (outcome.ok) dep.eventsCursor = String(outcome.last.body.next ?? outcome.last.body.cursor ?? dep.eventsCursor);
    }
    await sleep(profile.thinkMs * (0.5 + random()));
  }
}

let principalTurn = 0;
async function enqueue(dep, kind) {
  const key = `soak-j-${dep.name}-${seq += 1}`;
  const [subject, actor] = JOB_PRINCIPALS[principalTurn++ % JOB_PRINCIPALS.length];
  const job = { key, kind, dep, subject, tag: `j:${key}`, enqueuedMs: Date.now(), id: null, acked: false, state: null, settledMs: null, attemptSeen: 0 };
  jobs.set(key, job);
  const input = kind === "stamp" ? { tag: job.tag, owner: actor } : { text: `soak ${key}` };
  const outcome = await logical("enqueue", dep, "/jobs/enqueue", { operation: kind, input, key, delayMs: 0 }, { subject });
  if (outcome.ok) { job.acked = true; job.id = outcome.last.body.run?.id ?? null; job.state = outcome.last.body.run?.state ?? "QUEUED"; if (!job.id) job.acked = false; }
}
async function jobLane() {
  const random = rng(77);
  const period = 1000 / profile.jobRatePerS;
  while (running) {
    const roll = random();
    const t = Date.now();
    await enqueue(pickDep(random), roll < 0.45 ? "count" : roll < 0.9 ? "stamp" : "hold");
    await sleep(Math.max(0, period - (Date.now() - t)));
  }
}
async function burst() {
  const batch = [];
  for (let i = 0; i < profile.burstSize; i += 1) batch.push(enqueue(deployments[i % 2 === 0 ? 0 : 1], i % 3 === 0 ? "stamp" : "count"));
  await Promise.all(batch);
  log(`burst of ${profile.burstSize} jobs enqueued`);
}
const TERMINAL = new Set(["SUCCEEDED", "FAILED", "CANCELLED"]);
async function settler() {
  while (running || [...jobs.values()].some((j) => j.acked && !TERMINAL.has(j.state))) {
    const pending = [...jobs.values()].filter((j) => j.acked && j.id && !TERMINAL.has(j.state));
    let cursor = 0;
    const worker = async () => {
      while (cursor < pending.length) {
        const job = pending[cursor++];
        const up = job.dep.instances.filter((i) => i.up);
        const instance = up[cursor % Math.max(1, up.length)] ?? job.dep.instances[0];
        const a0 = Date.now();
        const result = await http(instance, "/jobs/status", { id: job.id }, job.subject);
        // Polling is not a workload kind; a failing poll is only retried on the next round, and is classified like any attempt.
        if (result.code === "ok") {
          job.state = result.body.run?.state ?? job.state; job.attemptSeen = result.body.run?.attempt ?? job.attemptSeen;
          if (TERMINAL.has(job.state)) job.settledMs = Date.now();
        } else if (!overlapsWindow(windows, a0, Date.now()) && !RETRYABLE(result.code)) {
          stats.unexpected.set(`poll|${result.code}`, { kind: "poll", code: result.code, count: (stats.unexpected.get(`poll|${result.code}`)?.count ?? 0) + 1, example: JSON.stringify(result.body).slice(0, 240) });
        }
      }
    };
    await Promise.all(Array.from({ length: 6 }, worker));
    await sleep(700);
  }
}

// ---------------------------------------------------------------------------------------------------------------------------- faults
const faults = [];
let partitionMode = 0;
async function injectFault(spec, backend, toxi) {
  const startS = elapsedS();
  const record_ = { type: spec.type, instance: spec.instance, startS, endS: startS };
  const windowGrace = { worker_kill: 15_000, db_kill: 15_000, partition: 40_000, restart_graceful: 25_000, restart_crash: 25_000 }[spec.type];
  const window = { type: spec.type, startMs: Date.now(), endMs: null, graceMs: windowGrace };
  windows.push(window);
  const target = instances.find((i) => i.name === spec.instance);
  try {
    if (spec.type === "worker_kill") {
      let pids = await childPids(target.pid);
      for (let i = 0; i < 20 && pids.length === 0; i += 1) { await sleep(250); pids = await childPids(target.pid); }
      await run("pkill", ["-9", "-P", String(target.pid)]);
      record_.killed = pids.length; record_.detail = `${pids.length} worker process(es) of instance ${target.name} (${target.language})`;
    } else if (spec.type === "db_kill") {
      record_.terminated = await backend.terminateConnections();
      record_.detail = `${record_.terminated} database connections terminated`;
    } else if (spec.type === "partition") {
      const mode = ["blackhole", "reset", "closed"][partitionMode++ % 3];
      const holdMs = { blackhole: 8000, reset: 6000, closed: 5000 }[mode];
      await toxi.cut(mode);
      await sleep(holdMs);
      await toxi.heal();
      record_.detail = `${mode} for ${holdMs / 1000} s`;
    } else {
      const graceful = spec.type === "restart_graceful";
      const t = Date.now();
      let stop = null;
      if (graceful) stop = await target.stopGraceful(60_000); else await target.crash();
      await sleep(1500);
      record_.orphansAfter = await groupMembers(target.pid);
      const leaked = await processesUnder(`${work}/service-${target.name}.json`);
      if (leaked) record_.orphansAfter += leaked;
      await target.start();
      record_.detail = `${graceful ? `SIGTERM exit in ${stop.ms} ms (code ${stop.code})` : "SIGKILL of the process group"}, back after ${Date.now() - t} ms on ${target.address}`;
      if (graceful && !stop.exited) record_.error = "instance ignored SIGTERM for 60 s";
    }
  } catch (error) {
    record_.error = String(error.message ?? error).slice(0, 300);
    try { await toxi.heal(); } catch { /* best effort */ }
  }
  window.endMs = Date.now();
  record_.endS = elapsedS();
  faults.push(record_);
  appendFileSync(join(outDir, "faults.jsonl"), JSON.stringify(record_) + "\n");
  log(`fault ${spec.type}${spec.instance ? ` ${spec.instance}` : ""}: ${record_.detail ?? record_.error ?? ""}`);
}
async function faultLoop(backend, toxi) {
  await sleep(firstFaultS * 1000);
  let i = 0;
  while (running && elapsedS() < durationS - stopFaultsBeforeEndS) {
    const slot = Date.now();
    await injectFault(FAULT_CYCLE[i++ % FAULT_CYCLE.length], backend, toxi);
    await sleep(Math.max(1000, faultPeriodS * 1000 - (Date.now() - slot)));
  }
}

// -------------------------------------------------------------------------------------------------------------------------- sampling
const samples = [];
const harnessRss = [];
const segments = {};
async function sample(backend) {
  const tS = elapsedS();
  const entry = { tS: round(tS, 1), instances: {}, interval: {} };
  try {
    for (const instance of instances) {
      const alive = instance.child && instance.child.exitCode === null && instance.child.signalCode === null;
      const item = { up: Boolean(alive), epoch: instance.epoch, sinceStartS: round((Date.now() - instance.startedMs) / 1000, 1) };
      if (alive) Object.assign(item, { pid: instance.pid, rssKiB: await rssKiB(instance.pid), fds: await fdCount(instance.pid), workers: (await childPids(instance.pid)).length });
      entry.instances[instance.name] = item;
      if (instance.name === "B" && alive) (segments[instance.epoch] ??= []).push({ sinceStartS: item.sinceStartS, rssKiB: item.rssKiB });
    }
    entry.dbConnections = await backend.connectionCount();
    const queue = await backend.queueCounts();
    entry.queue = queue;
    entry.queueDepth = (queue.QUEUED ?? 0) + (queue.RUNNING ?? 0) + (queue.CANCEL_REQUESTED ?? 0);
    entry.jobsEnqueued = jobs.size;
  } catch (error) { entry.error = String(error.message).slice(0, 200); }
  entry.harnessRssKiB = Math.round(process.memoryUsage().rss / 1024);
  harnessRss.push({ v: entry.harnessRssKiB });
  for (const [kind, v] of Object.entries(interval.kinds)) {
    const sorted = v.lat.sort((a, b) => a - b);
    entry.interval[kind] = { n: v.n, errors: v.errors, p50: round(percentile(sorted, 0.5, true)), p99: round(percentile(sorted, 0.99, true)) };
  }
  entry.errorCodes = Object.fromEntries(Object.entries(interval.codes).filter(([key]) => !key.endsWith(":ok")));
  entry.inFaultWindow = windows.some((w) => w.endMs === null || Date.now() <= w.endMs + w.graceMs);
  resetInterval();
  samples.push(entry);
  appendFileSync(join(outDir, "metrics.jsonl"), JSON.stringify(entry) + "\n");
  return entry;
}

// ------------------------------------------------------------------------------------------------------------------------------ main
const summarize = (values) => { if (!values.length) return null; const s = [...values].sort((a, b) => a - b); return { n: s.length, p50: percentile(s, 0.5, true), p95: percentile(s, 0.95, true), p99: percentile(s, 0.99, true) }; };

const db = {
  get shared() { return deployments[0].backend.sharedConnections; },
  async connectionCount() {
    const backends = deployments.map((d) => d.backend);
    return this.shared ? backends[0].connectionCount() : (await Promise.all(backends.map((b) => b.connectionCount()))).reduce((a, n) => a + n, 0);
  },
  async terminateConnections() {
    const backends = deployments.map((d) => d.backend);
    return this.shared ? backends[0].terminateConnections() : (await Promise.all(backends.map((b) => b.terminateConnections()))).reduce((a, n) => a + n, 0);
  },
  async queueCounts() {
    const merged = {};
    for (const d of deployments) for (const [state, n] of Object.entries(await d.backend.queueCounts())) merged[state] = (merged[state] ?? 0) + n;
    return merged;
  },
};

async function main() {
  const binaryVersion = (await cli(bin, ["--version"], { allowFail: true }))?.split("\n")[0] ?? "unknown";
  const proxy = new Toxiproxy(process.env.AIP_SOAK_TOXIPROXY_API, process.env.AIP_SOAK_TOXIPROXY_LISTEN, process.env.AIP_SOAK_TOXIPROXY_UPSTREAM, process.env.AIP_SOAK_TOXIPROXY_BIND);
  if (!proxy.api || !proxy.listen || !proxy.upstream) throw new Error("set AIP_SOAK_TOXIPROXY_API, AIP_SOAK_TOXIPROXY_LISTEN and AIP_SOAK_TOXIPROXY_UPSTREAM to a run-owned toxiproxy");
  if (!(backendName === "postgres" ? process.env.AIP_TEST_DATABASE_URL : process.env.AIP_TEST_MYSQL_URL)) throw new Error("the database URL environment variable is not set");
  const makeBackend = (tag) => (backendName === "postgres"
    ? new PgBackend({ tag, directUrl: process.env.AIP_TEST_DATABASE_URL, proxyHostPort: proxy.listen, bin })
    : new MysqlBackend({ tag, adminUrl: process.env.AIP_TEST_MYSQL_URL, proxyHostPort: proxy.listen, bin, poolMax }));
  // Two deployments on the one database server: `N` (Node workers, two instances, B is restarted by the faults) and `P` (Python workers,
  // one instance). A deployment has one worker language: the implementation digest binds the language, so a job accepted by an instance
  // of another language ends WIRE.IMPLEMENTATION_CHANGED by design.
  deployments.push({ name: "N", language: "node", backend: makeBackend("n"), instances: [], eventsCursor: "0", eventTags: new Map(), eventsSeen: 0, eventsExpired: 0 }, { name: "P", language: "python", backend: makeBackend("p"), instances: [], eventsCursor: "0", eventTags: new Map(), eventsSeen: 0, eventsExpired: 0 });
  let toxiCreated = false;
  const stopSignals = [];
  let verdict;
  let result;
  try {
    const backendLabel = deployments[0].backend.name;
    log(`soak ${selfTest ? "self-test" : "full"} on ${backendLabel}: ${durationS} s, sample every ${profile.sampleS} s, fault every ${faultPeriodS} s from ${firstFaultS} s; work dir ${work}`);
    await proxy.create(); toxiCreated = true;
    await cli(bin, ["service", "check", appPath]);
    for (const dep of deployments) {
      const base = await dep.backend.provision({ dir: work, appPath, jwksPath, issuer: ISSUER, audience: AUDIENCE, extensionsDir, poolMax });
      await dep.backend.bind("bob", 2);
      for (const [subject, actor] of JOB_PRINCIPALS) await dep.backend.bind(subject, actor);
      const names = dep.name === "N" ? ["A", "B"] : ["C"];
      for (const name of names) { const instance = new Instance(name, dep); dep.instances.push(instance); instances.push(instance); await instance.writeConfig(base); }
    }
    const [A, B, C] = instances;
    await Promise.all(instances.map((i) => i.start()));
    if (new Set(instances.map((i) => i.fingerprint)).size !== 1) throw new Error(`instances disagree on the contract fingerprint: ${instances.map((i) => i.fingerprint).join(" ")}`);
    fingerprint = A.fingerprint;
    log(`instances: A (node) ${A.address} pid ${A.pid}, B (node) ${B.address} pid ${B.pid}, C (python) ${C.address} pid ${C.pid}; contract ${fingerprint.slice(0, 12)}`);

    // Idle baseline before any load: descriptor counts to compare against after the run.
    await sleep(3000);
    const fdsIdleBaseline = Object.fromEntries(await Promise.all(instances.map(async (i) => [i.name, await fdCount(i.pid)])));

    const loadStart = Date.now();
    const apiLanes = Array.from({ length: profile.apiLanes }, (_, i) => apiLane(i));
    const generators = [jobLane(), faultLoop(db, proxy)];
    const settling = settler();
    const tailers = deployments.map((d) => eventTailer(d));
    const burster = (async () => { while (running) { await sleep(profile.burstEveryS * 1000); if (running) await burst(); } })();
    const sampler = (async () => {
      let next = loadStart + profile.sampleS * 1000;
      while (running) { await sleep(Math.max(0, next - Date.now())); if (!running) break; await sample(db); next += profile.sampleS * 1000; }
    })();
    while (Date.now() - loadStart < durationS * 1000) await sleep(1000);
    running = false;
    const elapsedLoad = (Date.now() - loadStart) / 1000;
    log(`load stopped after ${round(elapsedLoad)} s; draining`);
    await Promise.all([...apiLanes, ...generators, sampler, burster.catch(() => {})].filter(Boolean));
    // Drain: every acknowledged job reaches a terminal state (the settler ends when none is pending).
    const drainDeadline = Date.now() + profile.drainS * 1000;
    while ([...jobs.values()].some((j) => j.acked && !TERMINAL.has(j.state)) && Date.now() < drainDeadline) await sleep(1000);
    await Promise.race([settling, sleep(15_000)]);
    tailing = false;
    await Promise.all(tailers);
    await sleep(selfTest ? 20_000 : 75_000);
    await sample(db);

    const quiesce = {
      workersAtQuiesce: Object.fromEntries(await Promise.all(instances.map(async (i) => [i.name, (await childPids(i.pid)).length]))),
      fdsAtQuiesce: Object.fromEntries(await Promise.all(instances.map(async (i) => [i.name, await fdCount(i.pid)]))),
      dbConnectionsAtQuiesce: await db.connectionCount(),
    };
    log(`quiesce: ${JSON.stringify(quiesce)}`);
    const journal = await journalCheck();
    log(`journal: ${JSON.stringify({ ...journal, failedExamples: undefined })}`);

    // Stop every instance (SIGTERM), then prove that nothing of the deployment survives.
    stopSignals.push(...await Promise.all(instances.map((i) => i.stopGraceful(60_000))));
    await sleep(3000);
    const processesAfterStop = await processesUnder(work);
    await sleep(selfTest ? 3000 : 8000);
    const dbConnectionsAfterStop = await db.connectionCount();

    result = {
      profile,
      config: { mode: selfTest ? "self-test" : "full", backend: backendLabel, durationS, elapsedS: elapsedLoad, host: `${hostname()} ${process.platform}/${process.arch}`, binaryVersion, faultPeriodS, firstFaultS, poolMax },
      samples, faults, segments, harnessRss,
      attempts: {
        total: stats.total, tolerated: stats.tolerated, windowAttempts: stats.windowAttempts, windowFailures: stats.windowFailures, logicalTotal: stats.logicalTotal,
        logicalFailuresOutside: stats.logicalFailuresOutside, isolationViolations: stats.isolationViolations, unexpected: [...stats.unexpected.values()],
        byKind: Object.fromEntries(Object.entries(stats.byKind).map(([k, v]) => [k, { logical: v.logical, failed: v.failed }])),
        codes: [...stats.codes.entries()].map(([k, count]) => ({ class: k.split("|")[0], code: k.slice(k.indexOf("|") + 1), count })).sort((a, b) => b.count - a.count),
      },
      latency: Object.fromEntries(Object.entries(stats.byKind).map(([k, v]) => [k, summarize(v.steady)])),
      latencyTrend: Object.fromEntries(Object.entries(stats.byKind).map(([kind, v]) => {
        const lo = durationS / 3, hi = (2 * durationS) / 3;
        const first = v.steady.filter((_, i) => v.steadyAt[i] < lo && v.steadyAt[i] >= profile.warmupS / 2), last = v.steady.filter((_, i) => v.steadyAt[i] >= hi);
        return [kind, { firstN: first.length, lastN: last.length, firstP50: median(first), lastP50: median(last) }];
      })),
      jobs: { ...jobSummary(), attemptsHistogram: journal.attemptsHistogram },
      journal,
      leaks: { ...quiesce, fdsIdleBaseline, processesAfterStop, dbConnectionsAfterStop, stopSignals },
    };
    verdict = evaluate(result);
  } finally {
    running = false;
    for (const instance of instances) { if (instance.child && instance.child.exitCode === null && instance.child.signalCode === null) { try { process.kill(-instance.pid, "SIGKILL"); } catch { /* gone */ } } }
    if (toxiCreated) await proxy.delete();
    for (const dep of deployments) await dep.backend.cleanup();
    rmSync(work, { recursive: true, force: true });
  }
  writeFileSync(join(outDir, "summary.json"), JSON.stringify({ verdict, result: { ...result, samples: undefined, segments: undefined, harnessRss: undefined } }, null, 2));
  writeFileSync(join(outDir, "summary.md"), renderMarkdown(result, verdict));
  for (const c of verdict.checks) log(`${c.ok ? "ok  " : "FAIL"} ${c.name}: ${c.detail}`);
  log(verdict.ok ? "SOAK PASS" : "SOAK FAIL");
  process.exitCode = verdict.ok ? 0 : 1;
}

function jobSummary() {
  const all = [...jobs.values()];
  const settle = all.filter((j) => j.settledMs && j.state === "SUCCEEDED" && !overlapsWindow(windows, j.enqueuedMs, j.settledMs)).map((j) => j.settledMs - j.enqueuedMs);
  return {
    enqueued: all.length, acked: all.filter((j) => j.acked).length, byKind: all.reduce((m, j) => ({ ...m, [j.kind]: (m[j.kind] ?? 0) + 1 }), {}),
    settle: summarize(settle), attemptsHistogram: null,
  };
}

/** Compares what the harness issued and saw with what the databases hold: rows per key, states, effects, events (all deployments). */
async function journalCheck() {
  const j = {
    keysWithoutRow: { acked: 0, unknown: 0 }, keysWithDuplicateRows: 0, unsettled: 0, states: {}, failedTolerated: 0, failedUnexpected: 0, failedExamples: [],
    stampJobsSucceeded: 0, stampDuplicates: 0, stampMissing: 0, eventDuplicates: 0, eventMissing: 0, bundleDuplicates: 0, bundleMissingAcked: 0, bundlesAcked: 0,
    bundlesUnknown: 0, orphanStampTags: 0, effectStates: {}, effectsUnresolved: 0, eventsRead: 0, eventsExpired: 0, jobRowsForeign: 0, attemptsHistogram: {},
  };
  for (const dep of deployments) {
    const backend = dep.backend;
    const rows = await backend.jobRows();
    const byKey = new Map();
    for (const row of rows) byKey.set(row.key, [...(byKey.get(row.key) ?? []), row]);
    const tags = await backend.stampTags();
    const events = { tags: dep.eventTags, total: dep.eventsSeen };
    for (const [state, n] of Object.entries(await backend.effectStates())) j.effectStates[state] = (j.effectStates[state] ?? 0) + n;
    j.eventsRead += events.total;
    j.eventsExpired += dep.eventsExpired;
    const mine = [...jobs.values()].filter((job) => job.dep === dep);
    for (const job of mine) {
      const found = byKey.get(job.key) ?? [];
      if (found.length === 0) j.keysWithoutRow[job.acked ? "acked" : "unknown"] += 1;
      else if (found.length > 1) j.keysWithDuplicateRows += 1;
      const row = found[0];
      if (row) {
        j.states[row.state] = (j.states[row.state] ?? 0) + 1;
        j.attemptsHistogram[row.attempt] = (j.attemptsHistogram[row.attempt] ?? 0) + 1;
        if (!TERMINAL.has(row.state)) j.unsettled += 1;
        if (row.state === "FAILED" || row.state === "CANCELLED") {
          const inWindow = overlapsWindow(windows, job.enqueuedMs, job.settledMs ?? Date.now());
          if (inWindow) j.failedTolerated += 1; else j.failedUnexpected += 1;
          if (j.failedExamples.length < 6) j.failedExamples.push(`${dep.name} ${job.kind} ${job.key} ${row.state} attempt ${row.attempt} ${row.rejectCode} ${row.error.slice(0, 100)}`);
        }
      }
      if (job.kind === "stamp") {
        const stamped = tags.get(job.tag) ?? 0, evented = events.tags.get(job.tag) ?? 0;
        if (row?.state === "SUCCEEDED") {
          j.stampJobsSucceeded += 1;
          if (stamped === 0) j.stampMissing += 1;
          if (evented === 0) j.eventMissing += 1;
        }
        if (stamped > 1) j.stampDuplicates += 1;
        if (evented > 1) j.eventDuplicates += 1;
      }
    }
    for (const row of rows) if (!jobs.has(row.key)) j.jobRowsForeign += 1;
    const known = new Set(mine.filter((x) => x.kind === "stamp").map((x) => x.tag));
    for (const entry of bundles.values()) {
      if (entry.dep !== dep) continue;
      known.add(entry.tag);
      const n = tags.get(entry.tag) ?? 0;
      if (entry.acked) { j.bundlesAcked += 1; if (n === 0) j.bundleMissingAcked += 1; } else j.bundlesUnknown += 1;
      if (n > 1) j.bundleDuplicates += 1;
    }
    for (const tag of tags.keys()) if (!known.has(tag)) j.orphanStampTags += 1;
  }
  j.effectsUnresolved = (j.effectStates.PENDING ?? 0) + (j.effectStates.UNKNOWN ?? 0);
  return j;
}

/**
 * Follows a deployment's event stream through the product route (`/events/read`) for the whole run and counts events by the tag in their
 * payload. The service keeps only the latest 1,000 events per stream, so the exactly-once check cannot wait for the end of a multi-hour run.
 */
let tailing = true;
async function eventTailer(dep) {
  // Events belong to the principal that published them, so each job principal's stream is followed with its own cursor.
  const cursors = new Map(JOB_PRINCIPALS.map(([subject]) => [subject, "0"]));
  const drain = async () => {
    let complete = true;
    for (const [subject] of JOB_PRINCIPALS) {
      for (let page = 0; page < 1000; page += 1) {
        const instance = dep.instances.find((i) => i.up) ?? dep.instances[0];
        const reply = await http(instance, "/events/read", { stream: "notifications", after: cursors.get(subject), limit: 100 }, subject);
        if (reply.code !== "ok") { if (reply.code === "WIRE.CURSOR_EXPIRED") { dep.eventsExpired += 1; cursors.set(subject, "0"); } complete = false; break; }
        const events = reply.body.events ?? [];
        for (const event of events) { const tag = event.payload?.tag; if (tag) dep.eventTags.set(tag, (dep.eventTags.get(tag) ?? 0) + 1); dep.eventsSeen += 1; }
        if (!events.length) break;
        cursors.set(subject, String(reply.body.cursor ?? cursors.get(subject)));
      }
    }
    return complete;
  };
  while (tailing) { await drain().catch(() => false); await sleep(1500); }
  for (let i = 0; i < 20; i += 1) { if (await drain().catch(() => false)) return; await sleep(1000); }
}

main().catch((error) => { log("SOAK HARNESS ERROR", error.stack ?? error); process.exitCode = 2; });
