import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createInfrastructureClient, readSse } from "./infrastructure.ts";

const fingerprint = "a".repeat(64);
const id = "9d05f3a0-29ef-4efc-9000-4c5e3f3eb10d";
const token = "39b0a2ee-dadb-4a8f-8291-182994c040fc";
const ok = (fields: Record<string, unknown> = {}) => ({ ok: true, contractFingerprint: fingerprint, ...fields });
const lease = {
  id, owner: "issuer|alice", queue: "uploads", payload: { key: id }, deliveries: 1, max_deliveries: 4,
  epoch: 2, token, worker: "worker-1", lease_until: "2026-10-11T01:02:03Z",
};

test("objects sign and multipart methods use managed routes and return immutable validated values", async () => {
  const calls: unknown[][] = [];
  const client = createInfrastructureClient(async (route, body) => {
    calls.push([route, body]);
    if (route === "/objects/sign") return ok({ id, method: "PUT", url: "https://objects.example/upload", headers: { "content-type": "application/octet-stream", "content-length": "1024" }, expiresIn: 300 });
    if (route === "/objects/multipart/start") return ok({ id, uploadId: "opaque-upload" });
    if (route === "/objects/multipart/part") return ok({ id, partNumber: 1, method: "PUT", url: "https://objects.example/part", headers: { "content-length": "1024" }, expiresIn: 300 });
    if (route === "/objects/multipart/complete") return ok({ id, completed: true });
    return ok({ id });
  }, fingerprint);

  const signed = await client.objects.sign({ method: "PUT", size: 1024, contentType: "application/octet-stream" });
  assert.deepEqual(signed, { id, method: "PUT", url: "https://objects.example/upload", headers: { "content-type": "application/octet-stream", "content-length": "1024" }, expiresIn: 300 });
  assert.ok(Object.isFrozen(signed) && Object.isFrozen(signed.headers));
  const started = await client.objects.multipartStart({ contentType: "application/octet-stream" });
  assert.deepEqual(await client.objects.part({ id: started.id, uploadId: started.uploadId, partNumber: 1, size: 1024 }), {
    id, uploadId: "opaque-upload", partNumber: 1, size: 1024, method: "PUT", url: "https://objects.example/part", headers: { "content-length": "1024" }, expiresIn: 300,
  });
  assert.deepEqual(await client.objects.complete({ ...started, parts: [{ number: 1, etag: '"part-etag"' }] }), {
    id, completed: true,
  });
  assert.equal((await client.objects.abort(started)).aborted, true);
  assert.deepEqual(calls.map(([route]) => route), [
    "/objects/sign", "/objects/multipart/start", "/objects/multipart/part", "/objects/multipart/complete", "/objects/multipart/abort",
  ]);
  assert.deepEqual(calls[0]?.[1], { method: "PUT", size: 1024, contentType: "application/octet-stream" });
  assert.deepEqual(calls[2]?.[1], { id, uploadId: "opaque-upload", partNumber: 1, size: 1024 });
});

test("signed object receipts use the dispatched request even if the caller mutates its input", async () => {
  let release!: (value: unknown) => void;
  const client = createInfrastructureClient(async () => new Promise(resolve => { release = resolve; }), fingerprint);
  const input = { method: "PUT" as const, size: 1024, contentType: "application/octet-stream" };
  const pending = client.objects.sign(input);
  input.size = 2048;
  input.contentType = "text/plain";
  release(ok({ id, method: "PUT", url: "https://objects.example/upload", headers: { "content-type": "application/octet-stream", "content-length": "1024" }, expiresIn: 300 }));
  const signed = await pending;
  assert.equal(signed.headers["content-length"], "1024");
  assert.equal(signed.headers["content-type"], "application/octet-stream");
  const part = { id, uploadId: "original-upload", partNumber: 1, size: 1024 };
  const pendingPart = client.objects.part(part);
  part.uploadId = "other-upload";
  part.partNumber = 2;
  part.size = 2048;
  release(ok({ id, partNumber: 1, method: "PUT", url: "https://objects.example/part", headers: { "content-length": "1024" }, expiresIn: 300 }));
  const signedPart = await pendingPart;
  assert.equal(signedPart.uploadId, "original-upload");
  assert.equal(signedPart.partNumber, 1);
  assert.equal(signedPart.size, 1024);
});

test("messages support enqueue, lease claim, ack, nack, bounded DLQ page and redrive", async () => {
  const calls: unknown[][] = [];
  const client = createInfrastructureClient(async (route, body) => {
    calls.push([route, body]);
    if (route === "/messages/enqueue") return ok({ message: {
      id, owner: "issuer|alice", queue: "uploads", payload: { key: id }, state: "READY", deliveries: 0, max_deliveries: 4, last_error: null,
    } });
    if (route === "/messages/claim") return ok({ lease });
    if (route === "/messages/ack") return ok({ acknowledged: true });
    if (route === "/messages/nack") return ok({ released: true });
    if (route === "/messages/dead") return ok({ items: [{
      id, owner: "issuer|alice", queue: "uploads", payload: { key: id }, deliveries: 4, max_deliveries: 4,
      last_error: "TEMPORARY", created_at: "2026-10-10T00:00:00Z",
    }], next_cursor: null });
    return ok({ redriven: true });
  }, fingerprint);

  const message = await client.messages.enqueue({ queue: "uploads", key: "message-1", payload: { key: id } });
  assert.equal(message.state, "READY");
  assert.ok(Object.isFrozen(message) && Object.isFrozen(message.payload));
  const claimed = await client.messages.claim({ queue: "uploads", worker: "worker-1" });
  assert.equal(claimed?.token, token);
  assert.ok(Object.isFrozen(claimed));
  assert.equal(await client.messages.ack({ queue: "uploads", lease: claimed! }), true);
  assert.equal(await client.messages.nack({ queue: "uploads", lease: claimed!, error: "TEMPORARY" }), true);
  const dead = await client.messages.dead({ queue: "uploads", limit: 10 });
  assert.equal(dead.items.length, 1);
  assert.ok(Object.isFrozen(dead.items) && Object.isFrozen(dead.items[0]));
  assert.equal(await client.messages.redrive({ queue: "uploads", id, maxDeliveries: 5 }), true);
  assert.deepEqual(calls[0]?.[1], { queue: "uploads", key: "message-1", payload: { key: id } });
  assert.deepEqual(calls[1]?.[1], { queue: "uploads", worker: "worker-1" });
  assert.deepEqual(calls[2]?.[1], { queue: "uploads", lease: { ...lease, max_deliveries: 4 } });
});

test("rejects malformed input before transport, enforces object and payload/page bounds", async () => {
  let calls = 0;
  const client = createInfrastructureClient(async () => { calls++; return ok(); }, fingerprint);
  await assert.rejects(client.objects.sign({ method: "GET" } as any), (error: any) => error.code === "WIRE.BAD_VALUE");
  await assert.rejects(client.objects.part({ id, uploadId: "u", partNumber: 1, size: 0 }), (error: any) => error.code === "WIRE.BAD_VALUE");
  await assert.rejects(client.messages.enqueue({ queue: "bad queue", key: "k", payload: {} }), (error: any) => error.code === "WIRE.BAD_VALUE");
  await assert.rejects(client.messages.dead({ queue: "uploads", limit: 1001 }), (error: any) => error.code === "WIRE.BAD_VALUE");
  await assert.rejects(client.messages.enqueue({ queue: "uploads", key: "k", payload: { data: "x".repeat(1 << 20) } }), (error: any) => error.code === "WIRE.BAD_VALUE");
  assert.equal(calls, 0);
});

test("message pagination and duration limits match the HTTP contract", async () => {
  const calls: unknown[][] = [];
  const client = createInfrastructureClient(async (route, body) => {
    calls.push([route, body]);
    return ok({ items: [], next_cursor: null });
  }, fingerprint);
  await client.messages.dead({ queue: "uploads", cursor: id, limit: 10 });
  assert.deepEqual(calls, [["/messages/dead", { queue: "uploads", limit: 10, after: id }]]);
  await assert.rejects(client.messages.enqueue({ queue: "uploads", key: "k", payload: {}, ttlMs: 86_400_001 }), (error: any) => error.code === "WIRE.BAD_VALUE");
  await assert.rejects(client.messages.claim({ queue: "uploads", worker: "worker", leaseMs: 300_001 }), (error: any) => error.code === "WIRE.BAD_VALUE");
  await assert.rejects(client.messages.dead({ queue: "uploads", cursor: "not-a-uuid" }), (error: any) => error.code === "WIRE.BAD_VALUE");
  assert.equal(calls.length, 1);
});

