import { test } from "node:test";
import assert from "node:assert/strict";
import { createServer, type IncomingHttpHeaders, type ServerResponse } from "node:http";
import { connectTypedExtensions } from "../../sdk/transport/typed.ts";
import type { OperationBinding } from "../../sdk/engine/generic.ts";

type Operations = {
  chat: { input: { prompt: string }; chunk: { text: string }; output: { tokens: number } };
  length: { input: { text: string }; output: { length: number } };
};
const fingerprint = "b".repeat(64);
const deps = { worker: [], authorization: ["database", "principal", "deployment"] } as const;
const binding: OperationBinding<{}, {}, {}, {}, Operations> = {
  fingerprint, idWire: "safe-number-v13", readDescriptors: {}, extensions: {},
  operations: {
    chat: {
      input: { prompt: { type: "Text", nullable: false } }, chunk: { text: { type: "Text", nullable: false } }, output: { tokens: { type: "Int", nullable: false } },
      lifetime: "stream", effect: "none", deadlineMs: 30000, maxChunks: 3, maxBytes: 1000, dependencies: deps,
    },
    length: { input: { text: { type: "Text", nullable: false } }, output: { length: { type: "Int", nullable: false } }, lifetime: "sync", effect: "none", deadlineMs: 2000, dependencies: deps },
  },
};

const json = (body: unknown) => new Response(JSON.stringify(body), { headers: { "content-type": "application/json" } });
const sse = (frames: readonly string[], closed = true, onCancel?: () => void) => {
  const encoder = new TextEncoder();
  let index = 0;
  const body = new ReadableStream<Uint8Array>({
    pull(controller) {
      if (index < frames.length) controller.enqueue(encoder.encode(frames[index++]));
      else if (closed) controller.close();
      // an open stream stays pending until it is cancelled
      else return new Promise(() => {});
    },
    cancel() { onCancel?.(); },
  });
  return new Response(body, { headers: { "content-type": "text/event-stream" } });
};
const chunk = (seq: number, text: unknown) => `event: chunk\ndata: ${JSON.stringify({ seq, chunk: { text } })}\n\n`;
const done = (output: unknown, chunks: number, extra: Record<string, unknown> = {}) => `event: done\ndata: ${JSON.stringify({ ok: true, output, chunks, contractFingerprint: fingerprint, ...extra })}\n\n`;
const failed = (code: string) => `event: error\ndata: ${JSON.stringify({ ok: false, code, msg: code })}\n\n`;

function client(handler: (init: RequestInit | undefined) => Response | Promise<Response>) {
  return connectTypedExtensions("http://stream.invalid", "token", binding, async (url, init) => {
    const path = new URL(String(url)).pathname;
    if (path === "/session") return json({ ok: true, principal: { actorId: "1" }, remainingMs: 60000 });
    assert.equal(path, "/operation/stream");
    assert.equal(new Headers(init?.headers).get("x-aip-contract"), fingerprint);
    assert.equal(new Headers(init?.headers).get("accept"), "text/event-stream");
    assert.equal(new Headers(init?.headers).get("authorization"), "Bearer token");
    return handler(init);
  });
}

test("a stream yields validated chunks in order, then resolves the typed output", async () => {
  let sent: unknown;
  const c = client((init) => { sent = JSON.parse(String(init?.body)); return sse([chunk(1, "안"), chunk(2, "녕"), done({ tokens: 2 }, 2)]); });
  const stream = c.stream("chat", { prompt: "hi" });
  const seen: string[] = [];
  for await (const part of stream) { assert.ok(Object.isFrozen(part)); seen.push(part.text); }
  assert.deepEqual(seen, ["안", "녕"]);
  assert.deepEqual(await stream.result, { tokens: 2 });
  assert.deepEqual(sent, { operation: "chat", input: { prompt: "hi" } });
});

