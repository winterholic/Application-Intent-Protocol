import { test } from "node:test";
import assert from "node:assert/strict";
import { connectEventWebSocket, consumeEventWebSocket } from "../../sdk/transport/websocket.ts";

class FakeWebSocket extends EventTarget {
  static instances: FakeWebSocket[] = [];
  readonly sent: string[] = [];
  readonly protocols: string[];
  readonly url: string;
  readyState = 0;
  onopen: ((event: Event) => void) | null = null;
  onmessage: ((event: MessageEvent) => void) | null = null;
  onerror: ((event: Event) => void) | null = null;
  onclose: ((event: CloseEvent) => void) | null = null;

  constructor(url: string, protocols?: string | string[]) {
    super();
    this.url = url;
    this.protocols = typeof protocols === "string" ? [protocols] : protocols ?? [];
    FakeWebSocket.instances.push(this);
  }

  send(value: string): void { this.sent.push(value); }
  close(): void { this.readyState = 3; }
  open(): void { this.readyState = 1; this.dispatchEvent(new Event("open")); }
  message(data: string): void { this.dispatchEvent(new MessageEvent("message", { data })); }
}

const options = {
  url: "https://api.example/events/socket",
  token: "secret-session-token",
  sessionExpiresAtMs: Date.now() + 60_000,
  subscription: { stream: "notifications", after: "41", contractFingerprint: "a".repeat(64) },
  WebSocket: FakeWebSocket as unknown as typeof WebSocket,
};

test("browser websocket authenticates in the first frame and resumes from the explicit cursor", () => {
  FakeWebSocket.instances = [];
  const received: unknown[] = [];
  const mutableSubscription = { ...options.subscription };
  const connection = connectEventWebSocket({ ...options, subscription: mutableSubscription, onEvent: event => received.push(event) });
  mutableSubscription.stream = "changed-after-connect";
  const socket = FakeWebSocket.instances[0]!;

  assert.equal(socket.url, "wss://api.example/events/socket");
  assert.deepEqual(socket.protocols, []);
  assert.equal(socket.url.includes(options.token), false);
  socket.open();
  assert.deepEqual(JSON.parse(socket.sent[0]!), { type: "auth", token: options.token });
  assert.equal(socket.sent.some(frame => frame.includes(options.subscription.contractFingerprint)), false);

  socket.message(JSON.stringify({ type: "authenticated" }));
  assert.deepEqual(JSON.parse(socket.sent[1]!), {
    type: "subscribe", ...options.subscription,
  });
  socket.message(JSON.stringify({ type: "event", cursor: "42", payload: { message: "hello" } }));
  assert.deepEqual(received, [{ cursor: "42", payload: { message: "hello" } }]);
  assert.equal(connection.lastCursor, "42");
  connection.close();
});

test("browser websocket reports expired sessions and leaves reconnect cursor to the caller", () => {
  FakeWebSocket.instances = [];
  const stale: string[] = [];
  const connection = connectEventWebSocket({ ...options, onSessionStale: code => stale.push(code) });
  const socket = FakeWebSocket.instances[0]!;
  socket.open();
  socket.message(JSON.stringify({ type: "error", code: "WIRE.TOKEN_EXPIRED" }));
  assert.deepEqual(stale, ["WIRE.TOKEN_EXPIRED"]);
  assert.equal(socket.sent.length, 1);
  assert.equal(connection.lastCursor, options.subscription.after);
  assert.equal(socket.readyState, 3);
  connection.close();
  assert.equal(FakeWebSocket.instances.length, 1, "the helper does not reconnect implicitly");
});

test("browser websocket abort closes the socket and rejects stale sessions before connecting", () => {
  FakeWebSocket.instances = [];
  const controller = new AbortController();
  const connection = connectEventWebSocket({ ...options, signal: controller.signal });
  const socket = FakeWebSocket.instances[0]!;
  controller.abort();
  assert.equal(socket.readyState, 3);
  connection.close();

  assert.throws(() => connectEventWebSocket({
    ...options, sessionExpiresAtMs: Date.now() - 1,
  }), (error: any) => error.code === "WIRE.TOKEN_EXPIRED");
  assert.equal(FakeWebSocket.instances.length, 1);
});

test("browser websocket refuses credential-bearing query strings", () => {
  FakeWebSocket.instances = [];
  assert.throws(() => connectEventWebSocket({ ...options, url: `${options.url}?token=${options.token}` }), (error: any) => error.code === "WIRE.BAD_VALUE");
  assert.equal(FakeWebSocket.instances.length, 0);
});