test("message inputs enforce UTF-8 byte and payload limits before sending", async () => {
  let calls = 0;
  const client = createInfrastructureClient(async () => { calls++; return ok(); }, fingerprint);
  for (const key of ["한".repeat(86), "bad\u0085key"]) {
    await assert.rejects(client.messages.enqueue({ queue: "uploads", key, payload: {} }), (error: any) => error.code === "WIRE.BAD_VALUE");
  }
  await assert.rejects(client.messages.enqueue({ queue: "uploads", key: "k", payload: "x".repeat(512 * 1024) }), (error: any) => error.code === "WIRE.BAD_VALUE");
  await assert.rejects(client.messages.claim({ queue: "uploads", worker: "한".repeat(86) }), (error: any) => error.code === "WIRE.BAD_VALUE");
  const validLease = { id, owner: lease.owner, queue: lease.queue, payload: lease.payload, deliveries: 1, maxDeliveries: 4, epoch: 2, token, worker: "worker-1", leaseUntil: lease.lease_until };
  await assert.rejects(client.messages.nack({ queue: "uploads", lease: validLease, error: "한".repeat(171) }), (error: any) => error.code === "WIRE.BAD_VALUE");
  assert.equal(calls, 0);
});

test("validates response envelope, fingerprints, UUIDs and lease ownership without trusting bad data", async () => {
  const mismatch = createInfrastructureClient(async () => ({ ...ok({ lease }), contractFingerprint: "b".repeat(64) }), fingerprint);
  await assert.rejects(mismatch.messages.claim({ queue: "uploads", worker: "worker-1" }), (error: any) => error.code === "WIRE.CONTRACT_MISMATCH");
  const invalid = createInfrastructureClient(async () => ok({ lease: { ...lease, id: "../private" } }), fingerprint);
  await assert.rejects(invalid.messages.claim({ queue: "uploads", worker: "worker-1" }), (error: any) => error.code === "CLIENT.PROTOCOL_ERROR");

  const wrongOwnerCalls: unknown[][] = [];
  const wrongOwner = createInfrastructureClient(async (route, body) => { wrongOwnerCalls.push([route, body]); return ok({ acknowledged: true }); }, fingerprint);
  const forged = { id, owner: "issuer|bob", queue: "uploads", payload: { key: id }, deliveries: 1, maxDeliveries: 4, epoch: 2, token, worker: "worker-1", leaseUntil: "2026-10-11T01:02:03Z" };
  assert.equal(await wrongOwner.messages.ack({ queue: "uploads", lease: forged as any }), true);
  assert.equal((wrongOwnerCalls[0]?.[1] as any).lease.owner, "issuer|bob", "service must replace this untrusted owner using the authenticated principal");
});

test("readSse parses split UTF-8 frames, multiline data, ids, event names, and retry values", async () => {
  const encoder = new TextEncoder();
  const bytes = encoder.encode(": heartbeat\r\nid: evt-1\r\nevent: update\r\nretry: 2500\r\ndata: 첫째\r\ndata: 둘째\r\n\r\ndata: tail");
  const chunks = [bytes.slice(0, 17), bytes.slice(17, 23), bytes.slice(23)];
  const body = new ReadableStream<Uint8Array>({
    pull(controller) {
      const next = chunks.shift();
      if (next) controller.enqueue(next);
      else controller.close();
    },
  });
  const response = new Response(body, { headers: { "content-type": "text/event-stream; charset=utf-8" } });
  const events = [];
  for await (const event of readSse(response)) events.push(event);
  assert.deepEqual(events, [
    { event: "update", data: "첫째\n둘째", id: "evt-1", retryMs: 2500 },
  ]);
  assert.ok(Object.isFrozen(events[0]));
});

test("readSse rejects oversized frames and invalid response content types", async () => {
  const huge = new Response(new ReadableStream<Uint8Array>({ start(controller) {
    controller.enqueue(new TextEncoder().encode(`data: ${"x".repeat(64 * 1024 + 1)}\n\n`));
    controller.close();
  } }), { headers: { "content-type": "text/event-stream" } });
  await assert.rejects(async () => { for await (const _ of readSse(huge)) {} }, (error: any) => error.code === "CLIENT.PROTOCOL_ERROR");
  const wrongType = new Response("data: x\n\n", { headers: { "content-type": "application/json" } });
  await assert.rejects(async () => { for await (const _ of readSse(wrongType)) {} }, (error: any) => error.code === "CLIENT.PROTOCOL_ERROR");
});

test("readSse accepts lone CR line endings split across chunks", async () => {
  const chunks = [new TextEncoder().encode("data: one\r"), new TextEncoder().encode("\rdata: two\r\r")];
  const body = new ReadableStream<Uint8Array>({
    pull(controller) {
      const next = chunks.shift();
      if (next) controller.enqueue(next);
      else controller.close();
    },
  });
  const response = new Response(body, { headers: { "content-type": "text/event-stream" } });
  const events = [];
  for await (const event of readSse(response)) events.push(event);
  assert.deepEqual(events, [{ event: "message", data: "one" }, { event: "message", data: "two" }]);
});

test("readSse line byte limit is independent of split CRLF and lone CR delimiters", async () => {
  const encoder = new TextEncoder();
  const body = (parts: string[]) => new Response(new ReadableStream<Uint8Array>({ start(controller) {
    for (const part of parts) controller.enqueue(encoder.encode(part));
    controller.close();
  } }), { headers: { "content-type": "text/event-stream" } });
  const collect = async (parts: string[]) => {
    const events = [];
    for await (const event of readSse(body(parts))) events.push(event);
    return events;
  };
  // 6-byte field prefix plus 65,530 UTF-8 bytes, exactly the 64 KiB line limit.
  const payload = "한".repeat(21843) + "x";
  assert.equal(encoder.encode("data: " + payload).length, 64 * 1024);
  for (const parts of [["data: " + payload + "\r", "\n\r\n"], ["data: " + payload + "\r", "\r"], ["data: " + payload + "\n\n"]]) {
    assert.deepEqual(await collect(parts), [{ event: "message", data: payload }]);
  }
  for (const parts of [["data: " + payload + "x\r", "\n\r\n"], ["data: " + payload + "x", "\n\n"]]) {
    await assert.rejects(collect(parts), { code: "CLIENT.PROTOCOL_ERROR" });
  }
});

test("readSse cancellation stops the pending stream read", async () => {
  const response = new Response(new ReadableStream<Uint8Array>({ start() {} }), { headers: { "content-type": "text/event-stream" } });
  const controller = new AbortController();
  const iterator = readSse(response, controller.signal);
  const pending = iterator.next();
  controller.abort();
  await assert.rejects(pending, (error: any) => error.name === "AbortError");
});


test("product client shares session replacement and fingerprint with infrastructure routes", async () => {
  const { connect } = await import("../../../product/sdk/index.ts");
  let release!: (value: Response) => void;
  const requests: Array<{path:string; auth:string|null; contract:string|null}> = [];
  const fetcher: typeof fetch = async (url, init) => {
    const path = new URL(String(url)).pathname;
    const headers = new Headers(init?.headers);
    requests.push({path,auth:headers.get("authorization"),contract:headers.get("x-aip-contract")});
    if (path === "/session") return new Response(JSON.stringify({ok:true,principal:{actorId:"1"},remainingMs:60000}));
    return new Promise(resolve => { release = resolve; });
  };
  const client = connect("https://aip.invalid", "old", {fingerprint,idWire:"safe-number-v13",readDescriptors:{},extensions:{},operations:{}} as any, fetcher);
  assert.ok(client.messages, "product SDK must expose the managed infrastructure facade");
  const pending = client.messages.claim({queue:"uploads",worker:"worker"});
  while (!release) await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(requests[1], {path:"/messages/claim",auth:"Bearer old",contract:fingerprint});
  await client.replaceSession("new");
  release(new Response(JSON.stringify(ok({lease:null}))));
  await assert.rejects(pending, (error:any) => error.name === "ScopeChanged");
  assert.equal((client as any).callManaged, undefined);
});

test("a signed URL cannot point at another origin through protocol-relative or backslash forms, and signed headers carry no credentials", async () => {
  const respond = (url: string, headers: Record<string, string> = {}) =>
    createInfrastructureClient(async () => ok({ id, method: "PUT", url, headers: { "content-type": "application/octet-stream", "content-length": "1", ...headers }, expiresIn: 300 }), fingerprint);
  const sign = (client: ReturnType<typeof respond>) => client.objects.sign({ method: "PUT", size: 1, contentType: "application/octet-stream" });
  for (const url of ["//evil.example/up", "/\\evil.example/up", "\\\\evil.example/up", "http://objects.example/up", "ftp://objects.example/up", "relative/up"]) {
    await assert.rejects(sign(respond(url)), (error: any) => error.code === "CLIENT.PROTOCOL_ERROR", url);
  }
  for (const headers of [{ authorization: "Bearer stolen" }, { Cookie: "a=b" }, { "Proxy-Authorization": "x" }]) {
    await assert.rejects(sign(respond("https://objects.example/up", headers)), (error: any) => error.code === "CLIENT.PROTOCOL_ERROR", JSON.stringify(headers));
  }
  assert.equal((await sign(respond("/objects/local-put"))).url, "/objects/local-put");
});

