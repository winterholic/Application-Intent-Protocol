// DX-01 / DX-02: the public declaration catalog has one value, and the CLI, the HTTP route of a real `aip service serve`, the
// TypeScript SDK and the Python SDK all return exactly it. The projection omits private metadata (execution digest, policies,
// implementation names, grant names) and a change that only touches private metadata leaves it unchanged.
//
//   cargo build -p aip-cli && AIP_BIN=<path to aip> node --test --test-concurrency=1 product/tests/public-declarations-parity.test.mjs
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { after, test } from "node:test";
import { startFixture, cleanupTemp, root, run, binary } from "../test-support/service-fixture.mjs";

// Outbound and model streams need a deployment fence the plain fixture does not configure; the grant names are what matters here.
const source = readFileSync(join(root, "spikes/spike-v6-transport/tests/fixtures/public-catalog.aip"), "utf8")
  .replace("  effect managed\n  access http.billingProviderSecretName\n", "  effect none\n")
  .replace("  effect managed\n  access model.assistantSecretName\n", "  effect none\n");
const sdkEntry = join(root, "product/sdk/index.ts");
const pythonPath = join(root, "product/python");
const fixtures = [];
after(async () => {
  for (const fixture of fixtures) await fixture.stop();
  cleanupTemp();
});

function cli(definitionPath, wire, ...extra) {
  return JSON.parse(run(binary, ["service", "catalog", definitionPath, "--wire", wire, ...extra]));
}

for (const wire of ["decimal", "safe"]) {
  test(`public declarations are identical across CLI, HTTP, TypeScript and Python (${wire} wire)`, async () => {
    const f = await startFixture({ definition: source, wire, actors: { user: 1 }, sdkImport: sdkEntry, seed: "INSERT INTO ${S}.member(id,org) VALUES (1,'o');" });
    fixtures.push(f);
    const local = cli(f.appPath, wire, "--public");
    assert.equal(local.ok, true);
    assert.equal(local.contractFingerprint, f.fingerprint, "CLI and generated binding agree on the contract");
    assert.equal(local.declarations.version, "aip-public-declarations/1");
    // The full author catalog embeds the same projection.
    assert.deepEqual(cli(f.appPath, wire).publicDeclarations, local.declarations);

    // HTTP: default reply unchanged, projection on opt-in.
    const plain = await f.post("/capabilities", {}, { contract: null });
    assert.equal(plain.body.ok, true);
    assert.equal(plain.body.declarations, undefined);
    const http = await f.post("/capabilities", { projection: "aip-public-declarations/1" }, { contract: null });
    assert.equal(http.body.ok, true, JSON.stringify(http.body));
    assert.deepEqual(http.body.declarations, local.declarations, "HTTP equals the local CLI projection");
    assert.equal(http.body.contractFingerprint, f.fingerprint);
    for (const bad of [{ projection: "aip-public-declarations/9" }, { projection: "aip-public-declarations/1", more: 1 }, { more: 1 }]) {
      const refused = await f.post("/capabilities", bad, { contract: null });
      assert.equal(refused.body.code, "WIRE.BAD_REQUEST", JSON.stringify(bad));
    }
    assert.equal((await f.post("/capabilities", { projection: "aip-public-declarations/1" }, { token: "", contract: null })).body.code, "WIRE.UNAUTHENTICATED");

    // No private metadata, no execution digest, no policy text over the wire.
    const wireText = JSON.stringify(http.body);
    for (const secret of ["hiddenTopic", "private.", "hiddenAccessName", "owner = actor", "executionDigest", "readOnlyContractFingerprint", "nativePlan"]) {
      assert.ok(!wireText.includes(secret), `${secret} leaked`);
    }

    // TypeScript and Python SDK, against the same live service.
    writeFileSync(join(f.dir, "package.json"), '{"private":true,"type":"module"}\n');
    writeFileSync(join(f.dir, "decl.ts"), `
import { fetchDeclarations } from ${JSON.stringify(sdkEntry)};
const result = await fetchDeclarations(${JSON.stringify(f.base)}, ${JSON.stringify(f.tokens.user)}, { contractFingerprint: ${JSON.stringify(f.fingerprint)} });
console.log(JSON.stringify(result));
`);
    const ts = JSON.parse(run(process.execPath, [join(f.dir, "decl.ts")], { cwd: f.dir }).split("\n").at(-1));
    writeFileSync(join(f.dir, "decl.py"), `
import json, sys
sys.path.insert(0, ${JSON.stringify(pythonPath)})
from aip_sdk import connect
client = connect(${JSON.stringify(f.base)}, ${JSON.stringify(f.tokens.user)}, ${JSON.stringify(f.fingerprint)})
print(json.dumps(client.declarations()))
`);
    const py = JSON.parse(run("python3", [join(f.dir, "decl.py")], { cwd: f.dir }).split("\n").at(-1));
    assert.deepEqual(ts.declarations, local.declarations, "TypeScript SDK equals the CLI projection");
    assert.deepEqual(py.declarations, local.declarations, "Python SDK equals the CLI projection");
    assert.deepEqual(ts.runtime, py.runtime);
    assert.equal(ts.contractFingerprint, py.contractFingerprint);
    // A wrong pin is refused by both SDKs before any value is returned.
    const wrong = "0".repeat(64);
    writeFileSync(join(f.dir, "wrong.ts"), `
import { fetchDeclarations } from ${JSON.stringify(sdkEntry)};
try { await fetchDeclarations(${JSON.stringify(f.base)}, ${JSON.stringify(f.tokens.user)}, { contractFingerprint: ${JSON.stringify(wrong)} }); console.log("no error"); } catch (error: any) { console.log(error.code); }
`);
    assert.equal(run(process.execPath, [join(f.dir, "wrong.ts")], { cwd: f.dir }).split("\n").at(-1), "WIRE.CONTRACT_MISMATCH");
  });
}

test("a change that only touches private metadata leaves the projection and its fingerprint unchanged", () => {
  const a = cliOn(source, "a");
  const b = cliOn(source
    .replace("rows read when owner = actor\n  unique", "rows read when owner = actor or hits = 0\n  unique")
    .replace("implementation \"private.fetch\"", "implementation \"other.fetch\""), "b");
  assert.deepEqual(b.declarations, a.declarations);
  assert.equal(b.contractFingerprint, a.contractFingerprint);
});

function cliOn(text, name) {
  const dir = mkdtempSync(join(tmpdir(), `aip-pubdecl-${name}-`));
  const path = join(dir, "app.aip");
  writeFileSync(path, text);
  return cli(path, "decimal", "--public");
}
