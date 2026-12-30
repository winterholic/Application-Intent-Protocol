// FINAL-05: permission invariants along execution paths that only a running product reveals. Every case uses the official CLI service,
// a server-spawned Node worker, JWT identities and PostgreSQL; the operator action is the real `aip service principal revoke`.
// The questions: (1) a principal revoked while a durable job is running, can that job still write data, call out, publish, store a file,
// send a message? (2) a deactivated requester's waiting workflow, can it still act with the requester's authority after a signal?
// (3) a job whose data-level permission (suspended member) is withdrawn between enqueue and claim, does it still run?
// (4) does a signal or a replayed request keep working for a revoked caller?  The matrix is in plan-docs/final-1.0/evidence/FINAL-05-authz-matrix.md.
// The tests share one service and run in file order (later ones reuse rows and identities of earlier ones).
//   cargo build -p aip-cli && AIP_BIN=<aip> AIP_TEST_DATABASE_URL=... node --test product/tests/final-authz-lifecycle.test.mjs
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { binary, cleanupTemp, run, startFixture } from "../test-support/service-fixture.mjs";
import { fakeProvider, sdkEntry, sseSubscribe, tsClient, until } from "./final-support.mjs";

const definition = `
resource Member { fields { id: Id; suspended: Bool } rows read when true }
actor Member
predicate working(m: Member) = not m.suspended
resource Item {
  fields { id: Id; owner: Member; label: Text(1..20); marked: Bool }
  rows read when working(actor) and owner = actor
  expose create { allow owner = actor and working(actor); fields owner, label, marked }
  transition mark { allow working(actor) and owner = actor; from marked = false; to marked = true }
  extension write slowWrite {
    input { item: Item.Id; ms: Int(0..10000) }
    output { id: Item.Id; marked: Int }
    access read.Item, Item.mark
    effect db
    deadline 20s
    implementation "life.slowWrite"
  }
  expose read { select id, label, marked; sort id; budget { rows 50; depth 1; deadline 2s; cost 1000 } }
  expose apply mark { target id; bulk maxRows 1; internal }
}
operation job afterRevoke {
  input { item: Item.Id; kind: Text(1..10) }
  output { done: Text(1..20) }
  allow working(actor)
  access read.Item, Item.mark, http.outbound, events.audit, files.scratch, messages.relay
  effect managed
  deadline 30s
  implementation "life.afterRevoke"
}
operation job plain {
  input { item: Item.Id }
  output { done: Text(1..20) }
  allow working(actor)
  access read.Item, Item.mark
  effect managed
  deadline 30s
  implementation "life.plain"
}
operation read slowRead {
  input { ms: Int(0..10000) }
  output { secret: Text(1..20) }
  allow working(actor)
  effect none
  deadline 20s
  implementation "life.slowRead"
}
resource Gate { fields { id: Id; owner: Member; open: Bool } rows read when owner = actor }
operation job approveItem {
  input { item: Item.Id }
  output { done: Text(1..20) }
  allow working(actor)
  effect none
  workflow {
    expire 2 days
    step approval {
      wait go timeout 1 days
      payload { ok: Bool }
      allow actor != null
    }
    step apply {
      after approval
      operation plain
      with { item: input.item }
    }
    result { done: apply.done }
  }
}
`;
// The job reports the first thing it does after a pause in which the test revokes the principal.
const extension = `
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
export async function afterRevoke(input, ctx) {
  await sleep(2500);
  switch (input.kind) {
    case "apply": await ctx.data.apply("Item", "mark", [input.item], "mark-" + input.item); break;
    case "read": await ctx.data.read({ read: "Item", select: ["id"] }); break;
    case "http": await ctx.http.call("outbound", { item: String(input.item) }, "call-" + input.item); break;
    case "event": await ctx.events.publish("audit", "audit-" + input.item, { item: String(input.item) }); break;
    case "file": await ctx.files.put("scratch", { name: "x.txt", mediaType: "text/plain", base64: "eA==" }, "file-" + input.item); break;
    case "message": await ctx.messages.publish("relay", { item: String(input.item) }, "msg-" + input.item); break;
  }
  return { done: input.kind };
}
export async function slowRead(input, ctx) {
  await sleep(input.ms);
  return { secret: "the-answer" };
}
export async function slowWrite(input, ctx) {
  await sleep(input.ms);
  await ctx.data.apply("Item", "mark", [input.item], "mark-" + input.item);
  return { id: input.item, marked: 1 };
}
export async function plain(input, ctx) {
  await ctx.data.apply("Item", "mark", [input.item], "mark-" + input.item);
  return { done: "marked" };
}
`;