test("object confirmation validates the provider response and sends no caller size", async () => {
  const calls: unknown[][] = [];
  const client = createInfrastructureClient(async (route, body) => {
    calls.push([route, body]);
    return ok({id, size: 0});
  }, fingerprint);
  const confirmed = await client.objects.confirm({id});
  assert.deepEqual(confirmed, {id, size: 0});
  assert.ok(Object.isFrozen(confirmed));
  assert.deepEqual(calls, [["/objects/confirm", {id}]]);
  await assert.rejects(client.objects.confirm({id:"bad"}));
  for (const response of [{id, size:-1},{id, size:1.5},{id, size:Number.MAX_SAFE_INTEGER+1},{id:"00000000-0000-4000-8000-000000000001",size:1}]) {
    const broken = createInfrastructureClient(async () => ok(response),fingerprint);
    await assert.rejects(broken.objects.confirm({id}));
  }
});

test("confirmation is a managed transport route carrying the generated contract", async () => {
  const {connect} = await import("./transport.ts");
  const fetcher: typeof fetch = async (url, init) => {
    if (new URL(String(url)).pathname === "/session") return new Response(JSON.stringify({ok:true,principal:{actorId:"1"},remainingMs:60000}));
    assert.equal(new URL(String(url)).pathname, "/objects/confirm");
    assert.equal(new Headers(init?.headers).get("x-aip-contract"), fingerprint);
    assert.deepEqual(JSON.parse(String(init?.body)), {id});
    return new Response(JSON.stringify(ok({id,size:12})));
  };
  const transport = connect("http://objects.invalid","token",fetcher,{contractFingerprint:fingerprint,idWire:"safe-number-v13"});
  const client = createInfrastructureClient(transport.callManaged,fingerprint);
  assert.deepEqual(await client.objects.confirm({id}),{id,size:12});
});

test("readSse drops incomplete frames at disconnect, including a partial cursor", async () => {
  for (const tail of ["id: 2\ndata: incomplete", "id: 2\ndata: incomplete\n", "id: 2\rdata: incomplete\r"]) {
    const response = new Response("id: 1\ndata: complete\n\n" + tail, { headers: { "content-type": "text/event-stream" } });
    const events = [];
    for await (const event of readSse(response)) events.push(event);
    assert.deepEqual(events, [{ event: "message", data: "complete", id: "1" }]);
  }
});

test("readSse does not deliver another buffered event after cancellation", async () => {
  const response = new Response("id: 1\ndata: one\n\nid: 2\ndata: two\n\n", { headers: { "content-type": "text/event-stream" } });
  const controller = new AbortController();
  const iterator = readSse(response, controller.signal);
  assert.equal((await iterator.next()).value?.id, "1");
  controller.abort();
  await assert.rejects(iterator.next(), (error: any) => error.name === "AbortError");
});

const readBinding = {
  fingerprint, idWire: "safe-number-v13",
  readDescriptors: { Order: { root: true, maxRows: 10, fields: { id: { type: "Id", nullable: false } }, traverse: {} } },
  extensions: {}, operations: {},
} as any;
const readQuery = { read: "Order", select: ["id"], limit: 2 };
const readFrame = (type: string, rows: unknown[], digest = "b") =>
  `id: ${digest.repeat(64)}\nevent: message\ndata: ${JSON.stringify({ type, rows })}\n\n`;
const sessionReply = () => new Response(JSON.stringify({ ok: true, principal: { actorId: "1" }, remainingMs: 60000 }));
const sseReply = (body: string) => new Response(body, { headers: { "content-type": "text/event-stream" } });

test("product subscribeRead sends a query and fingerprint and validates whole snapshots", async () => {
  const { connect } = await import("../../../product/sdk/index.ts");
  const fetcher: typeof fetch = async (url, init) => {
    if (new URL(String(url)).pathname === "/session") return sessionReply();
    assert.equal(new URL(String(url)).pathname, "/events/subscribe");
    assert.equal(new Headers(init?.headers).get("authorization"), "Bearer old");
    assert.equal(new Headers(init?.headers).get("x-aip-contract"), fingerprint);
    assert.equal(new Headers(init?.headers).get("accept"), "text/event-stream");
    assert.equal(init?.redirect, "error");
    assert.equal(init?.credentials, "omit");
    assert.deepEqual(JSON.parse(String(init?.body)), { query: readQuery, contractFingerprint: fingerprint });
    return sseReply(readFrame("snapshot", [{ id: 1 }]) + readFrame("changed", [{ id: 2 }], "c"));
  };
  const client = connect("https://aip.invalid", "old", readBinding, fetcher);
  const frames = [];
  for await (const frame of client.subscribeRead(readQuery as any)) frames.push(frame);
  assert.deepEqual(frames, [{ type: "snapshot", rows: [{ id: 1 }] }, { type: "changed", rows: [{ id: 2 }] }]);
  for (const frame of frames) {
    assert.ok(Object.isFrozen(frame) && Object.isFrozen(frame.rows) && Object.isFrozen(frame.rows[0]));
  }
});

test("product subscribeRead refuses malformed rows, out-of-order snapshots and wire errors", async () => {
  const { connect } = await import("../../../product/sdk/index.ts");
  for (const [body, code] of [
    [readFrame("snapshot", [{ id: "1" }]), "CLIENT.PROTOCOL_ERROR"],
    [readFrame("changed", [{ id: 1 }]), "CLIENT.PROTOCOL_ERROR"],
    ["event: error\ndata: {\"code\":\"WIRE.UNAUTHENTICATED\"}\n\n", "WIRE.UNAUTHENTICATED"],
  ]) {
    const client = connect("https://aip.invalid", "old", readBinding, async url =>
      new URL(String(url)).pathname === "/session" ? sessionReply() : sseReply(body));
    await assert.rejects(client.subscribeRead(readQuery as any).next(), (error: any) => error.code === code);
  }
});

test("product subscribeRead discards buffered snapshots after session replacement", async () => {
  const { connect } = await import("../../../product/sdk/index.ts");
  let subscriptionSignal: AbortSignal | null | undefined;
  const client = connect("https://aip.invalid", "old", readBinding, async (url, init) => {
    if (new URL(String(url)).pathname === "/session") return sessionReply();
    subscriptionSignal = init?.signal;
    return sseReply(readFrame("snapshot", [{ id: 1 }]) + readFrame("changed", [{ id: 2 }], "c"));
  });
  const subscription = client.subscribeRead(readQuery as any);
  assert.deepEqual((await subscription.next()).value, { type: "snapshot", rows: [{ id: 1 }] });
  await client.replaceSession("new");
  assert.equal(subscriptionSignal?.aborted, true);
  await assert.rejects(subscription.next(), (error: any) => error.name === "ScopeChanged");
});

test("a dormant read subscription is fenced by the session that created it", async () => {
  const { connect } = await import("../../../product/sdk/index.ts");
  const tokens: (string | null)[] = [];
  const client = connect("https://aip.invalid", "old", readBinding, async (url, init) => {
    if (new URL(String(url)).pathname === "/session") return sessionReply();
    tokens.push(new Headers(init?.headers).get("authorization"));
    return sseReply(readFrame("snapshot", [{ id: 7 }]));
  });
  const old = client.subscribeRead(readQuery as any);
  await client.replaceSession("new");
  await assert.rejects(old.next(), (error: any) => error.name === "ScopeChanged");
  assert.deepEqual(tokens, []);
  const current = client.subscribeRead(readQuery as any);
  assert.deepEqual((await current.next()).value, { type: "snapshot", rows: [{ id: 7 }] });
  assert.deepEqual(tokens, ["Bearer new"]);
  await current.return();
});

test("read subscriptions invalidate stale cache at snapshot and change, without seeding the cache", async () => {
  const { connect } = await import("../../../product/sdk/index.ts");
  let reads = 0;
  const client = connect("https://aip.invalid", "old", readBinding, async url => {
    const path = new URL(String(url)).pathname;
    if (path === "/session") return sessionReply();
    if (path === "/read") return new Response(JSON.stringify({
      ok: true, contractFingerprint: fingerprint, rows: [{ id: ++reads }], deps: ["Order"], maxAgeMs: 60000,
    }));
    assert.equal(path, "/events/subscribe");
    return sseReply(readFrame("snapshot", [{ id: 10 }]) + readFrame("changed", [{ id: 11 }], "c"));
  });
  await client.read(readQuery as any);
  await client.read(readQuery as any);
  assert.equal(reads, 1);
  const subscription = client.subscribeRead(readQuery as any);
  assert.deepEqual((await subscription.next()).value?.rows, [{ id: 10 }]);
  await client.read(readQuery as any);
  await client.read(readQuery as any);
  assert.equal(reads, 2);
  assert.deepEqual((await subscription.next()).value?.rows, [{ id: 11 }]);
  await client.read(readQuery as any);
  assert.equal(reads, 3);
  await subscription.return();
});

