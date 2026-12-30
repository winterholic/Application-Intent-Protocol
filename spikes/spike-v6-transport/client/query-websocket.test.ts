import { test } from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { createHash } from "node:crypto";
import type { AddressInfo } from "node:net";
import { connect } from "../../../product/sdk/index.ts";

class FakeSocket extends EventTarget {
  static instances: FakeSocket[] = [];
  readonly sent: string[] = [];
  readyState = 0;
  readonly url: string;
  constructor(url: string) { super(); this.url = url; FakeSocket.instances.push(this); }
  send(data: string) { this.sent.push(data); }
  close() { this.readyState = 3; }
  open() { this.readyState = 1; this.dispatchEvent(new Event("open")); }
  message(data: unknown) { this.dispatchEvent(new MessageEvent("message", { data })); }
  closed(code = 1000, wasClean = true) {
    this.readyState = 3;
    this.dispatchEvent(Object.assign(new Event("close"), { code, wasClean }));
  }
}
const fingerprint = "a".repeat(64);
const binding = {
  fingerprint, idWire: "safe-number-v13",
  readDescriptors: { Order: { root: true, maxRows: 10, fields: { id: { type: "Id", nullable: false } }, traverse: {} } },
  extensions: {}, operations: {},
} as any;
const query = { read: "Order", select: ["id"], sort: [{ field: "id", dir: "desc" }], limit: 2 } as any;
const frame = (type: string, rows: unknown[], digest = "b".repeat(64)) =>
  JSON.stringify({ type: "event", cursor: digest, payload: { type, rows } });
const opts = { WebSocket: FakeSocket as unknown as typeof WebSocket };
const session = (actorId = "1", remainingMs = 60_000) => new Response(JSON.stringify({ ok: true, principal: { actorId }, remainingMs }));
const ticks = async (check: () => boolean) => {
  for (let i = 0; i < 100; i++) {
    if (check()) return;
    await new Promise(resolve => setImmediate(resolve));
  }
  throw new Error("socket did not start");
};
const socketFor = async (count: number) => {
  await ticks(() => FakeSocket.instances.length >= count);
  return FakeSocket.instances[count - 1];
};
function ack(socket: FakeSocket) {
  socket.open();
  socket.message(JSON.stringify({ type: "authenticated" }));
}
const newClient = (fetcher: typeof fetch = async () => session()) => {
  FakeSocket.instances = [];
  return connect("https://api.example", "secret-token", binding, fetcher);
};

test("generated query WS authenticates, validates full snapshots and never emits resume cursor", async () => {
  const client = newClient();
  const mutable = structuredClone(query);
  const iterator = client.subscribeReadWebSocket(mutable, opts);
  mutable.select.push("later");
  const next = iterator.next();
  const socket = await socketFor(1);
  assert.equal(socket.url, "wss://api.example/events/socket");
  ack(socket);
  assert.deepEqual(socket.sent.map(value => JSON.parse(value)), [
    { type: "auth", token: "secret-token" },
    { type: "subscribe", query, contractFingerprint: fingerprint },
  ]);
  assert.ok(!socket.url.includes("secret-token"));
  socket.message(frame("snapshot", [{ id: 2 }, { id: 1 }]));
  socket.message(frame("changed", [{ id: 3 }], "c".repeat(64)));
  const before = (await next).value;
  const after = (await iterator.next()).value;
  assert.deepEqual(before, { type: "snapshot", rows: [{ id: 2 }, { id: 1 }] });
  assert.deepEqual(after, { type: "changed", rows: [{ id: 3 }] });
  assert.ok(Object.isFrozen(before) && Object.isFrozen(before.rows) && Object.isFrozen(before.rows[0]));
  socket.closed(1001);
  assert.deepEqual(await iterator.next(), { done: true, value: undefined });
  const reopened = client.subscribeReadWebSocket(query, opts);
  const waiting = reopened.next();
  const second = await socketFor(2);
  ack(second);
  assert.deepEqual(JSON.parse(second.sent[1]), { type: "subscribe", query, contractFingerprint: fingerprint });
  second.message(frame("snapshot", [{ id: 3 }]));
  assert.equal((await waiting).value?.type, "snapshot");
  await reopened.return();
  assert.equal(second.readyState, 3);
  assert.equal(FakeSocket.instances.length, 2);
});