test("browser websocket rejects cursor regression, duplicate or gap without advancing resume state", () => {
  for (const invalid of ["41", "42", "44", "43\n", "9223372036854775808"]) {
    const errors: string[] = [];
    const events: string[] = [];
    const connection = connectEventWebSocket({ ...options, onEvent: event => events.push(event.cursor), onError: error => errors.push(error.code) });
    const socket = FakeWebSocket.instances.at(-1)!;
    socket.open();
    socket.message(JSON.stringify({ type: "authenticated" }));
    socket.message(JSON.stringify({ type: "event", cursor: "42", payload: {} }));
    socket.message(JSON.stringify({ type: "event", cursor: invalid, payload: {} }));
    assert.deepEqual(events, ["42"]);
    assert.deepEqual(errors, ["CLIENT.PROTOCOL_ERROR"]);
    assert.equal(connection.lastCursor, "42");
    assert.equal(socket.readyState, 3);
  }
});

test("browser websocket fails closed on non-object JSON and multibyte oversized frames", () => {
  for (const frame of ["null", "[]", JSON.stringify({ type: "event", cursor: "42", payload: "한".repeat(90_000) })]) {
    const errors: string[] = [];
    const connection = connectEventWebSocket({ ...options, onError: error => errors.push(error.code) });
    const socket = FakeWebSocket.instances.at(-1)!;
    socket.open();
    socket.message(JSON.stringify({ type: "authenticated" }));
    socket.message(frame);
    assert.deepEqual(errors, ["CLIENT.PROTOCOL_ERROR"]);
    assert.equal(connection.lastCursor, "41");
    assert.equal(socket.readyState, 3);
  }
});

test("browser websocket snapshots credentials and expiry across mutable caller options", () => {
  const mutable = { ...options, sessionExpiresAtMs: Date.now() + 60_000 };
  const connection = connectEventWebSocket(mutable);
  try {
    mutable.token = "different-token";
    mutable.sessionExpiresAtMs = 0;
    const socket = FakeWebSocket.instances.at(-1)!;
    socket.open();
    assert.deepEqual(JSON.parse(socket.sent[0]!), { type: "auth", token: options.token });
  } finally { connection.close(); }
});

test("browser websocket refuses a late event even before the expiry timer runs", () => {
  const originalNow = Date.now;
  const now = originalNow();
  const stale: string[] = [];
  const events: unknown[] = [];
  const connection = connectEventWebSocket({ ...options, sessionExpiresAtMs: now + 60_000, onSessionStale: code => stale.push(code), onEvent: event => events.push(event) });
  try {
    const socket = FakeWebSocket.instances.at(-1)!;
    socket.open();
    socket.message(JSON.stringify({ type: "authenticated" }));
    Date.now = () => now + 60_000;
    socket.message(JSON.stringify({ type: "event", cursor: "42", payload: {} }));
    assert.deepEqual(events, []);
    assert.deepEqual(stale, ["WIRE.TOKEN_EXPIRED"]);
    assert.equal(connection.lastCursor, "41");
    assert.equal(socket.readyState, 3);
  } finally { Date.now = originalNow; connection.close(); }
});

test("browser websocket rejects nonfinite JSON payload without advancing cursor", () => {
  const errors: string[] = [];
  const connection = connectEventWebSocket({ ...options, onError: error => errors.push(error.code) });
  try {
    const socket = FakeWebSocket.instances.at(-1)!;
    socket.open();
    socket.message(JSON.stringify({ type: "authenticated" }));
    socket.message('{"type":"event","cursor":"42","payload":{"n":1e999}}');
    assert.deepEqual(errors, ["CLIENT.PROTOCOL_ERROR"]);
    assert.equal(connection.lastCursor, "41");
    assert.equal(socket.readyState, 3);
  } finally { connection.close(); }
});

test("browser websocket closes on authentication or subscription send failure", () => {
  for (const duringSubscribe of [false, true]) {
    const errors: string[] = [];
    const connection = connectEventWebSocket({ ...options, onError: error => errors.push(error.code) });
    try {
      const socket = FakeWebSocket.instances.at(-1)!;
      if (duringSubscribe) socket.open();
      socket.send = () => { throw new Error("socket unavailable"); };
      if (duringSubscribe) socket.message(JSON.stringify({ type: "authenticated" }));
      else socket.open();
      assert.deepEqual(errors, ["CLIENT.NETWORK_ERROR"]);
      assert.equal(socket.readyState, 3);
      assert.equal(connection.lastCursor, "41");
    } finally { connection.close(); }
  }
});