test("read subscriptions reject empty or repeated digest frames", async () => {
  const { connect } = await import("../../../product/sdk/index.ts");
  for (const body of ["", readFrame("snapshot", [{ id: 1 }]) + readFrame("changed", [{ id: 2 }])]) {
    const client = connect("https://aip.invalid", "old", readBinding, async url =>
      new URL(String(url)).pathname === "/session" ? sessionReply() : sseReply(body));
    const subscription = client.subscribeRead(readQuery as any);
    if (body) assert.equal((await subscription.next()).value?.type, "snapshot");
    await assert.rejects(subscription.next(), { code: "CLIENT.PROTOCOL_ERROR" });
  }
});

test("an old read subscription cannot evict a new session's cached read", async () => {
  const { connect } = await import("../../../product/sdk/index.ts");
  let reads = 0;
  const client = connect("https://aip.invalid", "old", readBinding, async url => {
    const path = new URL(String(url)).pathname;
    if (path === "/session") return sessionReply();
    if (path === "/read") return new Response(JSON.stringify({
      ok: true, contractFingerprint: fingerprint, rows: [{ id: ++reads }], deps: ["Order"], maxAgeMs: 60000,
    }));
    return sseReply(readFrame("snapshot", [{ id: 10 }]) + readFrame("changed", [{ id: 11 }], "c"));
  });
  const subscription = client.subscribeRead(readQuery as any);
  await subscription.next();
  await client.replaceSession("new");
  await client.read(readQuery as any);
  await assert.rejects(subscription.next(), { name: "ScopeChanged" });
  await client.read(readQuery as any);
  assert.equal(reads, 1);
});

test("read subscription aborts while shared session preflight is pending", async () => {
  const { connect } = await import("../../../product/sdk/index.ts");
  let entered!: () => void;
  const started = new Promise<void>(resolve => { entered = resolve; });
  let release!: (response: Response) => void;
  let subscriptions = 0;
  const client = connect("https://aip.invalid", "old", readBinding, async url => {
    if (new URL(String(url)).pathname === "/session") {
      entered();
      return new Promise(resolve => { release = resolve; });
    }
    subscriptions++;
    return sseReply(readFrame("snapshot", [{ id: 1 }]));
  });
  const abort = new AbortController();
  const subscription = client.subscribeRead(readQuery as any, abort.signal);
  const next = subscription.next();
  await started;
  abort.abort();
  await assert.rejects(next, { name: "AbortError" });
  release(sessionReply());
  const fresh = client.subscribeRead(readQuery as any);
  assert.deepEqual((await fresh.next()).value?.rows, [{ id: 1 }]);
  await fresh.return();
  assert.equal(subscriptions, 1);
});

test("read subscription cancels late custom fetch body after abort", async () => {
  const { connect } = await import("../../../product/sdk/index.ts");
  let entered!: () => void;
  const started = new Promise<void>(resolve => { entered = resolve; });
  let release!: (response: Response) => void;
  let cancelled!: () => void;
  const closed = new Promise<void>(resolve => { cancelled = resolve; });
  const client = connect("https://aip.invalid", "old", readBinding, async url => {
    if (new URL(String(url)).pathname === "/session") return sessionReply();
    entered();
    return new Promise(resolve => { release = resolve; });
  });
  const abort = new AbortController();
  const next = client.subscribeRead(readQuery as any, abort.signal).next();
  await started;
  abort.abort();
  await assert.rejects(next, { name: "AbortError" });
  release(new Response(new ReadableStream({ cancel() { cancelled(); } }), { headers: { "content-type": "text/event-stream" } }));
  await closed;
});


test("infrastructure rejects ambiguous signed headers and malformed message receipts", async () => {
  for (const extra of [{"Content-Length":"1"}, {"X-Test":"a","x-test":"b"}, {"x-header\n":"bad"}]) {
    const client = createInfrastructureClient(async () => ok({id,method:"PUT",url:"https://objects.example/u",headers:{"content-type":"text/plain","content-length":"1",...extra},expiresIn:300}),fingerprint);
    await assert.rejects(client.objects.sign({method:"PUT",size:1,contentType:"text/plain"}),{code:"CLIENT.PROTOCOL_ERROR"});
  }
  for (const bad of [{...lease,worker:"different"}, {...lease,deliveries:5}]) {
    const client = createInfrastructureClient(async () => ok({lease:bad}),fingerprint);
    await assert.rejects(client.messages.claim({queue:"uploads",worker:"worker-1"}),{code:"CLIENT.PROTOCOL_ERROR"});
  }
  const dead = {...lease,created_at:lease.lease_until,last_error:null};
  const client = createInfrastructureClient(async () => ok({items:[dead,dead],next_cursor:id}),fingerprint);
  await assert.rejects(client.messages.dead({queue:"uploads"}),{code:"CLIENT.PROTOCOL_ERROR"});
});

test("message claim validates the original request rather than mutable caller input", async () => {
  let release!: (value:unknown)=>void;
  const client = createInfrastructureClient(async () => new Promise(resolve => {release=resolve;}),fingerprint);
  const input = {queue:"uploads",worker:"worker-1"};
  const pending = client.messages.claim(input);
  input.queue="other";
  input.worker="other-worker";
  release(ok({lease}));
  assert.equal((await pending)?.worker,"worker-1");
});


test("message JSON payloads never silently coerce unsupported values", async () => {
  let calls = 0;
  const client = createInfrastructureClient(async () => { calls++; return ok(); },fingerprint);
  const cyclic: unknown[] = [];
  cyclic.push(cyclic);
  for (const payload of [NaN, Infinity, {a:undefined}, new Date(), [,1], cyclic, "\ud800"]) {
    await assert.rejects(client.messages.enqueue({queue:"uploads",key:"k",payload}),{code:"WIRE.BAD_VALUE"});
  }
  assert.equal(calls,0);
  const malformed = createInfrastructureClient(async () => ok({lease:{...lease,payload:{a:NaN}}}),fingerprint);
  await assert.rejects(malformed.messages.claim({queue:"uploads",worker:"worker-1"}),{code:"CLIENT.PROTOCOL_ERROR"});
});


test("infrastructure lease settlement rejects malformed input without dispatch", async () => {
  let calls = 0;
  const client = createInfrastructureClient(async () => { calls++; return ok(); }, fingerprint);
  for (const bad of [null, undefined, [], {}, {id, payload: {}, queue:"other"}, {id, payload:"\ud800"}]) {
    await assert.rejects(client.messages.ack({queue:"uploads",lease:bad as any}), {code:"WIRE.BAD_VALUE"});
    await assert.rejects(client.messages.nack({queue:"uploads",lease:bad as any}), {code:"WIRE.BAD_VALUE"});
  }
  await assert.rejects(client.messages.enqueue({queue:"uploads",key:"\ud800",payload:{}}), {code:"WIRE.BAD_VALUE"});
  await assert.rejects(client.messages.claim({queue:"uploads",worker:"\ud800"}), {code:"WIRE.BAD_VALUE"});
  assert.equal(calls,0);
});

test("infrastructure malformed receipts retain request identity across object and message routes", async () => {
  const reply = (fields: Record<string,unknown>) => ok({requestId:"trace-infra-123",...fields});
  const claimed = {id,owner:lease.owner,queue:lease.queue,payload:lease.payload,deliveries:1,maxDeliveries:4,epoch:2,token,worker:lease.worker,leaseUntil:lease.lease_until};
  for (const [body, invoke] of [
    [reply({id,method:"GET",url:"//bad.example/u",expiresIn:300}), (c:any)=>c.objects.sign({method:"GET",id})],
    [reply({id,method:"GET",url:"https://objects.example/u",headers:{authorization:"private"},expiresIn:300}), (c:any)=>c.objects.sign({method:"GET",id})],
    [reply({lease:{...lease,worker:"different"}}), (c:any)=>c.messages.claim({queue:"uploads",worker:lease.worker})],
    [reply({lease:{...lease,payload:{bad:NaN}}}), (c:any)=>c.messages.claim({queue:"uploads",worker:lease.worker})],
    [reply({acknowledged:"true"}), (c:any)=>c.messages.ack({queue:"uploads",lease:claimed})],
    [reply({released:1}), (c:any)=>c.messages.nack({queue:"uploads",lease:claimed})],
    [reply({items:[],next_cursor:id}), (c:any)=>c.messages.dead({queue:"uploads"})],
    [reply({redriven:null}), (c:any)=>c.messages.redrive({queue:"uploads",id})],
  ] as const) {
    const client=createInfrastructureClient(async()=>body,fingerprint);
    await assert.rejects(invoke(client),(error:any)=>error.code==="CLIENT.PROTOCOL_ERROR" && error.requestId==="trace-infra-123" && !error.message.includes("private"));
  }
  assert.throws(()=>createInfrastructureClient(async()=>ok(),fingerprint+"\n"),{code:"CLIENT.PROTOCOL_ERROR"});
});

