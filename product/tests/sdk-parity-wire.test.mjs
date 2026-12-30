// OPS-06: the TypeScript and Python SDKs run the same scenarios against the same canned server replies. Their requests (route,
// method, security-relevant headers, JSON body) and their canonical results and errors must be identical, including the lost-response
// recovery of a write (same key, same body) and delegated administrator access.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { createServer } from "node:http";
import { once } from "node:events";
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { after, before, test } from "node:test";
import { connect, onBehalfOf, withTenant, WriteUnsettled } from "../sdk/index.ts";

const root = resolve(import.meta.dirname, "../..");
const fixture = JSON.parse(readFileSync(join(import.meta.dirname, "fixtures/sdk-parity-routes.json"), "utf8").replaceAll("$FP", "a".repeat(64)));
const FP = fixture.fingerprint;
const JOB = "9d05f3a0-29ef-4efc-9000-4c5e3f3eb10d";
const TOKEN = "parity-token";

const idType = { type: "Id", nullable: false };
const binding = {
  fingerprint: FP,
  idWire: "safe-number-v13",
  readDescriptors: { Item: { root: true, maxRows: 5, fields: { id: idType, title: { type: "Text", nullable: false } }, traverse: {} } },
  decimalAggregateDescriptors: { "Item.total": { type: "Decimal<20,2>", nullable: false } },
  extensions: { "Item.score": { input: { n: { type: "Int", nullable: false } }, output: { v: { type: "Int", nullable: false } } } },
  operations: {
    length: { lifetime: "sync", effect: "none", deadlineMs: 2000, input: { text: { type: "Text", nullable: false } }, output: { length: { type: "Int", nullable: false } }, dependencies: { worker: [], authorization: ["database"] } },
    notify: { lifetime: "durable", effect: "none", deadlineMs: 2000, input: { text: { type: "Text", nullable: false } }, output: { length: { type: "Int", nullable: false } }, dependencies: { worker: [], authorization: ["database"] } },
    feed: { lifetime: "stream", effect: "none", deadlineMs: 30000, maxChunks: 3, maxBytes: 1000, input: { prompt: { type: "Text", nullable: false } }, chunk: { text: { type: "Text", nullable: false } }, output: { tokens: { type: "Int", nullable: false } }, dependencies: { worker: [], authorization: ["database"] } },
  },
};

// ---- loopback server -------------------------------------------------------------------------------------------------------
const recorded = new Map(); // "lang/scenario" -> [{route, method, headers, body}]
const queues = new Map();
let server, base;

function replies(lang, scenario, route) {
  const key = `${lang}/${scenario}${route}`;
  if (!queues.has(key)) {
    const own = fixture.scenarios[scenario]?.[route] ?? fixture.common[route];
    queues.set(key, own ? structuredClone(own) : undefined);
  }
  return queues.get(key);
}