test("browser websocket network error is terminal and reported once", () => {
  const errors: string[] = [];
  const connection = connectEventWebSocket({ ...options, onError: error => errors.push(error.code) });
  try {
    const socket = FakeWebSocket.instances.at(-1)!;
    socket.dispatchEvent(new Event("error"));
    socket.dispatchEvent(new Event("error"));
    socket.dispatchEvent(new Event("open"));
    assert.deepEqual(errors, ["CLIENT.NETWORK_ERROR"]);
    assert.equal(socket.readyState, 3);
    assert.deepEqual(socket.sent, []);
  } finally { connection.close(); }
});

test("browser websocket rejects out-of-domain resume cursors before opening a connection", () => {
  const count = FakeWebSocket.instances.length;
  for (const after of ["01", "41\n", "9223372036854775808"]) {
    assert.throws(() => connectEventWebSocket({
      ...options, subscription: { ...options.subscription, after },
    }), (error: any) => error.code === "WIRE.BAD_VALUE");
  }
  assert.equal(FakeWebSocket.instances.length, count);
});

test("browser websocket resumes exactly at the signed 64-bit cursor boundary", () => {
  const errors: string[] = [];
  const connection = connectEventWebSocket({
    ...options, subscription: { ...options.subscription, after: "9223372036854775806" },
    onError: error => errors.push(error.code),
  });
  try {
    const socket = FakeWebSocket.instances.at(-1)!;
    socket.open();
    socket.message(JSON.stringify({ type: "authenticated" }));
    socket.message(JSON.stringify({ type: "event", cursor: "9223372036854775807", payload: null }));
    assert.equal(connection.lastCursor, "9223372036854775807");
    assert.deepEqual(errors, []);
    socket.message(JSON.stringify({ type: "event", cursor: "9223372036854775808", payload: null }));
    assert.equal(connection.lastCursor, "9223372036854775807");
    assert.deepEqual(errors, ["CLIENT.PROTOCOL_ERROR"]);
  } finally { connection.close(); }
});

test("browser websocket does not checkpoint a failed consumer", () => {
  const errors: string[] = [];
  const connection = connectEventWebSocket({ ...options, onEvent: () => { throw new Error("application failed"); }, onError: e => errors.push(e.code) });
  const socket = FakeWebSocket.instances.at(-1)!;
  socket.open();
  socket.message(JSON.stringify({ type: "authenticated" }));
  socket.message(JSON.stringify({ type: "event", cursor: "42", payload: null }));
  assert.equal(connection.lastCursor, "41");
  assert.deepEqual(errors, ["CLIENT.CONSUMER_ERROR"]);
  assert.equal(socket.readyState, 3);
});

test("browser websocket serializes async consumption and checkpoints only fulfilled callbacks", async () => {
  const errors: string[] = [];
  const delivered: string[] = [];
  let complete!: () => void;
  const first = new Promise<void>(resolve => { complete = resolve; });
  const connection = connectEventWebSocket({
    ...options, onError: e => errors.push(e.code),
    onEvent: event => {
      delivered.push(event.cursor);
      return event.cursor === "42" ? first : Promise.reject(new Error("failed"));
    },
  });
  const socket = FakeWebSocket.instances.at(-1)!;
  socket.open();
  socket.message(JSON.stringify({ type: "authenticated" }));
  socket.message(JSON.stringify({ type: "event", cursor: "42", payload: null }));
  socket.message(JSON.stringify({ type: "event", cursor: "43", payload: null }));
  assert.deepEqual(delivered, ["42"]);
  assert.equal(connection.lastCursor, "41");
  complete();
  await new Promise(resolve => setTimeout(resolve, 0));
  assert.deepEqual(delivered, ["42", "43"]);
  assert.equal(connection.lastCursor, "42");
  assert.deepEqual(errors, ["CLIENT.CONSUMER_ERROR"]);
  assert.equal(socket.readyState, 3);
});

