import assert from "node:assert/strict";
import { test } from "node:test";
import { DECLARATIONS_VERSION, fetchDeclarations, validateDeclarations } from "./declarations.ts";

const fingerprint = "c".repeat(64);
function reply(extra: Record<string, unknown> = {}, declarations: Record<string, unknown> = {}) {
  return {
    ok: true, contractFingerprint: fingerprint, idWire: "decimal-string-v13",
    declarations: {
      version: DECLARATIONS_VERSION, scope: "declared-public", authorization: "checked-on-call", idWire: "decimal-string-v13",
      resources: { Folder: { read: { root: true, fields: {}, traverse: {}, maxRows: 10, filter: [], sort: [], budget: {} } } },
      operations: { ask: { lifetime: "stream", effect: "none", deadlineMs: 1000, dependencies: { worker: [], authorization: [] }, input: {}, output: {}, chunk: {}, maxChunks: 4, maxBytes: 1000 } },
      featuresInUse: { "expose.read": ["Folder"] }, featureCatalog: "aip-feature-catalog/1", ...declarations,
    },
    ...extra,
  };
}
const json = (body: unknown) => new Response(JSON.stringify(body), { headers: { "content-type": "application/json" } });

test("fetchDeclarations sends exactly the opt-in projection and returns a frozen, validated value", async () => {
  let seen: { url: string; body: unknown; auth: string | null } | undefined;
  const fake: typeof fetch = async (input, init) => {
    seen = { url: String(input), body: JSON.parse(String(init?.body)), auth: new Headers(init?.headers).get("authorization") };
    return json(reply({ runtime: { version: "aip-runtime-features/1", configured: { "operation.stream": false } } }));
  };
  const result = await fetchDeclarations("http://x", "tok", { fetch: fake, contractFingerprint: fingerprint });
  assert.deepEqual(seen, { url: "http://x/capabilities", body: { projection: DECLARATIONS_VERSION }, auth: "Bearer tok" });
  assert.equal(result.declarations.operations.ask.lifetime, "stream");
  assert.equal(result.runtime?.configured["operation.stream"], false);
  assert.ok(Object.isFrozen(result.declarations.resources.Folder));
});

test("a pinned fingerprint, a missing projection and malformed shapes are refused whole", async () => {
  const serve = (body: unknown): typeof fetch => async () => json(body);
  await assert.rejects(fetchDeclarations("http://x", "t", { fetch: serve(reply()), contractFingerprint: "d".repeat(64) }), { code: "WIRE.CONTRACT_MISMATCH" });
  // An older server ignores nothing: it refuses the body, but a proxy could still answer with the plain catalog.
  const plain = { ok: true, contractFingerprint: fingerprint, idWire: "decimal-string-v13", operations: {} };
  await assert.rejects(fetchDeclarations("http://x", "t", { fetch: serve(plain) }), { code: "CLIENT.PROTOCOL_ERROR" });
  await assert.rejects(fetchDeclarations("http://x", "t", { fetch: serve({ ok: false, code: "WIRE.BAD_REQUEST", msg: "x", retry: "never" }) }), { code: "WIRE.BAD_REQUEST" });
  for (const broken of [
    reply({}, { version: "aip-public-declarations/2" }),
    reply({}, { scope: "everything" }),
    reply({}, { idWire: "safe-number-v13" }),
    reply({}, { resources: [] }),
    reply({}, { operations: { a: { lifetime: "forever", input: {}, output: {} } } }),
    reply({}, { operations: { a: { lifetime: "stream", input: {}, output: {} } } }),
    reply({}, { featuresInUse: { x: "Folder" } }),
    reply({ runtime: { version: "other", configured: {} } }),
    reply({ runtime: { version: "aip-runtime-features/1", configured: { a: 1 } } }),
    reply({ contractFingerprint: "nope" }),
  ]) assert.throws(() => validateDeclarations(broken), { code: "CLIENT.PROTOCOL_ERROR" });
});

test("declaration fetch uses normalized deployment prefix and SDK identity, rejects invalid options before dispatch", async () => {
  let calls = 0;
  const fake: typeof fetch = async (input, init) => {
    calls++;
    assert.equal(String(input), "http://x/prefix/capabilities");
    assert.match(new Headers(init?.headers).get("x-aip-sdk") ?? "", /^typescript\//u);
    return json(reply());
  };
  await fetchDeclarations("http://x/prefix///", "tok", {fetch: fake});
  assert.equal(calls,1);
  for (const limit of [0, -1, NaN, Infinity, 1.5]) {
    await assert.rejects(fetchDeclarations("http://x/prefix", "tok", {fetch: fake, maxResponseBytes: limit}), {code:"CLIENT.PROTOCOL_ERROR"});
  }
  await assert.rejects(fetchDeclarations("http://x/prefix", "tok", {fetch:fake, contractFingerprint:"bad"}), {code:"CLIENT.PROTOCOL_ERROR"});
  await assert.rejects(fetchDeclarations("http://x/prefix", null as unknown as string, {fetch:fake}), {code:"CLIENT.INVALID_TOKEN"});
  assert.equal(calls,1);
  await assert.rejects(fetchDeclarations("http://x", "tok", {
    fetch: async()=>new Response(JSON.stringify(reply()),{status:302,headers:{"content-type":"application/json","x-request-id":"decl-redirect-1"}}),
  }), {code:"CLIENT.PROTOCOL_ERROR",requestId:"decl-redirect-1"});
});