let provider;
let f;
before(async () => {
  provider = await fakeProvider(() => ({ status: 200, body: {} }));
  f = await startFixture({
    definition, actors: { alice: 1, bob: 2, carol: 3, dave: 4, erin: 5, frank: 6, gina: 7, hank: 8 }, extensions: { "life.mjs": extension }, sdkImport: sdkEntry,
    seed: "INSERT INTO ${S}.member(id, suspended) VALUES (1,false),(2,false),(3,false),(4,false),(5,false),(6,false),(7,false),(8,false);",
    workersConfig: {
      enable_file_uploads: true,
      integrations: [{ name: "outbound", url: provider.url + "/x", method: "POST", timeout_ms: 3000, max_request_bytes: 4096, max_response_bytes: 4096, allow_loopback: true }],
    },
    config: { limits: { jobs: 8 }, messaging: { enabled: true, client_publish: false, client_consume: false } },
  });
});
after(async () => { await f?.stop(); await provider?.close(); cleanupTemp(); });

const revoke = (subject) => run(binary, ["service", "principal", "--config", f.configPath, "revoke", "--subject", subject]);
const terminal = (client, id) => until("job " + id, async () => {
  const s = await client.jobs.status(id).catch((e) => ({ status: "REFUSED", error: e.code }));
  return ["SUCCEEDED", "FAILED", "CANCELLED", "REFUSED"].includes(s.status) ? s : null;
}, { tries: 300 });

test("a principal revoked while its durable job runs cannot make the job write, call out, publish, store or send anything", { timeout: 240_000 }, async () => {
  const alice = await tsClient(f, "alice");
  const made = await alice.bundle((b) => { for (const label of ["a", "b", "c", "d", "e", "f"]) b.create("Item", { owner: "1", label, marked: false }); }, { key: "items-1" });
  const ids = made.created.map((c) => c.id);
  const kinds = ["apply", "http", "event", "file", "message", "read"];
  const jobs = [];
  for (const [i, kind] of kinds.entries()) jobs.push(await alice.jobs.enqueue("afterRevoke", { item: ids[i], kind }, { key: "ar-" + kind }));
  await until("all jobs running", async () => {
    const states = await Promise.all(jobs.map((j) => alice.jobs.status(j.id).then((s) => s.status)));
    return states.every((s) => s === "RUNNING");
  });
  revoke("alice");
  const outcomes = {};
  for (const [i, kind] of kinds.entries()) {
    // The owner's token is dead, so the operator reads the run table directly (`jobs list` shows state and the failure code, no payload).
    outcomes[kind] = await until(kind, () => {
      const listed = JSON.parse(run(binary, ["service", "jobs", "--config", f.configPath, "list", "--limit", "50"])).jobs.find((j) => j.id === jobs[i].id);
      return listed && ["SUCCEEDED", "FAILED", "CANCELLED"].includes(listed.state) ? listed : null;
    }, { tries: 300 });
  }
  for (const [kind, job] of Object.entries(outcomes)) {
    assert.equal(job.state, "FAILED", `${kind}: a revoked principal's job must not succeed: ${JSON.stringify(job)}`);
    assert.equal(job.error, "WIRE.UNAUTHENTICATED", kind);
  }
  assert.equal(provider.requests.length, 0, "no outbound call left the server after the revocation");
  assert.equal(f.sql("SELECT count(*) FROM ${S}.item WHERE marked"), "0", "no transition committed after the revocation");

  // Positive control: the same six jobs of a principal that stays active do all of it, so the checks above can fail.
  const bob = await tsClient(f, "bob");
  const bobMade = await bob.bundle((b) => { for (const label of ["a", "b", "c", "d", "e", "f"]) b.create("Item", { owner: "2", label, marked: false }); }, { key: "items-2" });
  const bobJobs = [];
  for (const [i, kind] of kinds.entries()) bobJobs.push(await bob.jobs.enqueue("afterRevoke", { item: bobMade.created[i].id, kind }, { key: "ar-bob-" + kind }));
  for (const job of bobJobs) assert.equal((await terminal(bob, job.id)).status, "SUCCEEDED");
  assert.equal(provider.requests.length, 1);
  assert.equal(f.sql("SELECT count(*) FROM ${S}.item WHERE marked"), "1");
  assert.equal((await bob.events.read("audit", { after: "0" })).events.length, 1);
  const eventTables = f.sql("SELECT table_schema FROM information_schema.tables WHERE table_name='aip_events'").split("\n").filter(Boolean);
  const counts = eventTables.map((schema) => Number(f.sql(`SELECT count(*) FROM ${schema}.aip_events WHERE stream='audit'`)));
  assert.ok(counts.includes(1) && counts.every((n) => n <= 1), "only the active principal's event exists: " + JSON.stringify(counts));
});