test("browser websocket bounds async backlog and late completion cannot advance a closed connection", async () => {
  const errors: string[] = [];
  let complete!: () => void;
  const blocked = new Promise<void>(resolve => { complete = resolve; });
  const connection = connectEventWebSocket({ ...options, onEvent: () => blocked, onError: e => errors.push(e.code) });
  const socket = FakeWebSocket.instances.at(-1)!;
  socket.open();
  socket.message(JSON.stringify({ type: "authenticated" }));
  for (let cursor = 42; cursor < 61; cursor++) {
    socket.message(JSON.stringify({ type: "event", cursor: String(cursor), payload: null }));
  }
  assert.deepEqual(errors, ["CLIENT.CONSUMER_ERROR"]);
  assert.equal(socket.readyState, 3);
  complete();
  await Promise.resolve();
  assert.equal(connection.lastCursor, "41");
});

test("browser websocket fails closed on a gap while an async callback is pending", async () => {
  const errors: string[] = [];
  let finish!: () => void;
  const hold = new Promise<void>(resolve => { finish = resolve; });
  const connection = connectEventWebSocket({ ...options, onEvent: () => hold, onError: e => errors.push(e.code) });
  const socket = FakeWebSocket.instances.at(-1)!;
  socket.open();
  socket.message(JSON.stringify({ type: "authenticated" }));
  socket.message(JSON.stringify({ type: "event", cursor: "42", payload: null }));
  socket.message(JSON.stringify({ type: "event", cursor: "44", payload: null }));
  assert.deepEqual(errors, ["CLIENT.PROTOCOL_ERROR"]);
  finish();
  await Promise.resolve();
  assert.equal(connection.lastCursor, "41");
  assert.equal(socket.readyState, 3);
});

test("browser websocket abort discards queued events and does not checkpoint a late callback", async () => {
  const controller = new AbortController();
  const seen: string[] = [];
  let finish!: () => void;
  const hold = new Promise<void>(resolve => { finish = resolve; });
  const connection = connectEventWebSocket({
    ...options, signal: controller.signal, onEvent: event => { seen.push(event.cursor); return hold; },
  });
  const socket = FakeWebSocket.instances.at(-1)!;
  socket.open();
  socket.message(JSON.stringify({ type: "authenticated" }));
  socket.message(JSON.stringify({ type: "event", cursor: "42", payload: null }));
  socket.message(JSON.stringify({ type: "event", cursor: "43", payload: null }));
  controller.abort();
  finish();
  await Promise.resolve();
  assert.deepEqual(seen, ["42"]);
  assert.equal(connection.lastCursor, "41");
  assert.equal(socket.readyState, 3);
});

test("browser websocket pins mutable callback options at creation", () => {
  const seen: string[] = [];
  const mutable = { ...options, onEvent: (event: { cursor: string }) => { seen.push(event.cursor); } };
  const connection = connectEventWebSocket(mutable);
  try {
    mutable.onEvent = () => { throw new Error("unexpected replacement"); };
    const socket = FakeWebSocket.instances.at(-1)!;
    socket.open();
    socket.message(JSON.stringify({ type: "authenticated" }));
    socket.message(JSON.stringify({ type: "event", cursor: "42", payload: null }));
    assert.deepEqual(seen, ["42"]);
    assert.equal(connection.lastCursor, "42");
  } finally { connection.close(); }
});

test("browser websocket refuses remote plaintext and malformed subscription before creating socket", () => {
  const count=FakeWebSocket.instances.length;
  for (const url of ["http://api.example/events/socket", "ws://api.example/events/socket"]) {
    assert.throws(()=>connectEventWebSocket({...options,url}), {code:"WIRE.BAD_VALUE"});
  }
  for (const stream of ["bad stream", "notifications\n", "1notifications", "\ud800"]) {
    assert.throws(()=>connectEventWebSocket({...options,subscription:{...options.subscription,stream}}), {code:"WIRE.BAD_VALUE"});
  }
  for (const token of [" ", "token\n", "\ud800"]) {
    assert.throws(()=>connectEventWebSocket({...options,token}), {code:"WIRE.BAD_VALUE"});
  }
  assert.throws(()=>connectEventWebSocket({...options,subscription:{...options.subscription,contractFingerprint:options.subscription.contractFingerprint+"\n"}}), {code:"WIRE.BAD_VALUE"});
  assert.equal(FakeWebSocket.instances.length,count);
  const local=connectEventWebSocket({...options,url:"http://127.0.0.1:8080/events/socket"});
  assert.equal(FakeWebSocket.instances.at(-1)!.url,"ws://127.0.0.1:8080/events/socket");
  local.close();
});