test("transport rejects accessor requests before session preflight or write registration", async () => {
  const { connect } = await import("./transport.ts");
  let callbacks = 0;
  let requests = 0;
  const client = connect("https://aip.invalid", "old", async () => {
    requests++;
    throw new Error("must not dispatch");
  });
  const input = { get read() { callbacks++; return "Order"; } };
  await assert.rejects(client.read(input), {code:"WIRE.BAD_VALUE"});
  await assert.rejects(client.apply(input), {code:"WIRE.BAD_VALUE"});
  await assert.rejects(client.callOperation("inspect", input), {code:"WIRE.BAD_VALUE"});
  assert.deepEqual(client.pending(), []);
  assert.equal(callbacks, 0);
  assert.equal(requests, 0);
});

test("invalid response rejection does not wait indefinitely for custom body cancellation", { timeout: 2000 }, async () => {
  const { connect } = await import("./transport.ts");
  for (const headers of [
    {"content-type":"text/html"},
    {"content-type":"application/json","content-length":"10000000"},
  ] as Record<string, string>[]) {
    let cancelled = 0;
    const stream = new ReadableStream<Uint8Array>({
      cancel() { cancelled++; return new Promise<void>(() => {}); },
    });
    const client = connect("https://aip.invalid", null, async () => new Response(stream, {headers}), {maxResponseBytes:1024});
    await assert.rejects(client.post("/read", {}), {code:"CLIENT.PROTOCOL_ERROR"});
    assert.equal(cancelled, 1);
  }
});

test("generated facades reject original non-JSON inputs without executing accessors", async () => {
  const { connect } = await import("../../../product/sdk/index.ts");
  let calls = 0;
  let access = 0;
  const descriptor = {input:{value:{type:"Json",nullable:false}},output:{}};
  const binding = {...readBinding, extensions:{inspect:descriptor}, writeExtensions:{inspect:descriptor},
    operations:{inspect:descriptor, durable:{...descriptor,lifetime:"durable"}}};
  const client = connect("https://aip.invalid", "old", binding as any, async () => {
    calls++;
    throw new Error("must not dispatch");
  }) as any;
  const payload = {get value() { access++; return {x:1}; }};
  const custom = {value:new (class { x = 1; })()};
  for (const input of [payload, custom]) {
    await assert.rejects(client.extension("inspect", input), {code:"WIRE.BAD_VALUE"});
    await assert.rejects(client.operation("inspect", input), {code:"WIRE.BAD_VALUE"});
    await assert.rejects(client.writeExtension("inspect", input), {code:"WIRE.BAD_VALUE"});
    await assert.rejects(client.jobs.enqueue("durable", input, {key:"job"}), {code:"WIRE.BAD_VALUE"});
  }
  assert.throws(() => client.subscribeRead({get read() {access++; return "Order";}, select:["id"]}), {code:"WIRE.BAD_VALUE"});
  await assert.rejects(client.aggregate({get aggregate() {access++; return "Order.count";}}), {code:"WIRE.BAD_VALUE"});
  assert.equal(access, 0);
  assert.equal(calls, 0);
  assert.deepEqual(client.pending(), []);
});

test("generated operation and extension results freeze nested JSON data", async () => {
  const { connect } = await import("../../../product/sdk/index.ts");
  const descriptor = {input:{},output:{value:{type:"Json",nullable:false}}};
  const client = connect("https://aip.invalid", "old", {
    ...readBinding, extensions:{inspect:descriptor}, operations:{inspect:descriptor},
  } as any, async url => {
    if (new URL(String(url)).pathname === "/session") return sessionReply();
    return new Response(JSON.stringify(ok({output:{value:{items:[{count:1}]}}})));
  }) as any;
  for (const result of [await client.extension("inspect", {}), await client.operation("inspect", {})]) {
    assert.deepEqual(result, {value:{items:[{count:1}]}});
    assert.ok(Object.isFrozen(result) && Object.isFrozen(result.value) &&
      Object.isFrozen(result.value.items) && Object.isFrozen(result.value.items[0]));
  }
});

test("bundle builder rejects foreign, forged and wrong-resource handles before dispatch", async () => {
  const { connect } = await import("../../../product/sdk/index.ts");
  let requests = 0;
  const client = connect("https://aip.invalid", "old", readBinding, async () => {
    requests++;
    throw new Error("must not dispatch");
  }) as any;
  let leaked: unknown;
  await assert.rejects(client.bundle((b: any) => {
    leaked = b.create("Order", {});
    throw new Error("abort");
  }), /abort/);
  for (const target of [leaked, {created:0}]) {
    await assert.rejects(client.bundle((b: any) => {
      b.create("Order", {});
      b.apply({apply:"Order.confirm", target});
    }), {code:"CLIENT.PROTOCOL_ERROR"});
  }
  await assert.rejects(client.bundle((b: any) => {
    const other = b.create("Product", {});
    b.apply({apply:"Order.confirm", target:other});
  }), {code:"CLIENT.PROTOCOL_ERROR"});
  let access = 0;
  await assert.rejects(client.bundle((b: any) => {
    b.create("Order", {});
    b.apply({apply:"Order.confirm", get target() {access++; return {created:0};}});
  }), {code:"CLIENT.PROTOCOL_ERROR"});
  await assert.rejects(client.bundle((b: any) => {
    const order = b.create("Order", {});
    b.create("Line", {}, {get order() {access++; return order;}});
  }), {code:"CLIENT.PROTOCOL_ERROR"});
  assert.equal(access, 0);
  assert.equal(requests, 0);
  assert.deepEqual(client.pending(), []);
});

test("bundle builder closes after callback and rejects asynchronous partial bundles", async () => {
  const { connect } = await import("../../../product/sdk/index.ts");
  let requests = 0;
  const client = connect("https://aip.invalid", "old", readBinding, async () => {
    requests++;
    throw new Error("must not dispatch");
  }) as any;
  let builder: any;
  let continuation: Promise<unknown> | undefined;
  await assert.rejects(client.bundle((b: any) => {
    builder = b;
    b.create("Order", {});
    continuation = Promise.resolve().then(() => b.create("Line", {}));
    return continuation;
  }), {code:"CLIENT.PROTOCOL_ERROR"});
  await assert.rejects(continuation!, {code:"CLIENT.PROTOCOL_ERROR"});
  assert.throws(() => builder.create("Line", {}), {code:"CLIENT.PROTOCOL_ERROR"});
  assert.equal(requests, 0);
});

test("bundle rejects genuine async callbacks across realms without dispatch and keeps synchronous returns", async () => {
  const { connect } = await import("../../../product/sdk/index.ts");
  const { runInNewContext } = await import("node:vm");
  for (const wire of ["safe-number-v13", "decimal-string-v13"] as const) {
    const calls: {path:string; body:unknown}[] = [];
    const client = connect("https://aip.invalid", "old", {...readBinding,idWire:wire}, async (url, init) => {
      const path = new URL(String(url)).pathname;
      calls.push({path,body:JSON.parse(String(init?.body))});
      if (path === "/session") return sessionReply();
      return new Response(JSON.stringify(ok({applied:[],created:[{resource:"Order",id:wire === "safe-number-v13" ? 1 : "1"}],tags:[]})));
    }) as any;
    const values = {qty:1};
    let resolvePause!: () => void;
    const pause = new Promise<void>(resolve => { resolvePause = resolve; });
    const foreign = (code:string) => runInNewContext(code, {values,pause});
    const callbacks = [
      async (b:any) => { b.create("Order",values); },
      foreign('(async b => { b.create("Order",values); })'),
      foreign('(async b => { b.create("Order",values); throw new Error("foreign refusal"); })'),
      foreign('(async b => { b.create("Order",values); await pause; b.create("Line",values); })'),
    ];
    for (const [index, callback] of callbacks.entries()) {
      let admitted:any;
      let returned:Promise<unknown> | undefined;
      await assert.rejects(client.bundle((b:any) => {
        admitted = b;
        returned = callback(b);
        return returned;
      }, {key:"async-builder",retries:0}), {code:"CLIENT.PROTOCOL_ERROR"});
      assert.throws(() => admitted.create("Line",values), {code:"CLIENT.PROTOCOL_ERROR"});
      assert.deepEqual(calls, []);
      assert.deepEqual(client.pending(), []);
      // A rejected result is already observed by the SDK before this test
      // awaits it. Pending continuations also see the closed builder.
      if (index === callbacks.length - 1) resolvePause();
      await returned!.then(() => {}, () => {});
    }
    // Do not observe this returned rejection in the test: the builder must
    // own that observation, and node:test would report an unhandled rejection.
    await assert.rejects(client.bundle(foreign('(async b => { b.create("Order",values); throw new Error("unobserved foreign refusal"); })'),
      {key:"unobserved",retries:0}), {code:"CLIENT.PROTOCOL_ERROR"});
    await new Promise<void>(resolve => setImmediate(resolve));
    assert.deepEqual(calls, []);
    let access = 0;
    const synchronous = { get then() { access++; return () => {}; } };
    const foreignSync = foreign('(b => { b.create("Order",values); return 5; })');
    assert.equal((await client.bundle(foreignSync, {key:"foreign-sync",retries:0})).ok, true);
    assert.equal((await client.bundle((b:any) => { b.create("Order",values); return synchronous; }, {key:"sync-return",retries:0})).ok, true);
    assert.equal((await client.bundle({atomic:[{create:"Order",values}]}, {key:"raw",retries:0})).ok, true);
    assert.equal(access, 0);
    assert.deepEqual(calls.map(c => c.path), ["/session","/apply","/apply","/apply"]);
    assert.deepEqual(calls.filter(c => c.path === "/apply").map(c => c.body), [
      {key:"foreign-sync",request:{atomic:[{create:"Order",values}]}},
      {key:"sync-return",request:{atomic:[{create:"Order",values}]}},
      {key:"raw",request:{atomic:[{create:"Order",values}]}},
    ]);
  }
});