test("frames split across reads and keepalive comments are handled", async () => {
  const c = client(() => sse([": keepalive\n\n", "event: chunk\ndata: {\"seq\":1,", "\"chunk\":{\"text\":\"a\"}}\n\n", done({ tokens: 1 }, 1)]));
  const stream = c.stream("chat", { prompt: "x" });
  const seen: string[] = [];
  for await (const part of stream) seen.push(part.text);
  assert.deepEqual(seen, ["a"]);
  assert.deepEqual(await stream.result, { tokens: 1 });
});

test("a stream without a terminal frame is truncated, never a complete result", async () => {
  const c = client(() => sse([chunk(1, "a"), chunk(2, "b")]));
  const stream = c.stream("chat", { prompt: "x" });
  const seen: string[] = [];
  await assert.rejects(async () => { for await (const part of stream) seen.push(part.text); }, (error: any) => error.code === "CLIENT.STREAM_TRUNCATED");
  assert.deepEqual(seen, ["a", "b"]);
  await assert.rejects(stream.result, (error: any) => error.code === "CLIENT.STREAM_TRUNCATED");
});

test("a terminal error frame keeps the server's code and rejects the result", async () => {
  const c = client(() => sse([chunk(1, "a"), failed("WIRE.UNAUTHENTICATED")]));
  const stream = c.stream("chat", { prompt: "x" });
  const seen: string[] = [];
  await assert.rejects(async () => { for await (const part of stream) seen.push(part.text); }, (error: any) => error.code === "WIRE.UNAUTHENTICATED");
  assert.deepEqual(seen, ["a"]);
  await assert.rejects(stream.result, (error: any) => error.code === "WIRE.UNAUTHENTICATED");
});

test("refusals before the stream starts are ordinary JSON failures", async () => {
  const c = client(() => json({ ok: false, code: "WIRE.ACCESS_DENIED", msg: "denied" }));
  await assert.rejects(async () => { for await (const _ of c.stream("chat", { prompt: "x" })) { /* none */ } }, (error: any) => error.code === "WIRE.ACCESS_DENIED");
  const mismatch = client(() => json({ ok: false, code: "WIRE.CONTRACT_MISMATCH", msg: "m" }));
  await assert.rejects(async () => { for await (const _ of mismatch.stream("chat", { prompt: "x" })) { /* none */ } }, (error: any) => error.code === "WIRE.CONTRACT_MISMATCH");
});

test("frames that break the contract are protocol errors", async () => {
  const cases: Record<string, string[]> = {
    "chunk of the wrong type": [chunk(1, 42)],
    "chunk with an extra field": [`event: chunk\ndata: ${JSON.stringify({ seq: 1, chunk: { text: "a", extra: 1 } })}\n\n`],
    "chunk out of order": [chunk(2, "a")],
    "repeated seq": [chunk(1, "a"), chunk(1, "b")],
    "more chunks than the contract allows": [chunk(1, "a"), chunk(2, "b"), chunk(3, "c"), chunk(4, "d")],
    "done with the wrong chunk count": [chunk(1, "a"), done({ tokens: 1 }, 5)],
    "done with a wrong output type": [chunk(1, "a"), done({ tokens: "many" }, 1)],
    "done with another contract fingerprint": [chunk(1, "a"), done({ tokens: 1 }, 1, { contractFingerprint: "c".repeat(64) })],
    "frames after the terminal frame": [done({ tokens: 0 }, 0), chunk(1, "late")],
    "unknown event": ["event: weird\ndata: {}\n\n"],
    "chunk is not JSON": ["event: chunk\ndata: not json\n\n"],
  };
  for (const [name, frames] of Object.entries(cases)) {
    const c = client(() => sse(frames));
    await assert.rejects(async () => { for await (const _ of c.stream("chat", { prompt: "x" })) { /* drain */ } }, (error: any) => error.code === "CLIENT.PROTOCOL_ERROR", name);
  }
});

