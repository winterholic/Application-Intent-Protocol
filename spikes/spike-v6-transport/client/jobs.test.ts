import { test } from "node:test";
import assert from "node:assert/strict";
import { createJobsClient, type JobsBinding } from "./jobs.ts";
import { connectTypedExtensions } from "./typed.ts";
import type { OperationBinding, OperationDescriptors } from "../../spike-v5-sdk/sdk/generic.ts";
import { connect as connectProduct } from "../../../product/sdk/index.ts";

type Operations = {
  summarize: { input: { text: string }; output: { length: number } };
};
const fingerprint = "a".repeat(64);
const binding = {
  fingerprint,
  idWire: "safe-number-v13" as const,
  operations: {
    summarize: {
      input: { text: { type: "Text", nullable: false, range: [1, 20] as const } },
      output: { length: { type: "Int", nullable: false, range: [1, 20] as const } },
      lifetime: "durable" as const,
      effect: "none" as const,
      deadlineMs: 2000,
      dependencies: { worker: [], authorization: ["database"] },
    },
  } satisfies OperationDescriptors<Operations>,
};

// Model the generated binding without erasing its operation names or payload types.
const durableBinding: OperationBinding<{}, {}, {}, {}, Operations> = {
  ...binding, readDescriptors: {}, extensions: {},
};
type StructuredOperations = { summarize: { input: { detail: unknown }; output: { detail: unknown } } };
const structuredFields = { detail: { type: "Json", nullable: false } };
const structuredBinding: JobsBinding<StructuredOperations> = {
  ...binding, operations: { summarize: { ...binding.operations.summarize, input: structuredFields, output: structuredFields } },
};

const ok = (fields: Record<string, unknown> = {}) => ({ ok: true, contractFingerprint: fingerprint, ...fields });
const jobId = "9d05f3a0-29ef-4efc-9000-4c5e3f3eb10d";

test("enqueue snapshots typed input and sends the declared operation with defaults", async () => {
  const calls: unknown[][] = [];
  const client = createJobsClient(async (route, body) => {
    calls.push([route, body]);
    return ok({ run: { id: jobId, operation: "summarize", state: "QUEUED", attempt: 0 } });
  }, binding);
  const input = { text: "hello" };
  const job = await client.enqueue("summarize", input, { key: "request-1" });
  input.text = "changed";
  assert.deepEqual(calls[0], ["/jobs/enqueue", { operation: "summarize", input: { text: "hello" }, key: "request-1", delayMs: 0 }]);
  assert.deepEqual(job, { id: jobId, status: "QUEUED" });
  assert.ok(Object.isFrozen(job));
});

test("oauth sends only the provider or the callback values, validates input and responses, and never returns a token", async () => {
  const calls: unknown[][] = [];
  const state = "A".repeat(43);
  const link = { provider: "acme", scopes: ["read"], expiresAt: 1900000000, needsReauthorization: false };
  let reply: Record<string, unknown> = { authorizeUrl: `https://idp.example/authorize?state=${state}`, expiresInSeconds: 600 };
  const client = createJobsClient(async (route, body) => { calls.push([route, body]); return ok(reply); }, binding);
  assert.deepEqual(await client.oauth.begin("acme"), reply);
  reply = { link };
  assert.deepEqual(await client.oauth.complete(state, "code-1"), link);
  assert.deepEqual(await client.oauth.status("acme"), link);
  reply = { unlinked: true, revoked: null };
  assert.deepEqual(await client.oauth.unlink("acme"), { unlinked: true, revoked: null });
  assert.deepEqual(calls, [["/oauth/begin", { provider: "acme" }], ["/oauth/complete", { state, code: "code-1" }], ["/oauth/status", { provider: "acme" }], ["/oauth/unlink", { provider: "acme" }]]);
  const sent = calls.length;
  for (const bad of [() => client.oauth.begin("bad provider"), () => client.oauth.status(""), () => client.oauth.complete("short", "c"), () => client.oauth.complete(state, ""), () => client.oauth.complete(state, "has space"), () => client.oauth.unlink("a/b")]) {
    await assert.rejects(bad(), (error: any) => error.code === "WIRE.BAD_VALUE");
  }
  assert.equal(calls.length, sent, "malformed input never reaches the server");
  reply = { link: null };
  assert.equal(await client.oauth.status("acme"), null);
  for (const [response, run] of [
    [{ link: { ...link, provider: "other" } }, () => client.oauth.status("acme")],
    [{ link: { ...link, accessToken: "at-1" } }, () => client.oauth.complete(state, "c")],
    [{ authorizeUrl: "javascript:alert(1)", expiresInSeconds: 5 }, () => client.oauth.begin("acme")],
    [{ unlinked: "yes", revoked: null }, () => client.oauth.unlink("acme")],
  ] as const) {
    reply = response as Record<string, unknown>;
    await assert.rejects(run(), (error: any) => error.code === "CLIENT.PROTOCOL_ERROR");
  }
});

test("events.head sends the stream only, returns the cursor and rejects malformed streams and responses", async () => {
  const calls: unknown[][] = [];
  let reply: unknown = "41";
  const client = createJobsClient(async (route, body) => { calls.push([route, body]); return ok({ cursor: reply }); }, binding);
  assert.equal(await client.events.head("notifications"), "41");
  assert.deepEqual(calls, [["/events/head", { stream: "notifications" }]]);
  await assert.rejects(client.events.head("1bad"), (error: any) => error.code === "WIRE.BAD_VALUE");
  assert.equal(calls.length, 1);
  reply = 41;
  await assert.rejects(client.events.head("notifications"), (error: any) => error.code === "CLIENT.PROTOCOL_ERROR");
});

test("enqueue rejects invalid input before transport and validates the returned job", async () => {
  let calls = 0;
  const client = createJobsClient(async () => { calls++; return ok({ run: { id: "bad", operation: "summarize", state: "QUEUED" } }); }, binding);
  await assert.rejects(client.enqueue("summarize", { text: "" }, { key: "request-1" }), (error: any) => error.code === "WIRE.BAD_VALUE");
  await assert.rejects(client.enqueue("summarize", { text: "valid" }, { key: "request-1" }), (error: any) => error.code === "CLIENT.PROTOCOL_ERROR");
  assert.equal(calls, 1);
});

test("enqueue rejects operations declared with sync lifetime", async () => {
  let calls = 0;
  const syncBinding = { ...binding, operations: { summarize: { ...binding.operations.summarize, lifetime: "sync" as const } } };
  const client = createJobsClient(async () => { calls++; return ok(); }, syncBinding);
  await assert.rejects(client.enqueue("summarize", { text: "hello" }, { key: "request-1" }), (error: any) => error.code === "CLIENT.NOT_DURABLE");
  assert.equal(calls, 0);
});

test("status, cancel, and result use job routes and validate operation output", async () => {
  const calls: unknown[][] = [];
  const client = createJobsClient(async (route, body) => {
    calls.push([route, body]);
    if (route === "/jobs/status") return ok({ run: { id: jobId, operation: "summarize", state: "RUNNING", attempt: 1 } });
    if (route === "/jobs/cancel") return ok({ run: { id: jobId, operation: "summarize", state: "CANCELLED", attempt: 1 } });
    return ok({ id: jobId, operation: "summarize", output: { length: 5 } });
  }, binding);
  assert.equal((await client.status(jobId)).status, "RUNNING");
  assert.equal((await client.cancel(jobId)).status, "CANCELLED");
  const result = await client.result(jobId, "summarize");
  assert.deepEqual(result, { length: 5 });
  assert.ok(Object.isFrozen(result));
  assert.deepEqual(calls.map(([route]) => route), ["/jobs/status", "/jobs/cancel", "/jobs/result"]);
});

test("status exposes the business reason of a rejected job and refuses a reason it cannot trust", async () => {
  const failed = { id: jobId, operation: "summarize", state: "FAILED", attempt: 1, error: "WIRE.EXTENSION_REJECTED" };
  const reason = { appCode: "NOT_ALLOWED", message: "business rule refused" };
  let run: Record<string, unknown> = { ...failed, rejection: reason };
  const client = createJobsClient(async () => ok({ run }), binding);
  const receipt = await client.status(jobId);
  assert.deepEqual(receipt, { id: jobId, status: "FAILED", error: "WIRE.EXTENSION_REJECTED", rejection: reason });
  assert.ok(Object.isFrozen(receipt) && Object.isFrozen(receipt.rejection));
  // The reason is a snapshot: changing the server's object afterwards cannot change what the caller holds.
  (run.rejection as { message: string }).message = "changed";
  assert.equal(receipt.rejection?.message, "business rule refused");
  // The same receipt shape comes back from enqueue and cancel (a replayed failed run).
  run = { ...failed, rejection: reason };
  assert.deepEqual((await client.enqueue("summarize", { text: "hello" }, { key: "k" })).rejection, reason);
  // No reason without one: other failures keep only their platform code.
  run = { ...failed, error: "WIRE.EXTENSION_ERROR" };
  assert.equal("rejection" in (await client.status(jobId)), false);
  for (const bad of [
    { ...failed, rejection: { appCode: "lower", message: "x" } },
    { ...failed, rejection: { appCode: "A".repeat(49), message: "x" } },
    { ...failed, rejection: { appCode: "NOT_ALLOWED", message: "" } },
    { ...failed, rejection: { appCode: "NOT_ALLOWED", message: "x".repeat(201) } },
    { ...failed, rejection: { appCode: "NOT_ALLOWED", message: "bad\u0007bell" } },
    { ...failed, rejection: { appCode: "NOT_ALLOWED", message: "hidden\u200bmark" } },
    { ...failed, rejection: { appCode: "NOT_ALLOWED", message: "ok", extra: "stack at /srv/app.js:1" } },
    { ...failed, rejection: { appCode: "NOT_ALLOWED" } },
    { ...failed, rejection: "NOT_ALLOWED: business rule refused" },
    { ...failed, rejection: null },
    { ...failed, state: "SUCCEEDED", error: undefined, rejection: reason },
    { ...failed, error: "WIRE.EXTENSION_ERROR", rejection: reason },
  ]) {
    run = bad;
    await assert.rejects(client.status(jobId), (error: any) => error.code === "CLIENT.PROTOCOL_ERROR", JSON.stringify(bad));
  }
  // The longest allowed reason is accepted, counted in characters, not bytes.
  run = { ...failed, rejection: { appCode: "A".repeat(48), message: "한".repeat(200) } };
  assert.equal((await client.status(jobId)).rejection?.message.length, 200);
});