test("bundle snapshots each admitted operation and preserves valid same-builder references", async () => {
  const { connect } = await import("../../../product/sdk/index.ts");
  let dispatched: unknown;
  const client = connect("https://aip.invalid", "old", readBinding, async (url, init) => {
    if (new URL(String(url)).pathname === "/session") return sessionReply();
    dispatched = JSON.parse(String(init?.body));
    return new Response(JSON.stringify({ok:false,code:"WIRE.INVALID_STATE"}));
  }) as any;
  const values = {qty:1};
  let builder: any;
  const result = await client.bundle((b: any) => {
    builder = b;
    const order = b.create("Order", values);
    values.qty = 2;
    b.create("Line", {qty:2}, {order});
    b.apply({apply:"Order.confirm", target:order});
  }, {key:"bundle-snapshot",retries:0});
  assert.equal(result.ok, false);
  assert.deepEqual(dispatched, {key:"bundle-snapshot",request:{atomic:[
    {create:"Order",values:{qty:1}},
    {create:"Line",values:{qty:2},refs:{order:{created:0}}},
    {apply:"Order.confirm",target:{created:0}},
  ]}});
  assert.throws(() => builder.create("Line", {}), {code:"CLIENT.PROTOCOL_ERROR"});
});

test("typed write receipt freezes compose spans and rejects unsafe write options", async () => {
  const { connect } = await import("./transport.ts");
  let calls = 0;
  let accesses = 0;
  const client = connect("https://aip.invalid", "old", async url => {
    calls++;
    if (new URL(String(url)).pathname === "/session") return sessionReply();
    return new Response(JSON.stringify({ok:true,tags:[],applied:[{changed:[11],unchanged:[]}],
      created:[{resource:"Order",id:10}],ops:[
        {kind:"create",applied:[0,0],created:[0,1]},
        {kind:"compose",applied:[0,1],created:[1,1]},
      ]}));
  }, {idWire:"safe-number-v13"});
  const request = {atomic:[{create:"Order",values:{}},{compose:"Order",targets:{ids:[11]},steps:[{transition:"confirm"}]}]};
  await assert.rejects(client.apply(request,{get key(){accesses++;return "k";}}),{code:"WIRE.BAD_VALUE"});
  await assert.rejects(client.apply(request,{dropResponse:"yes"} as any),{code:"WIRE.BAD_VALUE"});
  assert.equal(accesses,0);
  assert.equal(calls,0);
  assert.deepEqual(client.pending(),[]);
  const result = await client.apply(request,{key:"span",retries:0});
  assert.equal(result.ok,true);
  assert.ok(Object.isFrozen(result.ops) && Object.isFrozen(result.ops[0]) &&
    Object.isFrozen(result.ops[0].applied) && Object.isFrozen(result.ops[1].created));
});

test("real product SSE disconnect exposes bounded transport error without yielding a partial change", async () => {
  const { createServer } = await import("node:http");
  const { connect } = await import("../../../product/sdk/index.ts");
  const paths: string[] = [];
  let mode: "short" | "invalid-id" | "eof" | "complete" = "short";
  let releaseFrame!: () => void;
  const first = readFrame("snapshot", [{ id: 1 }]);
  const incomplete = readFrame("changed", [{ id: 2 }], "c").slice(0, -1);
  const server = createServer(async (req, res) => {
    let raw = "";
    for await (const chunk of req) raw += chunk;
    paths.push(req.url ?? "");
    if (req.url === "/session") {
      res.writeHead(200, { "content-type": "application/json", connection: "close" }).end(
        JSON.stringify({ ok: true, principal: { actorId: "1" }, remainingMs: 60_000 }),
      );
      return;
    }
    assert.equal(req.url, "/events/subscribe");
    assert.equal(req.method, "POST");
    assert.equal(req.headers.authorization, "Bearer fixture-token");
    assert.equal(req.headers["x-aip-contract"], fingerprint);
    assert.deepEqual(JSON.parse(raw), { query: readQuery, contractFingerprint: fingerprint });
    const body = mode === "complete" ? first + readFrame("changed", [{ id: 3 }], "d") : first + incomplete;
    res.setHeader("content-type", "text/event-stream");
    res.setHeader("x-request-id", mode === "invalid-id" ? "not a valid id" : "req_synthetic_sse_disconnect");
    res.setHeader("connection", "close");
    if (mode === "short" || mode === "invalid-id") {
      res.setHeader("content-length", Buffer.byteLength(body) + 17);
    } else {
      res.useChunkedEncodingByDefault = false;
    }
    // Do not terminate the transport until the client consumes its first
    // complete snapshot; this test must not depend on scheduling or sleeps.
    releaseFrame = () => { res.end(body.slice(first.length)); };
    res.flushHeaders();
    res.write(first);
  });
  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const address = server.address();
  assert.ok(address && typeof address === "object");
  try {
    const client = connect("http://127.0.0.1:" + address.port, "fixture-token", readBinding);
    for (const nextMode of ["short", "invalid-id", "eof", "complete"] as const) {
      mode = nextMode;
      const stream = client.subscribeRead(readQuery as any);
      assert.deepEqual((await stream.next()).value, { type: "snapshot", rows: [{ id: 1 }] });
      releaseFrame();
      if (mode === "short" || mode === "invalid-id") {
        await assert.rejects(stream.next(), (error: any) =>
          error.code === "CLIENT.NETWORK_ERROR" &&
          error.requestId === (mode === "short" ? "req_synthetic_sse_disconnect" : undefined));
      } else if (mode === "eof") {
        assert.equal((await stream.next()).done, true);
      } else {
        assert.deepEqual((await stream.next()).value, { type: "changed", rows: [{ id: 3 }] });
        assert.equal((await stream.next()).done, true);
      }
    }
    assert.deepEqual(paths, ["/session", "/events/subscribe", "/events/subscribe", "/events/subscribe", "/events/subscribe"]);
  } finally {
    server.closeAllConnections();
    await new Promise<void>(resolve => server.close(() => resolve()));
  }
});

test("SSE parser diagnostics keep only safe response header IDs and preserve explicit cancellation", async () => {
  await assert.rejects(readSse(new Response("data: x\n\n", {
    headers: { "content-type": "application/json", "x-request-id": "req_bad_sse_media" },
  })).next(), { code: "CLIENT.PROTOCOL_ERROR", requestId: "req_bad_sse_media" });
  const invalid = Uint8Array.from([0xff]);
  for (const id of ["req_bad_sse_utf8", "invalid id"]) {
    await assert.rejects(readSse(new Response(invalid, {
      headers: { "content-type": "text/event-stream", "x-request-id": id },
    })).next(), (error: any) => error.code === "CLIENT.PROTOCOL_ERROR" &&
      error.requestId === (id === "invalid id" ? undefined : id));
  }
  const controller = new AbortController();
  const reason = new TypeError("explicit cancel reason");
  let started!: () => void;
  const entering = new Promise<void>(resolve => { started = resolve; });
  const body = new ReadableStream<Uint8Array>({
    pull() { started(); },
  });
  const pending = readSse(new Response(body, { headers: { "content-type": "text/event-stream" } }), controller.signal).next();
  await entering;
  controller.abort(reason);
  await assert.rejects(pending, error => error === reason);
});

