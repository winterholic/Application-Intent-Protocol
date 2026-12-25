import { test } from "node:test";
import assert from "node:assert/strict";
import { connect as rawConnect, WriteUnsettled } from "./transport.ts";

const request = { apply: "MemberAlarm.read", target: { ids: ["1"] } };
const query = { read: "MemberAlarm", select: ["id"] };
const reply = (body: unknown) => new Response(JSON.stringify(body));
const json = (body: unknown) => new Response(JSON.stringify(body), { headers: { "content-type": "application/json" } });

type Options = Parameters<typeof rawConnect>[3];
function connect(impl: typeof fetch, options: Options = {}) {
  return rawConnect("http://spike.invalid", "session", async (url, init) => {
    if (String(url).endsWith("/session")) return reply({ ok: true, principal: { actorId: "1" }, remainingMs: 60_000 });
    return impl(url, init);
  }, options);
}

test("HTML error page from a proxy is a protocol error, not a JSON syntax error", async () => {
  const client = connect(async () => new Response("<html><body>502 Bad Gateway</body></html>", { status: 502, headers: { "content-type": "text/html" } }));
  await assert.rejects(client.read(query), (error: any) => error.code === "CLIENT.PROTOCOL_ERROR");
});

test("JSON with an explicit json media type and parameters is accepted", async () => {
  const client = connect(async () => new Response(JSON.stringify({ ok: true, rows: [], deps: [] }), { headers: { "content-type": "application/json; charset=utf-8" } }));
  assert.deepEqual((await client.read(query)).rows, []);
});

test("a response over the size limit is refused before it is parsed", async () => {
  const huge = { ok: true, rows: ["x".repeat(10_000)], deps: [] };
  const declared = connect(async () => new Response(JSON.stringify(huge), { headers: { "content-type": "application/json", "content-length": "10040" } }), { maxResponseBytes: 2000 });
  await assert.rejects(declared.read(query), (error: any) => error.code === "CLIENT.PROTOCOL_ERROR");
  // No content-length (chunked): the bytes are counted while they stream in.
  const stream = new ReadableStream({
    start(controller) {
      for (let i = 0; i < 10; i++) controller.enqueue(new TextEncoder().encode("x".repeat(1000)));
      controller.close();
    },
  });
  const chunked = connect(async () => new Response(stream, { headers: { "content-type": "application/json" } }), { maxResponseBytes: 2000 });
  await assert.rejects(chunked.read(query), (error: any) => error.code === "CLIENT.PROTOCOL_ERROR");
});

test("a pending write that the server rejected as malformed can be discarded", async () => {
  let attempts = 0;
  const client = connect(async () => {
    attempts++;
    if (attempts === 1) throw new TypeError("response lost after the server stored nothing");
    return json({ ok: false, code: "WIRE.BAD_REQUEST" });
  });
  await assert.rejects(client.apply(request, { key: "one", retries: 0 }), WriteUnsettled);
  assert.deepEqual(client.pending(), ["one"]);
  assert.equal(client.discardPending("two"), false, "an unknown key is not a pending write");
  assert.equal(client.discardPending("one"), true);
  assert.deepEqual(client.pending(), []);
  // The cache is no longer held back by an unknown write.
  assert.equal((await client.read(query).catch(() => ({ stored: false }))).stored !== undefined, true);
});

test("applying the same request again after WriteUnsettled reuses the unsettled key instead of writing twice", async () => {
  const keys: string[] = [];
  let offline = true;
  const client = connect(async (_url, init) => {
    keys.push(JSON.parse(String(init?.body)).key);
    if (offline) throw new TypeError("offline");
    return json({ ok: true, changed: [1], unchanged: [], tags: ["MemberAlarm"], replayed: keys.length > 1 });
  });
  await assert.rejects(client.apply(request, { retries: 0 }), WriteUnsettled);
  offline = false;
  // The caller retries without remembering the key; a fresh random key would run a committed write a second time.
  const outcome = await client.apply(request, { retries: 0 });
  assert.equal(outcome.ok, true);
  assert.equal(keys.length, 2);
  assert.equal(keys[1], keys[0], "the retry carries the key of the unsettled attempt");
  assert.deepEqual(client.pending(), []);
});

test("a different request after WriteUnsettled still gets its own key", async () => {
  const keys: string[] = [];
  let offline = true;
  const client = connect(async (_url, init) => {
    keys.push(JSON.parse(String(init?.body)).key);
    if (offline) throw new TypeError("offline");
    return json({ ok: true, changed: [2], unchanged: [], tags: ["MemberAlarm"] });
  });
  await assert.rejects(client.apply(request, { retries: 0 }), WriteUnsettled);
  offline = false;
  await client.apply({ apply: "MemberAlarm.read", target: { ids: ["2"] } }, { retries: 0 });
  assert.notEqual(keys[1], keys[0]);
  assert.deepEqual(client.pending(), [keys[0]], "the first unsettled write remains pending");
});

const FIXTURE_FP = "a".repeat(64);
const FIXTURE_ID = "req_0123456789abcdef01234567";
type Frame = { status: number; body: unknown; redirect?: boolean };

