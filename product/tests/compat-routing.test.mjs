// OPS-01 on the product path: two live services with adjacent versions of one definition answer each other's shared synchronous reads
// only when the operator approved that exact pair (`aip service compat-plan`), both directions, with both SDKs. Nothing else changes:
// writes, jobs, other routes, unlisted operations and unknown fingerprints keep the exact contract gate, and a shared read is still
// authorized by the answering server's own current policy.
//   cargo build -p aip-cli && AIP_BIN=<path to aip> node --test product/tests/compat-routing.test.mjs
import assert from "node:assert/strict";
import { after, test } from "node:test";
import { mkdtempSync, rmSync, writeFileSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { binary, cleanupTemp, psql, root, run, startFixture } from "../test-support/service-fixture.mjs";
import { connectCompatibilityReads } from "../sdk/index.ts";

const BASE = `
actor Member
resource Member { fields { id: Id } rows read when id = actor }
operation read existing { input { label: Text } output { n: Int } allow actor != null effect none deadline 2s implementation "r.existing" }
operation read sealed { input { label: Text } output { n: Int } allow false effect none deadline 2s implementation "r.existing" }
`;
const ADDED = `operation read added { input { label: Text } output { n: Int } allow actor != null effect none deadline 2s implementation "r.existing" }\n`;
const OLD = BASE;
const NEW = BASE + ADDED;
const extension = `export function existing(input) { return { n: input.label.length }; }\n`;
const VERSION = "aip-operation-compatibility/1";
const dir = mkdtempSync(join(tmpdir(), "aip-compat-"));
const started = [];
after(async () => {
  for (const f of started) await f.stop();
  rmSync(dir, { recursive: true, force: true });
  cleanupTemp();
});

const write = (name, text) => { const path = join(dir, name); writeFileSync(path, text); return path; };
const plan = (oldText, newText, ...reads) => {
  const args = ["service", "compat-plan", "--old", write("old.aip", oldText), "--new", write("new.aip", newText), "--wire", "decimal", "--out", join(dir, "manifest.json")];
  for (const read of reads) args.push("--allow-read", read);
  const result = run(binary, args, { allowFail: true });
  return { status: result.status, out: JSON.parse(result.stdout || result.stderr || "{}") };
};
const descriptors = (f) => JSON.parse(readFileSync(join(f.dir, "binding.ts"), "utf8").match(/export const operationDescriptors = (\{.*\}) as const;/u)[1]);
const digestOf = (f) => psql(`SELECT facts_digest FROM ${f.schema}.aip_migrate_meta WHERE singleton`).trim();
const start = (definition, manifest) => startFixture({
  definition, actors: { alice: 1 }, extensions: { "r.mjs": extension }, python: true,
  seed: "INSERT INTO ${S}.member(id) VALUES (1);",
  config: manifest ? { compatibility: { manifest } } : undefined,
}).then((f) => { started.push(f); return f; });

test("compat-plan refuses every pair that is not purely additive reads, and every unshared name", () => {
  assert.equal(plan(OLD, NEW, "existing", "sealed").status, 0);
  const cases = [
    ["a changed policy of a shared operation", OLD, NEW.replace("allow actor != null effect none deadline 2s implementation \"r.existing\" }\noperation read sealed", "allow false effect none deadline 2s implementation \"r.existing\" }\noperation read sealed"), ["existing"], "COMPAT_INELIGIBLE"],
    ["a removed operation", NEW, OLD, ["existing"], "COMPAT_INELIGIBLE"],
    ["no addition at all", OLD, OLD, ["existing"], "COMPAT_INELIGIBLE"],
    ["an added stream", OLD, OLD + `operation stream later { input { label: Text } chunk { text: Text(0..20) } output { n: Int } allow actor != null effect none deadline 5s implementation "r.existing" }\n`, ["existing"], "COMPAT_INELIGIBLE"],
    ["an added operation as shared", OLD, NEW, ["added"], "COMPAT_PLAN"],
    ["an unknown name", OLD, NEW, ["nope"], "COMPAT_PLAN"],
    ["a name listed twice", OLD, NEW, ["existing", "existing"], "COMPAT_PLAN"],
  ];
  for (const [what, oldText, newText, reads, code] of cases) {
    const result = plan(oldText, newText, ...reads);
    assert.notEqual(result.status, 0, what);
    assert.equal(result.out.code, code, `${what}: ${JSON.stringify(result.out)}`);
  }
});

test("an old SDK reaches a new service and a new SDK reaches an old service, only for approved shared reads", { timeout: 300_000 }, async () => {
  assert.equal(plan(OLD, NEW, "existing", "sealed").status, 0);
  const manifest = join(dir, "manifest.json");
  const oldService = await start(OLD, manifest);
  const newService = await start(NEW, manifest);
  assert.notEqual(oldService.fingerprint, newService.fingerprint);
  const own = { token: "alice" };
  const direct = await newService.post("/operation", { operation: "existing", input: { label: "abc" } }, own);
  assert.equal(direct.body.output.n, 3, "the service still answers its own contract");
  const sealedDirect = (await newService.post("/operation", { operation: "sealed", input: { label: "abc" } }, own)).body;
  assert.equal(sealedDirect.ok, false);

  const discover = (service, peerFingerprint, body = { compatibility: VERSION }, token = "alice") => service.post("/capabilities", body, { token: token, contract: peerFingerprint });
  const call = (service, peerFingerprint, operation, token = "alice") => service.post("/operation", { operation, input: { label: "abc" } }, { token: token, contract: peerFingerprint });

  for (const [client, server, label] of [[oldService, newService, "old client, new service"], [newService, oldService, "new client, old service"]]) {
    const found = (await discover(server, client.fingerprint)).body;
    assert.equal(found.ok, true, `${label}: ${JSON.stringify(found)}`);
    assert.deepEqual(Object.keys(found.operations).sort(), ["existing", "sealed"], label);
    assert.equal(found.contractFingerprint, client.fingerprint);
    assert.equal(found.idWire, "decimal-string-v13");
    assert.deepEqual(found.compatibility, { version: VERSION, serverFingerprint: server.fingerprint, serverFactsDigest: digestOf(server) });
    for (const name of Object.keys(found.operations)) assert.deepEqual(found.operations[name], descriptors(client)[name], `${label}: ${name} descriptor equals what the client was built with`);

    const answered = (await call(server, client.fingerprint, "existing")).body;
    assert.equal(answered.ok, true, `${label}: ${JSON.stringify(answered)}`);
    assert.deepEqual(answered.output, { n: 3 });
    assert.equal(answered.contractFingerprint, client.fingerprint);
    assert.equal(answered.compatibility.serverFingerprint, server.fingerprint);

    // Listing an operation grants nothing: the answering server's own policy refuses `sealed`, exactly as it does for its own clients.
    const sealed = (await call(server, client.fingerprint, "sealed")).body;
    const sealedOwn = (await server.post("/operation", { operation: "sealed", input: { label: "abc" } }, own)).body;
    assert.deepEqual({ ok: sealed.ok, code: sealed.code }, { ok: false, code: sealedOwn.code }, label);
    // Authentication still comes first.
    assert.equal((await call(server, client.fingerprint, "existing", "")).body.code, "WIRE.UNAUTHENTICATED", label);
  }

  // Everything outside "shared synchronous read through /operation" keeps the exact gate.
  const oldFingerprint = oldService.fingerprint;
  assert.equal((await call(newService, oldFingerprint, "added")).body.code, "WIRE.CONTRACT_MISMATCH", "an operation the old contract does not have");
  assert.equal((await call(oldService, newService.fingerprint, "added")).body.code, "WIRE.CONTRACT_MISMATCH", "approved list does not include it");
  for (const [path, body] of [["/read", { query: { read: "Member", select: ["id"] } }], ["/status", { key: "k", request: {} }], ["/apply", { key: "k", request: { apply: "Member.x", target: { ids: [1] } } }], ["/extension", { extension: "Member.x", input: {} }], ["/operation/stream", { operation: "existing", input: { label: "a" } }], ["/jobs/enqueue", { operation: "existing", input: { label: "a" }, key: "k", delayMs: 0 }]]) {
    const reply = (await newService.post(path, body, { token: "alice", contract: oldFingerprint })).body;
    assert.equal(reply.ok, false, path);
    assert.notEqual(reply.code, undefined, path);
    assert.ok(["WIRE.CONTRACT_MISMATCH", "WIRE.CONTRACT_REQUIRED", "WIRE.BAD_REQUEST"].includes(reply.code), `${path}: ${reply.code}`);
  }
  // A fingerprint nobody approved, a missing pin and a malformed discovery request stay refused.
  assert.equal((await call(newService, "a".repeat(64), "existing")).body.code, "WIRE.CONTRACT_MISMATCH");
  assert.equal((await newService.post("/operation", { operation: "existing", input: { label: "a" } }, { token: "alice", contract: false })).body.ok, false);
  assert.notEqual((await discover(newService, "a".repeat(64))).body.ok, true);
  for (const body of [{ compatibility: "aip-operation-compatibility/2" }, { compatibility: VERSION, extra: 1 }, { compatibility: 1 }]) {
    assert.notEqual((await discover(newService, oldFingerprint, body)).body.ok, true, JSON.stringify(body));
  }
  // The plain `/capabilities` reply is unchanged for everyone.
  const plain = (await newService.post("/capabilities", {}, own)).body;
  assert.equal(plain.ok, true);
  assert.equal(plain.compatibility, undefined);

  // The deployment fence still decides: a marker that no longer matches the running definition refuses the shared read.
  const marker = digestOf(newService);
  psql(`UPDATE ${newService.schema}.aip_migrate_meta SET facts_digest = repeat('0', 64) WHERE singleton`);
  assert.equal((await call(newService, oldFingerprint, "existing")).body.code, "WIRE.DEPLOYMENT_CHANGED");
  assert.equal((await discover(newService, oldFingerprint)).body.code, "WIRE.DEPLOYMENT_CHANGED");
  psql(`UPDATE ${newService.schema}.aip_migrate_meta SET facts_digest = '${marker}' WHERE singleton`);
  assert.equal((await call(newService, oldFingerprint, "existing")).body.ok, true);

  // Both SDKs, both directions, over the same live services.
  for (const [client, server] of [[oldService, newService], [newService, oldService]]) {
    const sdk = connectCompatibilityReads(server.base, server.tokens.alice, { fingerprint: client.fingerprint, idWire: "decimal-string-v13", operations: descriptors(client) },
      { serverFingerprint: server.fingerprint, serverFactsDigest: digestOf(server), allowedOperations: ["existing", "sealed"] });
    assert.deepEqual(await sdk.operation("existing", { label: "héllo" }), { n: 5 });
    await assert.rejects(sdk.operation("existing", { label: 7 }), { code: "WIRE.BAD_VALUE" });
    // The allowlist is the operator's list: an SDK that allows fewer names than the manifest approves refuses the catalog.
    const narrower = connectCompatibilityReads(server.base, server.tokens.alice, { fingerprint: client.fingerprint, idWire: "decimal-string-v13", operations: descriptors(client) },
      { serverFingerprint: server.fingerprint, serverFactsDigest: digestOf(server), allowedOperations: ["existing"] });
    await assert.rejects(narrower.operation("existing", { label: "x" }), { code: "WIRE.CONTRACT_MISMATCH" });
    // An approved name is still authorized by the server's own policy.
    await assert.rejects(sdk.operation("sealed", { label: "x" }), (error) => error.code !== undefined && error.code !== "WIRE.CONTRACT_MISMATCH");
    const python = `
import json, os, sys
sys.path.insert(0, ${JSON.stringify(join(root, "product/python"))})
from aip_sdk import connect_compatibility_reads
args = json.loads(os.environ["COMPAT_ARGS"])
c = connect_compatibility_reads(args["base"], args["token"], args["selected"], "decimal-string-v13", args["local"],
    server_fingerprint=args["peer"], server_facts_digest=args["digest"], allowed_operations=["existing", "sealed"])
print(json.dumps(c.operation("existing", {"label": "héllo"})))
`;
    const output = run("python3", ["-I", "-c", python], { env: { COMPAT_ARGS: JSON.stringify({ base: server.base, token: server.tokens.alice, selected: client.fingerprint, local: descriptors(client), peer: server.fingerprint, digest: digestOf(server) }) } });
    assert.deepEqual(JSON.parse(output.split("\n").at(-1)), { n: 5 });
    // A stale pin (the operator approved another peer) is caught by the SDK before any call is dispatched.
    const wrongPin = connectCompatibilityReads(server.base, server.tokens.alice, { fingerprint: client.fingerprint, idWire: "decimal-string-v13", operations: descriptors(client) },
      { serverFingerprint: "e".repeat(64), serverFactsDigest: digestOf(server), allowedOperations: ["existing", "sealed"] });
    await assert.rejects(wrongPin.operation("existing", { label: "x" }), { code: "WIRE.CONTRACT_MISMATCH" });
  }
});

test("a manifest that does not describe this deployment, or whose pins were edited, stops the service from starting", { timeout: 300_000 }, async () => {
  assert.equal(plan(OLD, NEW, "existing").status, 0);
  const good = JSON.parse(readFileSync(join(dir, "manifest.json"), "utf8"));
  const tampered = (patch) => { const manifest = structuredClone(good); Object.assign(manifest.pairs[0], patch); return write("tampered.json", JSON.stringify(manifest)); };
  const widened = structuredClone(good); widened.pairs[0].allowSharedReads = ["existing", "added"];
  const unrelated = plan(OLD, NEW + `operation read other { input { label: Text } output { n: Int } allow actor != null effect none deadline 2s implementation "r.existing" }\n`, "existing");
  assert.equal(unrelated.status, 0);
  const otherPair = readFileSync(join(dir, "manifest.json"), "utf8");
  for (const [what, manifest] of [
    ["an edited fingerprint pin", tampered({ newFingerprint: "f".repeat(64) })],
    ["an edited facts digest pin", tampered({ newFactsDigest: "f".repeat(64) })],
    ["a read the pair does not share", write("widened.json", JSON.stringify(widened))],
    ["a pair that does not contain the deployed definition", write("other.json", otherPair)],
    ["an unknown member", tampered({ allowAll: true })],
    ["unreadable json", write("bad.json", "{")],
  ]) {
    await assert.rejects(start(NEW, manifest), /COMPAT_CONFIG|startup rejected|exited/u, what);
  }
  // Without the configuration the same peer pin is refused, as it was before this feature existed.
  const plainService = await start(NEW);
  const stranger = (await plainService.post("/operation", { operation: "existing", input: { label: "a" } }, { token: "alice", contract: "b".repeat(64) })).body;
  assert.equal(stranger.code, "WIRE.CONTRACT_MISMATCH");
  assert.notEqual((await plainService.post("/capabilities", { compatibility: VERSION }, { token: "alice", contract: "b".repeat(64) })).body.ok, true);
});