test("result rejects an output outside the declared descriptor", async () => {
  const client = createJobsClient(async () => ok({ id: jobId, operation: "summarize", output: { length: 21 } }), binding);
  await assert.rejects(client.result(jobId, "summarize"), (error: any) => error.code === "CLIENT.PROTOCOL_ERROR");
});

test("events validates cursor and page size and preserves opaque cursors", async () => {
  const calls: unknown[][] = [];
  const client = createJobsClient(async (route, body) => {
    calls.push([route, body]);
    return ok({ events: [{ cursor: "opaque:cursor", payload: { id: jobId } }], cursor: "opaque:next" });
  }, binding);
  const page = await client.events.read("notifications", { after: "cursor/from-server", limit: 10 });
  assert.equal(page.cursor, "opaque:next");
  assert.deepEqual(calls, [["/events/read", { stream: "notifications", after: "cursor/from-server", limit: 10 }]]);
  await client.events.read("notifications");
  assert.deepEqual(calls[1], ["/events/read", { stream: "notifications", after: "0", limit: 100 }]);
  await assert.rejects(client.events.read("notifications", { limit: 101 }), (error: any) => error.code === "WIRE.BAD_VALUE");
});

test("file operations encode and decode base64 JSON within the request size limit", async () => {
  const calls: unknown[][] = [];
  const client = createJobsClient(async (route, body) => {
    calls.push([route, body]);
    if (route === "/files/put") return ok({ file: { id: "file-1", bucket: "reports", name: "a.txt", mediaType: "text/plain", size: 5 } });
    if (route === "/files/get") return ok({ file: { id: "file-1", bucket: "reports", name: "a.txt", mediaType: "text/plain", size: 5 }, base64: "aGVsbG8=" });
    return ok({ deleted: true });
  }, binding);
  assert.deepEqual(await client.files.put("reports", "a.txt", new Uint8Array([104, 101, 108, 108, 111]), "text/plain"), { id: "file-1", bucket: "reports", name: "a.txt", mediaType: "text/plain", size: 5 });
  const file = await client.files.get("file-1");
  assert.ok(file.bytes instanceof Uint8Array);
  assert.deepEqual([...file.bytes], [104, 101, 108, 108, 111]);
  assert.ok(Object.isFrozen(file), "the metadata object is read-only");
  file.bytes.set([65], 0);
  assert.equal(file.bytes[0], 65);
  const second = await client.files.get("file-1");
  assert.deepEqual([...second.bytes], [104, 101, 108, 108, 111], "downloaded bytes belong to one caller only");
  assert.notEqual(second.bytes.buffer, file.bytes.buffer);
  assert.equal(await client.files.delete("file-1"), true);
  assert.deepEqual(calls[0], ["/files/put", { bucket: "reports", name: "a.txt", mediaType: "text/plain", base64: "aGVsbG8=" }]);
  await assert.rejects(client.files.put("reports", "large.bin", new Uint8Array(768 * 1024 - 1024 + 1), "application/octet-stream"), (error: any) => error.code === "WIRE.BAD_VALUE");
});

test("a refused upload surfaces WIRE.FILE_REJECTED with its request id and does not retry", async () => {
  let calls = 0;
  const client = createJobsClient(async (route) => {
    calls++;
    assert.equal(route, "/files/put");
    return { ok: false, code: "WIRE.FILE_REJECTED", retry: "never", requestId: "req_file_policy" };
  }, binding);
  await assert.rejects(
    client.files.put("reports", "shell.php.png", new Uint8Array([1, 2, 3]), "image/png"),
    (error: any) => error.code === "WIRE.FILE_REJECTED" && error.retry === "never" && error.requestId === "req_file_policy",
  );
  assert.equal(calls, 1);
});

test("zero-byte managed files preserve exact metadata and empty bytes", async () => {
  const calls: unknown[][] = [];
  const metadata = { id: "file-empty", bucket: "reports", name: "empty.txt", mediaType: "text/plain", size: 0 };
  const client = createJobsClient(async (route, body) => {
    calls.push([route, body]);
    if (route === "/files/put") return ok({ file: metadata });
    if (route === "/files/get") return ok({ file: metadata, base64: "" });
    assert.fail(`unexpected route ${route}`);
  }, binding);
  assert.deepEqual(await client.files.put("reports", "empty.txt", new Uint8Array(0), "text/plain"), metadata);
  const { bytes, ...retrieved } = await client.files.get("file-empty");
  assert.deepEqual(retrieved, metadata);
  assert.deepEqual(bytes, new Uint8Array(0));
  assert.deepEqual(calls, [
    ["/files/put", { bucket: "reports", name: "empty.txt", mediaType: "text/plain", base64: "" }],
    ["/files/get", { id: "file-empty" }],
  ]);
});

test("server errors and contract mismatches are surfaced with stable codes", async () => {
  const denied = createJobsClient(async () => ({ ok: false, code: "WIRE.FORBIDDEN" }), binding);
  await assert.rejects(denied.status(jobId), (error: any) => error.code === "WIRE.FORBIDDEN");
  const mismatch = createJobsClient(async () => ({ ...ok({ run: { id: jobId, state: "QUEUED" } }), contractFingerprint: "b".repeat(64) }), binding);
  await assert.rejects(mismatch.status(jobId), (error: any) => error.code === "WIRE.CONTRACT_MISMATCH");
});

test("typed jobs share the authenticated contract transport and reject responses after session replacement", async () => {
  let release!: (response: Response) => void;
  const requests: { path: string; authorization: string | null; fingerprint: string | null; body: unknown }[] = [];
  const response = (value: unknown) => new Response(JSON.stringify(value));
  const typedBinding = durableBinding;
  const fetcher: typeof fetch = async (url, init) => {
    const path = new URL(String(url)).pathname;
    const headers = new Headers(init?.headers);
    requests.push({ path, authorization: headers.get("authorization"), fingerprint: headers.get("x-aip-contract"), body: init?.body ? JSON.parse(String(init.body)) : {} });
    if (path === "/session") return response({ ok: true, principal: { actorId: "1" }, remainingMs: 60000 });
    return new Promise(resolve => { release = resolve; });
  };
  const client = connectTypedExtensions("http://jobs.invalid", "old-token", typedBinding, fetcher);
  assert.equal(Object.hasOwn(client, "callManaged"), false);
  assert.ok(client.jobs);
  const pending = client.jobs.enqueue("summarize", { text: "hello" }, { key: "job-key" });
  while (!release) await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(requests[0], { path: "/session", authorization: "Bearer old-token", fingerprint: null, body: {} });
  assert.deepEqual(requests[1], {
    path: "/jobs/enqueue", authorization: "Bearer old-token", fingerprint,
    body: { operation: "summarize", input: { text: "hello" }, key: "job-key", delayMs: 0 },
  });
  await client.replaceSession("new-token");
  release(response({ ok: true, contractFingerprint: fingerprint, run: { id: jobId, operation: "summarize", state: "QUEUED", attempt: 0 } }));
  await assert.rejects(pending, (error: any) => error.name === "ScopeChanged");
});

test("typed client leaves jobs unavailable when operation descriptors have no lifetime metadata", () => {
  const typedBinding = {
    ...binding,
    operations: { summarize: { input: binding.operations.summarize.input, output: binding.operations.summarize.output } },
    readDescriptors: {},
    extensions: {},
  } as any;
  const client = connectTypedExtensions("http://jobs.invalid", "token", typedBinding, async () => new Response("{}"));
  assert.equal(client.jobs, undefined);
  assert.equal(client.files, undefined);
  assert.equal(client.events, undefined);
});

test("typed client exposes jobs only for durable operation descriptors", () => {
  const typedBinding = { ...binding, readDescriptors: {}, extensions: {}, operations: {
    summarize: { ...binding.operations.summarize, lifetime: "sync" },
  } } as any;
  const client = connectTypedExtensions("http://jobs.invalid", "token", typedBinding, async () => new Response("{}"));
  assert.equal(client.jobs, undefined);
});

test("events.watch resumes after the last yielded cursor and reconnects after an empty page", async () => {
  const calls: unknown[][] = [];
  let page = 0;
  const client = createJobsClient(async (route, body) => {
    calls.push([route, body]);
    page++;
    if (page === 1) return ok({ events: [], cursor: "cursor:advanced" });
    if (page === 2) return ok({ events: [{ cursor: "cursor:one", payload: { n: 1 } }, { cursor: "cursor:two", payload: { n: 2 } }], cursor: "cursor:two" });
    return ok({ events: [], cursor: "cursor:two" });
  }, binding);
  const controller = new AbortController();
  const watch = client.events.watch("notifications", { after: "cursor:start", intervalMs: 50, signal: controller.signal });
  const first = await watch.next();
  assert.deepEqual(first.value, { cursor: "cursor:one", payload: { n: 1 } });
  const second = await watch.next();
  assert.deepEqual(second.value, { cursor: "cursor:two", payload: { n: 2 } });
  const waiting = watch.next();
  while (calls.length < 3) await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(calls.slice(0, 3).map(([, body]) => (body as any).after), ["cursor:start", "cursor:advanced", "cursor:two"]);
  controller.abort();
  assert.equal((await waiting).done, true);
});