test("query WS rejects malformed/order/descriptor frames, duplicate digest and missing snapshot", async () => {
  for (const message of [
    frame("changed", [{ id: 1 }]),
    frame("snapshot", [{ id: "1" }]),
    frame("snapshot", [{ id: 1, undeclared: "x" }]),
    frame("snapshot", [{ id: 1 }], "1"),
    '{"type":"event","cursor":"'+ "b".repeat(64) +'","payload":{"type":"snapshot","rows":[{"id":1e999}]}}',
    '{"type":"event","cursor":"'+ "b".repeat(64) +'","payload":{"type":"snapshot","rows":[{"id":"\\ud800"}]}}',
    new Uint8Array([1]), "x".repeat(256 * 1024 + 1),
  ]) {
    const client = newClient();
    const iterator = client.subscribeReadWebSocket(query, opts);
    const next = iterator.next();
    const socket = await socketFor(1);
    ack(socket); socket.message(message);
    await assert.rejects(next, { code: "CLIENT.PROTOCOL_ERROR" });
    assert.equal(socket.readyState, 3);
  }
  const client = newClient();
  const duplicate = client.subscribeReadWebSocket(query, opts);
  const first = duplicate.next();
  const socket = await socketFor(1);
  ack(socket); socket.message(frame("snapshot", [{ id: 1 }]));
  await first;
  socket.message(frame("changed", [{ id: 2 }]));
  await assert.rejects(duplicate.next(), { code: "CLIENT.PROTOCOL_ERROR" });
  const empty = client.subscribeReadWebSocket(query, opts);
  const waiting = empty.next();
  const emptySocket = await socketFor(2);
  ack(emptySocket); emptySocket.closed();
  await assert.rejects(waiting, { code: "CLIENT.PROTOCOL_ERROR" });
});

test("query WS admission errors are typed; terminal refusal drops pending snapshots", async () => {
  for (const code of ["WIRE.UNAUTHENTICATED", "WIRE.TOKEN_EXPIRED", "WIRE.CONTRACT_MISMATCH", "WIRE.DEPLOYMENT_CHANGED", "WIRE.FILTER_NOT_ALLOWED"]) {
    const client = newClient();
    const iterator = client.subscribeReadWebSocket(query, opts);
    const next = iterator.next();
    const socket = await socketFor(1);
    ack(socket); socket.message(frame("snapshot", [{ id: 1 }]));
    await next;
    socket.message(frame("changed", [{ id: 2 }], "c".repeat(64)));
    socket.message(JSON.stringify({ type: "error", code }));
    await assert.rejects(iterator.next(), { code });
    assert.equal(socket.readyState, 3);
  }
});

test("query WS abort, dormant prior generation and active buffered session replacement", async () => {
  const client = newClient();
  const dormant = client.subscribeReadWebSocket(query, opts);
  const active = client.subscribeReadWebSocket(query, opts);
  const next = active.next();
  const socket = await socketFor(1);
  ack(socket); socket.message(frame("snapshot", [{ id: 1 }]));
  await next;
  socket.message(frame("changed", [{ id: 2 }], "c".repeat(64)));
  await client.replaceSession("new-token");
  await assert.rejects(dormant.next(), { name: "ScopeChanged" });
  await assert.rejects(active.next(), { name: "ScopeChanged" });
  assert.equal(socket.readyState, 3);
  assert.equal(FakeSocket.instances.length, 1);
  const controller = new AbortController();
  const fresh = client.subscribeReadWebSocket(query, { ...opts, signal: controller.signal });
  const pending = fresh.next();
  const nextSocket = await socketFor(2);
  ack(nextSocket);
  assert.deepEqual(JSON.parse(nextSocket.sent[0]), { type: "auth", token: "new-token" });
  controller.abort();
  await assert.rejects(pending, { name: "AbortError" });
  assert.equal(nextSocket.readyState, 3);
});

