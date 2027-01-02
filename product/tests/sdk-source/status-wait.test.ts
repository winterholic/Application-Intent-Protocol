import { test } from "node:test";
import assert from "node:assert/strict";
import { createServer, type IncomingHttpHeaders, type ServerResponse } from "node:http";
import { connect } from "../../sdk/index.ts";
import { connect as rawConnect } from "../../sdk/transport/transport.ts";

const fingerprint = "c".repeat(64);
const jobId = "9d05f3a0-29ef-4efc-9000-4c5e3f3eb10d";
const binding = {
  fingerprint, idWire: "safe-number-v13" as const, readDescriptors: {}, extensions: {},
  operations: { work: { lifetime: "durable" as const, effect: "none" as const, deadlineMs: 1000, input: {}, output: {}, dependencies: { worker: [], authorization: ["database"] } } },
};
const json = (body: unknown) => new Response(JSON.stringify(body), { headers: { "content-type": "application/json" } });
const run = (state: string) => ({ ok: true, contractFingerprint: fingerprint, run: { id: jobId, operation: "work", state, attempt: 1 } });

function client(replies: Record<string, unknown[]>, seen: { path: string; body: any }[] = []) {
  return connect("http://status.invalid", "token", binding as any, async (url, init) => {
    const path = new URL(String(url)).pathname;
    if (path === "/session") return json({ ok: true, principal: { actorId: "1" }, remainingMs: 60_000 });
    seen.push({ path, body: JSON.parse(String(init?.body)) });
    const queue = replies[path] ?? [];
    return json(queue.length > 1 ? queue.shift() : queue[0]);
  });
}

test("status observes a committed write without sending or settling it", async () => {
  const seen: { path: string; body: any }[] = [];
  const c: any = client({ "/status": [{ ok: false, code: "WIRE.NOT_FOUND", retry: "never" }, { ok: true, changed: [1], unchanged: [], tags: ["Item"], replayed: true, contractFingerprint: fingerprint }] }, seen);
  const request = { apply: "Item.archive", target: { ids: [1] } };
  const missing = await c.status(request, "k1");
  assert.equal(missing.ok, false);
  assert.equal(missing.code, "WIRE.NOT_FOUND");
  const found = await c.status(request, "k1");
  assert.equal(found.ok, true);
  assert.deepEqual(seen.map(s => s.path), ["/status", "/status"]);
  assert.deepEqual(seen[0].body, { request, key: "k1" });
  assert.deepEqual(c.pending(), [], "status never creates a pending write");
  assert.ok(Object.isFrozen(found));
});

test("status refuses bad input before sending and a malformed or foreign receipt is a protocol error", async () => {
  const seen: { path: string; body: any }[] = [];
  const request = { apply: "Item.archive", target: { ids: [1] } };
  const bad: any = client({}, seen);
  await assert.rejects(bad.status(request, ""), { code: "WIRE.BAD_REQUEST" });
  await assert.rejects(bad.status(request, "x".repeat(101)), { code: "WIRE.BAD_REQUEST" });
  await assert.rejects(bad.status("not an object", "k"), { code: "WIRE.BAD_VALUE" });
  await assert.rejects(bad.status({ n: Number.NaN }, "k"), { code: "WIRE.BAD_VALUE" });
  assert.deepEqual(seen, []);
  for (const reply of [{ ok: true }, { ok: true, changed: [1], unchanged: [], tags: ["Item"], contractFingerprint: "d".repeat(64) }, { nothing: true }, "x"]) {
    const c: any = client({ "/status": [reply] });
    await assert.rejects(c.status(request, "k"), { code: "CLIENT.PROTOCOL_ERROR" }, JSON.stringify(reply));
  }
});

test("jobs.wait polls until the job leaves the active states and then stops", async () => {
  const seen: { path: string; body: any }[] = [];
  const c: any = client({ "/jobs/status": [run("QUEUED"), run("RUNNING"), run("SUCCEEDED")] }, seen);
  const receipt = await c.jobs.wait(jobId, { timeoutMs: 5000, intervalMs: 5 });
  assert.equal(receipt.status, "SUCCEEDED");
  assert.equal(seen.length, 3);
});

test("jobs.wait returns the last observation at the deadline, never starts a request after it and validates its options", async () => {
  const seen: { path: string; body: any }[] = [];
  const c: any = client({ "/jobs/status": [run("RUNNING")] }, seen);
  const started = Date.now();
  const receipt = await c.jobs.wait(jobId, { timeoutMs: 60, intervalMs: 20 });
  assert.equal(receipt.status, "RUNNING", "a job still active at the deadline is returned, not an error");
  assert.ok(Date.now() - started < 1000);
  const polled = seen.length;
  await new Promise(resolve => setTimeout(resolve, 100));
  assert.equal(seen.length, polled, "no request after the budget is spent");
  const before = seen.length;
  for (const options of [{ timeoutMs: -1 }, { intervalMs: 0 }, { intervalMs: Number.NaN }, { timeoutMs: "1" }, [] as any, null as any]) {
    await assert.rejects(c.jobs.wait(jobId, options), { code: "WIRE.BAD_VALUE" }, JSON.stringify(options));
  }
  await assert.rejects(c.jobs.wait("not-a-job", {}), { code: "WIRE.BAD_VALUE" });
  assert.equal(seen.length, before);
});