test("events.watch aborts during polling delay without sending another request", async () => {
  let notify!: () => void;
  const called = new Promise<void>(resolve => { notify = resolve; });
  let calls = 0;
  const client = createJobsClient(async () => { calls++; notify(); return ok({ events: [], cursor: "cursor:0" }); }, binding);
  const controller = new AbortController();
  const watch = client.events.watch("notifications", { intervalMs: 50, signal: controller.signal });
  const pending = watch.next();
  await called;
  controller.abort();
  assert.equal((await pending).done, true);
  assert.equal(calls, 1);
});

test("events.watch retries temporary errors but immediately surfaces expired cursors", async () => {
  let calls = 0;
  const client = createJobsClient(async () => {
    calls++;
    if (calls === 1) throw Object.assign(new Error("offline"), { code: "WIRE.DB_UNAVAILABLE" });
    return ok({ events: [{ cursor: "cursor:ok", payload: { n: 1 } }], cursor: "cursor:ok" });
  }, binding);
  const watch = client.events.watch("notifications", { intervalMs: 50 });
  assert.deepEqual((await watch.next()).value, { cursor: "cursor:ok", payload: { n: 1 } });
  assert.equal(calls, 2);
  await watch.return();

  calls = 0;
  const expired = createJobsClient(async () => { calls++; return { ok: false, code: "WIRE.CURSOR_EXPIRED" }; }, binding);
  const expiredWatch = expired.events.watch("notifications", { intervalMs: 50 });
  await assert.rejects(expiredWatch.next(), (error: any) => error.code === "WIRE.CURSOR_EXPIRED");
  assert.equal(calls, 1);
});

test("event watch snapshots options without accessors and retains the live signal", async () => {
  let accesses = 0;
  const requests: unknown[] = [];
  const client = createJobsClient(async (_path, body) => {
    requests.push(body);
    return ok({ events: [{ cursor: "next", payload: null }], cursor: "next" });
  }, binding);
  for (const options of [
    { get after() { accesses++; return "start"; } },
    { get signal() { accesses++; return undefined; } },
    { [Symbol("hidden")]: true },
    Object.create({ after: "start" }),
  ]) {
    await assert.rejects(client.events.watch("notifications", options).next(), { code: "WIRE.BAD_VALUE" });
  }
  assert.equal(accesses, 0);
  assert.deepEqual(requests, []);
  const controller = new AbortController();
  const options = { after: "start", intervalMs: 50, signal: controller.signal };
  const watch = client.events.watch("notifications", options);
  options.after = "changed";
  options.intervalMs = 0;
  options.signal = new AbortController().signal;
  assert.equal((await watch.next()).value?.cursor, "next");
  assert.deepEqual(requests, [{ stream: "notifications", after: "start", limit: 100 }]);
  controller.abort();
  assert.equal((await watch.next()).done, true);
});

test("events.watch validates interval bounds before reading", async () => {
  let calls = 0;
  const client = createJobsClient(async () => { calls++; return ok({ events: [], cursor: "0" }); }, binding);
  await assert.rejects(client.events.watch("notifications", { intervalMs: 49 }).next(), (error: any) => error.code === "WIRE.BAD_VALUE");
  await assert.rejects(client.events.watch("notifications", { intervalMs: 30001 }).next(), (error: any) => error.code === "WIRE.BAD_VALUE");
  assert.equal(calls, 0);
});

test("failed job receipts preserve uncertain effect diagnostics", async () => {
  const client = createJobsClient(async () => ok({ run: { id: jobId, operation: "summarize", state: "FAILED", attempt: 1, error: "WIRE.CANCELLATION_UNCONFIRMED" } }), binding);
  assert.deepEqual(await client.status(jobId), { id: jobId, status: "FAILED", error: "WIRE.CANCELLATION_UNCONFIRMED" });
});

test("an operation whose input and output hold Uuid ids (a durable job keyed by a UUID row) validates and enqueues", async () => {
  type UuidOperations = { approve: { input: { request: string }; output: { video_id: string } } };
  const uuidBinding = {
    fingerprint,
    idWire: "decimal-string-v13" as const,
    operations: {
      approve: {
        input: { request: { type: "Uuid", nullable: false } },
        output: { video_id: { type: "Uuid", nullable: false } },
        lifetime: "durable" as const,
        effect: "managed" as const,
        deadlineMs: 60_000,
        dependencies: { worker: ["database"], authorization: ["database"] },
      },
    } satisfies OperationDescriptors<UuidOperations>,
  };
  const request = "ffffffff-0000-4000-8000-000000000001";
  const video = "aaaaaaaa-0000-4000-8000-000000000009";
  const calls: unknown[][] = [];
  const client = createJobsClient(async (route, body) => {
    calls.push([route, body]);
    return route === "/jobs/result"
      ? ok({ id: jobId, operation: "approve", output: { video_id: video } })
      : ok({ run: { id: jobId, operation: "approve", state: "QUEUED", attempt: 0 } });
  }, uuidBinding);
  const job = await client.enqueue("approve", { request }, { key: "uuid-1" });
  assert.equal(job.status, "QUEUED");
  assert.deepEqual(calls[0], ["/jobs/enqueue", { operation: "approve", input: { request }, key: "uuid-1", delayMs: 0 }]);
  assert.deepEqual(await client.result(jobId, "approve"), { video_id: video });
  // A Uuid field is still checked: a decimal id or free text is not one.
  await assert.rejects(client.enqueue("approve", { request: "123" }, { key: "uuid-2" }), (error: any) => error.code === "WIRE.BAD_VALUE");
  await assert.rejects(client.enqueue("approve", { request: "FFFFFFFF-0000-4000-8000-000000000001" }, { key: "uuid-3" }), (error: any) => error.code === "WIRE.BAD_VALUE");
  assert.equal(calls.length, 2, "the two invalid inputs never reached the transport");
});

test("managed file helpers reject path components and malformed MIME metadata", async () => {
  let requests = 0;
  const client = createJobsClient(async () => {
    requests++;
    return ok({ file: { id: "f1", bucket: "reports", name: "a.txt", mediaType: "text/plain/extra", size: 2 }, base64: "aGk=" });
  }, binding);
  for (const [bucket, name, type] of [
    ["..", "a.txt", "text/plain"],
    ["reports", "a/b", "text/plain"],
    ["reports", "a.txt", "text/plain\n"],
    ["reports", "a.txt", "text/plain/extra"],
    ["reports", "a.txt\n", "text/plain"],
  ]) {
    await assert.rejects(client.files.put(bucket, name, new Uint8Array([104, 105]), type), (error: any) => error.code === "WIRE.BAD_VALUE");
  }
  assert.equal(requests, 0);
  await assert.rejects(client.files.get("f1"), (error: any) => error.code === "CLIENT.PROTOCOL_ERROR");
});

test("durable jobs share bounded structured and numeric scalar validation with sync operations", async () => {
  const fields = {
    detail: { type: "Record", nullable: false, fields: {
      labels: { type: "List<Text,2>", nullable: false },
      note: { type: "Text", nullable: true, optional: true },
    } },
    exact: { type: "Int64", nullable: false },
    approx: { type: "Float", nullable: true },
  };
  const good = { detail: { labels: ["가".repeat(1365) + "a", "😀"] }, exact: "-9223372036854775808", approx: null };
  const invalid = [
    { ...good, detail: { labels: ["가".repeat(1366)] } },
    { ...good, detail: { labels: ["a", "b", "c"] } },
    { ...good, detail: { labels: [], extra: true } },
    { ...good, exact: "9223372036854775808" },
    { ...good, approx: Infinity },
  ];
  const structured = { ...binding, operations: { summarize: { ...binding.operations.summarize, input: fields, output: fields } } } as any;
  for (const idWire of ["legacy", "safe-number-v13", "decimal-string-v13"]) {
    let calls = 0;
    let output: unknown = good;
    const client = createJobsClient(async (route) => {
      calls++;
      return route === "/jobs/enqueue"
        ? ok({ run: { id: jobId, operation: "summarize", state: "QUEUED", attempt: 0 } })
        : ok({ id: jobId, operation: "summarize", output });
    }, { ...structured, idWire }) as any;
    for (const value of invalid) {
      await assert.rejects(client.enqueue("summarize", value, { key: "structured" }), { code: "WIRE.BAD_VALUE" });
    }
    assert.equal(calls, 0);
    assert.equal((await client.enqueue("summarize", good, { key: "structured" })).id, jobId);
    assert.deepEqual(await client.result(jobId, "summarize"), good);
    for (const value of invalid) {
      output = value;
      await assert.rejects(client.result(jobId, "summarize"), { code: "CLIENT.PROTOCOL_ERROR" });
    }
  }
});

