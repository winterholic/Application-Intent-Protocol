import { test } from "node:test";
import assert from "node:assert/strict";
import { connect } from "../../../product/sdk/index.ts";
const fingerprint = "a".repeat(64);
const binding = { fingerprint, idWire: "safe-number-v13",
  readDescriptors: { Order: { root: true, maxRows: 10, fields: { id: { type: "Id", nullable: false } }, traverse: {} } },
  extensions: {}, operations: {},
} as any;
const query = { read: "Order", select: ["id"] } as any;
const session = () => new Response(JSON.stringify({ ok: true, principal: { actorId: "1" }, remainingMs: 60000 }));
const refusal = { ok: false, code: "WIRE.UNAUTHENTICATED", requestId: "req_12345678", retry: "reauthenticate" };

test("TS SSE cached-principal HTTP200 admission refusal preserves exact code and safe request ID", async () => {
  let sends = 0;
  let reads = 0;
  const client = connect("https://aip.invalid", "old", binding, async url => {
    const path = new URL(String(url)).pathname;
    if (path === "/session") return session();
    if (path === "/read") return new Response(JSON.stringify({ ok: true, contractFingerprint: fingerprint, rows: [{ id: ++reads }], deps: ["Order"], maxAgeMs: 60000 }));
    if (++sends === 1) return new Response('id: ' + "b".repeat(64) + '\ndata: {"type":"snapshot","rows":[{"id":1}]}\n\n' +
      'event: error\ndata: {"code":"WIRE.UNAUTHENTICATED"}\n\n', { headers: { "content-type": "text/event-stream" } });
    return new Response(JSON.stringify(refusal), { status: 200, headers: {
      "content-type": "application/json; charset=utf-8", "x-request-id": "req_header123",
    } });
  });
  const active = client.subscribeRead(query);
  assert.equal((await active.next()).value?.type, "snapshot");
  await assert.rejects(active.next(), { code: "WIRE.UNAUTHENTICATED" });
  await client.read(query); await client.read(query); assert.equal(reads, 1);
  await assert.rejects(client.subscribeRead(query).next(), { code: "WIRE.UNAUTHENTICATED", requestId: "req_12345678", retry: "reauthenticate" });
  assert.equal(sends, 2, "no automatic retry");
  await client.read(query); assert.equal(reads, 2, "same-generation terminal error invalidates reads");
});

test("TS SSE never accepts JSON success, malformed media or malformed/truncated refusal", async () => {
  const results = [
    [new Response(JSON.stringify({ ok: true, rows: [{ id: 1 }] }), { headers: { "content-type": "application/json", "x-request-id": "req_success12" } }), "CLIENT.PROTOCOL_ERROR"],
    [new Response(JSON.stringify(refusal), { headers: { "content-type": "text/html", "x-request-id": "req_badmedia" } }), "CLIENT.PROTOCOL_ERROR"],
    [new Response('{"ok":false,', { headers: { "content-type": "application/json" } }), "CLIENT.PROTOCOL_ERROR"],
    [new Response(new ReadableStream({ start(controller) { controller.enqueue(new TextEncoder().encode('{"ok":false,')); controller.error(new TypeError("transport reset")); } }), { headers: { "content-type": "application/json" } }), "CLIENT.NETWORK_ERROR"],
  ] as const;
  for (const [response, code] of results) {
    const client = connect("https://aip.invalid", "old", binding, async url => new URL(String(url)).pathname === "/session" ? session() : response);
    await assert.rejects(client.subscribeRead(query).next(), { code });
  }
});

test("query SSE refuses unexpected successful HTTP status without consuming its body", async () => {
  for (const [status, media, id] of [
    [206, "text/event-stream", "req_partial206"],
    [201, "text/event-stream", "req_created201"],
    [206, "application/json", "req_partial_json"],
    [206, "text/event-stream", "invalid id"],
  ] as const) {
    let cancelled = 0;
    const bytes = new TextEncoder().encode(media === "application/json" ? JSON.stringify(refusal) :
      'id: ' + "b".repeat(64) + '\ndata: {"type":"snapshot","rows":[{"id":1}]}\n\n');
    const body = new ReadableStream<Uint8Array>({
      start(controller) { controller.enqueue(bytes); },
      cancel() { cancelled++; },
    });
    const response = new Response(body, { status, headers: { "content-type": media, "x-request-id": id } });
    const client = connect("https://aip.invalid", "old", binding, async url =>
      new URL(String(url)).pathname === "/session" ? session() : response);
    await assert.rejects(client.subscribeRead(query).next(), (error: any) =>
      error.code === "CLIENT.PROTOCOL_ERROR" &&
      error.requestId === (id === "invalid id" ? undefined : id));
    assert.equal(cancelled, 1, "unexpected successful-status body is canceled");
  }
});

test("query SSE semantic failures correlate only the safe response-header request ID", async () => {
  const digest = "b".repeat(64);
  const snapshot = 'id: ' + digest + '\ndata: {"type":"snapshot","rows":[{"id":1}]}\n\n';
  const tail = 'event: error\ndata: {"code":"WIRE.UNAUTHENTICATED","requestId":"req_frame_fake","retry":"later"}\n\n';
  for (const [body, code, id, hasSnapshot] of [
    [snapshot + tail, "WIRE.UNAUTHENTICATED", "req_semantic_error", true],
    [snapshot + 'id: ' + digest + '\ndata: {"type":"changed","rows":[{"id":2}]}\n\n', "CLIENT.PROTOCOL_ERROR", "req_digest_repeat", true],
    [snapshot + 'data: {"type":\n\n', "CLIENT.PROTOCOL_ERROR", "req_bad_frame_json", true],
    [snapshot + 'id: ' + "c".repeat(64) + '\ndata: {"type":"changed","rows":[{"id":"2"}]}\n\n', "CLIENT.PROTOCOL_ERROR", "req_bad_frame_row", true],
    [': keepalive\n\n', "CLIENT.PROTOCOL_ERROR", "req_missing_snapshot", false],
    [snapshot + tail, "WIRE.UNAUTHENTICATED", "invalid id", true],
  ] as const) {
    const client = connect("https://aip.invalid", "old", binding, async url =>
      new URL(String(url)).pathname === "/session" ? session() :
      new Response(body, { headers: { "content-type": "text/event-stream", "x-request-id": id } }));
    const iterator = client.subscribeRead(query);
    if (hasSnapshot) assert.deepEqual((await iterator.next()).value, { type: "snapshot", rows: [{ id: 1 }] });
    await assert.rejects(iterator.next(), (error: any) =>
      error.code === code && error.requestId === (id === "invalid id" ? undefined : id) && error.retry === undefined);
  }
});
