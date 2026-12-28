import assert from "node:assert/strict";
import { test } from "node:test";
import { collectWindow, normalizeDocument } from "./data.mjs";

// The actual worker functions run against deterministic capability doubles.
// Intercept deliberate crash injection; this does not test durable persistence.
function interceptExit(t) {
  const crash = new Error("simulated worker exit");
  t.mock.method(process, "exit", code => {
    assert.equal(code, 1);
    throw crash;
  });
  return crash;
}

test("collection reconstructs an identical effect after intervening progress", async t => {
  const crash = interceptExit(t);
  const input = { checkpoint: 21, version: 0, cursor: 20, collected: 20 };
  let row = { id: 21, cursor: 0, collected: 0, version: 0 };
  const calls = [];
  const ctx = {
    reject: code => Object.assign(new Error(code), { code }),
    data: {
      read: async () => ({ rows: [row] }),
      apply: async (...args) => {
        calls.push(structuredClone(args));
        if (calls.length === 1) row = { id: 21, cursor: 20, collected: 20, version: 1 };
        else assert.deepEqual(args, calls[0]);
        return { changed: [21] };
      },
    },
  };
  await assert.rejects(collectWindow(input, ctx), error => error === crash);
  row = { id: 21, cursor: 40, collected: 35, version: 2 };
  assert.deepEqual(await collectWindow(input, ctx), { changed: 1, cursor: 20, collected: 20, version: 1 });
  assert.equal(calls.length, 2);
  assert.deepEqual(row, { id: 21, cursor: 40, collected: 35, version: 2 });
});

test("fresh backward collection is rejected before the effect", async () => {
  let effects = 0;
  const ctx = {
    reject: code => Object.assign(new Error(code), { code }),
    data: {
      read: async () => ({ rows: [{ id: 21, cursor: 20, collected: 20, version: 1 }] }),
      apply: async () => { effects++; },
    },
  };
  for (const input of [
    { checkpoint: 21, version: 1, cursor: 10, collected: 20 },
    { checkpoint: 21, version: 1, cursor: 40, collected: 10 },
  ]) {
    await assert.rejects(collectWindow(input, ctx), { code: "BAD_WINDOW" });
  }
  assert.equal(effects, 0);
});

test("document retry reconstructs UTF-8 bytes and both stable effect keys", async t => {
  const crash = interceptExit(t);
  const calls = [];
  const ctx = {
    job: { attempt: 1 },
    files: {
      put: async (...args) => {
        calls.push(structuredClone(args));
        return { id: "file-1" };
      },
    },
    events: {
      publish: async (...args) => {
        calls.push(structuredClone(args));
        return { cursor: "1" };
      },
    },
  };
  const input = { text: "한글\r\n😀\r끝" };
  const expected = Buffer.from("한글\n😀\n끝", "utf8");
  await assert.rejects(normalizeDocument(input, ctx), error => error === crash);
  ctx.job.attempt = 2;
  assert.deepEqual(await normalizeDocument(input, ctx), { fileId: "file-1", cursor: "1", bytes: expected.length });
  assert.deepEqual(calls.slice(0, 2), [
    ["documents", { name: "normalized.txt", mediaType: "text/plain", base64: expected.toString("base64") }, "document-v1"],
    ["documentReady", "ready-v1", { fileId: "file-1", bytes: expected.length }],
  ]);
  assert.deepEqual(calls.slice(2), calls.slice(0, 2));
});

test("a failed file capability never publishes a completion event", async () => {
  const failure = new Error("file failed");
  const ctx = {
    job: { attempt: 1 },
    files: { put: async () => { throw failure; } },
    events: { publish: async () => assert.fail("file failure must stop publication") },
  };
  await assert.rejects(normalizeDocument({ text: "x" }, ctx), error => error === failure);
});