test("durable job values reject trailing newline scalars and malformed descriptors without raw TypeError", async () => {
  const fields = { date: { type: "Date", nullable: false }, amount: { type: "Decimal<5,2>", nullable: false } };
  const structured = { ...binding, operations: { summarize: { ...binding.operations.summarize, input: fields, output: fields } } } as any;
  const client = createJobsClient(async () => { throw new Error("invalid request reached transport"); }, structured) as any;
  await assert.rejects(client.enqueue("summarize", { date: "2024-02-29\n", amount: "12.30" }, { key: "date" }), { code: "WIRE.BAD_VALUE" });
  await assert.rejects(client.enqueue("summarize", { date: "2024-02-29", amount: "12.30\n" }, { key: "decimal" }), { code: "WIRE.BAD_VALUE" });
  const malformed = { ...structured, operations: { summarize: { ...structured.operations.summarize, input: { amount: { type: "Decimal<5,2>", nullable: false, range: 4 } } } } };
  const broken = createJobsClient(async () => { throw new Error("invalid request reached transport"); }, malformed) as any;
  await assert.rejects(broken.enqueue("summarize", { amount: "12.30" }, { key: "malformed" }), { code: "WIRE.BAD_VALUE" });
});

test("terminal enqueue replay invalidates cached reads; queued receipts do not", async () => {
  let reads = 0;
  let state = "QUEUED";
  const typedBinding = { ...binding, readDescriptors: { Item: { root: true, maxRows: 10, fields: { label: { type: "Text" } }, traverse: {} } } } as any;
  const client = connectTypedExtensions("http://jobs.invalid", null, typedBinding, async (url) => {
    const path = new URL(String(url)).pathname;
    const result = path === "/session" ? { ok: true, principal: { actorId: null }, remainingMs: null }
      : path === "/read" ? ok({ rows: [{ label: String(++reads) }], deps: ["Item"], maxAgeMs: 60000 })
      : ok({ run: { id: jobId, operation: "summarize", state, attempt: 1 } });
    return new Response(JSON.stringify(result));
  }) as any;
  const query = { read: "Item", select: ["label"] };
  assert.deepEqual((await client.read(query)).rows, [{ label: "1" }]);
  await client.jobs.enqueue("summarize", { text: "hello" }, { key: "same" });
  assert.equal((await client.read(query)).cached, true);
  for (const terminal of ["SUCCEEDED", "FAILED", "CANCELLED"]) {
    state = terminal;
    const previous = reads;
    await client.jobs.enqueue("summarize", { text: "hello" }, { key: "same" });
    assert.equal((await client.read(query)).cached, false);
    assert.equal(reads, previous + 1);
  }
});

test("job status and result reject sync operations and inconsistent status aliases", async () => {
  const mixed = { ...binding, operations: { ...binding.operations,
    sync: { ...binding.operations.summarize, lifetime: "sync" as const } } } as any;
  let run = { id: jobId, operation: "summarize", state: "RUNNING", status: "SUCCEEDED", attempt: 1 };
  let calls = 0;
  const client = createJobsClient(async () => { calls++; return ok({ run }); }, mixed) as any;
  await assert.rejects(client.status(jobId), { code: "CLIENT.PROTOCOL_ERROR" });
  run = { ...run, status: "RUNNING", operation: "sync" };
  await assert.rejects(client.status(jobId), { code: "CLIENT.PROTOCOL_ERROR" });
  await assert.rejects(client.cancel(jobId), { code: "CLIENT.PROTOCOL_ERROR" });
  await assert.rejects(client.result(jobId, "sync"), { code: "CLIENT.NOT_DURABLE" });
  assert.equal(calls, 3);
});

test("event pages cannot exceed the requested count or cursor length", async () => {
  let events = [{ cursor: "1", payload: {} }, { cursor: "2", payload: {} }];
  const client = createJobsClient(async () => ok({ events, cursor: "2" }), binding);
  await assert.rejects(client.events.read("notifications", { limit: 1 }), { code: "CLIENT.PROTOCOL_ERROR" });
  events = [{ cursor: "x".repeat(1025), payload: {} }];
  await assert.rejects(client.events.read("notifications"), { code: "CLIENT.PROTOCOL_ERROR" });
});

test("event and job identifiers reject trailing newline and invalid Unicode before sending", async () => {
  let calls = 0;
  const client = createJobsClient(async () => { calls++; return ok({ events: [], cursor: "ok" }); }, binding);
  await assert.rejects(client.status(jobId + "\n"), { code: "WIRE.BAD_VALUE" });
  for (const [stream, after] of [["notifications\n", "0"], ["notifications", "\ud800"], ["notifications", "😀".repeat(513)]]) {
    await assert.rejects(client.events.read(stream, { after }), { code: "WIRE.BAD_VALUE" });
    await assert.rejects(client.events.watch(stream, { after }).next(), { code: "WIRE.BAD_VALUE" });
  }
  assert.equal(calls, 0);
  assert.deepEqual(await client.events.read("notifications", { after: "😀".repeat(512) }), { events: [], cursor: "ok" });
  const malformed = createJobsClient(async () => ok({ events: [{ cursor: "\ud800", payload: null }], cursor: "ok" }), binding);
  await assert.rejects(malformed.events.read("notifications"), { code: "CLIENT.PROTOCOL_ERROR" });
});


test("job key and delay are bounded by the server contract before transport", async () => {
  let calls = 0;
  const client = createJobsClient(async () => { calls++; return ok(); }, binding);
  for (const options of [{ key: "" }, { key: "😀".repeat(26) }, { key: "a\u200b" }, { key: "valid", delayMs: 86_400_001 }]) {
    await assert.rejects(client.enqueue("summarize", { text: "hello" }, options), { code: "WIRE.BAD_VALUE" });
  }
  assert.equal(calls, 0);
});

test("typed event watch stops buffered delivery on session replacement", async () => {
  const typedBinding = durableBinding;
  const calls: { token: string | null; after: string }[] = [];
  const fetcher: typeof fetch = async (url, init) => {
    const token = new Headers(init?.headers).get("authorization");
    if (String(url).endsWith("/session")) return new Response(JSON.stringify({ ok: true, principal: { actorId: "1" }, remainingMs: 60000 }));
    const after = JSON.parse(String(init?.body)).after;
    calls.push({ token, after });
    const events = [{ cursor: "1", payload: token }, { cursor: "2", payload: token }].filter(event => Number(event.cursor) > Number(after));
    return new Response(JSON.stringify(ok({ events, cursor: "2" })));
  };
  const client = connectTypedExtensions("http://jobs.invalid", "old-token", typedBinding, fetcher);
  assert.ok(client.events);
  const watch = client.events.watch("notifications");
  assert.deepEqual((await watch.next()).value, { cursor: "1", payload: "Bearer old-token" });
  await client.replaceSession("new-token");
  assert.equal((await watch.next()).done, true);
  assert.deepEqual(calls, [{ token: "Bearer old-token", after: "0" }]);
  const reopened = client.events.watch("notifications", { after: "1" });
  assert.deepEqual((await reopened.next()).value, { cursor: "2", payload: "Bearer new-token" });
  await reopened.return();
  assert.deepEqual(calls.at(-1), { token: "Bearer new-token", after: "1" });
});

test("event watch wakes from idle and retry delays on session change", async () => {
  for (const failure of [false, true]) {
    const scope = new AbortController();
    let called!: () => void;
    const entered = new Promise<void>(resolve => { called = resolve; });
    let calls = 0;
    const client = createJobsClient(async () => {
      calls++;
      called();
      if (failure) throw Object.assign(new Error("offline"), { code: "WIRE.DB_UNAVAILABLE" });
      return ok({ events: [], cursor: "0" });
    }, binding, () => scope.signal);
    const watch = client.events.watch("notifications", { intervalMs: 30000 });
    const next = watch.next();
    await entered;
    await new Promise(resolve => setImmediate(resolve));
    scope.abort();
    assert.equal((await next).done, true);
    assert.equal(calls, 1);
  }
});

test("lost enqueue acknowledgement requires an explicit retry with the same key and input", async () => {
  const calls: unknown[] = [];
  const client = createJobsClient(async (route, body) => {
    assert.equal(route, "/jobs/enqueue");
    calls.push(structuredClone(body));
    if (calls.length === 1) throw new TypeError("lost acknowledgement");
    return ok({ run: { id: jobId, operation: "summarize", state: "RUNNING", attempt: 1 } });
  }, binding);
  const input = { text: "hello" };
  const options = { key: "stable-key", delayMs: 50 };
  await assert.rejects(client.enqueue("summarize", input, options), TypeError);
  assert.equal(calls.length, 1);
  assert.deepEqual(await client.enqueue("summarize", input, options), { id: jobId, status: "RUNNING" });
  assert.deepEqual(calls, [
    { operation: "summarize", input, key: "stable-key", delayMs: 50 },
    { operation: "summarize", input, key: "stable-key", delayMs: 50 },
  ]);
});

test("event polling respects explicit stop guidance without retrying or changing cursor", async () => {
  for (const retry of ["never", "check-first", "reauthenticate"]) {
    let calls = 0;
    const client = createJobsClient(async () => {
      calls++;
      return { ok: false, code: "WIRE.DB_UNAVAILABLE", retry, requestId: "trace-event-123" };
    }, binding);
    await assert.rejects(client.events.watch("notifications", { intervalMs: 50 }).next(),
      { code: "WIRE.DB_UNAVAILABLE", retry, requestId: "trace-event-123" });
    assert.equal(calls, 1);
  }
  let calls = 0;
  const terminal = createJobsClient(async () => {
    calls++;
    return { ok: false, code: "WIRE.CURSOR_EXPIRED", retry: "later" };
  }, binding);
  await assert.rejects(terminal.events.watch("notifications", { intervalMs: 50 }).next(), { code: "WIRE.CURSOR_EXPIRED" });
  assert.equal(calls, 1);
});