test("input is validated before anything is sent and the operation kind is checked", async () => {
  let calls = 0;
  const c = client(() => { calls++; return sse([done({ tokens: 0 }, 0)]); });
  assert.throws(() => c.stream("chat", { prompt: 42 } as never), (error: any) => error.code === "WIRE.BAD_VALUE");
  assert.throws(() => c.stream("missing" as never, {} as never), (error: any) => error.code === "WIRE.NOT_EXPOSED");
  assert.throws(() => c.stream("length" as never, { text: "a" } as never), (error: any) => error.code === "CLIENT.NOT_STREAM");
  await assert.rejects(c.operation("chat" as never, { prompt: "x" } as never), (error: any) => error.code === "CLIENT.STREAM_ONLY");
  assert.equal(calls, 0, "refused calls never reach the server");
});

test("leaving the loop early cancels the connection", async () => {
  let cancelled = false;
  const c = client(() => sse([chunk(1, "a"), chunk(2, "b")], false, () => { cancelled = true; }));
  const stream = c.stream("chat", { prompt: "x" });
  for await (const part of stream) { assert.equal(part.text, "a"); break; }
  await assert.rejects(stream.result, (error: any) => error.name === "AbortError");
  await new Promise((resolve) => setTimeout(resolve, 20));
  assert.equal(cancelled, true, "the response body was cancelled, which closes the connection");
});

test("an AbortSignal and cancel() stop a stream that is waiting for the next chunk", async () => {
  for (const mode of ["signal", "cancel"] as const) {
    let cancelled = false;
    const c = client(() => sse([chunk(1, "a")], false, () => { cancelled = true; }));
    const controller = new AbortController();
    const stream = c.stream("chat", { prompt: "x" }, { signal: controller.signal });
    const seen: string[] = [];
    const reading = (async () => { for await (const part of stream) { seen.push(part.text); if (mode === "signal") controller.abort(); else stream.cancel(); } })();
    await assert.rejects(reading, (error: any) => error.name === "AbortError" || /abort/i.test(String(error?.message)));
    await assert.rejects(stream.result);
    assert.deepEqual(seen, ["a"]);
    await new Promise((resolve) => setTimeout(resolve, 20));
    assert.equal(cancelled, true, mode);
  }
});

test("a stream is single-use", async () => {
  const c = client(() => sse([done({ tokens: 0 }, 0)]));
  const stream = c.stream("chat", { prompt: "x" });
  for await (const _ of stream) { /* none */ }
  assert.throws(() => stream[Symbol.asyncIterator](), (error: any) => error.code === "CLIENT.PROTOCOL_ERROR");
});

test("completed iterator remains done for subsequent and queued next calls", async () => {
  const c = client(() => sse([chunk(1, "a"), done({ tokens: 1 }, 1)]));
  const stream = c.stream("chat", { prompt: "x" });
  const iterator = stream[Symbol.asyncIterator]();
  assert.deepEqual(await iterator.next(), { done: false, value: { text: "a" } });
  const results = await Promise.all([iterator.next(), iterator.next(), iterator.next()]);
  assert.deepEqual(results, [{ done: true, value: undefined }, { done: true, value: undefined }, { done: true, value: undefined }]);
  assert.deepEqual(await iterator.next(), { done: true, value: undefined });
  assert.deepEqual(await stream.result, { tokens: 1 });
  assert.throws(() => stream[Symbol.asyncIterator](), (error: any) => error.code === "CLIENT.PROTOCOL_ERROR");
});

test("terminal error is preserved and the retained iterator stays completed", async () => {
  const c = client(() => sse([chunk(1, "a"), failed("WIRE.REQUEST_TIMEOUT")]));
  const stream = c.stream("chat", { prompt: "x" });
  const iterator = stream[Symbol.asyncIterator]();
  assert.deepEqual(await iterator.next(), { done: false, value: { text: "a" } });
  await assert.rejects(iterator.next(), (error: any) => error.code === "WIRE.REQUEST_TIMEOUT");
  await assert.rejects(stream.result, (error: any) => error.code === "WIRE.REQUEST_TIMEOUT");
  assert.deepEqual(await iterator.next(), { done: true, value: undefined });
});