test("jobs.wait can be cancelled by its signal", async () => {
  const c: any = client({ "/jobs/status": [run("RUNNING")] });
  const controller = new AbortController();
  const waiting = c.jobs.wait(jobId, { timeoutMs: 60_000, intervalMs: 10_000, signal: controller.signal });
  setTimeout(() => controller.abort(new Error("stop")), 30);
  await assert.rejects(waiting, { message: "stop" });
});

type WaitRequest = { path: string; body: unknown; headers: IncomingHttpHeaders };
const waitJson = (res: ServerResponse, body: unknown) => {
  res.writeHead(200, { "content-type": "application/json" });
  res.end(JSON.stringify(body));
};
async function withWaitLoopback(
  status: (res: ServerResponse, request: WaitRequest) => void,
  check: (c: ReturnType<typeof client>, requests: WaitRequest[]) => Promise<void>,
): Promise<void> {
  const requests: WaitRequest[] = [];
  const server = createServer((req, res) => {
    void (async () => {
      req.setEncoding("utf8");
      let raw = "";
      for await (const part of req) raw += part;
      const request = { path: req.url ?? "", headers: req.headers, body: JSON.parse(raw) };
      requests.push(request);
      if (req.url === "/session") {
        waitJson(res, { ok: true, principal: { actorId: "1" }, remainingMs: 60_000 });
      } else if (req.url === "/jobs/status") {
        status(res, request);
      } else {
        waitJson(res, { ok: false, code: "WIRE.NOT_EXPOSED" });
      }
    })().catch(() => res.destroy());
  });
  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  try {
    const address = server.address();
    assert.ok(address && typeof address === "object");
    const c = connect(`http://127.0.0.1:${address.port}`, "token", binding as any);
    await check(c, requests);
  } finally {
    const closed = new Promise<void>((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
    server.closeAllConnections();
    await closed;
  }
}

function deferred(): { promise: Promise<void>; settle: () => void } {
  let settle!: () => void;
  const promise = new Promise<void>(resolve => { settle = resolve; });
  return { promise, settle };
}

async function boundedOutcome(pending: Promise<unknown>): Promise<unknown> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([
      pending.then(value => value, error => error),
      new Promise(resolve => { timer = setTimeout(() => resolve("pending"), 1000); }),
    ]);
  } finally { if (timer !== undefined) clearTimeout(timer); }
}

test("real job wait preserves normal completion and timeout zero last observation", { timeout: 5000 }, async () => {
  let statusCalls = 0;
  await withWaitLoopback(res => waitJson(res, run(++statusCalls === 1 ? "RUNNING" : "SUCCEEDED")), async (c: any, requests) => {
    const active = await c.jobs.wait(jobId, { timeoutMs: 0 });
    assert.equal(active.status, "RUNNING");
    assert.equal(statusCalls, 1);
    const terminal = await c.jobs.wait(jobId, { timeoutMs: 5000, intervalMs: 5 });
    assert.equal(terminal.status, "SUCCEEDED");
    assert.deepEqual(requests.map(r => r.path), ["/session", "/jobs/status", "/jobs/status"]);
    assert.deepEqual(requests.slice(1).map(r => r.body), [{ id: jobId }, { id: jobId }]);
  });
});

test("real job wait abort cancels its held status request without another poll or job mutation", { timeout: 5000 }, async () => {
  const received = deferred();
  const closed = deferred();
  await withWaitLoopback(res => {
    res.once("close", closed.settle);
    res.writeHead(200, { "content-type": "application/json" });
    res.flushHeaders();
    received.settle();
  }, async (c: any, requests) => {
    const controller = new AbortController();
    const reason = new DOMException("stop job wait", "AbortError");
    const waiting = c.jobs.wait(jobId, { timeoutMs: 5000, intervalMs: 500, signal: controller.signal });
    // Observe rejection even when the baseline has to close the server during cleanup.
    waiting.catch(() => {});
    await received.promise;
    controller.abort(reason);
    assert.equal(await boundedOutcome(waiting), reason);
    await closed.promise;
    assert.deepEqual(requests.map(r => r.path), ["/session", "/jobs/status"]);
    assert.deepEqual(requests[1].body, { id: jobId });
  });
});

