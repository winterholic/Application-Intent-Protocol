// Offline CLI + loopback HTTP + actual TS/Python SDK failure-envelope parity.
// The loopback responder supplies registry entries, not a product authorization
// decision or evidence a code is legal on this route.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { createServer } from "node:http";
import { once } from "node:events";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { connect, WriteUnsettled } from "../../spikes/spike-v6-transport/client/transport.ts";

const root = resolve(import.meta.dirname, "../..");
const binary = resolve(root, process.env.CARGO_TARGET_DIR || "target", "debug/aip");
const env = Object.fromEntries(["PATH", "HOME", "TMPDIR", "LANG", "SystemRoot"].filter(key => process.env[key] !== undefined).map(key => [key, process.env[key]]));
const fp = "a".repeat(64), token = "synthetic-token";
const guidance = new Set(["never", "later", "check-first", "reauthenticate"]);

function cli(...args) {
  const result = spawnSync(binary, args, { cwd: root, env, encoding: "utf8", timeout: 30_000, maxBuffer: 4 * 1024 * 1024 });
  assert.ifError(result.error);
  assert.equal(result.signal, null);
  assert.equal(result.status, 0, args.join(" "));
  assert.equal(result.stderr, "");
  return JSON.parse(result.stdout);
}

function registry() {
  const entries = cli("diagnostics", "--area", "wire", "--json");
  assert.ok(Array.isArray(entries) && entries.length > 0);
  const byCode = new Map();
  for (const entry of entries) {
    assert.match(entry.code, /^WIRE\.[A-Z][A-Z0-9_]*$/);
    assert.equal(entry.area, "wire");
    assert.equal(entry.kind, "wire");
    assert.ok(["request", "authentication", "authorization", "contract", "limit", "availability", "outcome", "server"].includes(entry.class), entry.code);
    assert.ok(guidance.has(entry.retry), entry.code);
    assert.equal(byCode.has(entry.code), false, entry.code);
    byCode.set(entry.code, entry);
  }
  assert.deepEqual(new Set(entries.map(x => x.retry)), guidance);
  return byCode;
}

const anchors = {
  "WIRE.UNAUTHENTICATED": ["authentication", "reauthenticate"],
  "WIRE.ACCESS_DENIED": ["authorization", "never"],
  "WIRE.CONTRACT_MISMATCH": ["contract", "never"],
  "WIRE.COMMIT_UNKNOWN": ["outcome", "check-first"],
  "WIRE.BULK_LIMIT": ["limit", "never"],
};

test("CLI wire registry listing and explain agree on security and outcome anchors", () => {
  const byCode = registry();
  for (const [code, [kind, retry]] of Object.entries(anchors)) {
    const entry = byCode.get(code);
    assert.ok(entry, code);
    assert.deepEqual([entry.class, entry.retry], [kind, retry], code);
    assert.deepEqual(cli("explain-code", code, "--json"), entry);
  }
  const unsettled = cli("explain-code", "CLIENT.WRITE_UNSETTLED", "--json");
  assert.equal(unsettled.area, "client");
  assert.equal(unsettled.retry, byCode.get("WIRE.COMMIT_UNKNOWN").retry);
});

function python(base, cases, writes) {
  // Use the real default urllib transport, not a Python fake. No caller
  // credentials, proxy configuration, Python site packages or startup scripts.
  const child = spawn("python3", ["-I", join(root, "product/tests/failure_contract_parity_probe.py"), base], {
    cwd: root, env, stdio: ["pipe", "pipe", "pipe"], timeout: 60_000,
  });
  let output = "", error = "";
  const completed = new Promise((resolve, reject) => {
    child.on("error", reject);
    child.stdout.setEncoding("utf8").on("data", data => { output += data; });
    child.stderr.setEncoding("utf8").on("data", data => { error += data; });
    child.stdin.on("error", reject);
    child.on("close", (code, signal) => {
      if (code !== 0 || signal !== null) return reject(new Error(`Python loopback probe failed: ${code}/${signal}: ${error.slice(0, 1200)}`));
      try { resolve(JSON.parse(output)); } catch (e) { reject(e); }
    });
  });
  child.stdin.end(JSON.stringify({ cases: cases.map(x => x.key), writes: writes.map(x => x.key), fp, token }));
  return completed;
}