test("browser websocket rejects non-scalar JSON keys and values before checkpoint", () => {
  for (const payload of ['"\\ud800"', '{"\\udfff":1}']) {
    const errors:string[]=[];
    const connection=connectEventWebSocket({...options,onError:e=>errors.push(e.code)});
    try {
      const socket=FakeWebSocket.instances.at(-1)!;
      socket.open();
      socket.message('{"type":"authenticated"}');
      socket.message('{"type":"event","cursor":"42","payload":'+payload+'}');
      assert.deepEqual(errors,["CLIENT.PROTOCOL_ERROR"]);
      assert.equal(connection.lastCursor,"41");
    } finally { connection.close(); }
  }
});

test("terminal error callbacks cannot reenter event delivery", () => {
  const delivered: string[] = [];
  const errors: string[] = [];
  let socket: FakeWebSocket;
  const connection = connectEventWebSocket({
    ...options,
    onEvent: event => delivered.push(event.cursor),
    onError: error => {
      errors.push(error.code);
      socket.message(JSON.stringify({ type: "event", cursor: "42", payload: null }));
      socket.dispatchEvent(new Event("error"));
    },
  });
  socket = FakeWebSocket.instances.at(-1)!;
  try {
    socket.open();
    socket.message(JSON.stringify({ type: "authenticated" }));
    socket.message("invalid JSON");
    assert.deepEqual(errors, ["CLIENT.PROTOCOL_ERROR"]);
    assert.deepEqual(delivered, []);
    assert.equal(connection.lastCursor, "41");
    assert.equal(socket.readyState, 3);
  } finally { connection.close(); }
});

test("native closing state fences a pending asynchronous consumer before close event", async () => {
  let complete!: () => void;
  const first = new Promise<void>(resolve => { complete = resolve; });
  const connection = connectEventWebSocket({ ...options, onEvent: () => first });
  const socket = FakeWebSocket.instances.at(-1)!;
  try {
    socket.open();
    socket.message(JSON.stringify({ type: "authenticated" }));
    socket.message(JSON.stringify({ type: "event", cursor: "42", payload: null }));
    socket.readyState = 2;
    complete();
    await first;
    assert.equal(connection.lastCursor, "41");
  } finally { connection.close(); }
});

test("abort during native socket construction closes without sending credentials", () => {
  const controller = new AbortController();
  class AbortingSocket extends FakeWebSocket {
    constructor(url: string) {
      super(url);
      controller.abort();
    }
  }
  const connection = connectEventWebSocket({
    ...options, signal: controller.signal, WebSocket: AbortingSocket as unknown as typeof WebSocket,
  });
  const socket = FakeWebSocket.instances.at(-1)!;
  assert.equal(socket.readyState, 3);
  socket.dispatchEvent(new Event("open"));
  assert.equal(socket.sent.length, 0);
  assert.equal(connection.lastCursor, "41");
  connection.close();
});

test("browser websocket validates and sends the same accessor-backed credentials and subscription", () => {
  let tokenReads = 0, cursorReads = 0, streamReads = 0, fingerprintReads = 0;
  const connection = connectEventWebSocket({
    ...options,
    get token() { return ++tokenReads === 1 ? options.token : "unexpected-token"; },
    subscription: {
      get stream() { return ++streamReads === 1 ? options.subscription.stream : "unexpected-stream"; },
      get after() { return ++cursorReads === 1 ? options.subscription.after : "999"; },
      get contractFingerprint() { return ++fingerprintReads === 1 ? options.subscription.contractFingerprint : "invalid"; },
    },
  });
  const socket = FakeWebSocket.instances.at(-1)!;
  try {
    socket.open();
    socket.message(JSON.stringify({ type: "authenticated" }));
    assert.deepEqual(socket.sent.map(frame => JSON.parse(frame)), [
      { type: "auth", token: options.token },
      { type: "subscribe", ...options.subscription },
    ]);
    assert.deepEqual([tokenReads, cursorReads, streamReads, fingerprintReads], [1, 1, 1, 1]);
  } finally { connection.close(); }
});

test("browser websocket refuses unsolicited authentication acknowledgement before the open frame", () => {
  const errors: string[] = [];
  const received: string[] = [];
  const connection = connectEventWebSocket({
    ...options, onError: error => errors.push(error.code), onEvent: event => received.push(event.cursor),
  });
  const socket = FakeWebSocket.instances.at(-1)!;
  try {
    socket.message(JSON.stringify({ type: "authenticated" }));
    socket.open();
    socket.message(JSON.stringify({ type: "event", cursor: "42", payload: null }));
    assert.deepEqual(errors, ["CLIENT.PROTOCOL_ERROR"]);
    assert.deepEqual(received, []);
    assert.deepEqual(socket.sent, []);
    assert.equal(connection.lastCursor, "41");
  } finally { connection.close(); }
});