test("real job wait cannot resume polling after same-principal session renewal", { timeout: 5000 }, async () => {
  const received = deferred();
  let statusCalls = 0;
  await withWaitLoopback(res => {
    waitJson(res, run(++statusCalls === 1 ? "RUNNING" : "SUCCEEDED"));
    if (statusCalls === 1) received.settle();
  }, async (c: any, requests) => {
    const waiting = c.jobs.wait(jobId, { timeoutMs: 5000, intervalMs: 500 });
    waiting.catch(() => {});
    await received.promise;
    // Let the real client consume the first response, well before its next poll.
    await new Promise(resolve => setTimeout(resolve, 50));
    await c.replaceSession("replacement-token");
    const outcome = await boundedOutcome(waiting);
    assert.equal((outcome as Error).name, "ScopeChanged");
    assert.equal(statusCalls, 1);
    assert.deepEqual(requests.map(r => r.path), ["/session", "/jobs/status", "/session"]);
    assert.equal(requests[1].headers.authorization, "Bearer token");
    assert.equal(requests[2].headers.authorization, "Bearer replacement-token");
  });
});

test("real job wait keeps a finite long interval instead of overflowing into immediate polls", { timeout: 5000 }, async () => {
  const received = deferred();
  let statusCalls = 0;
  await withWaitLoopback(res => {
    waitJson(res, run(++statusCalls === 1 ? "RUNNING" : "SUCCEEDED"));
    if (statusCalls === 1) received.settle();
  }, async (c: any, requests) => {
    const controller = new AbortController();
    const reason = new DOMException("stop long job wait", "AbortError");
    const waiting = c.jobs.wait(jobId, { timeoutMs: 3_000_000_000, intervalMs: 3_000_000_000, signal: controller.signal });
    waiting.catch(() => {});
    await received.promise;
    await new Promise(resolve => setTimeout(resolve, 50));
    controller.abort(reason);
    assert.equal(await boundedOutcome(waiting), reason);
    assert.deepEqual(requests.map(r => r.path), ["/session", "/jobs/status"]);
  });
});