test("object upload metadata cannot execute accessors or change after local admission", async () => {
  const calls: unknown[][] = [];
  let accesses = 0;
  const client = createInfrastructureClient(async (route, body) => {
    calls.push([route, body]);
    return { ok: false, code: "WIRE.BAD_VALUE" };
  }, fingerprint);
  let mimeReads = 0, sizeReads = 0, startReads = 0, partReads = 0;
  await assert.rejects(client.objects.sign({
    method: "PUT", size: 1,
    get contentType() { accesses++; return ++mimeReads === 1 ? "text/plain" : "text/plain; charset=utf-8"; },
  }), { code: "WIRE.BAD_VALUE" });
  await assert.rejects(client.objects.sign({
    method: "PUT", contentType: "text/plain",
    get size() { accesses++; return ++sizeReads <= 3 ? 1 : -1; },
  }), { code: "WIRE.BAD_VALUE" });
  await assert.rejects(client.objects.multipartStart({
    get contentType() { accesses++; return ++startReads === 1 ? "text/plain" : "text/plain/extra"; },
  }), { code: "WIRE.BAD_VALUE" });
  await assert.rejects(client.objects.part({
    id, uploadId: "opaque-upload", partNumber: 1,
    get size() { accesses++; return ++partReads <= 3 ? 1 : -1; },
  }), { code: "WIRE.BAD_VALUE" });
  assert.deepEqual(calls, [], "invalid post-validation metadata must never dispatch");
  assert.equal(accesses, 0);
});

test("ordinary one-byte object upload metadata and omitted/undefined optional id remain supported", async () => {
  const calls: unknown[][] = [];
  const client = createInfrastructureClient(async (route, body) => {
    calls.push([route, body]);
    if (route === "/objects/sign") return ok({
      id, method: "PUT", url: "https://synthetic.invalid/upload",
      headers: { "content-type": "text/plain", "content-length": "1" }, expiresIn: 300,
    });
    if (route === "/objects/multipart/start") return ok({ id, uploadId: "opaque-upload" });
    return ok({ id, partNumber: 1, method: "PUT", url: "https://synthetic.invalid/part",
      headers: { "content-length": "1" }, expiresIn: 300 });
  }, fingerprint);
  const signed = await client.objects.sign({ method: "PUT", size: 1, contentType: "text/plain", id: undefined });
  assert.equal(signed.headers["content-length"], "1");
  const started = await client.objects.multipartStart({ contentType: "text/plain" });
  assert.equal((await client.objects.part({ ...started, partNumber: 1, size: 1 })).size, 1);
  assert.deepEqual(calls, [
    ["/objects/sign", { method: "PUT", size: 1, contentType: "text/plain" }],
    ["/objects/multipart/start", { contentType: "text/plain" }],
    ["/objects/multipart/part", { id, uploadId: "opaque-upload", partNumber: 1, size: 1 }],
  ]);
});

{

  const fp = "a".repeat(64);
  const id = "9d05f3a0-29ef-4efc-9000-4c5e3f3eb10d";
  const uploadId = "opaque-upload";
  const own = { id, uploadId };
  const part = { number: 1, etag: '"part-one"' };
  type Client = ReturnType<typeof createInfrastructureClient>;

  for (const [name, invoke] of [
    ["confirm own id", (c: Client, a: (v: unknown) => PropertyDescriptor) => c.objects.confirm(Object.defineProperty({}, "id", a(id)) as any)],
    ["abort own upload id", (c: Client, a: (v: unknown) => PropertyDescriptor) => c.objects.abort(Object.defineProperty({ id }, "uploadId", a(uploadId)) as any)],
    ["complete own part list", (c: Client, a: (v: unknown) => PropertyDescriptor) => c.objects.complete(Object.defineProperty({ ...own }, "parts", a([part])) as any)],
    ["complete own etag", (c: Client, a: (v: unknown) => PropertyDescriptor) => c.objects.complete({ ...own, parts: [Object.defineProperty({ number: 1 }, "etag", a(part.etag)) as any] })],
    ["complete own array element", (c: Client, a: (v: unknown) => PropertyDescriptor) => c.objects.complete({ ...own, parts: Object.defineProperty([part], "0", a(part)) })],
    ["complete dense array", (c: Client) => c.objects.complete({ ...own, parts: Array(1) })],
  ] as const) {
    test("object lifecycle admission: " + name, async () => {
      const calls: unknown[] = [];
      let accessed = 0;
      const client = createInfrastructureClient(async (route, body) => {
        calls.push([route, body]);
        return { ok: true, contractFingerprint: fp, id, size: 1, completed: true };
      }, fp);
      const accessor = (value: unknown) => ({ configurable: true, enumerable: true, get() { accessed++; return value; } });
      await assert.rejects(invoke(client, accessor), { code: "WIRE.BAD_VALUE" });
      assert.equal(accessed, 0, "admission must not execute accessors");
      assert.deepEqual(calls, [], "malformed input must not dispatch");
    });
  }

  test("object lifecycle ordinary data and completed fields stay compatible", async () => {
    const calls: unknown[] = [];
    const client = createInfrastructureClient(async (route, body) => {
      calls.push([route, body]);
      return { ok: true, contractFingerprint: fp, id, size: 1, completed: true };
    }, fp);
    assert.deepEqual(await client.objects.confirm({ id: id.toUpperCase() }), { id, size: 1 });
    assert.deepEqual(await client.objects.complete({ ...own, parts: [part] }), { id, completed: true });
    assert.deepEqual(await client.objects.abort({ ...own }), { id, aborted: true });
    assert.deepEqual(calls, [["/objects/confirm", { id }], ["/objects/multipart/complete", { ...own, parts: [part] }], ["/objects/multipart/abort", own]]);
  });

  test("multipart completion snapshots its own part data before awaiting transport", async () => {
    let sent: unknown;
    let release!: (v: unknown) => void;
    const client = createInfrastructureClient(async (_route, body) => {
      sent = body;
      return new Promise(resolve => { release = resolve; });
    }, fp);
    const input = { ...own, parts: [{ ...part }] };
    const pending = client.objects.complete(input);
    input.uploadId = "changed";
    input.parts[0].etag = "changed";
    input.parts.push({ number: 2, etag: "changed" });
    release({ ok: true, contractFingerprint: fp, id, completed: true });
    assert.deepEqual(await pending, { id, completed: true });
    assert.deepEqual(sent, { ...own, parts: [part] });
  });

}

test("signed receipt validation agrees with the shared URL/header corpus", async () => {
  const cases = JSON.parse(readFileSync(new URL("../../../product/tests/fixtures/object-receipt-parity.json", import.meta.url), "utf8"));
  const reject = (error: any) => error.code === "CLIENT.PROTOCOL_ERROR";
  for (const [url, valid] of [...cases.urls, ["/" + "😀".repeat(4096), false], ["/" + "😀".repeat(4095), true]]) {
    const client = createInfrastructureClient(async () => ok({ id, method: "GET", url, expiresIn: 300 }), fingerprint);
    const result = client.objects.sign({ method: "GET", id });
    if (valid) assert.equal((await result).url, url);
    else await assert.rejects(result, reject);
    const partClient = createInfrastructureClient(async () => ok({ id, method: "PUT", url, expiresIn: 300, partNumber: 1, headers: { "content-length": "1" } }), fingerprint);
    const part = partClient.objects.part({ id, uploadId: "u", partNumber: 1, size: 1 });
    if (valid) assert.equal((await part).url, url);
    else await assert.rejects(part, reject);
  }
  for (const [headers, valid] of [...cases.headers, [{ "x-meta": "😀".repeat(2049) }, false], [{ "x-meta": "😀".repeat(2048) }, true]]) {
    const client = createInfrastructureClient(async () => ok({ id, method: "GET", url: "/file", expiresIn: 300, headers }), fingerprint);
    const result = client.objects.sign({ method: "GET", id });
    if (valid) assert.deepEqual((await result).headers, Object.fromEntries(Object.entries(headers).map(([key, value]) => [key.toLowerCase(), value])));
    else await assert.rejects(result, reject);
  }
  const missing = createInfrastructureClient(async () => ok({ id, method: "GET", url: "/file", expiresIn: 300 }), fingerprint);
  assert.deepEqual((await missing.objects.sign({ method: "GET", id })).headers, {});
});