before(async () => {
  server = createServer((req, res) => {
    const chunks = [];
    req.on("data", chunk => chunks.push(chunk));
    req.on("end", () => {
      const [, lang, scenario, ...rest] = new URL(req.url, "http://x").pathname.split("/");
      const route = "/" + rest.join("/");
      const text = Buffer.concat(chunks).toString("utf8");
      const log = recorded.get(`${lang}/${scenario}`) ?? [];
      recorded.set(`${lang}/${scenario}`, log);
      const pick = name => req.headers[name] === undefined ? undefined : String(req.headers[name]);
      log.push({
        route, method: req.method,
        headers: {
          authorization: pick("authorization"), "x-aip-contract": pick("x-aip-contract"), "x-aip-on-behalf-of": pick("x-aip-on-behalf-of"), "x-aip-tenant": pick("x-aip-tenant"),
          "content-type": pick("content-type")?.split(";")[0].trim(), accept: pick("accept") === "*/*" ? undefined : pick("accept"),
          // The SDK names itself ("typescript/x" or "python/x"); only the version must agree.
          "x-aip-sdk-version": pick("x-aip-sdk")?.split("/")[1],
        },
        body: text === "" ? undefined : JSON.parse(text),
      });
      const queue = replies(lang, scenario, route);
      if (!queue) { res.writeHead(404, { "content-type": "application/json" }); res.end(JSON.stringify({ ok: false, code: "WIRE.NOT_FOUND" })); return; }
      const reply = queue.length > 1 ? queue.shift() : queue[0];
      if (reply.$drop) { req.socket.destroy(); return; }
      if (reply.$sse) { res.writeHead(200, { "content-type": "text/event-stream", ...(reply.$requestId ? { "x-request-id": reply.$requestId } : {}) }); res.end(reply.$sse.join("")); return; }
      res.writeHead(reply.$status ?? 200, { "content-type": "application/json", "x-request-id": "req-parity-1" });
      res.end(JSON.stringify(reply.$status ? reply.body : reply));
    });
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  base = `http://127.0.0.1:${server.address().port}`;
  await runBothSides();
});
after(() => server.close());

// ---- TypeScript scenarios (canonical results; the Python twins are in sdk_parity_driver.py) -------------------------------
const clientFor = (name, fetchImpl) => connect(`${base}/ts/${name}`, TOKEN, binding, fetchImpl);
const thrown = async fn => {
  try { await fn(); } catch (error) { return { thrown: { code: error.code, retry: error.retry ?? null } }; }
  return { thrown: null };
};

const ts = {
  session: async n => clientFor(n).session(),
  read: async n => (await clientFor(n).read({ read: "Item", select: ["id", "title"], limit: 2 })).rows,
  "base-url-trailing": async n => {
    // A deployment path prefix must remain exact even with a copied trailing separator.
    const c = connect(`${base}/ts/${n}///`, TOKEN, binding);
    const session = await c.session();
    const rows = (await c.read({ read: "Item", select: ["id", "title"], limit: 2 })).rows;
    const applied = await c.apply({ apply: "Item.archive", target: { ids: [1] } }, { key: "prefix-archive-1" });
    const operation = await c.operation("length", { text: "ready" });
    const job = await c.jobs.status(JOB);
    const head = await c.events.head("equipment");
    const stream = c.stream("feed", { prompt: "hi" });
    const chunks = [];
    for await (const chunk of stream) chunks.push(chunk);
    return { session, rows, applied, operation, job: job.status, head, chunks, result: await stream.result };
  },
  "read-refused": n => thrown(() => clientFor(n).read({ read: "Item", select: ["id"] })),
  "read-contract-mismatch": n => thrown(() => clientFor(n).read({ read: "Item", select: ["id"] })),
  aggregate: n => clientFor(n).aggregate({ aggregate: "Item.count", input: { scope: "all" } }),
  "aggregate-decimal": n => clientFor(n).aggregateDecimal({ aggregate: "Item.total" }),
  extension: n => clientFor(n).extension("Item.score", { n: 3 }),
  apply: n => clientFor(n).apply({ apply: "Item.archive", target: { ids: [1] } }, { key: "k-apply" }),
  "apply-rejected": n => clientFor(n).apply({ apply: "Item.archive", target: { ids: [1] } }, { key: "k-rej" }),
  create: n => clientFor(n).bundle({ atomic: [{ create: "Item", values: { title: "x" } }] }, { key: "k-create" }),
  upsert: n => clientFor(n).upsert({ upsert: "Item", values: { code: "sku", title: "x" }, update: {} }, { key: "k-upsert" }),
  operation: n => clientFor(n).operation("length", { text: "hello" }),
  stream: async n => {
    const stream = clientFor(n).stream("feed", { prompt: "hi" });
    const chunks = [];
    for await (const chunk of stream) chunks.push(chunk);
    return { chunks, result: await stream.result };
  },
  "stream-truncated": async n => {
    const stream = clientFor(n).stream("feed", { prompt: "hi" });
    const chunks = [];
    try { for await (const chunk of stream) chunks.push(chunk); } catch (error) { return { chunks, thrown: { code: error.code, retry: error.retry ?? null } }; }
    return { chunks, thrown: null };
  },
  "stream-business-refusal": async n => {
    const c = clientFor(n);
    const results = [];
    for (let i = 0; i < 4; i++) {
      const stream = c.stream("feed", { prompt: "hi" });
      const chunks = [];
      let refusal = null;
      try {
        for await (const chunk of stream) chunks.push(chunk);
      } catch (error) {
        refusal = { code: error.code, appCode: error.appCode ?? null, message: error.message,
          requestId: error.requestId ?? null, retry: error.retry ?? null };
      }
      let resultAvailable = false;
      try { await stream.result; resultAvailable = true; }
      catch (error) { assert.equal(error.code, refusal?.code); }
      results.push({ chunks, refusal, resultAvailable });
    }
    return results;
  },
  jobs: async n => {
    const c = clientFor(n);
    const enqueued = await c.jobs.enqueue("notify", { text: "hi" }, { key: "job-key" });
    const status = await c.jobs.status(JOB);
    const signalled = await c.jobs.signal(JOB, "approve", { by: "ops" }, { key: "sig-key" });
    const cancelled = await c.jobs.cancel(JOB);
    const result = await c.jobs.result(JOB, "notify");
    return { enqueued: [enqueued.id, enqueued.status], status: status.status, signal: signalled.status, cancel: cancelled.status, result };
  },
  "jobs-rejection": async n => {
    const c = clientFor(n);
    const failed = await c.jobs.status(JOB);
    // A reason on a run that was not rejected is a protocol error in both SDKs.
    const untrusted = await thrown(() => c.jobs.status(JOB));
    return { status: failed.status, error: failed.error, rejection: failed.rejection, untrusted };
  },
  files: async n => {
    const c = clientFor(n);
    const put = await c.files.put("reports", "a.txt", new TextEncoder().encode("hello"), "text/plain");
    const got = await c.files.get("file-1");
    return { put, get: [...got.bytes], delete: await c.files.delete("file-1") };
  },
  oauth: async n => {
    const c = clientFor(n);
    const state = "A".repeat(43);
    return { begin: await c.oauth.begin("acme"), complete: await c.oauth.complete(state, "code-1"), status: await c.oauth.status("acme"), unlink: await c.oauth.unlink("acme") };
  },
  events: async n => {
    const c = clientFor(n);
    const page = await c.events.read("notifications", { after: "cursor/x", limit: 10 });
    return { cursor: page.cursor, events: page.events, head: await c.events.head("notifications") };
  },
  privacy: async n => {
    const p = clientFor(n).privacy;
    const started = await p.verify.start("contact_email", "a@example.com");
    await p.verify.confirm("contact_email", "a@example.com", "123456");
    const status = await p.verify.status();
    await p.consent.give("marketing", "v1");
    await p.consent.withdraw("marketing", "v1");
    const consents = await p.consent.list();
    const exported = await p.exportData();
    const got = await p.getExport(JOB);
    const erased = await p.erase();
    const eraseStatus = await p.eraseStatus();
    return { start: started.expiresInSecs, status, consents, export: [exported.id, exported.bytes], get: got.export,
      erase: [erased.complete, erased.request.state], eraseStatus: eraseStatus.state };
  },
  rag: async n => {
    const r = clientFor(n).rag;
    return { search: await r.search("kb", "alpha", { topK: 3, minScore: 0.1 }), answer: await r.answer("kb", "what is first?"),
      index: await r.index("kb", "d1", "doc://d1", "alpha beta"), delete: await r.delete("kb", "d1") };
  },
  messages: async n => {
    const m = clientFor(n).messages;
    const message = await m.enqueue({ queue: "mail", key: "k1", payload: { to: "a" }, delayMs: 0, maxDeliveries: 5 });
    const lease = await m.claim({ queue: "mail", worker: "w1", leaseMs: 30000 });
    return { enqueue: [message.id, message.state, message.maxDeliveries], lease, ack: await m.ack({ queue: "mail", lease }),
      nack: await m.nack({ queue: "mail", lease, error: "boom" }), dead: await m.dead({ queue: "mail", limit: 10 }),
      redrive: await m.redrive({ queue: "mail", id: JOB, maxDeliveries: 3 }) };
  },
  "messages-presence": async n => {
    const m = clientFor(n).messages;
    const enqueue = () => m.enqueue({ queue: "equipment", key: "calibration-1", payload: null });
    const claim = () => m.claim({ queue: "equipment", worker: "inspector" });
    const dead = cursor => m.dead({ queue: "equipment", limit: 1, ...(cursor ? { cursor } : {}) });
    const refused = async fn => {
      try { await fn(); } catch (error) { return { code: error.code, requestId: error.requestId ?? null }; }
      return null;
    };
    const message = await enqueue();
    const badMessage = [await refused(enqueue), await refused(enqueue)];
    const empty = await claim();
    const lease = await claim();
    const badClaim = [await refused(claim), await refused(claim)];
    const { payload: _ignored, ...missingPayload } = lease;
    const badInput = [await refused(() => m.ack({ queue: "equipment", lease: missingPayload })),
      await refused(() => m.nack({ queue: "equipment", lease: missingPayload }))];
    const ack = await m.ack({ queue: "equipment", lease });
    const nack = await m.nack({ queue: "equipment", lease });
    const first = await dead();
    const last = await dead(first.nextCursor);
    const badDead = [await refused(() => dead()), await refused(() => dead()), await refused(() => dead())];
    return { message, empty, lease, ack, nack, first, last, badMessage, badClaim, badInput, badDead };
  },
  objects: async n => {
    const o = clientFor(n).objects;
    const sign = await o.sign({ method: "PUT", size: 5, contentType: "text/plain" });
    const confirm = await o.confirm({ id: JOB });
    const start = await o.multipartStart({ contentType: "text/plain" });
    const part = await o.part({ id: JOB, uploadId: "up-1", partNumber: 1, size: 5 });
    const complete = await o.complete({ id: JOB, uploadId: "up-1", parts: [{ number: 1, etag: "e1" }] });
    const abort = await o.abort({ id: JOB, uploadId: "up-1" });
    return { sign, confirm, start, part, complete, abort };
  },
  "pending-recovery": async n => {
    const c = clientFor(n);
    const result = await c.apply({ apply: "Item.archive", target: { ids: [1] } }, { key: "k-pend", retries: 2 });
    return { result, pending: c.pending() };
  },
  "pending-unsettled": async n => {
    const c = clientFor(n);
    const request = { apply: "Item.archive", target: { ids: [1] } };
    let first = null, second = null;
    try { await c.apply(request, { key: "k-lost", retries: 0 }); } catch (error) { if (error instanceof WriteUnsettled) first = { unsettled: true, key: error.key ?? null }; else throw error; }
    const pendingBefore = c.pending();
    try { await c.apply(request, { key: "k-lost", retries: 0 }); } catch (error) { if (error instanceof WriteUnsettled) second = { unsettled: true }; else throw error; }
    const settled = await c.retryPending();
    return { first, pendingBefore, second, settled: settled.map(s => ({ key: s.key, replayed: s.replayed ?? null })), pendingAfter: c.pending() };
  },
  bundle: async n => {
    const result = await clientFor(n).bundle(b => { const item = b.create("Item", { title: "x" }); b.apply({ apply: "Item.archive", target: item }); }, { key: "k-bundle" });
    return result;
  },
  compose: n => clientFor(n).compose({ compose: "Item", targets: { ids: [1] }, steps: [{ transition: "archive" }, { create: "Log", values: { name: { const: "x" } } }] }, { key: "k-compose" }),
  "write-status": async n => {
    const c = clientFor(n);
    const request = { apply: "Item.archive", target: { ids: [1] } };
    const missing = await c.status(request, "k-stat");
    const found = await c.status(request, "k-stat");
    return { missing: [missing.ok, missing.code], found: [found.ok, found.replayed ?? null], pending: c.pending() };
  },
  "jobs-wait": async n => {
    const receipt = await clientFor(n).jobs.wait(JOB, { timeoutMs: 5000, intervalMs: 10 });
    return { id: receipt.id, status: receipt.status };
  },
  tenant: async n => {
    const c = connect(`${base}/ts/${n}`, TOKEN, binding, withTenant("42"));
    await c.read({ read: "Item", select: ["id"] });
    await c.apply({ apply: "Item.archive", target: { ids: [1] } }, { key: "k-ten" });
    await c.extension("Item.score", { n: 3 });
    await c.operation("length", { text: "hello" });
    await c.jobs.status(JOB);
    return { done: true };
  },
  delegation: async n => {
    const c = connect(`${base}/ts/${n}`, TOKEN, binding, onBehalfOf("member-42"));
    await c.read({ read: "Item", select: ["id"] });
    await c.apply({ apply: "Item.archive", target: { ids: [1] } }, { key: "k-del" });
    await c.extension("Item.score", { n: 3 });
    await c.jobs.enqueue("notify", { text: "hi" }, { key: "job-del" });
    await c.jobs.status(JOB);
    return { done: true };
  },
};

// ---- run both sides once, compare per scenario -----------------------------------------------------------------------------
const tsOutcome = {};
let pyOutcome = {};

async function runBothSides() {
  for (const [name, run] of Object.entries(ts)) {
    try { tsOutcome[name] = { result: await run(name) }; }
    catch (error) { tsOutcome[name] = error.code ? { error: { code: error.code, retry: error.retry ?? null } } : { harness: String(error?.stack ?? error) }; }
  }
  // Asynchronous on purpose: the loopback server lives in this process and must keep answering while Python runs.
  const child = await promisify(execFile)("python3", ["-I", join(import.meta.dirname, "sdk_parity_driver.py"), base], { cwd: root, timeout: 120_000, env: { PATH: process.env.PATH, PYTHONIOENCODING: "utf-8" } });
  pyOutcome = JSON.parse(child.stdout);
}

const normalize = value => JSON.parse(JSON.stringify(value ?? null));
const sorted = value => JSON.stringify(value, (_k, v) => v && typeof v === "object" && !Array.isArray(v) ? Object.fromEntries(Object.entries(v).sort(([a], [b]) => a < b ? -1 : 1)) : v);

for (const name of Object.keys(fixture.scenarios)) {
  test(`parity: ${name}`, () => {
    // Guard against a vacuous pass: both sides must really have produced an outcome and exchanged more than the session check.
    assert.ok(tsOutcome[name]?.result !== undefined || tsOutcome[name]?.error !== undefined, "TypeScript produced no outcome");
    assert.ok(name === "session" || (recorded.get(`py/${name}`) ?? []).some(call => call.route !== "/session" && call.route !== "/capabilities"), "Python sent no scenario request");
    assert.ok(ts[name], `scenario ${name} has no TypeScript implementation`);
    assert.ok(pyOutcome[name], `scenario ${name} has no Python implementation`);
    assert.equal(tsOutcome[name].harness, undefined, tsOutcome[name].harness);
    assert.equal(pyOutcome[name].harness, undefined, pyOutcome[name].harness);
    // Identical wire: same routes in the same order, same security headers, same JSON bodies.
    const tsWire = recorded.get(`ts/${name}`) ?? [], pyWire = recorded.get(`py/${name}`) ?? [];
    assert.ok(tsWire.length > 0, "TypeScript sent nothing");
    // The only sanctioned difference: a Python client has no generated binding, so it fetches the operation catalog once.
    const discoveries = pyWire.filter(call => call.route === "/capabilities");
    assert.ok(discoveries.length <= 1, "at most one catalog discovery");
    assert.equal(tsWire.some(call => call.route === "/capabilities"), false);
    const view = wire => wire.filter(call => call.route !== "/capabilities").map(({ route, method, headers, body }) => ({ route, method, headers: Object.fromEntries(Object.entries(headers).filter(([, v]) => v !== undefined)), body }));
    assert.deepEqual(JSON.parse(sorted(view(pyWire))), JSON.parse(sorted(view(tsWire))), `${name}: wire differs`);
    // Identical canonical outcome (result or error code and retry guidance).
    assert.deepEqual(JSON.parse(sorted(normalize(pyOutcome[name]))), JSON.parse(sorted(normalize(tsOutcome[name]))), `${name}: outcome differs`);
  });
}

test("every shared scenario exists on both sides", () => {
  assert.deepEqual(Object.keys(ts).sort(), Object.keys(fixture.scenarios).sort());
  assert.deepEqual(Object.keys(pyOutcome).sort(), Object.keys(fixture.scenarios).sort());
});

test("tenant: the header is sent on exactly the data routes", () => {
  const routes = new Map(recorded.get("ts/tenant").map(call => [call.route, call.headers["x-aip-tenant"]]));
  for (const tenanted of ["/read", "/apply", "/extension", "/operation"]) assert.equal(routes.get(tenanted), "42", tenanted);
  for (const other of ["/session", "/jobs/status"]) assert.equal(routes.get(other), undefined, other);
});

test("delegation: the header is sent on exactly the delegated routes", () => {
  const routes = new Map(recorded.get("ts/delegation").map(call => [call.route, call.headers["x-aip-on-behalf-of"]]));
  for (const delegated of ["/read", "/apply", "/extension", "/jobs/enqueue"]) assert.equal(routes.get(delegated), "member-42", delegated);
  for (const other of ["/session", "/jobs/status"]) assert.equal(routes.get(other), undefined, other);
});

test("message receipts distinguish explicit null from omitted data on both SDKs", () => {
  const protocol = { code: "CLIENT.PROTOCOL_ERROR", requestId: "req-parity-1" };
  const badInput = { code: "WIRE.BAD_VALUE", requestId: null };
  for (const outcome of [tsOutcome["messages-presence"], pyOutcome["messages-presence"]]) {
    const value = outcome.result;
    assert.equal(value.message.payload, null);
    assert.equal(value.message.lastError, null);
    assert.equal(value.empty, null);
    assert.equal(value.lease.payload, null);
    assert.equal(value.ack, true);
    assert.equal(value.nack, true);
    assert.equal(value.first.items[0].payload, null);
    assert.equal(value.first.items[0].lastError, null);
    assert.equal(value.first.nextCursor, value.first.items[0].id);
    assert.deepEqual(value.last, { items: [], nextCursor: null });
    assert.deepEqual(value.badMessage, [protocol, protocol]);
    assert.deepEqual(value.badClaim, [protocol, protocol]);
    assert.deepEqual(value.badDead, [protocol, protocol, protocol]);
    assert.deepEqual(value.badInput, [badInput, badInput]);
  }
  for (const lang of ["ts", "py"]) {
    const calls = recorded.get(`${lang}/messages-presence`);
    assert.equal(calls.filter(call => call.route === "/messages/ack").length, 1);
    assert.equal(calls.filter(call => call.route === "/messages/nack").length, 1);
    assert.equal(calls.filter(call => call.route === "/messages/dead").length, 5);
  }
});

test("stream business failure parity retains partial chunks but never a result", () => {
  const expected = [
    { code: "WIRE.EXTENSION_REJECTED", appCode: "CAPACITY_FULL", message: "예약 가능한 슬롯이 없습니다", requestId: "req_stream_123456", retry: "never" },
    { code: "WIRE.EXTENSION_REJECTED", appCode: "CAPACITY_FULL", message: "No capacity", requestId: null, retry: null },
    { code: "WIRE.EXTENSION_REJECTED", appCode: null, message: "WIRE.EXTENSION_REJECTED", requestId: "req_stream_123456", retry: "later" },
    { code: "WIRE.EXTENSION_ERROR", appCode: null, message: "WIRE.EXTENSION_ERROR", requestId: null, retry: "check-first" },
  ].map(refusal => ({ chunks: [{ text: "partial" }], refusal, resultAvailable: false }));
  for (const outcome of [tsOutcome["stream-business-refusal"], pyOutcome["stream-business-refusal"]]) {
    assert.deepEqual(outcome.result, expected);
  }
  for (const lang of ["ts", "py"]) {
    assert.equal(recorded.get(`${lang}/stream-business-refusal`).filter(call => call.route === "/operation/stream").length, 4);
  }
});

test("copied deployment base URL keeps its prefix and exactly one route separator", () => {
  for (const outcome of [tsOutcome["base-url-trailing"], pyOutcome["base-url-trailing"]]) {
    assert.equal(outcome.result.session.actorId, "7");
    assert.deepEqual(outcome.result.rows, [{ id: 1, title: "Calibration" }]);
    assert.equal(outcome.result.applied.ok, true);
    assert.deepEqual(outcome.result.operation, { length: 5 });
    assert.equal(outcome.result.job, "RUNNING");
    assert.equal(outcome.result.head, "opaque:equipment-head");
    assert.deepEqual(outcome.result.chunks, [{ text: "ready" }]);
    assert.deepEqual(outcome.result.result, { tokens: 1 });
  }
  for (const lang of ["ts", "py"]) {
    const routes = recorded.get(`${lang}/base-url-trailing`).map(call => call.route).filter(route => route !== "/capabilities");
    assert.deepEqual(routes, ["/session", "/read", "/apply", "/operation", "/jobs/status", "/events/head", "/operation/stream"]);
  }
});