test("all registered wire guidance crosses loopback HTTP unchanged in both SDKs", { timeout: 90_000 }, async () => {
  // All registry codes are synthetic envelope samples, including those which
  // would normally originate in a different endpoint. No route/retry policy
  // is inferred from these samples.
  const cases = [...registry().values()].map((entry, i) => ({
    key: `Fixture${i}`, code: entry.code, tryValue: entry.retry, expectedRetry: entry.retry,
    requestId: `req_contract_${String(i).padStart(4, "0")}`,
  }));
  cases.push(
    { key: "MalformedRetry", code: "WIRE.ACCESS_DENIED", tryValue: "unknown-guidance", expectedRetry: null, requestId: "req_contract_invalid" },
    { key: "MalformedType", code: "WIRE.ACCESS_DENIED", tryValue: ["later"], expectedRetry: null, requestId: "req_contract_array" },
    { key: "MissingRetry", code: "WIRE.ACCESS_DENIED", expectedRetry: null, requestId: "req_contract_missing" },
  );
  const byCode = registry();
  const writes = ["WIRE.ACCESS_DENIED", "WIRE.CONTRACT_MISMATCH", "WIRE.COMMIT_UNKNOWN"].map((code, i) => ({
    code, key: `write-contract-${i}`, tryValue: byCode.get(code).retry,
    requestId: `req_contract_write_${i}`,
  }));
  const byKey = new Map(cases.map(c => [c.key, c]));
  const writeByKey = new Map(writes.map(c => [c.key, c]));
  const seen = new Map([...cases, ...writes].map(c => [c.key, 0]));
  const faults = [];
  const server = createServer(async (req, res) => {
    try {
      assert.equal(req.method, "POST");
      assert.equal(req.headers.authorization, `Bearer ${token}`);
      let data = "";
      for await (const chunk of req) {
        data += chunk;
        assert.ok(data.length <= 4096);
      }
      const body = JSON.parse(data);
      let reply;
      const headers = { "content-type": "application/json", connection: "close" };
      if (req.url === "/session") {
        assert.deepEqual(body, {});
        reply = { ok: true, principal: { actorId: "1" }, remainingMs: 60_000 };
      } else {
        assert.equal(req.headers["x-aip-contract"], fp);
        let sample;
        if (req.url === "/read") {
          sample = byKey.get(body.query.read);
          assert.ok(sample, "unknown read fixture case");
          assert.deepEqual(body, { query: { read: sample.key, select: ["id"] } });
        } else {
          assert.equal(req.url, "/apply");
          sample = writeByKey.get(body.key);
          assert.ok(sample, "unknown write fixture case");
          assert.deepEqual(body, { request: { apply: "Fixture.change" }, key: sample.key });
        }
        seen.set(sample.key, seen.get(sample.key) + 1);
        headers["x-request-id"] = sample.requestId;
        reply = { ok: false, code: sample.code, requestId: sample.requestId, retry: sample.tryValue };
      }
      const payload = JSON.stringify(reply);
      res.writeHead(200, { ...headers, "content-length": Buffer.byteLength(payload) });
      res.end(payload);
    } catch (cause) {
      faults.push(cause);
      res.writeHead(500, { connection: "close" });
      res.end();
    }
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  try {
    const base = `http://127.0.0.1:${server.address().port}`;
    const client = connect(base, token, fetch, { contractFingerprint: fp });
    const expected = cases.map(({ code, requestId, expectedRetry }) => ({ code, requestId, retry: expectedRetry }));
    const ts = [];
    for (const c of cases) {
      await assert.rejects(client.read({ read: c.key, select: ["id"] }), e => {
        assert.equal(e instanceof Error, true);
        ts.push({ code: e.code, requestId: e.requestId, retry: e.retry ?? null });
        return true;
      });
    }
    assert.deepEqual(ts, expected);
    const expectedWrites = writes.map(({ code, key, requestId, tryValue }) => ({
      code: code === "WIRE.COMMIT_UNKNOWN" ? "CLIENT.WRITE_UNSETTLED" : code,
      state: code === "WIRE.COMMIT_UNKNOWN" ? "unsettled" : "rejected",
      requestId, retry: tryValue,
      key: code === "WIRE.COMMIT_UNKNOWN" ? key : null,
    }));
    const tsWrites = [];
    for (const sample of writes) {
      if (sample.code === "WIRE.COMMIT_UNKNOWN") {
        await assert.rejects(client.apply({ apply: "Fixture.change" }, { key: sample.key, retries: 0 }), e => {
          assert.ok(e instanceof WriteUnsettled);
          tsWrites.push({ code: e.code, state: "unsettled", requestId: e.requestId, retry: e.retry, key: e.key });
          return true;
        });
      } else {
        const rejected = await client.apply({ apply: "Fixture.change" }, { key: sample.key, retries: 0 });
        assert.equal(rejected.ok, false);
        tsWrites.push({ code: rejected.code, state: "rejected", requestId: rejected.requestId, retry: rejected.retry, key: null });
      }
    }
    assert.deepEqual(tsWrites, expectedWrites);
    assert.deepEqual(await python(base, cases, writes), { reads: expected, writes: expectedWrites });
    assert.deepEqual(faults, []);
    // None of these failed reads or bounded writes should be repeated or
    // falsely settle as success. Both SDKs made one call per sample.
    assert.ok([...seen.values()].every(count => count === 2));
    console.log(`wire failure envelope parity: ${cases.length - 3} registered + 3 malformed/missing guidance cases + 3 write outcomes; 2 SDKs`);
  } finally {
    server.closeAllConnections();
    await new Promise((resolve, reject) => server.close(err => err ? reject(err) : resolve()));
  }
});