test("managed message methods admit and dispatch a single observation of known input properties", async t => {
  const calls: unknown[][] = [];
  const client = createInfrastructureClient(async (route, body) => {
    calls.push([route, body]);
    if (route === "/messages/enqueue") return ok({message:{
      id, owner:"issuer|alice", queue:"uploads", payload:{key:id}, state:"READY", deliveries:0, max_deliveries:4, last_error:null,
    }});
    if (route === "/messages/claim") return ok({lease});
    if (route === "/messages/ack") return ok({acknowledged:true});
    if (route === "/messages/nack") return ok({released:true});
    if (route === "/messages/dead") return ok({items:[],next_cursor:null});
    if (route === "/messages/redrive") return ok({redriven:true});
    throw new Error("Unexpected fixture route");
  }, fingerprint);

  // Computed readonly inputs are structurally valid. Keep their observable
  // values stable and count reads; do not depend on a changing getter or
  // external side effects to distinguish validation from body construction.
  async function tracked<T extends object, R>(values:T, action:(input:T)=>Promise<R>, expected:unknown[], inherited=false): Promise<R> {
    const reads: Record<string,number> = {};
    const props = {};
    for (const [key,value] of Object.entries(values)) {
      reads[key]=0;
      Object.defineProperty(props,key,{enumerable:true,get(){reads[key]++;return value;}});
    }
    const input = (inherited ? Object.create(props) : props) as T;
    const before = calls.length;
    const result = await action(input);
    assert.equal(calls.length,before+1);
    assert.deepEqual(calls[before],expected);
    assert.deepEqual(reads,Object.fromEntries(Object.keys(values).map(key=>[key,1])));
    return result;
  }
  const payload={key:id};
  // A plain successful claim receipt is the preexisting public lease shape.
  const claimed={id,owner:lease.owner,queue:lease.queue,payload:lease.payload,
    deliveries:lease.deliveries,maxDeliveries:lease.max_deliveries,epoch:lease.epoch,
    token:lease.token,worker:lease.worker,leaseUntil:lease.lease_until};
  await t.test("enqueue",async()=>{
    const enqueued = await tracked({queue:"uploads",key:"message-1",payload,delayMs:0,ttlMs:1000,maxDeliveries:4},
      input=>client.messages.enqueue(input),["/messages/enqueue",{queue:"uploads",key:"message-1",payload,delayMs:0,ttlMs:1000,maxDeliveries:4}]);
    assert.equal(enqueued.state,"READY");
  });
  await t.test("claim",async()=>{
    assert.deepEqual(await tracked({queue:"uploads",worker:"worker-1",leaseMs:1000},
      input=>client.messages.claim(input),["/messages/claim",{queue:"uploads",worker:"worker-1",leaseMs:1000}],true),claimed);
  });
  await t.test("ack",async()=>{
    assert.equal(await tracked({queue:"uploads",lease:claimed},input=>client.messages.ack(input),
      ["/messages/ack",{queue:"uploads",lease}]),true);
  });
  await t.test("nack",async()=>{
    assert.equal(await tracked({queue:"uploads",lease:claimed,error:"TEMPORARY"},input=>client.messages.nack(input),
      ["/messages/nack",{queue:"uploads",lease,error:"TEMPORARY"}],true),true);
  });
  await t.test("dead",async()=>{
    assert.deepEqual(await tracked({queue:"uploads",limit:10,cursor:id},input=>client.messages.dead(input),
      ["/messages/dead",{queue:"uploads",limit:10,after:id}]),{items:[],nextCursor:null});
  });
  await t.test("redrive",async()=>{
    assert.equal(await tracked({queue:"uploads",id,maxDeliveries:5},input=>client.messages.redrive(input),
      ["/messages/redrive",{queue:"uploads",id,maxDeliveries:5}],true),true);
  });
});

test("managed message optional values distinguish omission from malformed explicit inputs", async () => {
  const calls: unknown[][] = [];
  const client = createInfrastructureClient(async (route, body) => {
    calls.push([route, body]);
    if (route === "/messages/dead") return ok({items:[],next_cursor:null});
    throw new Error("Malformed fixture input must not dispatch");
  }, fingerprint);
  assert.deepEqual(await client.messages.dead({queue:"uploads"}),{items:[],nextCursor:null});
  assert.deepEqual(await client.messages.dead({queue:"uploads",limit:undefined,cursor:undefined}),{items:[],nextCursor:null});
  assert.deepEqual(calls,[["/messages/dead",{queue:"uploads",limit:50}],["/messages/dead",{queue:"uploads",limit:50}]]);
  for (const action of [
    ()=>client.messages.enqueue({queue:"uploads",key:"message-1",payload:{},delayMs:null} as any),
    ()=>client.messages.claim({queue:"uploads",worker:"worker-1",leaseMs:null} as any),
    ()=>client.messages.ack({queue:"uploads",lease:null} as any),
    ()=>client.messages.nack({queue:"uploads",lease:null,error:"TEMPORARY"} as any),
    ()=>client.messages.dead({queue:"uploads",limit:null} as any),
    ()=>client.messages.redrive({queue:"uploads",id,maxDeliveries:null} as any),
  ]) await assert.rejects(action(),{code:"WIRE.BAD_VALUE"});
  assert.equal(calls.length,2);
});

test("managed message validation stops before later fields when an earlier input is invalid", async () => {
  let calls = 0;
  let laterReads = 0;
  const client = createInfrastructureClient(async () => {
    calls++;
    throw new Error("Unexpected fixture dispatch");
  }, fingerprint);
  const later = () => { laterReads++; throw new Error("Unexpected later read"); };
  for (const action of [
    () => client.messages.enqueue({queue:"", get key(){return later();}, payload:{}}),
    () => client.messages.claim({queue:"", get worker(){return later();}}),
    () => client.messages.ack({queue:"", get lease(){return later();}}),
    () => client.messages.nack({queue:"", get error(){return later();}, get lease(){return later();}}),
    () => client.messages.dead({queue:"", get limit(){return later();}}),
    () => client.messages.redrive({queue:"", get id(){return later();}}),
    () => client.messages.enqueue({queue:"uploads", key:"", get delayMs(){return later();}, payload:{}}),
    () => client.messages.enqueue({queue:"uploads", key:"message-1", delayMs:-1, get ttlMs(){return later();}, payload:{}}),
    () => client.messages.enqueue({queue:"uploads", key:"message-1", ttlMs:0, get maxDeliveries(){return later();}, payload:{}}),
    () => client.messages.enqueue({queue:"uploads", key:"message-1", maxDeliveries:0, get payload(){return later();}}),
    () => client.messages.claim({queue:"uploads", worker:"", get leaseMs(){return later();}}),
    () => client.messages.nack({queue:"uploads", error:"", get lease(){return later();}}),
    () => client.messages.dead({queue:"uploads", limit:0, get cursor(){return later();}}),
    () => client.messages.redrive({queue:"uploads", id:"", get maxDeliveries(){return later();}}),
  ]) await assert.rejects(action(), {code:"WIRE.BAD_VALUE"});
  assert.equal(laterReads, 0);
  assert.equal(calls, 0);
});

test("managed message payload and lease remain owned snapshots while dispatch is pending", async () => {
  const calls: unknown[][] = [];
  let release!: (value: unknown) => void;
  const client = createInfrastructureClient(async (route, body) => {
    calls.push([route, body]);
    return new Promise(resolve => { release = resolve; });
  }, fingerprint);
  const payload = {nested:{value:"original"}};
  const enqueued = client.messages.enqueue({queue:"uploads",key:"message-1",payload});
  payload.nested.value = "changed";
  release(ok({message:{
    id,owner:lease.owner,queue:"uploads",payload:{nested:{value:"original"}},
    state:"READY",deliveries:0,max_deliveries:4,last_error:null,
  }}));
  assert.equal((await enqueued).state,"READY");
  assert.deepEqual(calls[0],["/messages/enqueue",{queue:"uploads",key:"message-1",payload:{nested:{value:"original"}}}]);
  for (const action of ["ack","nack"] as const) {
    const inputLease = {
      id,owner:lease.owner,queue:lease.queue,payload:{nested:{value:"original"}},
      deliveries:lease.deliveries,maxDeliveries:lease.max_deliveries,epoch:lease.epoch,
      token:lease.token,worker:lease.worker,leaseUntil:lease.lease_until,
    };
    const pending = action === "ack"
      ? client.messages.ack({queue:"uploads",lease:inputLease})
      : client.messages.nack({queue:"uploads",lease:inputLease,error:"TEMPORARY"});
    inputLease.payload.nested.value = "changed";
    inputLease.worker = "other-worker";
    release(action === "ack" ? ok({acknowledged:true}) : ok({released:true}));
    assert.equal(await pending,true);
    assert.deepEqual(calls[calls.length-1],[
      "/messages/"+action,
      {queue:"uploads",lease:{...lease,payload:{nested:{value:"original"}}},...(action === "nack" ? {error:"TEMPORARY"} : {})},
    ]);
  }
  assert.equal(calls.length,3);
});