const listed = (id) => JSON.parse(run(binary, ["service", "jobs", "--config", f.configPath, "list", "--limit", "100"])).jobs.find((j) => j.id === id);
const finished = (id) => until("run " + id, () => { const j = listed(id); return j && ["SUCCEEDED", "FAILED", "CANCELLED"].includes(j.state) ? j : null; }, { tries: 300 });

test("a waiting workflow of a deactivated requester does not act with the requester's authority after someone else signals it", { timeout: 240_000 }, async () => {
  const carol = await tsClient(f, "carol");
  const made = await carol.bundle((b) => { b.create("Item", { owner: "3", label: "wf", marked: false }); }, { key: "wf-item" });
  const item = made.created[0].id;
  const run1 = await carol.jobs.enqueue("approveItem", { item }, { key: "wf-1" });
  await until("workflow to wait", async () => (await carol.jobs.status(run1.id)).status === "RUNNING");
  revoke("carol");
  // Another active user (bob) signals: the wait step's allow is `actor != null`, so the signal itself is accepted.
  const bob = await tsClient(f, "bob");
  let signalled;
  for (let i = 0; i < 100; i++) {
    signalled = await bob.jobs.signal(run1.id, "go", { ok: true }, { key: "go-1" }).then((r) => r, (e) => ({ code: e.code }));
    if (signalled.code !== "WIRE.JOB_NOT_READY") break;
    await new Promise((r) => setTimeout(r, 200));
  }
  const states = () => f.sql("SELECT operation||' '||state||' '||coalesce(error,'') FROM ${S}.aip_jobs WHERE operation IN ('approveItem','plain') ORDER BY created_at").split("\n");
  await until("the workflow to end", () => !states().some((x) => x.startsWith("approveItem RUNNING") || x.startsWith("plain RUNNING") || x.startsWith("plain QUEUED")), { tries: 150 });
  const ended = { state: states().join(" | "), error: null };
  assert.ok(!states().some((x) => x === "approveItem SUCCEEDED "), "the revoked requester's workflow completed");
  assert.equal(f.sql("SELECT marked FROM ${S}.item WHERE id=" + item), "f", "the revoked requester's authority was used after the revocation");
});