async function nativeResponseFixture(frames: Frame[], action: (client: ReturnType<typeof rawConnect>, seen: unknown[]) => Promise<void>) {
  const { createServer } = await import("node:http");
  const { once } = await import("node:events");
  const seen: unknown[] = [];
  const failures: unknown[] = [];
  const server = createServer(async (req, res) => {
    try {
      let raw = "";
      for await (const chunk of req) {
        raw += chunk;
        assert.ok(raw.length <= 4096);
      }
      assert.equal(req.headers.authorization, "Bearer synthetic");
      const body = JSON.parse(raw);
      let frame;
      if (req.url === "/session") {
        frame = { status: 200, body: { ok: true, principal: { actorId: "1" }, remainingMs: 60_000 } };
      } else {
        assert.notEqual(req.url, "/forbidden", "redirect must not be followed");
        assert.equal(req.headers["x-aip-contract"], FIXTURE_FP);
        seen.push({ path: req.url, body });
        frame = frames.shift();
        assert.ok(frame, "unexpected extra request");
      }
      const payload = JSON.stringify(frame.body);
      const headers: Record<string, string | number> = {
        "content-type": "application/json", "content-length": Buffer.byteLength(payload),
        connection: "close", "x-request-id": FIXTURE_ID,
      };
      if (frame.redirect) headers.location = "/forbidden";
      res.writeHead(frame.status, headers);
      res.end(payload);
    } catch (error) {
      failures.push(error);
      res.writeHead(500, { connection: "close" });
      res.end();
    }
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  try {
    const address = server.address();
    assert.ok(address && typeof address !== "string");
    await action(rawConnect(`http://127.0.0.1:${address.port}`, "synthetic", fetch, { contractFingerprint: FIXTURE_FP }), seen);
    assert.deepEqual(frames, []);
    assert.deepEqual(failures, []);
  } finally {
    server.closeAllConnections();
    await new Promise<void>((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
  }
}

test("native HTTP error-status success envelopes do not settle a read or populate its cache", async t => {
  const good = { ok: true, contractFingerprint: FIXTURE_FP, rows: [{ id: "1" }], deps: ["MemberAlarm"] };
  for (const status of [401, 429, 502]) {
    await t.test(`HTTP ${status}`, () => nativeResponseFixture([{ status, body: good }, { status: 201, body: good }], async (client, seen) => {
      await assert.rejects(client.read(query), (error: any) =>
        error.code === "CLIENT.PROTOCOL_ERROR" && error.requestId === FIXTURE_ID && error.retry === undefined);
      assert.equal(seen.length, 1);
      assert.deepEqual((await client.read(query)).rows, good.rows);
      assert.equal(seen.length, 2);
    }));
  }
  await t.test("redirect response", () => nativeResponseFixture([{ status: 307, body: good, redirect: true }, { status: 200, body: good }], async (client, seen) => {
    await assert.rejects(client.read(query));
    assert.equal(seen.length, 1);
    assert.deepEqual((await client.read(query)).rows, good.rows);
    assert.equal(seen.length, 2);
  }));
});

test("native HTTP error-status negative envelopes keep wire rejection diagnostics", async () => {
  const refusals = [
    { status: 401, body: { ok: false, code: "WIRE.UNAUTHENTICATED", retry: "reauthenticate" } },
    { status: 429, body: { ok: false, code: "WIRE.RATE_LIMITED", retry: "later" } },
    { status: 500, body: { ok: false, code: "WIRE.INTERNAL", retry: "never" } },
  ];
  await nativeResponseFixture([...refusals], async (client, seen) => {
    for (const { body } of refusals) {
      await assert.rejects(client.read(query), (error: any) =>
        error.code === body.code && error.retry === body.retry && error.requestId === FIXTURE_ID);
    }
    assert.equal(seen.length, 3);
  });
});

test("native positive error-status or redirect receipts cannot falsely settle a pending write", async t => {
  const good = { ok: true, contractFingerprint: FIXTURE_FP, changed: ["1"], unchanged: [], tags: ["MemberAlarm"] };
  for (const status of [307, 429, 502]) {
    await t.test(`HTTP ${status}`, () => nativeResponseFixture([{ status, body: good, redirect: status === 307 },
      { status: 200, body: good }], async (client, seen) => {
      await assert.rejects(client.apply(request, { key: "same-key", retries: 0 }), (error: any) =>
        error instanceof WriteUnsettled && error.key === "same-key" && (status === 307 || error.requestId === FIXTURE_ID));
      assert.deepEqual(client.pending(), ["same-key"]);
      assert.equal(seen.length, 1, "no automatic resend");
      assert.equal((await client.apply(request, { key: "same-key", retries: 0 })).ok, true);
      assert.deepEqual(client.pending(), []);
      assert.equal(seen.length, 2);
      assert.deepEqual(seen[0], seen[1]);
    }));
  }
});

test("default retry policy never changes the implicit key/body or settles contradictory receipts", async () => {
  const good = { ok: true, contractFingerprint: FIXTURE_FP, changed: ["1"], unchanged: [], tags: ["MemberAlarm"] };
  await nativeResponseFixture([429, 502, 500, 200].map(status => ({ status, body: good })), async (client, seen) => {
    let key = "";
    await assert.rejects(client.apply(request), (error: any) => {
      if (!(error instanceof WriteUnsettled)) return false;
      key = error.key;
      return error.requestId === FIXTURE_ID;
    });
    assert.ok(key);
    assert.deepEqual(client.pending(), [key]);
    assert.equal(seen.length, 3, "default permits two same-key retries only");
    assert.deepEqual(seen, Array(3).fill({ path: "/apply", body: { request, key } }));
    assert.equal((await client.apply(request, { retries: 0 })).ok, true);
    assert.deepEqual(client.pending(), []);
    assert.deepEqual(seen, Array(4).fill(seen[0]));
  });
});
