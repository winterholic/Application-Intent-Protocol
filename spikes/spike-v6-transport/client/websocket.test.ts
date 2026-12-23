import { test } from "node:test";
import assert from "node:assert/strict";
import { connectEventWebSocket } from "./websocket.ts";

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