test("withdrawing a data-level permission (suspended member) stops a queued job at claim and a running job at its next call", { timeout: 240_000 }, async () => {
  const bob = await tsClient(f, "bob");
  const made = await bob.bundle((b) => { for (const label of ["q1", "q2"]) b.create("Item", { owner: "2", label, marked: false }); }, { key: "susp-items" });
  const [queuedItem, runningItem] = made.created.map((c) => c.id);
  // Queued: delayed start, permission withdrawn before the claim.
  const queued = await bob.jobs.enqueue("plain", { item: queuedItem }, { key: "susp-queued", delayMs: 2500 });
  const running = await bob.jobs.enqueue("afterRevoke", { item: runningItem, kind: "apply" }, { key: "susp-running" });
  await until("running job started", async () => (await bob.jobs.status(running.id)).status === "RUNNING");
  f.sql("UPDATE ${S}.member SET suspended = true WHERE id = 2");
  const a = await finished(queued.id);
  const b = await finished(running.id);
  f.sql("UPDATE ${S}.member SET suspended = false WHERE id = 2");
  assert.equal(a.state, "FAILED", JSON.stringify(a));
  assert.equal(b.state, "FAILED", JSON.stringify(b));
  assert.equal(f.sql("SELECT count(*) FROM ${S}.item WHERE marked AND id IN (" + queuedItem + "," + runningItem + ")"), "0");
});

// Every authenticated route refuses a revoked, a missing and a garbage token with the same WIRE.UNAUTHENTICATED, and none of them
// answers a body that depends on the data behind the route (an unknown job id, an empty stream and a real one look the same).
test("route sweep: revoked, missing and garbage credentials get WIRE.UNAUTHENTICATED on every authenticated route", { timeout: 240_000 }, async () => {
  const routes = [
    ["/session", {}], ["/read", { read: "Item", select: ["id"] }], ["/status", { key: "k" }],
    ["/apply", { key: "k", request: { create: "Item", values: { owner: "1", label: "x", marked: false } } }],
    ["/extension", { name: "x", input: {} }], ["/operation", { operation: "plain", input: { item: "1" } }],
    ["/operation/stream", { operation: "plain", input: {} }],
    ["/jobs/enqueue", { operation: "plain", input: { item: "1" }, key: "k" }], ["/jobs/status", { id: "00000000-0000-4000-8000-000000000000" }],
    ["/jobs/result", { id: "00000000-0000-4000-8000-000000000000" }], ["/jobs/cancel", { id: "00000000-0000-4000-8000-000000000000" }],
    ["/jobs/signal", { id: "00000000-0000-4000-8000-000000000000", signal: "go", key: "k", payload: {} }],
    ["/events/read", { stream: "audit", after: "0", limit: 10 }], ["/events/head", { stream: "audit" }],
    ["/events/subscribe", { stream: "audit", after: "0", contractFingerprint: f.fingerprint }],
    ["/files/put", { bucket: "scratch", name: "x.txt", mediaType: "text/plain", base64: "eA==" }],
    ["/files/get", { id: "00000000-0000-4000-8000-000000000000" }], ["/files/delete", { id: "00000000-0000-4000-8000-000000000000" }],
    ["/messages/publish", { queue: "relay", payload: {}, key: "k" }], ["/messages/claim", { queue: "relay", worker: "w", leaseMs: 1000 }],
    ["/objects/sign", { name: "x", bytes: 1 }], ["/rag/search", { corpus: "c", query: "q" }],
  ];
  f.sql("UPDATE ${S}.member SET suspended = false");
  revoke("carol");
  const results = [];
  for (const [path, body] of routes) {
    for (const [label, token] of [["revoked", f.tokens.carol], ["garbage", "not-a-token"], ["missing", ""]]) {
      const r = await f.post(path, body, { token, headers: path === "/events/subscribe" ? { accept: "text/event-stream" } : {} });
      results.push({ path, label, status: r.status, code: r.body.code ?? (r.body.ok === true ? "OK" : r.body.notJson ? "notJson" : "?") });
    }
  }
  // A revoked or garbage token never gets past authentication. No token at all is an anonymous caller (SDK.md "익명 호출"): the data
  // routes answer it under the policies' `actor = null` reading, every managed route (jobs, events, files, messages, objects, rag) refuses it.
  const dataRoutes = new Set(["/session", "/read", "/status", "/apply", "/extension", "/operation", "/operation/stream"]);
  const bad = results.filter((r) => r.code !== "WIRE.UNAUTHENTICATED" && !(r.label === "missing" && dataRoutes.has(r.path)));
  assert.deepEqual(bad, [], "a route answered a request with a revoked or garbage credential, or a managed route answered an anonymous one");
  // The anonymous data routes give nothing away: no row of the business data, no write.
  const anonymousRead = await f.post("/read", { read: "Item", select: ["id", "label"] }, { token: "" });
  assert.deepEqual(anonymousRead.body.rows ?? [], [], JSON.stringify(anonymousRead.body));
  const anonymousWrite = await f.post("/apply", { key: "anon-1", request: { create: "Item", values: { owner: "1", label: "anon", marked: false } } }, { token: "" });
  assert.equal(anonymousWrite.body.ok, false, JSON.stringify(anonymousWrite.body));
  assert.equal(f.sql("SELECT count(*) FROM ${S}.item WHERE label='anon'"), "0");
});

