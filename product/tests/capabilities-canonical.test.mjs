// FINAL-01 step 3: `/capabilities` carries `canonicalContractFingerprint` next to the unchanged `contractFingerprint`.
// The value equals what `aip service catalog --canonical` prints for the scope the server pinned, the pinned member keeps meaning
// "legacy fingerprint of this deployment", and both SDKs still discover and call with the extra member present.
//
//   cargo build -p aip-cli && node --test --test-concurrency=1 product/tests/capabilities-canonical.test.mjs
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { after, test } from "node:test";
import { startFixture, cleanupTemp, root, run, binary } from "../test-support/service-fixture.mjs";

const definition = readFileSync(join(root, "product/tests/fixtures/sdk-semantics/app.aip"), "utf8");
const fixtures = [];
after(async () => {
  for (const f of fixtures) await f.stop();
  cleanupTemp();
});

test("/capabilities reports the canonical fingerprint of the pinned scope and both SDKs ignore it", { timeout: 300_000 }, async () => {
  const f = await startFixture({ definition, actors: { alice: 1 }, wire: "decimal", sdkImport: join(root, "product/sdk/index.ts"),
    seed: "INSERT INTO ${S}.member(id,name) VALUES (1,'alice');" });
  fixtures.push(f);
  const served = (await f.post("/capabilities", {}, { token: "alice", contract: false })).body;
  assert.equal(served.ok, true, JSON.stringify(served));
  assert.match(served.contractFingerprint, /^[0-9a-f]{64}$/u);
  assert.match(served.canonicalContractFingerprint, /^[0-9a-f]{64}$/u);
  assert.notEqual(served.canonicalContractFingerprint, served.contractFingerprint);

  const catalog = JSON.parse(run(binary, ["service", "catalog", f.appPath, "--canonical", "--wire", "decimal"]));
  const scope = Object.keys(catalog.legacyFingerprints).find((name) => catalog.legacyFingerprints[name] === served.contractFingerprint);
  assert.ok(scope, "the pinned fingerprint is one of the three legacy scopes");
  assert.equal(served.canonicalContractFingerprint, catalog.canonicalFingerprints[scope], "same value as `catalog --canonical` for the pinned scope");

  // The generated binding and the x-aip-contract header still use the legacy value only.
  const binding = readFileSync(join(f.dir, "binding.ts"), "utf8");
  assert.ok(binding.includes(served.contractFingerprint));
  assert.ok(!binding.includes(served.canonicalContractFingerprint), "the canonical value is not part of the generated binding");
  const noHeader = (await f.post("/read", { read: "Member", select: ["id"] }, { token: "alice", contract: served.canonicalContractFingerprint })).body;
  assert.equal(noHeader.code, "WIRE.CONTRACT_MISMATCH", "the canonical value is not accepted as the admission pin");

  // Python: discover() adopts the pinned fingerprint and ignores the new member.
  const script = join(f.dir, "discover.py");
  writeFileSync(script, `
import json, sys
sys.path.insert(0, ${JSON.stringify(join(root, "product/python"))})
from aip_sdk import connect
client = connect(${JSON.stringify(f.base)}, ${JSON.stringify(f.tokens.alice)})
reply = client.discover()
print(json.dumps({"fingerprint": client.contract_fingerprint, "ok": reply.get("ok")}))
`);
  const python = JSON.parse(run("python3", ["-I", script]));
  assert.deepEqual(python, { fingerprint: served.contractFingerprint, ok: true });

  // TypeScript: the typed client with the generated binding reads the same service.
  const tsScript = join(f.dir, "discover.ts");
  writeFileSync(tsScript, `
import { connect } from ${JSON.stringify(join(root, "product/sdk/index.ts"))};
import { contract } from "./binding.ts";
const client = connect(${JSON.stringify(f.base)}, ${JSON.stringify(f.tokens.alice)}, contract);
const rows = (await client.read({ read: "Account", select: ["id"] })).rows;
console.log(JSON.stringify({ rows: rows.length }));
`);
  const ts = JSON.parse(run("node", [tsScript], { cwd: f.dir }));
  assert.equal(typeof ts.rows, "number");
});