test("abort before consumption rejects result promptly without sending a request", async () => {
  for (const mode of ["pre-aborted", "signal", "cancel"] as const) {
    let calls = 0;
    const c = connectTypedExtensions("http://stream.invalid", "token", binding, async () => {
      calls++;
      throw new Error("unexpected network request");
    });
    const controller = new AbortController();
    const reason = new DOMException("cancelled before consumption", "AbortError");
    if (mode === "pre-aborted") controller.abort(reason);
    const stream = c.stream("chat", { prompt: "x" }, { signal: controller.signal });
    if (mode === "signal") controller.abort(reason);
    if (mode === "cancel") stream.cancel(reason);
    const observed = stream.result.then(
      () => "resolved",
      (error) => error,
    );
    const outcome = await Promise.race([observed, new Promise(resolve => setImmediate(() => resolve("pending")))]);
    assert.equal(outcome, reason, mode);
    assert.equal(calls, 0, mode);
    const iterator = stream[Symbol.asyncIterator]();
    await assert.rejects(iterator.next(), (error: unknown) => error === reason);
    assert.deepEqual(await iterator.next(), { done: true, value: undefined });
    assert.equal(calls, 0, mode);
  }
});

test("returning a retained iterator cancels result and leaves subsequent next calls done", async () => {
  let cancelled = false;
  const c = client(() => sse([chunk(1, "a")], false, () => { cancelled = true; }));
  const stream = c.stream("chat", { prompt: "x" });
  const iterator = stream[Symbol.asyncIterator]();
  assert.deepEqual(await iterator.next(), { done: false, value: { text: "a" } });
  assert.deepEqual(await iterator.return!(), { done: true, value: undefined });
  await assert.rejects(stream.result, (error: any) => error.name === "AbortError");
  assert.deepEqual(await iterator.next(), { done: true, value: undefined });
  assert.equal(cancelled, true);
});

const REAL_REQUEST_ID = "ordinary-stream-001";
const sseHeaders = { "content-type": "text/event-stream", "x-request-id": REAL_REQUEST_ID };
type RecordedRequest = { path: string; body: unknown; headers: IncomingHttpHeaders };