const resumePolicy = { maxReconnects: 2, initialDelayMs: 50, maxDelayMs: 100 };
const fireClose = (socket: FakeWebSocket, code: number) => {
  socket.readyState = 3;
  socket.dispatchEvent(Object.assign(new Event("close"), { code }));
};
const eventFrame = (cursor: string) => JSON.stringify({ type: "event", cursor, payload: { cursor } });
const authAck = (socket: FakeWebSocket) => { socket.open(); socket.message(JSON.stringify({ type: "authenticated" })); };
const awaitCount = async (count: number) => {
  for (let i = 0; i < 100 && FakeWebSocket.instances.length < count; i++) await new Promise(resolve => setTimeout(resolve, 5));
  assert.equal(FakeWebSocket.instances.length, count);
  return FakeWebSocket.instances[count - 1]!;
};

test("opt-in reconnect resumes consumed cursor exactly, bounded total backoff and no query digest", async () => {
  FakeWebSocket.instances = [];
  const received: string[] = [];
  const mutable = { ...options.subscription };
  const policy = { ...resumePolicy };
  const run = consumeEventWebSocket({ ...options, subscription: mutable, reconnect: policy, onEvent: event => received.push(event.cursor) });
  const rejected = assert.rejects(run, { code: "CLIENT.NETWORK_ERROR", lastCursor: "43" });
  mutable.after = "0"; policy.maxReconnects = 5;
  const first = await awaitCount(1); authAck(first); first.message(eventFrame("42")); fireClose(first, 1006);
  const second = await awaitCount(2); authAck(second);
  assert.deepEqual(JSON.parse(second.sent[1]!), { type: "subscribe", ...options.subscription, after: "42" });
  second.message(eventFrame("43")); fireClose(second, 1000);
  const third = await awaitCount(3); authAck(third);
  assert.deepEqual(JSON.parse(third.sent[1]!), { type: "subscribe", ...options.subscription, after: "43" });
  fireClose(third, 1006); await rejected;
  assert.deepEqual(received, ["42", "43"]);
  assert.equal(FakeWebSocket.instances.length, 3);
});

test("retention, permission, session and contract errors are terminal; no zero/latest fallback", async () => {
  for (const code of ["WIRE.CURSOR_EXPIRED", "WIRE.FORBIDDEN", "WIRE.UNAUTHENTICATED", "WIRE.TOKEN_EXPIRED", "WIRE.CONTRACT_MISMATCH", "WIRE.DEPLOYMENT_CHANGED"]) {
    FakeWebSocket.instances = [];
    const run = consumeEventWebSocket({ ...options, reconnect: resumePolicy, onEvent: () => {} });
    const rejected = assert.rejects(run, { code, lastCursor: "41" });
    const socket = await awaitCount(1); authAck(socket);
    socket.message(JSON.stringify({ type: "error", code }));
    await rejected;
    assert.equal(FakeWebSocket.instances.length, 1);
  }
});

test("duplicate after reconnect is refused, not skipped; application sees no duplicate", async () => {
  FakeWebSocket.instances = [];
  const received: string[] = [];
  const run = consumeEventWebSocket({ ...options, reconnect: resumePolicy, onEvent: event => received.push(event.cursor) });
  const rejected = assert.rejects(run, { code: "CLIENT.PROTOCOL_ERROR", lastCursor: "42" });
  const first = await awaitCount(1); authAck(first); first.message(eventFrame("42")); fireClose(first, 1006);
  const resumed = await awaitCount(2); authAck(resumed); resumed.message(eventFrame("42"));
  await rejected; assert.deepEqual(received, ["42"]); assert.equal(FakeWebSocket.instances.length, 2);
});

test("uncertain asynchronous consumer disconnect does not replay an effect", async () => {
  FakeWebSocket.instances = [];
  let accepted!: () => void;
  const pending = new Promise<void>(resolve => { accepted = resolve; });
  let effects = 0;
  const run = consumeEventWebSocket({ ...options, reconnect: resumePolicy, onEvent: () => { effects++; return pending; } });
  const rejected = assert.rejects(run, { code: "CLIENT.CONSUMER_ERROR", lastCursor: "41" });
  const first = await awaitCount(1); authAck(first); first.message(eventFrame("42")); fireClose(first, 1006);
  await rejected; accepted(); await pending; await new Promise(resolve => setImmediate(resolve));
  assert.equal(effects, 1); assert.equal(FakeWebSocket.instances.length, 1);
});