test("query WS no socket for preflight refusal, stale principal, invalid URL or cancellation", async () => {
  let count = 0;
  const bad = newClient(async () => ++count === 1 ? session() : session("2"));
  await assert.rejects(bad.subscribeReadWebSocket(query, opts).next(), { code: "WIRE.UNAUTHENTICATED" });
  assert.equal(FakeSocket.instances.length, 0);
  const rejected = newClient(async () => new Response(JSON.stringify({ ok: false, code: "WIRE.TOKEN_EXPIRED" })));
  await assert.rejects(rejected.subscribeReadWebSocket(query, opts).next(), { code: "WIRE.TOKEN_EXPIRED" });
  assert.equal(FakeSocket.instances.length, 0);
  const invalid = connect("http://example.com", "token", binding, async () => assert.fail("unsafe HTTP admission"));
  assert.throws(() => invalid.subscribeReadWebSocket(query, opts), { code: "WIRE.BAD_VALUE" });
  const controller = new AbortController();
  const client = newClient();
  const iterator = client.subscribeReadWebSocket(query, { ...opts, signal: controller.signal });
  controller.abort();
  await assert.rejects(iterator.next(), { name: "AbortError" });
  assert.equal(FakeSocket.instances.length, 0);
});

test("query WS bounded queue, authentication ACK timeout and abnormal close", async () => {
  const client = newClient();
  const slow = client.subscribeReadWebSocket(query, opts);
  const first = slow.next();
  const socket = await socketFor(1);
  ack(socket); socket.message(frame("snapshot", [{ id: 1 }])); await first;
  for (let i = 0; i < 17; i++) socket.message(frame("changed", [{ id: i + 2 }], i.toString(16).padStart(64, "0")));
  await assert.rejects(slow.next(), { code: "CLIENT.CONSUMER_ERROR" });
  const timeout = client.subscribeReadWebSocket(query, { ...opts, authTimeoutMs: 100 });
  const waiting = timeout.next();
  const timeoutSocket = await socketFor(2);
  timeoutSocket.open();
  await assert.rejects(waiting, { code: "CLIENT.AUTH_TIMEOUT" });
  const broken = client.subscribeReadWebSocket(query, opts);
  const error = broken.next();
  const brokenSocket = await socketFor(3);
  ack(brokenSocket); brokenSocket.closed(1006, false);
  await assert.rejects(error, { code: "CLIENT.NETWORK_ERROR" });
});

test("query WS preflight refuses oversized or invalid token and expires locally without sending rows", async () => {
  let calls = 0;
  const client = newClient(async () => { calls++; return session(); });
  const large = { ...query, filter: [{ field: "id", op: "eq", value: "x".repeat(16 * 1024) }] };
  await assert.rejects(client.subscribeReadWebSocket(large, opts).next(), { code: "WIRE.PAYLOAD_TOO_LARGE" });
  const invalid = connect("https://api.example", "bad token", binding, async () => { calls++; return session(); });
  await assert.rejects(invalid.subscribeReadWebSocket(query, opts).next(), { code: "WIRE.BAD_VALUE" });
  assert.equal(calls, 0);
  const expires = newClient(async () => session("1", 150));
  const iterator = expires.subscribeReadWebSocket(query, opts);
  const pending = iterator.next();
  const socket = await socketFor(1);
  ack(socket);
  await assert.rejects(pending, { code: "WIRE.TOKEN_EXPIRED" });
  assert.equal(socket.readyState, 3);
});