test("malformed managed success receipts preserve their request ID without retry", async () => {
  for (const [route, fields, invoke] of [
    ["/jobs/status", { run: { id: jobId, operation: "summarize", state: "UNKNOWN", attempt: 0 } }, (c: any) => c.status(jobId)],
    ["/jobs/cancel", { run: { id: "wrong", operation: "summarize", state: "RUNNING", attempt: 0 } }, (c: any) => c.cancel(jobId)],
    ["/jobs/enqueue", { run: null }, (c: any) => c.enqueue("summarize", { text: "hello" }, { key: "stable" })],
    ["/jobs/result", { id: jobId, operation: "summarize", output: { length: 999 } }, (c: any) => c.result(jobId, "summarize")],
    ["/events/read", { events: [], cursor: 3 }, (c: any) => c.events.read("notifications")],
    ["/files/get", { file: { id: "file-1", bucket: "reports", name: "a.txt", mediaType: "text/plain", size: 1 }, base64: "YR==" }, (c: any) => c.files.get("file-1")],
    ["/files/put", { file: null }, (c: any) => c.files.put("reports", "a.txt", new Uint8Array([1]), "text/plain")],
    ["/files/delete", { deleted: false }, (c: any) => c.files.delete("file-1")],
  ] as const) {
    let calls = 0;
    const client = createJobsClient(async actual => {
      calls++;
      assert.equal(actual, route);
      return ok({ ...fields, requestId: "trace-managed-123" });
    }, binding);
    await assert.rejects(invoke(client), { code: "CLIENT.PROTOCOL_ERROR", requestId: "trace-managed-123" });
    assert.equal(calls, 1);
  }
});

test("opaque event pages reject duplicates and rewind before delivering any events", async () => {
  let calls = 0;
  const event = (cursor: string) => ({ cursor, payload: null });
  const pages = [
    { events: [event("start")], cursor: "next" },
    { events: [event("one"), event("one")], cursor: "next" },
    { events: [event("one")], cursor: "start" },
    { events: [event("one"), event("two")], cursor: "one" },
    { events: [event("one"), event("two")], cursor: "opaque:next" },
    { events: [], cursor: "start" },
  ];
  const client = createJobsClient(async () => ok({ ...pages[calls++], requestId: "trace-event-123" }), binding);
  for (let i = 0; i < 4; i++) {
    const watch = client.events.watch("notifications", { after: "start", intervalMs: 50 });
    await assert.rejects(watch.next(), (error: any) => error.code === "CLIENT.PROTOCOL_ERROR" && error.requestId === "trace-event-123");
  }
  assert.equal(calls, 4);
  assert.equal((await client.events.read("notifications", { after: "start" })).cursor, "opaque:next");
  assert.deepEqual(await client.events.read("notifications", { after: "start" }), { events: [], cursor: "start" });
});

test("managed file ids enforce scalar text and upload receipts bind the sent size", async () => {
  let calls = 0;
  const buffer = new ArrayBuffer(2);
  const bytes = new Uint8Array(buffer);
  bytes.set([104, 105]);
  const client = createJobsClient(async (route, body) => {
    calls++;
    if (route === "/files/put") {
      assert.equal((body as any).base64, "aGk=");
      structuredClone(buffer, { transfer: [buffer] });
      return ok({ file: { id: "f1", bucket: "reports", name: "a.txt", mediaType: "text/plain", size: 2 } });
    }
    return ok({ deleted: true });
  }, binding);
  for (const id of ["\ud800", "😀".repeat(257), "a\0b"]) {
    await assert.rejects(client.files.get(id), { code: "WIRE.BAD_VALUE" });
    await assert.rejects(client.files.delete(id), { code: "WIRE.BAD_VALUE" });
  }
  assert.equal(calls, 0);
  assert.equal((await client.files.put("reports", "a.txt", bytes, "text/plain")).size, 2);
  assert.equal(bytes.byteLength, 0);
  assert.equal(await client.files.delete("😀".repeat(256)), true);
});

test("an event iterator created before session replacement never starts under the new session", async () => {
  let calls = 0;
  let scope = new AbortController();
  const client = createJobsClient(async () => { calls++; return ok({ events: [{ cursor: "1", payload: null }], cursor: "1" }); }, binding, () => scope.signal);
  const old = client.events.watch("notifications");
  scope.abort();
  scope = new AbortController();
  assert.deepEqual(await old.next(), { done: true, value: undefined });
  assert.equal(calls, 0);
  const current = client.events.watch("notifications");
  assert.equal((await current.next()).value?.cursor, "1");
  await current.return();
});

test("event watch cancellation stops a pending read even if a custom transport ignores its signal", async () => {
  for (const replace of [false, true]) {
    const scope = new AbortController();
    const caller = new AbortController();
    let entered!: (signal: AbortSignal | undefined) => void;
    const started = new Promise<AbortSignal | undefined>(resolve => { entered = resolve; });
    let release!: (value: unknown) => void;
    const client = createJobsClient(async (_path, _body, signal) => {
      entered(signal);
      return new Promise(resolve => { release = resolve; });
    }, binding, () => scope.signal);
    const watch = client.events.watch("notifications", { signal: caller.signal });
    const next = watch.next();
    const signal = await started;
    (replace ? scope : caller).abort();
    assert.equal(signal?.aborted, true);
    assert.deepEqual(await next, { done: true, value: undefined });
    release(ok({ events: [{ cursor: "1", payload: null }], cursor: "1" }));
  }
});

test("typed event watch passes cancellation through to the actual fetch", async () => {
  const typedBinding = durableBinding;
  let entered!: (signal: AbortSignal | null | undefined) => void;
  const started = new Promise<AbortSignal | null | undefined>(resolve => { entered = resolve; });
  const client = connectTypedExtensions("http://jobs.invalid", "old-token", typedBinding, async (url, init) => {
    if (String(url).endsWith("/session")) return new Response(JSON.stringify({ ok: true, principal: { actorId: "1" }, remainingMs: 60000 }));
    entered(init?.signal);
    return new Promise((_resolve, reject) => {
      init?.signal?.addEventListener("abort", () => reject(init.signal?.reason), { once: true });
    });
  });
  assert.ok(client.events);
  const watch = client.events.watch("notifications");
  const next = watch.next();
  const signal = await started;
  await client.replaceSession("new-token");
  assert.equal(signal?.aborted, true);
  assert.deepEqual(await next, { done: true, value: undefined });
});

test("event watch abort cancels a pending JSON response body", async () => {
  const typedBinding = durableBinding;
  let entered!: () => void;
  const started = new Promise<void>(resolve => { entered = resolve; });
  let cancelled!: () => void;
  const closed = new Promise<void>(resolve => { cancelled = resolve; });
  const client = connectTypedExtensions("http://jobs.invalid", "old-token", typedBinding, async url => {
    if (String(url).endsWith("/session")) return new Response(JSON.stringify({ ok: true, principal: { actorId: "1" }, remainingMs: 60000 }));
    return new Response(new ReadableStream({ pull() { entered(); }, cancel() { cancelled(); } }), { headers: { "content-type": "application/json" } });
  });
  const abort = new AbortController();
  assert.ok(client.events);
  const next = client.events.watch("notifications", { signal: abort.signal }).next();
  await started;
  abort.abort();
  assert.equal((await next).done, true);
  await closed;
});


test("job enqueue rejects malformed options before transport and exact fingerprint is mandatory", async () => {
  let calls = 0;
  const post = async () => { calls++; return ok(); };
  const client = createJobsClient(post,binding);
  for (const options of [null,undefined,[],1]) {
    await assert.rejects(client.enqueue("summarize",{text:"valid"},options as any),{code:"WIRE.BAD_VALUE"});
  }
  assert.throws(()=>createJobsClient(post,{...binding,fingerprint:fingerprint+"\n"}),{code:"CLIENT.PROTOCOL_ERROR"});
  assert.equal(calls,0);
});


test("job snapshots reject non-JSON input before any transport and preserve valid shared values", async () => {
  const structured = structuredBinding;
  let calls=0;
  const client=createJobsClient<StructuredOperations>(async()=>{calls++;return ok({run:{id:jobId,operation:"summarize",state:"QUEUED",attempt:0}});},structured);
  class RecordLike { detail={n:1}; }
  const cycle:any={};cycle.self=cycle;
  for(const input of [new RecordLike(),{detail:()=>1},{detail:undefined},{detail:NaN},{detail:new Date()},{detail:new Map()},{detail:[,1]},{detail:cycle},{detail:{[Symbol("hidden")]:1}},{detail:"\ud800"}]) {
    await assert.rejects(client.enqueue("summarize",input,{key:"snapshot-test"}),{code:"WIRE.BAD_VALUE"});
  }
  assert.equal(calls,0);
  const shared={n:1};
  assert.equal((await client.enqueue("summarize",{detail:{a:shared,b:shared}},{key:"snapshot-test"})).id,jobId);
  assert.equal(calls,1);
});

test("malformed job output never exposes a clone error and retains response diagnostics", async () => {
  const structured = structuredBinding;
  for(const output of [{detail:()=>1},{detail:undefined},{detail:new Date()},{detail:"\ud800"},{detail:{[Symbol("hidden")]:1}},{}]) {
    const client=createJobsClient<StructuredOperations>(async()=>ok({id:jobId,operation:"summarize",output,requestId:"trace-job-123",retry:"check-first"}),structured);
    await assert.rejects(client.result(jobId,"summarize"),(e:any)=>e.code==="CLIENT.PROTOCOL_ERROR" && e.requestId==="trace-job-123" && e.retry==="check-first");
  }
  const good=createJobsClient<StructuredOperations>(async()=>ok({id:jobId,operation:"summarize",output:{detail:{n:1}}}),structured);
  assert.deepEqual(await good.result(jobId,"summarize"),{detail:{n:1}});
});

