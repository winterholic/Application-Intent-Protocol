import { test } from "node:test";
import assert from "node:assert/strict";
import { connect } from "../../sdk/transport/transport.ts";

// A read is cached for the server's maxAgeMs and the client's own writes invalidate it by tag. A durable job writes on the server
// where the client cannot know the tags, so a job that has finished must not leave the stale read behind.
const fingerprint = "c".repeat(64);
const query = { read: "VideoRequest", select: ["id"] };
const reply = (body: unknown) => new Response(JSON.stringify(body));

function clientWith(terminal: "SUCCEEDED" | "FAILED" | "RUNNING" = "SUCCEEDED") {
  const reads: number[] = [];
  const fetchImpl: typeof fetch = async (url) => {
    const path = new URL(String(url)).pathname;
    if (path === "/session") return reply({ ok: true, principal: { actorId: "1" }, remainingMs: 60_000 });
    if (path === "/read") {
      reads.push(reads.length);
      return reply({ ok: true, contractFingerprint: fingerprint, rows: [reads.length], deps: ["VideoRequest"], maxAgeMs: 60_000 });
    }
    if (path === "/jobs/status") return reply({ ok: true, contractFingerprint: fingerprint, run: { id: "9d05f3a0-29ef-4efc-9000-4c5e3f3eb10d", operation: "approve", state: terminal, attempt: 1 } });
    if (path === "/jobs/result") return reply({ ok: true, contractFingerprint: fingerprint, id: "9d05f3a0-29ef-4efc-9000-4c5e3f3eb10d", operation: "approve", output: {} });
    return reply({ ok: false, code: "WIRE.NOT_EXPOSED" });
  };
  const client = connect("http://spike.invalid", "token", fetchImpl, { contractFingerprint: fingerprint });
  return { client, reads };
}

test("a read is cached until a job reaches a terminal state, then it is read again", async () => {
  const { client, reads } = clientWith("SUCCEEDED");
  await client.read(query);
  await client.read(query);
  assert.equal(reads.length, 1, "within maxAgeMs the second read is served from the cache");
  await client.callManaged("/jobs/status", { id: "9d05f3a0-29ef-4efc-9000-4c5e3f3eb10d" });
  const fresh = await client.read(query);
  assert.equal(reads.length, 2, "the finished job made the cached read stale");
  assert.deepEqual(fresh.rows, [2]);
});

test("fetching a job result also drops cached reads", async () => {
  const { client, reads } = clientWith("SUCCEEDED");
  await client.read(query);
  await client.callManaged("/jobs/result", { id: "9d05f3a0-29ef-4efc-9000-4c5e3f3eb10d" });
  await client.read(query);
  assert.equal(reads.length, 2);
});

test("a job that is still running leaves the cache alone", async () => {
  const { client, reads } = clientWith("RUNNING");
  await client.read(query);
  await client.callManaged("/jobs/status", { id: "9d05f3a0-29ef-4efc-9000-4c5e3f3eb10d" });
  await client.read(query);
  assert.equal(reads.length, 1);
});

test("a failed job may have written before it failed, so it drops cached reads too", async () => {
  const { client, reads } = clientWith("FAILED");
  await client.read(query);
  await client.callManaged("/jobs/status", { id: "9d05f3a0-29ef-4efc-9000-4c5e3f3eb10d" });
  await client.read(query);
  assert.equal(reads.length, 2);
});

test("uncertain job mutation replies invalidate cached reads without automatic retry", async () => {
  const id = "9d05f3a0-29ef-4efc-9000-4c5e3f3eb10d";
  for (const route of ["/jobs/enqueue", "/jobs/cancel"]) {
    for (const fault of ["network", "unknown", "malformed", "unknown-state", "conflicting-state", "object-state"]) {
      let reads = 0;
      let mutations = 0;
      const client = connect("http://spike.invalid", "token", async (url) => {
        const path = new URL(String(url)).pathname;
        if (path === "/session") return reply({ ok: true, principal: { actorId: "1" }, remainingMs: 60_000 });
        if (path === "/read") return reply({ ok: true, contractFingerprint: fingerprint, rows: [++reads], deps: ["VideoRequest"], maxAgeMs: 60_000 });
        assert.equal(path, route);
        mutations++;
        if (fault === "network") throw new TypeError("lost acknowledgement");
        if (fault === "unknown") return reply({ ok: false, code: "WIRE.COMMIT_UNKNOWN" });
        if (fault === "malformed") return reply({ ok: "yes" });
        const run = fault === "object-state" ? { id, state: { toString: null } } : fault === "unknown-state" ? { id, state: "UNRECOGNIZED" } : { id, state: "RUNNING", status: "SUCCEEDED" };
        return reply({ ok: true, contractFingerprint: fingerprint, run });
      }, { contractFingerprint: fingerprint });
      await client.read(query);
      await client.read(query);
      assert.equal(reads, 1);
      const pending = client.callManaged(route, route === "/jobs/enqueue" ? { operation: "approve", input: {}, key: "stable-key" } : { id });
      if (["network", "unknown", "malformed"].includes(fault)) await assert.rejects(pending);
      else await pending; // the typed layer validates the receipt; the raw transport must still invalidate
      assert.equal(mutations, 1, "mutation must not be automatically repeated");
      assert.deepEqual((await client.read(query)).rows, [2]);
    }
  }
});

test("successful queued job admission does not discard a valid read cache", async () => {
  let reads = 0;
  const client = connect("http://spike.invalid", "token", async (url) => {
    const path = new URL(String(url)).pathname;
    if (path === "/session") return reply({ ok: true, principal: { actorId: "1" }, remainingMs: 60_000 });
    if (path === "/read") return reply({ ok: true, contractFingerprint: fingerprint, rows: [++reads], deps: ["VideoRequest"], maxAgeMs: 60_000 });
    return reply({ ok: true, contractFingerprint: fingerprint, run: { id: "9d05f3a0-29ef-4efc-9000-4c5e3f3eb10d", operation: "approve", state: "QUEUED", attempt: 0 } });
  }, { contractFingerprint: fingerprint });
  await client.read(query);
  await client.callManaged("/jobs/enqueue", { operation: "approve", input: {}, key: "stable-key" });
  await client.read(query);
  assert.equal(reads, 1);
});