test("query WS cache invalidation is current-generation only; does not seed read cache", async () => {
  let reads = 0;
  const client = newClient(async url => new URL(String(url)).pathname === "/session" ? session() :
    new Response(JSON.stringify({ ok: true, contractFingerprint: fingerprint, rows: [{ id: ++reads }], deps: ["Order"], maxAgeMs: 60000 })));
  await client.read(query); await client.read(query);
  assert.equal(reads, 1);
  const iterator = client.subscribeReadWebSocket(query, opts);
  const pending = iterator.next();
  const socket = await socketFor(1);
  ack(socket); socket.message(frame("snapshot", [{ id: 11 }])); await pending;
  await client.read(query); await client.read(query);
  assert.equal(reads, 2);
  await client.replaceSession("new");
  await client.read(query);
  assert.equal(reads, 3);
  await assert.rejects(iterator.next(), { name: "ScopeChanged" });
  await client.read(query);
  assert.equal(reads, 3);
});

// A real loopback RFC6455 peer (no server runtime or external network).
// The tiny test-only peer accepts client masked frames and responds with
// unmasked text; the production SDK is the native Node WebSocket API.
function wsFrame(opcode: number, bytes: Buffer): Buffer {
  if (bytes.length < 126) return Buffer.concat([Buffer.from([0x80 | opcode, bytes.length]), bytes]);
  const head = Buffer.alloc(4); head[0] = 0x80 | opcode; head[1] = 126; head.writeUInt16BE(bytes.length, 2);
  return Buffer.concat([head, bytes]);
}
test("real loopback native WebSocket sends first-frame auth then exact query and receives full results", async () => {
  const seen: unknown[] = [];
  const sockets = new Set<import("node:stream").Duplex>();
  const server = createServer();
  server.on("upgrade", (request, socket, head) => {
    sockets.add(socket);
    socket.on("close", () => sockets.delete(socket));
    const accept = createHash("sha1").update(String(request.headers["sec-websocket-key"]) + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").digest("base64");
    assert.equal(request.url, "/events/socket");
    assert.equal(request.headers.authorization, undefined);
    socket.write("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: "+accept+"\r\n\r\n");
    let buffer = head;
    const send = (text: string) => socket.write(wsFrame(1, Buffer.from(text)));
    const receive = (chunk: Buffer) => {
      buffer = Buffer.concat([buffer, chunk]);
      while (buffer.length >= 6) {
        let length = buffer[1] & 127, offset = 2;
        if (length === 126) { if (buffer.length < 8) return; length = buffer.readUInt16BE(2); offset = 4; }
        assert.ok(buffer[1] & 128);
        if (buffer.length < offset + 4 + length) return;
        const mask = buffer.subarray(offset, offset + 4), data = Buffer.from(buffer.subarray(offset + 4, offset + 4 + length));
        const opcode = buffer[0] & 15;
        buffer = buffer.subarray(offset + 4 + length);
        for (let i = 0; i < data.length; i++) data[i] ^= mask[i % 4];
        if (opcode === 8) { socket.end(wsFrame(8, data)); return; }
        assert.equal(opcode, 1);
        const parsed = JSON.parse(data.toString()); seen.push(parsed);
        if (parsed.type === "auth") send(JSON.stringify({ type: "authenticated" }));
        else { send(frame("snapshot", [{ id: 2 }])); send(frame("changed", [{ id: 3 }], "c".repeat(64))); }
      }
    };
    socket.on("data", receive);
    receive(Buffer.alloc(0));
  });
  await new Promise<void>(resolve => server.listen(0, "127.0.0.1", resolve));
  try {
    const client = connect("http://127.0.0.1:" + (server.address() as AddressInfo).port, "local-test-token", binding, async () => session());
    const controller = new AbortController();
    const iterator = client.subscribeReadWebSocket(query, { signal: controller.signal });
    try {
      assert.deepEqual((await iterator.next()).value, { type: "snapshot", rows: [{ id: 2 }] });
      assert.deepEqual((await iterator.next()).value, { type: "changed", rows: [{ id: 3 }] });
    } finally { controller.abort(); await iterator.return(); }
    assert.deepEqual(seen, [{ type: "auth", token: "local-test-token" }, { type: "subscribe", query, contractFingerprint: fingerprint }]);
  } finally {
    for (const socket of sockets) socket.destroy();
    await new Promise<void>(resolve => server.close(() => resolve()));
  }
});