test("job status refuses malformed diagnostics and contradictory success", async () => {
  const run = { id: jobId, operation: "summarize", state: "SUCCEEDED", attempt: 1 };
  let receipt: Record<string, unknown> = run;
  const client = createJobsClient(async () => ok({ run: receipt, requestId: "job-receipt" }), binding);
  for (const invalid of [
    { ...run, error: "WIRE.COMMIT_UNKNOWN" },
    { ...run, state: "FAILED", error: "" },
    { ...run, state: "FAILED", error: " \t" },
    { ...run, state: "FAILED", error: "bad\0code" },
    { ...run, state: "FAILED", error: "\ud800" },
    { ...run, operation: "" },
  ]) {
    receipt = invalid;
    await assert.rejects(client.status(jobId), (error: any) => error.code === "CLIENT.PROTOCOL_ERROR");
  }
  receipt = { ...run, error: null };
  assert.equal((await client.status(jobId)).status, "SUCCEEDED");
  receipt = { ...run, state: "CANCELLED", error: "WIRE.RETRY_LATER" };
  assert.equal((await client.status(jobId)).error, "WIRE.RETRY_LATER");
});

test("job options and injected event payloads retain strict JSON data boundaries", async () => {
  let accesses = 0;
  let calls = 0;
  const client = createJobsClient(async () => {
    calls++;
    return ok({events:[{cursor:"next",payload:{get value() {accesses++; return 1;}}}],cursor:"next"});
  }, binding);
  await assert.rejects(client.enqueue("summarize", {text:"hello"}, {get key() {accesses++; return "k";}}), {code:"WIRE.BAD_VALUE"});
  await assert.rejects(client.events.read("notifications", {get limit() {accesses++; return 10;}}), {code:"WIRE.BAD_VALUE"});
  assert.equal(calls, 0);
  await assert.rejects(client.events.read("notifications"), {code:"CLIENT.PROTOCOL_ERROR"});
  assert.equal(calls, 1);
  assert.equal(accesses, 0);
});

test("managed receipt fields and nested metadata refuse accessors before reading", async () => {
  let reads = 0;
  const accessor = () => { reads++; throw Error("unexpected getter"); };
  const run = { id: jobId, operation: "summarize", state: "RUNNING", attempt: 1 };
  const file = { id: "file-1", bucket: "reports", name: "a.txt", mediaType: "text/plain", size: 1 };
  const cases: Array<[Record<string, unknown>, (client: any) => Promise<unknown>]> = [
    [Object.defineProperty(ok(), "run", { enumerable: true, get: accessor }), c => c.status(jobId)],
    [ok({run: Object.defineProperty({...run}, "id", { enumerable: true, get: accessor })}), c => c.cancel(jobId)],
    [ok({run: Object.defineProperty({...run}, "operation", { enumerable: true, get: accessor })}), c => c.enqueue("summarize", {text:"hello"}, {key:"receipt"})],
    [Object.defineProperty(ok({cursor:"next"}), "events", { enumerable: true, get: accessor }), c => c.events.read("notifications")],
    [Object.defineProperty(ok({id:jobId,operation:"summarize"}), "output", { enumerable: true, get: accessor }), c => c.result(jobId,"summarize")],
    [ok({file: Object.defineProperty({...file}, "size", { enumerable: true, get: accessor })}), c => c.files.put("reports","a.txt",new Uint8Array([1]),"text/plain")],
    [Object.defineProperty(ok({file}), "base64", { enumerable: true, get: accessor }), c => c.files.get("file-1")],
  ];
  for (const [reply, invoke] of cases) {
    reply.requestId = "trace-receipt-123";
    const client = createJobsClient(async () => reply, binding);
    await assert.rejects(invoke(client), {code:"CLIENT.PROTOCOL_ERROR",requestId:"trace-receipt-123"});
  }
  assert.equal(reads, 0);
});

test("managed envelope and remaining receipt scalars reject accessors and inherited values", async () => {
  let reads = 0;
  const id = "trace-envelope-123";
  const accessor = () => { reads++; throw Error("unexpected getter"); };
  const withGetter = (body: Record<string, unknown>, key: string) =>
    Object.defineProperty(body, key, {enumerable:true,get:accessor});
  const good = {ok:true,contractFingerprint:fingerprint,requestId:id};
  const cases: Array<[Record<string,unknown>, (client:any)=>Promise<unknown>, string]> = [
    [withGetter({...good},"ok"), c=>c.status(jobId), "CLIENT.PROTOCOL_ERROR"],
    [withGetter({...good},"contractFingerprint"), c=>c.status(jobId), "WIRE.CONTRACT_MISMATCH"],
    [withGetter({ok:false,requestId:id},"code"), c=>c.status(jobId), "CLIENT.PROTOCOL_ERROR"],
    [withGetter({ok:false,code:"WIRE.NOT_FOUND",requestId:id},"msg"), c=>c.status(jobId), "WIRE.NOT_FOUND"],
    [Object.assign(Object.create(good), {requestId:id}), c=>c.status(jobId), "CLIENT.PROTOCOL_ERROR"],
    [withGetter({...good,events:[]},"cursor"), c=>c.events.read("notifications"), "CLIENT.PROTOCOL_ERROR"],
    [withGetter({...good,operation:"summarize",output:{length:1}},"id"), c=>c.result(jobId,"summarize"), "CLIENT.PROTOCOL_ERROR"],
    [withGetter({...good,id:jobId,output:{length:1}},"operation"), c=>c.result(jobId,"summarize"), "CLIENT.PROTOCOL_ERROR"],
    [withGetter({...good},"deleted"), c=>c.files.delete("f1"), "CLIENT.PROTOCOL_ERROR"],
  ];
  for (const [reply, invoke, code] of cases) {
    const client = createJobsClient(async()=>reply,binding);
    await assert.rejects(invoke(client),{code,requestId:id});
  }
  assert.equal(reads,0);
});