test("real typed write-extension status validates committed output without settling or replaying pending writes", { timeout: 5000 }, async () => {
  type Writes = { "Item.recount": { input: { delta: number }; output: { remaining: number; note: string | null } } };
  const writes = {
    ...binding,
    __writes: undefined as unknown as Writes,
    writeExtensions: {
      "Item.recount": {
        access: ["Item"], input: { delta: { type: "Int", nullable: false } },
        output: { remaining: { type: "Int", nullable: false }, note: { type: "Text", nullable: true } },
      },
    },
  } as const;
  const request = { extension: "Item.recount", input: { delta: 1 } };
  const key = "recount-key";
  const good = { ok: true, contractFingerprint: fingerprint, output: { remaining: 3, note: null }, tags: ["Item"], replayed: true };
  const malformed = { ...good, output: { remaining: "bad", note: null }, requestId: "req_body_ignored" };
  const missingFingerprint = { ok: true, output: good.output, tags: ["Item"], requestId: "req_body_ignored" };
  const historical = { ok: true, output: { historical: "value" }, tags: ["Item"] };
  const statuses = [malformed, missingFingerprint, { ok: false, code: "WIRE.NOT_FOUND" }, good, historical, historical];
  const seen: WaitRequest[] = [];
  let applies = 0;
  const server = createServer((req, res) => {
    void (async () => {
      req.setEncoding("utf8");
      let raw = "";
      for await (const part of req) raw += part;
      seen.push({ path: req.url ?? "", headers: req.headers, body: JSON.parse(raw) });
      const body = req.url === "/session" ? { ok: true, principal: { actorId: "1" }, remainingMs: 60_000 }
        : req.url === "/apply" ? (++applies === 1 ? malformed : good)
        : req.url === "/status" ? statuses.shift() : { ok: false, code: "WIRE.NOT_EXPOSED" };
      res.writeHead(200, { "content-type": "application/json", "x-request-id": "req_status_real" });
      res.end(JSON.stringify(body));
    })().catch(() => res.destroy());
  });
  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  try {
    const address = server.address();
    assert.ok(address && typeof address === "object");
    const c = connect(`http://127.0.0.1:${address.port}`, "token", writes);
    await assert.rejects(c.writeExtension("Item.recount", request.input, { key, retries: 0 }), { code: "CLIENT.WRITE_UNSETTLED", key });
    assert.deepEqual(c.pending(), [key]);
    for (let i = 0; i < 2; i++) {
      await assert.rejects(c.status(request, key), { code: "CLIENT.PROTOCOL_ERROR", requestId: "req_status_real" });
      assert.deepEqual(c.pending(), [key], "malformed observational receipt must not settle pending write");
    }
    const missing = await c.status(request, key);
    assert.deepEqual(missing, { ok: false, code: "WIRE.NOT_FOUND" });
    const found = await c.status(request, key);
    assert.deepEqual(found, good);
    assert.ok(Object.isFrozen(found.output));
    const old = await c.status({ extension: "Item.oldRecount", input: {} }, "historical-key");
    assert.deepEqual(old, historical);
    assert.deepEqual(c.pending(), [key], "valid status and historical inspection are read-only");
    assert.equal(applies, 1, "status must not replay");
    const recovered = await c.writeExtension("Item.recount", request.input, { key, retries: 0 });
    assert.deepEqual(recovered, { ...good, recovered: true });
    assert.deepEqual(c.pending(), []);
    const untyped = rawConnect(`http://127.0.0.1:${address.port}`, "token", fetch, { contractFingerprint: fingerprint });
    assert.deepEqual(await untyped.status(request, "untyped-key"), historical);
    assert.deepEqual(seen.map(r => r.path), ["/session", "/apply", "/status", "/status", "/status", "/status", "/status", "/apply", "/session", "/status"]);
    assert.deepEqual(seen[1].body, seen[7].body);
    assert.deepEqual(seen.slice(2, 6).map(r => r.body), Array(4).fill({ request, key }));
    assert.equal(statuses.length, 0);
  } finally {
    const closed = new Promise<void>((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
    server.closeAllConnections();
    await closed;
  }
});

test("real ordinary write status requires existing WIRE failure syntax without settling", {timeout:5000}, async()=>{
  for(const idWire of ["safe-number-v13","decimal-string-v13"] as const)for(const typed of [false,true]){
    const id=idWire==="safe-number-v13"?11:"11";
    const request={apply:"Event.mark",target:{ids:[id]}};
    const good={ok:true,contractFingerprint:fingerprint,changed:[id],unchanged:[],tags:["Event"]};
    const invalid=["not-wire","WIRE.bad","WIRE.","WIRE.BAD_VALUE\n","",1,null];
    const future={ok:false,code:"WIRE.FUTURE_RESULT",retry:"later"};
    const missing={ok:false,code:"WIRE.NOT_FOUND",retry:"never"};
    const states=invalid.map(code=>({status:200,value:{ok:false,code}}));
    states.push({status:409,value:future},{status:404,value:missing},{status:200,value:good} as any);
    const seen: WaitRequest[]=[];
    let applies=0;
    const server=createServer((req,res)=>{
      void(async()=>{
        req.setEncoding("utf8");let raw="";for await(const part of req)raw+=part;
        const body=JSON.parse(raw),path=req.url??"";
        seen.push({path,body,headers:req.headers});
        const result=path==="/session"?{status:200,value:{ok:true,principal:{actorId:"1"},remainingMs:60000}}
          :path==="/apply"?{status:200,value:++applies===1?{ok:false,code:"not-wire"}:good}:states.shift()!;
        res.writeHead(result.status,{"content-type":"application/json","x-request-id":"fixture-status-1"});
        res.end(JSON.stringify(result.value));
      })().catch(()=>res.destroy());
    });
    await new Promise<void>((resolve,reject)=>{server.once("error",reject);server.listen(0,"127.0.0.1",resolve);});
    try{
      const addr=server.address();assert.ok(addr&&typeof addr==="object");
      const base="http://127.0.0.1:"+addr.port;
      const c:any=typed?connect(base,"token",{...binding,idWire} as any):rawConnect(base,"token",fetch,{contractFingerprint:fingerprint,idWire});
      await assert.rejects(c.apply(request,{key:"status-key",retries:0}),{code:"CLIENT.WRITE_UNSETTLED"});
      for(const code of invalid){
        await assert.rejects(c.status(request,"status-key"),{code:"CLIENT.PROTOCOL_ERROR",requestId:"fixture-status-1"},String(code));
        assert.deepEqual(c.pending(),["status-key"]);
      }
      assert.deepEqual(await c.status(request,"status-key"),future);
      assert.deepEqual(await c.status(request,"status-key"),missing);
      assert.deepEqual(await c.status(request,"status-key"),good);
      assert.deepEqual(c.pending(),["status-key"]);
      assert.deepEqual((await c.retryPending())[0],{...good,recovered:true,key:"status-key"});
      assert.deepEqual(c.pending(),[]);
      assert.equal(states.length,0);
      assert.deepEqual(seen.map(r=>r.path),["/session","/apply",...Array(invalid.length+3).fill("/status"),"/apply"]);
      assert.deepEqual(seen.slice(1).map(r=>r.body),Array(seen.length-1).fill({request,key:"status-key"}));
    }finally{
      const closed=new Promise<void>((resolve,reject)=>server.close(error=>error?reject(error):resolve()));
      server.closeAllConnections();await closed;
    }
  }
});