test("document event ACK loss replays identical file and event effects", async () => {
  const lost = Object.assign(new Error("event acknowledgement lost"), { code: "WIRE.COMMIT_UNKNOWN" });
  const calls = [];
  const ctx = {
    job: { attempt: 1 },
    files: { put: async (...args) => { calls.push(structuredClone(args)); return { id: "file-1" }; } },
    events: { publish: async (...args) => {
      calls.push(structuredClone(args));
      if (ctx.job.attempt === 1) throw lost;
      return { cursor: "event-1" };
    } },
  };
  const input = { text: "한\r\n😀" };
  await assert.rejects(normalizeDocument(input, ctx), error => error === lost);
  ctx.job.attempt = 2;
  assert.deepEqual(await normalizeDocument(input, ctx), { fileId: "file-1", cursor: "event-1", bytes: 8 });
  assert.deepEqual(calls.slice(2), calls.slice(0, 2));
});

test("resumed document propagates permission refusal before publishing", async () => {
  const denied = Object.assign(new Error("permission revoked"), { code: "WIRE.ACCESS_DENIED" });
  let puts = 0;
  const ctx = {
    job: { attempt: 2 },
    files: { put: async () => { puts++; throw denied; } },
    events: { publish: async () => assert.fail("refused file cannot produce event") },
  };
  await assert.rejects(normalizeDocument({ text: "x" }, ctx), error => error === denied);
  assert.equal(puts, 1);
});

test("hidden or stale checkpoint never produces a fabricated completion receipt", async () => {
  const input = { checkpoint: 21, version: 0, cursor: 20, collected: 20 };
  for (const [rows, code] of [[[], "WIRE.MISSING_TARGET"], [[{ id: 21, cursor: 40, collected: 35, version: 2 }], "WIRE.CONFLICT"]]) {
    const failure = Object.assign(new Error(code), { code });
    const calls = [];
    const ctx = { data: {
      read: async () => ({ rows }),
      apply: async (...args) => { calls.push(args); throw failure; },
    } };
    await assert.rejects(collectWindow(input, ctx), error => error === failure);
    assert.deepEqual(calls, [["CollectionCursor", "advance", [21], "advance-window", { cursor: 20, collected: 20 }, { version: 0 }]]);
  }
});

test("declared-size plain text normalization preserves exact Unicode bytes and completion metadata", async () => {
  // These are valid declared Text(1..4096) inputs, not a test of the ingress
  // validator or actual managed storage. No arbitrary document parser is used.
  const cases = [
    ["x", "x"],
    ["\r", "\n"],
    ["\n", "\n"],
    ["\r\n\r\r\n", "\n\n\n"],
    ["가\r\n😀\re\u0301\u2028끝", "가\n😀\ne\u0301\u2028끝"],
    ["x".repeat(4096), "x".repeat(4096)],
    ["😀".repeat(4096), "😀".repeat(4096)],
    ["\r\n".repeat(2048), "\n".repeat(2048)],
    ["가😀\r\n".repeat(1024), "가😀\n".repeat(1024)],
  ];
  for (const [text, expected] of cases) {
    assert.ok([...text].length >= 1 && [...text].length <= 4096);
    const bytes = Buffer.from(expected, "utf8");
    const calls = [];
    const ctx = {
      job: { attempt: 2 },
      files: { put: async (...args) => { calls.push(structuredClone(args)); return { id: "fixture-file" }; } },
      events: { publish: async (...args) => { calls.push(structuredClone(args)); return { cursor: "fixture-cursor" }; } },
    };
    assert.deepEqual(await normalizeDocument({ text }, ctx), {
      fileId: "fixture-file", cursor: "fixture-cursor", bytes: bytes.length,
    });
    assert.deepEqual(calls, [
      ["documents", { name: "normalized.txt", mediaType: "text/plain", base64: bytes.toString("base64") }, "document-v1"],
      ["documentReady", "ready-v1", { fileId: "fixture-file", bytes: bytes.length }],
    ]);
  }
});