test("a synchronous operation or write extension that is running when its caller is revoked returns no result and commits nothing", { timeout: 120_000 }, async () => {
  // Fresh identities: the earlier tests revoked alice and carol.
  const bob = await tsClient(f, "bob");
  const control = await bob.operation("slowRead", { ms: 0 });
  assert.equal(control.secret, "the-answer", "positive control: an active caller gets the answer");

  const made = await bob.bundle((b) => { b.create("Item", { owner: "2", label: "w1", marked: false }); b.create("Item", { owner: "2", label: "w2", marked: false }); }, { key: "sync-items" });
  const [writeItem, controlItem] = made.created.map((c) => c.id);
  const ok = await f.post("/apply", { key: "ctl-write", request: { extension: "Item.slowWrite", input: { item: controlItem, ms: 0 } } }, { token: "bob" });
  assert.equal(ok.body.ok, true, "positive control: an active caller's write extension commits: " + JSON.stringify(ok.body));
  assert.equal(f.sql("SELECT marked FROM ${S}.item WHERE id=" + controlItem), "t");

  const slowRead = f.post("/operation", { operation: "slowRead", input: { ms: 2000 } }, { token: "bob" });
  const slowWrite = f.post("/apply", { key: "slow-write", request: { extension: "Item.slowWrite", input: { item: writeItem, ms: 2000 } } }, { token: "bob" });
  await new Promise((r) => setTimeout(r, 700));
  revoke("bob");
  const [r, w] = await Promise.all([slowRead, slowWrite]);
  assert.notEqual(r.body.ok, true, "the revoked caller received the operation's answer: " + JSON.stringify(r.body));
  assert.notEqual(w.body.ok, true, "the revoked caller's write extension committed: " + JSON.stringify(w.body));
  assert.equal(f.sql("SELECT marked FROM ${S}.item WHERE id=" + writeItem), "f");
});

test("event and read-result subscriptions end with WIRE.UNAUTHENTICATED when the principal is revoked, and keep running for the others", { timeout: 120_000 }, async () => {
  const dave = await tsClient(f, "dave");
  const made = await dave.bundle((b) => { b.create("Item", { owner: "4", label: "sub", marked: false }); }, { key: "sub-item" });
  assert.equal(made.ok, true);
  await dave.jobs.enqueue("afterRevoke", { item: made.created[0].id, kind: "event" }, { key: "sub-event" });
  const events = await sseSubscribe(f, "dave", "audit");
  const rows = await sseSubscribe(f, "dave", undefined, { body: { query: { read: "Item", select: ["id", "label"], sort: [{ field: "id" }] }, contractFingerprint: f.fingerprint } });
  const erinRows = await sseSubscribe(f, "erin", undefined, { body: { query: { read: "Item", select: ["id", "label"], sort: [{ field: "id" }] }, contractFingerprint: f.fingerprint } });
  assert.equal(events.seen.status, 200, JSON.stringify(events.seen));
  await until("both streams to start", () => events.seen.events.length >= 1 && rows.seen.events.length >= 1 && erinRows.seen.events.length >= 1, { tries: 100 });
  assert.deepEqual(erinRows.seen.events[0].data.rows, [], "another user's snapshot does not contain dave's row");
  revoke("dave");
  await until("dave's streams to end", () => events.seen.ended && rows.seen.ended, { tries: 100 });
  for (const s of [events.seen, rows.seen]) assert.ok(s.errors.some((e) => e.code === "WIRE.UNAUTHENTICATED"), JSON.stringify(s.errors));
  assert.equal(erinRows.seen.ended, false, "the other subscriber is unaffected");
  erinRows.close();
});