test("transient typed error reconnects only selected policy; cancelling backoff stops", async () => {
  FakeWebSocket.instances = [];
  const controller = new AbortController();
  const run = consumeEventWebSocket({ ...options, signal: controller.signal, reconnect: resumePolicy, onEvent: () => {} });
  const first = await awaitCount(1); authAck(first);
  first.message(JSON.stringify({type:"error",code:"WIRE.DB_UNAVAILABLE"}));
  const second = await awaitCount(2); authAck(second);
  second.message(eventFrame("42")); second.message(JSON.stringify({type:"error",code:"WIRE.SERVER_BUSY"}));
  await new Promise(resolve => setTimeout(resolve, 10)); controller.abort();
  assert.equal(await run, "42"); assert.equal(FakeWebSocket.instances.length, 2);
});

test("invalid policy/digest and expiry or unknown close never begin another connection", async () => {
  FakeWebSocket.instances = [];
  for (const reconnect of [{...resumePolicy,maxReconnects:6},{...resumePolicy,initialDelayMs:0},{...resumePolicy,maxDelayMs:5001}]) {
    await assert.rejects(consumeEventWebSocket({...options,reconnect,onEvent:()=>{}}),{code:"WIRE.BAD_VALUE"});
  }
  await assert.rejects(consumeEventWebSocket({...options, subscription:{...options.subscription,after:"b".repeat(64)},reconnect:resumePolicy,onEvent:()=>{}}),{code:"WIRE.BAD_VALUE"});
  assert.equal(FakeWebSocket.instances.length,0);
  const expiring = consumeEventWebSocket({...options,reconnect:{...resumePolicy,initialDelayMs:100,maxDelayMs:100},sessionExpiresAtMs:Date.now()+75,onEvent:()=>{}});
  const refused=assert.rejects(expiring,{code:"WIRE.TOKEN_EXPIRED",lastCursor:"41"});
  const first=await awaitCount(1);authAck(first);fireClose(first,1006);await refused;
  const unknown=consumeEventWebSocket({...options,reconnect:resumePolicy,onEvent:()=>{}});
  const bad=assert.rejects(unknown,{code:"CLIENT.PROTOCOL_ERROR",lastCursor:"41"});
  const second=await awaitCount(2);authAck(second);fireClose(second,1008);await bad;
  assert.equal(FakeWebSocket.instances.length,2);
});