async function withLoopback(
  write: (response: ServerResponse) => void,
  run: (c: ReturnType<typeof client>, requests: RecordedRequest[]) => Promise<void>,
): Promise<void> {
  const requests: RecordedRequest[] = [];
  const server = createServer((req, res) => {
    void (async () => {
      req.setEncoding("utf8");
      let raw = "";
      for await (const part of req) raw += part;
      requests.push({ path: req.url ?? "", body: JSON.parse(raw), headers: req.headers });
      if (req.url === "/session") {
        res.writeHead(200, { "content-type": "application/json" });
        res.end(JSON.stringify({ ok: true, principal: { actorId: "1" }, remainingMs: 60000 }));
      } else if (req.url === "/operation/stream") {
        write(res);
      } else {
        res.writeHead(404, { "content-type": "application/json" });
        res.end(JSON.stringify({ ok: false, code: "WIRE.NOT_EXPOSED" }));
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
    const c = connectTypedExtensions(`http://127.0.0.1:${address.port}`, "token", binding);
    await run(c, requests);
  } finally {
    const closed = new Promise<void>((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
    server.closeAllConnections();
    await closed;
  }
}

function assertRealRequest(requests: RecordedRequest[]): void {
  assert.deepEqual(requests.map(r => r.path), ["/session", "/operation/stream"]);
  const request = requests[1];
  assert.deepEqual(request.body, { operation: "chat", input: { prompt: "sample" } });
  assert.equal(request.headers.accept, "text/event-stream");
  assert.equal(request.headers["x-aip-contract"], fingerprint);
  assert.equal(request.headers.authorization, "Bearer token");
}

test("real loopback stream delivers typed chunks and terminal result through fetch", { timeout: 5000 }, async () => {
  await withLoopback(res => {
    res.writeHead(200, sseHeaders);
    res.write(chunk(1, "샘플"));
    res.end(done({ tokens: 1 }, 1));
  }, async (c, requests) => {
    const stream = c.stream("chat", { prompt: "sample" });
    const seen = [];
    for await (const item of stream) seen.push(item);
    assert.deepEqual(seen, [{ text: "샘플" }]);
    assert.deepEqual(await stream.result, { tokens: 1 });
    assertRealRequest(requests);
  });
});

test("real loopback terminal failures retain HTTP correlation and supported diagnostics", { timeout: 5000 }, async () => {
  for (const failureFrame of [
    { ok: false, code: "WIRE.REQUEST_TIMEOUT", msg: "timed out", retry: "later" },
    { ok: false, code: "WIRE.EXTENSION_REJECTED", msg: "Sample unavailable", appCode: "SAMPLE_UNAVAILABLE", retry: "never" },
  ]) {
    await withLoopback(res => {
      res.writeHead(200, sseHeaders);
      res.write(chunk(1, "partial"));
      res.end(`event: error\ndata: ${JSON.stringify(failureFrame)}\n\n`);
    }, async (c, requests) => {
      const stream = c.stream("chat", { prompt: "sample" });
      const iterator = stream[Symbol.asyncIterator]();
      assert.deepEqual(await iterator.next(), { done: false, value: { text: "partial" } });
      const checkFailure = (error: any) => {
        assert.equal(error.code, failureFrame.code);
        assert.equal(error.requestId, REAL_REQUEST_ID);
        assert.equal(error.retry, failureFrame.retry);
        if (failureFrame.appCode) {
          assert.equal(error.appCode, failureFrame.appCode);
          assert.equal(error.message, failureFrame.msg);
        } else {
          assert.equal(error.appCode, undefined);
        }
        return true;
      };
      await assert.rejects(iterator.next(), checkFailure);
      await assert.rejects(stream.result, checkFailure);
      assert.deepEqual(await iterator.next(), { done: true, value: undefined });
      assertRealRequest(requests);
    });
  }
});

test("real loopback truncated response cannot publish a terminal result", { timeout: 5000 }, async () => {
  await withLoopback(res => {
    const payload = chunk(1, "partial") + done({ tokens: 1 }, 1);
    res.writeHead(200, { ...sseHeaders, "content-length": Buffer.byteLength(payload) + 20, connection: "close" });
    res.end(payload);
  }, async (c, requests) => {
    const stream = c.stream("chat", { prompt: "sample" });
    const check = (error: any) => error.code === "CLIENT.NETWORK_ERROR" && error.requestId === REAL_REQUEST_ID;
    await assert.rejects(async () => { for await (const _ of stream) { /* drain */ } }, check);
    await assert.rejects(stream.result, check);
    assertRealRequest(requests);
  });
});

test("real loopback active abort closes stream transport and keeps original reason", { timeout: 5000 }, async () => {
  let close!: () => void;
  const closed = new Promise<void>(resolve => { close = resolve; });
  await withLoopback(res => {
    res.once("close", close);
    res.writeHead(200, sseHeaders);
    res.write(chunk(1, "partial"));
  }, async (c, requests) => {
    const controller = new AbortController();
    const reason = new DOMException("stop sample", "AbortError");
    const stream = c.stream("chat", { prompt: "sample" }, { signal: controller.signal });
    const iterator = stream[Symbol.asyncIterator]();
    assert.deepEqual(await iterator.next(), { done: false, value: { text: "partial" } });
    controller.abort(reason);
    await assert.rejects(iterator.next(), error => error === reason);
    await assert.rejects(stream.result, error => error === reason);
    await closed;
    assertRealRequest(requests);
  });
});