test("another principal cannot replay, probe or collide with a caller's idempotency keys, job keys or request status", { timeout: 120_000 }, async () => {
  const erin = await tsClient(f, "erin");
  const frank = await tsClient(f, "frank");
  const a = await erin.bundle((b) => { b.create("Item", { owner: "5", label: "k", marked: false }); }, { key: "shared-key" });
  const b = await frank.bundle((x) => { x.create("Item", { owner: "6", label: "k", marked: false }); }, { key: "shared-key" });
  assert.equal(a.ok, true);
  assert.equal(b.ok, true);
  assert.notEqual(b.replayed, true, "the same key from another principal is a new request, not erin's replay");
  assert.notEqual(b.created[0].id, a.created[0].id);
  // The status of a request is the caller's own: frank cannot read erin's outcome by key.
  const probe = await f.post("/status", { key: "only-erin" }, { token: "frank" });
  assert.equal(probe.body.ok, false);
  const erinJob = await erin.jobs.enqueue("plain", { item: a.created[0].id }, { key: "job-key" });
  const frankJob = await frank.jobs.enqueue("plain", { item: b.created[0].id }, { key: "job-key" });
  assert.notEqual(frankJob.id, erinJob.id, "the same job key of another owner is another job");
  await assert.rejects(() => frank.jobs.status(erinJob.id), (e) => /NOT_FOUND/u.test(e.code));
  await assert.rejects(() => frank.jobs.cancel(erinJob.id), (e) => /NOT_FOUND/u.test(e.code));
  // Frank cannot enqueue a job on erin's row either: the job runs with frank's authority and the row is invisible to it.
  const untouched = (await erin.bundle((x) => { x.create("Item", { owner: "5", label: "u", marked: false }); }, { key: "untouched" })).created[0].id;
  const cross = await frank.jobs.enqueue("plain", { item: untouched }, { key: "job-cross" });
  const end = await until("cross job", () => JSON.parse(run(binary, ["service", "jobs", "--config", f.configPath, "list", "--limit", "100"])).jobs.find((j) => j.id === cross.id && ["FAILED", "SUCCEEDED"].includes(j.state)), { tries: 200 });
  assert.equal(end.state, "FAILED", JSON.stringify(end));
  assert.equal(f.sql("SELECT marked FROM ${S}.item WHERE id=" + untouched), "f", "frank's job did not touch erin's row");
});

test("SDK: a client cannot be switched to another identity, clients do not share a cache, and a revoked token's cached rows expire within maxAgeMs", { timeout: 120_000 }, async () => {
  const erin = await tsClient(f, "erin");
  const rowsOf = (r) => r.rows.map((x) => x.label).sort();
  const own = await erin.read({ read: "Item", select: ["id", "label"] });
  assert.ok(rowsOf(own).includes("u"), "erin sees her own rows");
  assert.equal((await erin.read({ read: "Item", select: ["id", "label"] })).cached, true, "the second identical read is served from the cache");
  // replaceSession refreshes the same identity only; another actor's token is refused and the old identity stays in force.
  await assert.rejects(() => erin.replaceSession(f.tokens.frank), (e) => e.code === "CLIENT.SCOPE_CONFLICT");
  assert.ok(rowsOf(await erin.read({ read: "Item", select: ["id", "label"] })).includes("u"), "still erin after the refused switch");
  // A second client of another identity starts cold and never receives erin's cached rows.
  const frank = await tsClient(f, "frank");
  const frankRows = await frank.read({ read: "Item", select: ["id", "label"] });
  assert.equal(frankRows.cached, false);
  assert.ok(!rowsOf(frankRows).includes("u"), "frank must not see erin's row 'u'");
  // Revocation: frank's cached result is the only thing that can still answer, and it expires with the server's maxAgeMs.
  assert.equal((await frank.read({ read: "Item", select: ["id", "label"] })).cached, true);
  revoke("frank");
  const stale = await frank.read({ read: "Item", select: ["id", "label"] }).then((r) => ({ cached: r.cached }), (e) => ({ code: e.code }));
  assert.ok(stale.cached === true || stale.code === "WIRE.UNAUTHENTICATED", JSON.stringify(stale));
  await new Promise((r) => setTimeout(r, 1300));
  await assert.rejects(() => frank.read({ read: "Item", select: ["id", "label"] }), (e) => e.code === "WIRE.UNAUTHENTICATED");
  // erin is unaffected by frank's revocation.
  assert.ok(rowsOf(await erin.read({ read: "Item", select: ["id", "label"] })).includes("u"));
});

