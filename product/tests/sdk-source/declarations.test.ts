import assert from "node:assert/strict";
import { test } from "node:test";
import { DECLARATIONS_VERSION, fetchDeclarations, validateDeclarations } from "../../sdk/transport/declarations.ts";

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

test("declaration fetch owns the selected options across concurrent ordinary requests", async () => {
  const otherFingerprint = "d".repeat(64);
  const responses: Array<(response: Response) => void> = [];
  const fake: typeof fetch = async (input, init) => {
    assert.equal(String(input), "http://x/capabilities");
    assert.deepEqual(JSON.parse(String(init?.body)), { projection: DECLARATIONS_VERSION });
    return new Promise(resolve => { responses.push(resolve); });
  };
  const options = { fetch: fake, contractFingerprint: fingerprint, maxResponseBytes: 65536 };
  const first = fetchDeclarations("http://x", "tok", options);
  // A caller may reuse its options object for the next app's declaration fetch.
  // The already-dispatched request should still use its admitted local values.
  options.contractFingerprint = otherFingerprint;
  options.maxResponseBytes = 131072;
  const second = fetchDeclarations("http://x", "tok", options);
  assert.equal(responses.length, 2);
  responses[1](json(reply({contractFingerprint: otherFingerprint})));
  assert.equal((await second).contractFingerprint, otherFingerprint);
  responses[0](json(reply()));
  assert.equal((await first).contractFingerprint, fingerprint);
  assert.equal(responses.length, 2);
  // The usual explicit mismatch continues to fail without retry.
  await assert.rejects(fetchDeclarations("http://x", "tok", {
    fetch: async () => json(reply()), contractFingerprint: otherFingerprint,
  }), {code:"WIRE.CONTRACT_MISMATCH"});
});

test("declaration fetch observes each valid structural option once and retains omission", async () => {
  let dispatches = 0;
  const fake: typeof fetch = async () => { dispatches++; return json(reply()); };
  const reads = {limit:0,pin:0,fetch:0};
  const getters = {
    get maxResponseBytes(){reads.limit++;return undefined;},
    get contractFingerprint(){reads.pin++;return fingerprint;},
    get fetch(){reads.fetch++;return fake;},
  };
  assert.equal((await fetchDeclarations("http://x","tok",Object.create(getters))).contractFingerprint,fingerprint);
  assert.deepEqual(reads,{limit:1,pin:1,fetch:1});
  assert.equal((await fetchDeclarations("http://x","tok",{fetch:fake,contractFingerprint:undefined,maxResponseBytes:undefined})).contractFingerprint,fingerprint);
  assert.equal((await fetchDeclarations("http://x","tok",{fetch:fake})).contractFingerprint,fingerprint);
  assert.equal(dispatches,3);
});

test("declaration fetch rejects explicit non-integer limit before reading later options", async () => {
  let laterReads = 0;
  let dispatches = 0;
  const fake: typeof fetch = async () => { dispatches++; return json(reply()); };
  await assert.rejects(fetchDeclarations("http://x","tok",{fetch:fake,maxResponseBytes:null as unknown as number}),{code:"CLIENT.PROTOCOL_ERROR"});
  await assert.rejects(fetchDeclarations("http://x","tok",{
    maxResponseBytes:0,
    get contractFingerprint(): never {laterReads++;throw new Error("Unexpected later option read");},
    get fetch(): never {laterReads++;throw new Error("Unexpected later option read");},
  }),{code:"CLIENT.PROTOCOL_ERROR"});
  await assert.rejects(fetchDeclarations("http://x","tok",{
    contractFingerprint:"bad",
    get fetch(): never {laterReads++;throw new Error("Unexpected later option read");},
  }),{code:"CLIENT.PROTOCOL_ERROR"});
  assert.equal(laterReads,0);
  assert.equal(dispatches,0);
});