// A valid JSON prefix is not a complete fixed-length HTTP response. Use
// the default fetch transport, not an injected Response, against loopback.
test("real HTTP incomplete fixed-length event and write receipts fail closed", { timeout: 10000 }, async () => {
  const { createServer } = await import("node:http");
  const { connect } = await import("./transport.ts");
  const events: string[] = [];
  const writes: string[] = [];
  const eventReply = (cursor: string) => ok({events: [{cursor, payload: {n: 1}}], cursor});
  let mode: "short" | "fixed" | "chunked" | "eof" = "short";
  const server = createServer(async (req, res) => {
    let raw = "";
    for await (const chunk of req) raw += chunk;
    const input = JSON.parse(raw);
    let content: unknown;
    const route = req.url;
    if (route === "/session") content = {ok: true, principal: {actorId: "42"}, remainingMs: 10000};
    else if (route === "/events/read") {
      events.push(input.after);
      content = eventReply(mode === "short" ? "poison" : "confirmed");
    } else if (route === "/apply") {
      writes.push(raw);
      content = ok({changed: [1], unchanged: [], tags: [], replayed: mode !== "short"});
    } else { res.writeHead(404).end(); return; }
    const body = JSON.stringify(content);
    res.setHeader("content-type", "application/json");
    res.setHeader("x-request-id", "req_synthetic_framing");
    res.setHeader("connection", "close");
    if (route === "/session" || mode === "fixed" || mode === "short") {
      res.setHeader("content-length", Buffer.byteLength(body) + (route !== "/session" && mode === "short" ? 17 : 0));
    } else if (mode === "chunked") {
      res.setHeader("transfer-encoding", "chunked");
    } else {
      res.useChunkedEncodingByDefault = false;
    }
    res.flushHeaders();
    res.end(body);
  });
  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const address = server.address();
  assert.ok(address && typeof address === "object");
  try {
    const raw = connect("http://127.0.0.1:" + address.port, "fixture-token", undefined, {contractFingerprint: fingerprint});
    const client = createJobsClient(raw.callManaged, binding, raw.eventScope);
    await assert.rejects(client.events.read("notifications", {after: "checkpoint"}), {code: "CLIENT.NETWORK_ERROR", requestId: "req_synthetic_framing"});
    assert.deepEqual(events, ["checkpoint"]);
    const request = {apply: "MemberAlarm.read", target: {ids: [1]}};
    await assert.rejects(raw.apply(request, {key: "framing-key", retries: 0}), {code: "CLIENT.WRITE_UNSETTLED", requestId: "req_synthetic_framing"});
    assert.deepEqual(raw.pending(), ["framing-key"]);
    mode = "fixed";
    const recovered = await raw.retryPending();
    assert.equal(recovered.length, 1);
    assert.equal(recovered[0].ok, true);
    assert.deepEqual(raw.pending(), []);
    assert.equal(writes.length, 2);
    assert.equal(writes[0], writes[1]);
    for (const framing of ["fixed", "chunked", "eof"] as const) {
      mode = framing;
      const page = await client.events.read("notifications", {after: "checkpoint"});
      assert.equal(page.cursor, "confirmed");
      assert.equal(page.events[0].cursor, "confirmed");
    }
    assert.deepEqual(events, Array(4).fill("checkpoint"));
    mode = "short";
    const watch = client.events.watch("notifications", {after: "checkpoint", intervalMs: 50});
    const pending = watch.next();
    // Wait for the first request to be observed, then return a normal frame on
    // retry. No partial event/cursor from the first reply may be delivered.
    const deadline = Date.now() + 3000;
    while (events.length < 5 && Date.now() < deadline) await new Promise(resolve => setTimeout(resolve, 5));
    assert.equal(events.length, 5);
    mode = "fixed";
    assert.deepEqual(await pending, {done: false, value: {cursor: "confirmed", payload: {n: 1}}});
    assert.deepEqual(events.slice(4), ["checkpoint", "checkpoint"]);
    await watch.return();
  } finally {
    server.closeAllConnections();
    await new Promise<void>((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
  }
});

// Use the default product HTTP transport. The server fixture enforces the
// native 767 KiB wire limit and acknowledges the actual decoded body.
test("real product managed-file uploads use bounded intrinsic bytes, not shadowed properties", { timeout: 20000 }, async (t) => {
  const { createServer } = await import("node:http");
  const { connect } = await import("../../../product/sdk/index.ts");
  const max = 768 * 1024 - 1024;
  const requestId = "req_file_upload_bound";
  const uploads: { body: Record<string, any>; size: number; auth: unknown; contract: unknown; sdk: unknown; method: unknown }[] = [];
  const downloads: { body: unknown; auth: unknown; contract: unknown; sdk: unknown }[] = [];
  const server = createServer(async (req, res) => {
    let raw = "";
    for await (const chunk of req) raw += chunk;
    const body = JSON.parse(raw);
    let reply: unknown;
    if (req.url === "/session") reply = { ok: true, principal: { actorId: "42" }, remainingMs: 60000 };
    else if (req.url === "/files/put") {
      const size = Buffer.from(body.base64, "base64").length;
      uploads.push({body, size, auth: req.headers.authorization, contract: req.headers["x-aip-contract"],
        sdk: req.headers["x-aip-sdk"], method: req.method});
      reply = size > max
        ? { ok: false, code: "WIRE.PAYLOAD_TOO_LARGE", requestId }
        : ok({ file: { id: jobId, bucket: body.bucket, name: body.name, mediaType: body.mediaType, size } });
    } else if (req.url === "/files/get") {
      downloads.push({ body, auth: req.headers.authorization, contract: req.headers["x-aip-contract"], sdk: req.headers["x-aip-sdk"] });
      reply = ok({ file: { id: jobId, bucket: "reports", name: "sample.bin", mediaType: "application/octet-stream", size: 4 }, base64: "AQIDBA==" });
    } else { res.writeHead(404).end(); return; }
    const payload = JSON.stringify(reply);
    res.writeHead(200, { "content-type": "application/json", "content-length": Buffer.byteLength(payload),
      "x-request-id": requestId, connection: "close" });
    res.end(payload);
  });
  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const address = server.address();
  assert.ok(address && typeof address === "object");
  const client = connect("http://127.0.0.1:" + address.port, "fixture-token", durableBinding);
  const files = client.files;
  assert.ok(files);
  try {
    await t.test("actual oversized input cannot evade the preflight with a shadow byteLength", async () => {
      const large = new Uint8Array(max + 1);
      Object.defineProperty(large, "byteLength", { value: 1 });
      const before = uploads.length;
      await assert.rejects(files.put("reports", "large.bin", large, "application/octet-stream"), { code: "WIRE.BAD_VALUE" });
      assert.equal(uploads.length, before, "the oversized bytes must never reach the HTTP server");
    });
    await t.test("caller-controlled subarray and byteLength accessors cannot substitute or hide the actual bytes", async () => {
      const view = new Uint8Array([1, 2]);
      let callbacks = 0;
      Object.defineProperty(view, "subarray", { value: () => { callbacks++; return new Uint8Array([9, 9]); } });
      Object.defineProperty(view, "byteLength", { get: () => { callbacks++; return 2; } });
      const receipt = await files.put("reports", "actual.bin", view, "application/octet-stream");
      assert.equal(receipt.size, 2);
      assert.deepEqual({ callbacks, base64: uploads.at(-1)?.body.base64 }, { callbacks: 0, base64: "AQI=" });
    });
    await t.test("detached input fails closed rather than uploading an empty file", async () => {
      const detached = new Uint8Array(2);
      structuredClone(detached.buffer, { transfer: [detached.buffer] });
      const before = uploads.length;
      await assert.rejects(files.put("reports", "detached.bin", detached, "application/octet-stream"), { code: "WIRE.BAD_VALUE" });
      assert.equal(uploads.length, before);
    });
    await t.test("out-of-bounds resizable-buffer view fails closed rather than uploading an empty file", async () => {
      const resizable = new ArrayBuffer(4, { maxByteLength: 8 });
      const view = new Uint8Array(resizable, 2, 2);
      resizable.resize(1);
      const before = uploads.length;
      await assert.rejects(files.put("reports", "out-of-bounds.bin", view, "application/octet-stream"), { code: "WIRE.BAD_VALUE" });
      assert.equal(uploads.length, before);
    });
    await t.test("valid empty, offset, Buffer and exact native sized uploads keep the wire contract", async () => {
      for (const [name, data, expected] of [
        ["empty.bin", new Uint8Array(0), ""],
        ["offset.bin", new Uint8Array(new Uint8Array([8, 1, 2, 8]).buffer, 1, 2), "AQI="],
        ["buffer.bin", Buffer.from([3, 4]), "AwQ="],
        ["max.bin", new Uint8Array(max).fill(127), Buffer.alloc(max, 127).toString("base64")],
      ] as const) {
        const receipt = await files.put("reports", name, data, "application/octet-stream");
        assert.deepEqual(receipt, { id: jobId, bucket: "reports", name, mediaType: "application/octet-stream", size: data.byteLength });
        assert.ok(Object.isFrozen(receipt));
        const sent = uploads.at(-1)!;
        assert.deepEqual(sent.body, {bucket: "reports", name, mediaType: "application/octet-stream", base64: expected});
        assert.equal(sent.size, data.byteLength);
      }
      for (const sent of uploads) {
        assert.equal(sent.auth, "Bearer fixture-token");
        assert.equal(sent.contract, fingerprint);
        assert.match(String(sent.sdk), /^typescript\//);
        assert.equal(sent.method, "POST");
      }
    });
    await t.test("real downloads return independent native bytes and frozen metadata", async () => {
      const first = await files.get(jobId);
      const native: Uint8Array = first.bytes;
      assert.ok(native instanceof Uint8Array);
      assert.ok(Object.isFrozen(first));
      assert.deepEqual([...native], [1, 2, 3, 4]);
      assert.deepEqual([...native.slice(1, 3)], [2, 3]);
      native.set([9, 8], 1);
      assert.deepEqual([...first.bytes], [1, 9, 8, 4]);
      const second = await files.get(jobId);
      assert.deepEqual([...second.bytes], [1, 2, 3, 4]);
      assert.notEqual(first.bytes.buffer, second.bytes.buffer);
      assert.equal(second.size, 4);
      assert.deepEqual(downloads.map(request => request.body), [{ id: jobId }, { id: jobId }]);
      for (const request of downloads) {
        assert.equal(request.auth, "Bearer fixture-token");
        assert.equal(request.contract, fingerprint);
        assert.match(String(request.sdk), /^typescript\//);
      }
    });
  } finally {
    server.closeAllConnections();
    await new Promise<void>((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
  }
});

test("malformed nonterminal job mutation receipt invalidates the same session's cached reads", async () => {
  const typedBinding = { ...binding, readDescriptors: { Item: { root: true, maxRows: 10, fields: { label: { type: "Text" } }, traverse: {} } } } as any;
  const query = { read: "Item", select: ["label"] };
  for (const route of ["/jobs/enqueue", "/jobs/cancel"]) {
    for (const change of [{ id: "bad-id" }, { operation: "other" }, { attempt: -1 },
      { state: "RUNNING" }, { state: "CANCEL_REQUESTED" }, { state: "FAILED", error: "WIRE.EFFECT_UNKNOWN" },
      { state: "SUCCEEDED" }, {}]) {
      let reads = 0, mutations = 0;
      const client = connectTypedExtensions("http://jobs.invalid", null, typedBinding, async url => {
        const path = new URL(String(url)).pathname;
        if (path === "/session") return new Response(JSON.stringify({ ok: true, principal: { actorId: null }, remainingMs: null }));
        if (path === "/read") return new Response(JSON.stringify(ok({ rows: [{ label: String(++reads) }], deps: ["Item"], maxAgeMs: 60000 })));
        assert.equal(path, route);
        mutations++;
        return new Response(JSON.stringify(ok({ run: { id: jobId, operation: "summarize", state: "QUEUED", attempt: 0, ...change } })));
      }) as any;
      await client.read(query);
      assert.equal((await client.read(query)).cached, true);
      const pending = route === "/jobs/enqueue" ? client.jobs.enqueue("summarize", { text: "hello" }, { key: "same" }) : client.jobs.cancel(jobId);
      const invalid = ["id", "operation", "attempt"].some(key => Object.hasOwn(change, key));
      if (invalid) await assert.rejects(pending, { code: "CLIENT.PROTOCOL_ERROR" });
      else {
        const receipt = await pending;
        if (change.error) assert.equal(receipt.error, change.error);
      }
      const expectedCached = !invalid && !["FAILED", "SUCCEEDED"].includes(change.state ?? "");
      assert.equal((await client.read(query)).cached, expectedCached, JSON.stringify({ route, change }));
      assert.equal(reads, expectedCached ? 1 : 2);
      assert.equal(mutations, 1);
    }
  }
});

test("job mutation preflight and late old-session receipt leave the current read cache alone", async () => {
  const typedBinding = { ...binding, readDescriptors: { Item: { root: true, maxRows: 10, fields: { label: { type: "Text" } }, traverse: {} } } } as any;
  const query = { read: "Item", select: ["label"] };
  for (const route of ["/jobs/enqueue", "/jobs/cancel"]) {
    let reads = 0, mutations = 0;
    let release!: (response: Response) => void;
    const client = connectTypedExtensions("http://jobs.invalid", "old-token", typedBinding, async (url, init) => {
      const path = new URL(String(url)).pathname;
      if (path === "/session") {
        const token = new Headers(init?.headers).get("authorization");
        return new Response(JSON.stringify({ ok: true, principal: { actorId: token === "Bearer different-actor" ? "2" : "1" }, remainingMs: 60000 }));
      }
      if (path === "/read") return new Response(JSON.stringify(ok({ rows: [{ label: String(++reads) }], deps: ["Item"], maxAgeMs: 60000 })));
      assert.equal(path, route);
      mutations++;
      return new Promise(resolve => { release = resolve; });
    }) as any;
    assert.equal(client.invalidateMutationReceipt, undefined);
    await client.read(query);
    const bad = route === "/jobs/enqueue" ? client.jobs.enqueue("summarize", { text: "" }, { key: "same" }) : client.jobs.cancel("bad-id");
    await assert.rejects(bad, { code: "WIRE.BAD_VALUE" });
    assert.equal(mutations, 0);
    assert.equal((await client.read(query)).cached, true);
    await assert.rejects(client.replaceSession("different-actor"), { code: "CLIENT.SCOPE_CONFLICT" });
    const pending = route === "/jobs/enqueue" ? client.jobs.enqueue("summarize", { text: "hello" }, { key: "same" }) : client.jobs.cancel(jobId);
    const rejected = assert.rejects(pending);
    while (!release) await new Promise(resolve => setImmediate(resolve));
    await client.replaceSession("new-token");
    await client.read(query);
    assert.equal((await client.read(query)).cached, true);
    release(new Response(JSON.stringify(ok({ run: { id: "bad-id", operation: "summarize", state: "QUEUED", attempt: 0 } }))));
    await rejected;
    assert.equal((await client.read(query)).cached, true);
    assert.equal(reads, 2);
    assert.equal(mutations, 1);
  }
});

test("only malformed cache-preserving job states call the extra receipt invalidation hook", async () => {
  for (const route of ["/jobs/enqueue", "/jobs/cancel"]) {
    for (const [change, expected] of [
      [{ state: "QUEUED" }, 1], [{ state: "RUNNING" }, 1], [{ state: "CANCEL_REQUESTED" }, 1],
      [{ state: "FAILED" }, 0], [{ state: "SUCCEEDED" }, 0], [{ state: "CANCELLED" }, 0],
      [{ state: "UNRECOGNIZED" }, 0], [{ state: "RUNNING", status: "SUCCEEDED" }, 0],
    ] as const) {
      let calls = 0, invalidations = 0;
      const client = createJobsClient(async path => {
        assert.equal(path, route);
        calls++;
        return ok({ run: { id: "bad-id", operation: "summarize", attempt: 0, ...change } });
      }, binding, () => new AbortController().signal, () => { invalidations++; });
      await assert.rejects(route === "/jobs/enqueue" ? client.enqueue("summarize", { text: "hello" }, { key: "same" }) : client.cancel(jobId), { code: "CLIENT.PROTOCOL_ERROR" });
      assert.equal(invalidations, expected);
      assert.equal(calls, 1);
    }
  }
  const controller = new AbortController();
  let invalidations = 0;
  const client = createJobsClient(async () => {
    controller.abort();
    return ok({ run: { id: "bad-id", operation: "summarize", state: "QUEUED", attempt: 0 } });
  }, binding, () => controller.signal, () => { invalidations++; });
  await assert.rejects(client.enqueue("summarize", { text: "hello" }, { key: "same" }), { code: "CLIENT.PROTOCOL_ERROR" });
  assert.equal(invalidations, 0);
});

test("signal sends one scalar payload under an idempotency key and checks the receipt", async () => {
  const calls: unknown[][] = [];
  const client = createJobsClient(async (route, body) => {
    calls.push([route, body]);
    return ok({ accepted: true, replayed: calls.length > 1 });
  }, binding);
  const payload = { approved: true, note: "ok", count: 2, none: null };
  const first = await client.signal(jobId, "approve", payload, { key: "sig-1" });
  (payload as any).approved = false;
  const again = await client.signal(jobId, "approve", { approved: true, note: "ok", count: 2, none: null }, { key: "sig-1" });
  assert.deepEqual(calls[0], ["/jobs/signal", { id: jobId, signal: "approve", key: "sig-1", payload: { approved: true, note: "ok", count: 2, none: null } }]);
  assert.deepEqual(first, { accepted: true, replayed: false });
  assert.deepEqual(again, { accepted: true, replayed: true });
  assert.ok(Object.isFrozen(first));
});

test("signal rejects a malformed id, name, key or payload before the transport and a malformed receipt after it", async () => {
  let calls = 0;
  const client = createJobsClient(async () => { calls++; return ok({ accepted: true }); }, binding);
  const bad = (cause: unknown) => (error: any) => error.code === cause;
  await assert.rejects(client.signal("nope", "approve", {}, { key: "k" }), bad("WIRE.BAD_VALUE"));
  await assert.rejects(client.signal(jobId, "bad name", {}, { key: "k" }), bad("WIRE.BAD_VALUE"));
  await assert.rejects(client.signal(jobId, "approve", {}, { key: "" }), bad("WIRE.BAD_VALUE"));
  await assert.rejects(client.signal(jobId, "approve", { nested: { a: 1 } } as any, { key: "k" }), bad("WIRE.BAD_VALUE"));
  await assert.rejects(client.signal(jobId, "approve", [] as any, { key: "k" }), bad("WIRE.BAD_VALUE"));
  assert.equal(calls, 0);
  await assert.rejects(client.signal(jobId, "approve", { approved: true }, { key: "k" }), bad("CLIENT.PROTOCOL_ERROR"));
  assert.equal(calls, 1);
});

test("signal surfaces the server refusal code unchanged", async () => {
  const client = createJobsClient(async () => ({ ok: false, code: "WIRE.NOT_FOUND" }), binding);
  await assert.rejects(client.signal(jobId, "approve", { approved: true }, { key: "k" }), { code: "WIRE.NOT_FOUND" });
});

/** Compile-time consumer contract; not invoked during runtime tests. */
async function typedConsumerContract(): Promise<void> {
  const client = connectProduct("http://jobs.invalid", "fixture-token", durableBinding);
  // @ts-expect-error managed surfaces are optional until the consumer checks them.
  await client.jobs.enqueue("summarize", { text: "hello" }, { key: "consumer" });
  const { jobs, events, files } = client;
  assert.ok(jobs && events && files);
  const job = await jobs.enqueue("summarize", { text: "hello" }, { key: "consumer" });
  const output = await jobs.result(job.id, "summarize");
  const count: number = output.length;
  assert.equal(typeof count, "number");
  // @ts-expect-error generated operation name is not arbitrary.
  await jobs.enqueue("notDeclared", { text: "hello" }, { key: "consumer" });
  // @ts-expect-error generated input keeps its declared text type.
  await jobs.enqueue("summarize", { text: 123 }, { key: "consumer" });
  // @ts-expect-error typed operation results remain read-only.
  output.length = 3;
  const file = await files.get("sample-file");
  const bytes: Uint8Array = file.bytes;
  const copy = bytes.slice();
  bytes.set(copy);
  assert.equal([...file.bytes].length, file.size);
  // @ts-expect-error metadata property remains immutable.
  file.name = "changed";
}

test("managed job and event options reject explicit null and invalid live options before dispatch", async () => {
  let calls = 0;
  let getters = 0;
  const client = createJobsClient(async (route) => {
    calls++;
    return route === "/events/read" ? ok({ events: [{ cursor: "1", payload: {} }], cursor: "1" })
      : ok({ run: { id: jobId, operation: "summarize", state: "SUCCEEDED", attempt: 1 } });
  }, binding);
  for (const options of [
    { timeoutMs: null }, { intervalMs: null }, { signal: null }, { signal: {} },
    new Date(), Object.create({ timeoutMs: 0 }),
    { get timeoutMs() { getters++; return 0; } },
    { get signal() { getters++; return new AbortController().signal; } },
  ]) {
    await assert.rejects(client.wait(jobId, options as any), { code: "WIRE.BAD_VALUE" });
  }
  await assert.rejects(client.enqueue("summarize", { text: "hello" }, { key: "valid", delayMs: null } as any), { code: "WIRE.BAD_VALUE" });
  for (const options of [{ after: null }, { limit: null }]) {
    await assert.rejects(client.events.read("notifications", options as any), { code: "WIRE.BAD_VALUE" });
  }
  for (const options of [{ after: null }, { intervalMs: null }, { signal: null }, { signal: {} }]) {
    await assert.rejects(client.events.watch("notifications", options as any).next(), { code: "WIRE.BAD_VALUE" });
  }
  assert.equal(getters, 0);
  assert.equal(calls, 0);
  assert.equal((await client.wait(jobId, { timeoutMs: 0 })).status, "SUCCEEDED");
  assert.equal(calls, 1);
});

test("managed polling preserves cancellation and result with fresh transport races", async () => {
  const controller = new AbortController();
  let calls = 0;
  const client = createJobsClient(async (route, body, signal) => {
    assert.equal(route, "/jobs/status");
    assert.deepEqual(body, { id: jobId });
    assert.ok(signal);
    if (++calls === 4) {
      controller.abort(new Error("stop after active receipts"));
      return new Promise(() => {});
    }
    return ok({ run: { id: jobId, operation: "summarize", state: "RUNNING", attempt: 1 } });
  }, binding);
  await assert.rejects(client.wait(jobId, { timeoutMs: 1000, intervalMs: 1, signal: controller.signal }), { message: "stop after active receipts" });
  assert.equal(calls, 4);
});