test("an operator's account-state SUSPENDED ends the account's sessions and its queued work like a revoke, and ACTIVE does not bring them back", { timeout: 120_000 }, async () => {
  const gina = await tsClient(f, "gina");
  const made = await gina.bundle((b) => { b.create("Item", { owner: "7", label: "g", marked: false }); }, { key: "g-item" });
  const item = made.created[0].id;
  assert.ok((await gina.read({ read: "Item", select: ["id"] })).rows.length >= 1);
  const privacy = (...args) => run(binary, ["service", "privacy", "--config", f.configPath, ...args]);
  privacy("enable");
  // The job sleeps 2.5 s before it writes, so the state change lands while it runs.
  const queued = await gina.jobs.enqueue("afterRevoke", { item, kind: "apply" }, { key: "g-job" });
  privacy("account-state", "--actor", "7", "--state", "SUSPENDED", "--reason", "abuse report");
  await assert.rejects(() => f.post("/read", { query: { read: "Item", select: ["id"] } }, { token: "gina" }).then((r) => { if (r.body.ok !== false) throw Object.assign(new Error("served"), { body: r.body }); throw Object.assign(new Error(r.body.code), { code: r.body.code }); }), (e) => e.code === "WIRE.UNAUTHENTICATED");
  const end = await until("suspended account's job to settle", () => JSON.parse(run(binary, ["service", "jobs", "--config", f.configPath, "list", "--limit", "100"])).jobs.find((j) => j.id === queued.id && ["FAILED", "SUCCEEDED", "CANCELLED"].includes(j.state)), { tries: 200 });
  assert.notEqual(end.state, "SUCCEEDED", "a suspended account's job completed: " + JSON.stringify(end));
  assert.equal(f.sql("SELECT marked FROM ${S}.item WHERE id=" + item), "f");
  // ACTIVE records the state but is not a re-bind: the old token stays dead until the operator binds the principal again.
  privacy("account-state", "--actor", "7", "--state", "ACTIVE", "--reason", "cleared");
  const again = await f.post("/read", { query: { read: "Item", select: ["id"] } }, { token: "gina" });
  assert.equal(again.body.code, "WIRE.UNAUTHENTICATED", JSON.stringify(again.body));
});

test("a data-level suspension that lands while a write extension runs stops its next data call and commits nothing", { timeout: 120_000 }, async () => {
  const hank = await tsClient(f, "hank");
  const made = await hank.bundle((b) => { b.create("Item", { owner: "8", label: "h1", marked: false }); b.create("Item", { owner: "8", label: "h2", marked: false }); }, { key: "h-items" });
  const [slowItem, controlItem] = made.created.map((c) => c.id);
  const ok = await f.post("/apply", { key: "h-ctl", request: { extension: "Item.slowWrite", input: { item: controlItem, ms: 0 } } }, { token: "hank" });
  assert.equal(ok.body.ok, true, "positive control: a member in good standing commits: " + JSON.stringify(ok.body));
  const running = f.post("/apply", { key: "h-slow", request: { extension: "Item.slowWrite", input: { item: slowItem, ms: 2000 } } }, { token: "hank" });
  await new Promise((r) => setTimeout(r, 700));
  f.sql("UPDATE ${S}.member SET suspended = true WHERE id = 8");
  const reply = await running;
  assert.notEqual(reply.body.ok, true, "a suspended member's write extension committed: " + JSON.stringify(reply.body));
  assert.equal(f.sql("SELECT marked FROM ${S}.item WHERE id=" + slowItem), "f");
});