// Real TCP/RFC6455 test peer: independent fixture journal persists across
// physical reconnect. The peer is not the AIP service or a database.
test("native loopback disconnect, checkpoint resume, expired cursor refusal and independent journal", { timeout: 5000 }, async () => {
  const { createServer } = await import("node:http");
  const { createHash } = await import("node:crypto");
  const peer = createServer();
  const sockets = new Set<import("node:stream").Duplex>();
  const journal = [{ cursor: "42", payload: { n: 1 } }, { cursor: "43", payload: { n: 2 } }];
  const subscriptions: string[] = [];
  let owner = 0;
  const packet = (opcode: number, bytes: Buffer) => {
    if (bytes.length < 126) return Buffer.concat([Buffer.from([0x80 | opcode, bytes.length]), bytes]);
    const head = Buffer.alloc(4); head[0] = 0x80 | opcode; head[1] = 126; head.writeUInt16BE(bytes.length, 2);
    return Buffer.concat([head, bytes]);
  };
  peer.on("upgrade", (request, socket, head) => {
    sockets.add(socket); socket.on("close", () => sockets.delete(socket));
    const attempt = ++owner;
    assert.equal(request.url, "/events/socket"); assert.equal(request.headers.authorization, undefined);
    const accept = createHash("sha1").update(String(request.headers["sec-websocket-key"]) + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").digest("base64");
    socket.write("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: " + accept + "\r\n\r\n");
    let buffer = head;
    const send = (value: object) => socket.write(packet(1, Buffer.from(JSON.stringify(value))));
    let authenticated = false;
    const receive = (chunk: Buffer) => {
      buffer = Buffer.concat([buffer, chunk]);
      while (buffer.length >= 6) {
        let length = buffer[1] & 127, offset = 2;
        if (length === 126) { if (buffer.length < 8) return; length = buffer.readUInt16BE(2); offset = 4; }
        assert.ok(buffer[1] & 128);
        if (buffer.length < offset + 4 + length) return;
        const mask = buffer.subarray(offset, offset + 4), data = Buffer.from(buffer.subarray(offset + 4, offset + 4 + length));
        const opcode = buffer[0] & 15; buffer = buffer.subarray(offset + 4 + length);
        for (let i = 0; i < data.length; i++) data[i] ^= mask[i % 4];
        if (opcode === 8) { socket.end(packet(8, data)); return; }
        assert.equal(opcode, 1);
        const parsed = JSON.parse(data.toString());
        if (!authenticated) {
          assert.deepEqual(parsed, { type: "auth", token: "loopback-test-only" });
          authenticated = true; send({ type: "authenticated" }); continue;
        }
        assert.deepEqual(parsed, { type: "subscribe", stream: "notifications", after: String(40 + attempt), contractFingerprint: options.subscription.contractFingerprint });
        subscriptions.push(parsed.after);
        const event = journal.find(item => BigInt(item.cursor) === BigInt(parsed.after) + 1n)!;
        send({ type: "event", ...event });
        if (attempt === 1) setTimeout(() => socket.destroy(), 30);
        else send({ type: "error", code: "WIRE.CURSOR_EXPIRED" });
      }
    };
    socket.on("data", receive); receive(Buffer.alloc(0));
  });
  await new Promise<void>(resolve => peer.listen(0, "127.0.0.1", resolve));
  try {
    const received: unknown[] = [];
    const address = peer.address() as import("node:net").AddressInfo;
    await assert.rejects(consumeEventWebSocket({
      url: "ws://127.0.0.1:" + address.port + "/events/socket",
      token: "loopback-test-only", sessionExpiresAtMs: Date.now() + 10000,
      subscription: options.subscription, reconnect: resumePolicy, onEvent: event => received.push(event),
    }), { code: "WIRE.CURSOR_EXPIRED", lastCursor: "43" });
    assert.deepEqual(subscriptions, ["41", "42"]);
    assert.deepEqual(received, journal);
    assert.equal(owner, 2);
  } finally {
    for (const socket of sockets) socket.destroy();
    await new Promise<void>(resolve => peer.close(() => resolve()));
  }
});

test("fulfilled asynchronous consumer resumes only after the old helper advances checkpoint; auth timeout terminal", async () => {
  FakeWebSocket.instances = [];
  let complete!: () => void;
  const consumed = new Promise<void>(resolve => { complete = resolve; });
  const run = consumeEventWebSocket({ ...options, authTimeoutMs: 100, reconnect: resumePolicy, onEvent: () => consumed });
  const refused = assert.rejects(run, { code: "CLIENT.AUTH_TIMEOUT", lastCursor: "42" });
  const first = await awaitCount(1); authAck(first); first.message(eventFrame("42"));
  complete(); await consumed; await new Promise(resolve => setImmediate(resolve));
  fireClose(first, 1006);
  const resumed = await awaitCount(2); resumed.open();
  // Missing ACK does not create a third authenticated attempt.
  await refused; assert.equal(FakeWebSocket.instances.length, 2);
});

// WHATWG: a client may close only with 1000 or 3000-4999. A stale-session close with 1008 throws InvalidAccessError in browsers and
// Node, which used to escape the message handler after the terminal outcome had been decided (found by the live RT-02 test).
test("a stale session closes with a code a WebSocket client is allowed to send and never throws out of the handler", () => {
  FakeWebSocket.instances = [];
  const closes: [number | undefined, string | undefined][] = [];
  class StrictSocket extends FakeWebSocket {
    close(code?: number, reason?: string): void {
      if (code !== undefined && code !== 1000 && !(code >= 3000 && code <= 4999)) throw new DOMException("invalid code", "InvalidAccessError");
      closes.push([code, reason]);
      this.readyState = 3;
    }
  }
  const stale: string[] = [];
  connectEventWebSocket({ ...options, WebSocket: StrictSocket as unknown as typeof WebSocket, onSessionStale: code => stale.push(code) });
  const socket = FakeWebSocket.instances[0]!;
  socket.open();
  socket.message(JSON.stringify({ type: "authenticated" }));
  socket.message(JSON.stringify({ type: "error", code: "WIRE.UNAUTHENTICATED" }));
  assert.deepEqual(stale, ["WIRE.UNAUTHENTICATED"]);
  assert.deepEqual(closes, [[1000, "WIRE.UNAUTHENTICATED"]]);
});
