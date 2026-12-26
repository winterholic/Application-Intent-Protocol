// OPS-10: fresh install and upgrade of one deployment with the `aip` binary built on this machine (any supported target).
// Fresh install: check, gen, init, principal bind, serve, authenticated write and read. Upgrade: the new definition adds a nullable
// column; the new binary's plan is not blocked, a wrong digest is refused without touching data, the acknowledged digest applies,
// existing rows and idempotency survive, the old definition is then refused with SCHEMA_MISMATCH, and restoring the pre-upgrade dump
// brings the old definition back. Engine-version upgrade between two different binaries is product/tools/upgrade-drill.mjs.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { once } from "node:events";
import { after, test } from "node:test";
import { binary, cleanupTemp, psql, run, startFixture } from "../test-support/service-fixture.mjs";

const v1 = `resource Member { fields { id: Id } }
actor Member
resource Item { fields { id: Id; owner: Member; checked: Bool } rows read when owner = actor
  transition mark { allow owner = actor; from checked = false; to checked = true; repeat unchanged }
  expose read { select id, checked; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } }
  expose apply mark { target id; bulk maxRows 1 } }
`;
const v2 = v1.replace("checked: Bool }", "checked: Bool; note: Text? }");
let f;
after(async () => { await f?.stop(); cleanupTemp(); });

function startService(appPath, configPath) {
  const child = spawn(binary, ["service", "serve", appPath, "--config", configPath], {
    env: { ...process.env, AIP_TEST_DATABASE: process.env.AIP_TEST_DATABASE_URL }, stdio: ["ignore", "pipe", "pipe"],
  });
  let out = "";
  child.stderr.on("data", (c) => { out += c; });
  return new Promise((ok, fail) => {
    const timer = setTimeout(() => fail(new Error(`start timeout ${out}`)), 20_000);
    child.stdout.on("data", (c) => {
      out += c;
      const line = out.split("\n")[0];
      if (!out.includes("\n")) return;
      clearTimeout(timer);
      try { const m = JSON.parse(line); m.ok && m.event === "listening" ? ok({ child, address: m.address }) : fail(new Error(out)); } catch (e) { fail(e); }
    });
    child.once("exit", (code) => { clearTimeout(timer); fail(new Error(`exit ${code}: ${out}`)); });
  });
}
const stopService = async (s) => { const done = once(s.child, "exit"); s.child.kill("SIGTERM"); const [code] = await done; assert.equal(code, 0, "SIGTERM stops the service cleanly"); };
async function refusedStart(appPath, configPath) {
  const child = spawn(binary, ["service", "serve", appPath, "--config", configPath], { env: { ...process.env, AIP_TEST_DATABASE: process.env.AIP_TEST_DATABASE_URL }, stdio: ["ignore", "pipe", "pipe"] });
  let out = "";
  child.stdout.on("data", (c) => { out += c; }); child.stderr.on("data", (c) => { out += c; });
  const timer = setTimeout(() => child.kill("SIGKILL"), 15_000);
  const [code] = await once(child, "exit"); clearTimeout(timer);
  return { code, out };
}

test("fresh install, authenticated write and read, upgrade by acknowledged digest, refusal of the old definition and restore", { timeout: 300_000 }, async () => {
  f = await startFixture({
    definition: v1, actors: { alice: 1 }, python: false,
    seed: "INSERT INTO ${S}.member(id) VALUES (1); INSERT INTO ${S}.item(id, owner_id, checked) VALUES (11, 1, false), (12, 1, false);",
  });
  // Fresh install is proven: the fixture ran check, gen, init, principal bind and serve.
  const read = async (fx) => (await fx.post("/read", { query: { read: "Item", select: ["id", "checked"] } }, { token: "alice" })).body;
  const write = (fx) => fx.post("/apply", { request: { apply: "Item.mark", target: { ids: ["11"] } }, key: "install-1" }, { token: "alice" });
  assert.equal((await read(f)).ok, true);
  const first = await write(f);
  assert.equal(first.body.ok, true, JSON.stringify(first.body));

  // Stop the service, keep the schema, take the pre-upgrade dump.
  const exited = once(f.child, "exit"); f.child.kill("SIGTERM"); assert.equal((await exited)[0], 0); f.child = null;
  const dump = run("pg_dump", [process.env.AIP_TEST_DATABASE_URL, "--schema", f.schema, "--clean", "--if-exists", "--no-owner", "--no-privileges"]);
  const v2Path = f.appPath.replace("app.aip", "app-v2.aip");
  writeFileSync(v2Path, v2);

  const plan = JSON.parse(run(binary, ["service", "migrate", v2Path, "--config", f.configPath]));
  assert.equal(plan.blocked, false, JSON.stringify(plan));
  assert.match(plan.digest, /^[a-f0-9]{64}$/u);
  const wrong = run(binary, ["service", "migrate", v2Path, "--config", f.configPath, "--apply", "0".repeat(64)], { allowFail: true });
  assert.notEqual(wrong.status, 0, "a digest that was not reviewed is refused");
  assert.equal(psql(`SELECT count(*) FROM information_schema.columns WHERE table_schema='${f.schema}' AND table_name='item' AND column_name='note'`), "0");
  run(binary, ["service", "migrate", v2Path, "--config", f.configPath, "--apply", plan.digest]);
  assert.equal(psql(`SELECT count(*) FROM information_schema.columns WHERE table_schema='${f.schema}' AND table_name='item' AND column_name='note'`), "1");
  assert.equal(psql(`SELECT checked FROM ${f.schema}.item WHERE id=11`), "t", "existing data survives the migration");

  // New definition serves the same data; the earlier idempotency key replays.
  const newFingerprint = JSON.parse(run(binary, ["service", "gen", v2Path, "--out", f.configPath.replace("service.json", "binding-v2.ts")])).fingerprint;
  const upgraded = await startService(v2Path, f.configPath);
  try {
    const call = async (path, body) => (await fetch(`http://${upgraded.address}${path}`, {
      method: "POST", headers: { "content-type": "application/json", authorization: `Bearer ${f.tokens.alice}`, "x-aip-contract": newFingerprint }, body: JSON.stringify(body),
    })).json();
    const rows = await call("/read", { query: { read: "Item", select: ["id", "checked"] } });
    assert.equal(rows.ok, true, JSON.stringify(rows));
    assert.equal(rows.rows.find((r) => String(r.id) === "11").checked, true);
    const replay = await call("/apply", { request: { apply: "Item.mark", target: { ids: ["11"] } }, key: "install-1" });
    assert.equal(replay.replayed, true, JSON.stringify(replay));
  } finally { await stopService(upgraded); }

  // The old definition must not serve the migrated schema.
  const old = await refusedStart(f.appPath, f.configPath);
  assert.notEqual(old.code, 0);
  assert.match(old.out, /SCHEMA_MISMATCH/u);

  // Restore the pre-upgrade dump: the note column is gone and the old definition serves again with its row state.
  const restored = spawnSync("psql", [process.env.AIP_TEST_DATABASE_URL, "-X", "-v", "ON_ERROR_STOP=1", "-q"], { input: dump, encoding: "utf8" });
  assert.equal(restored.status, 0, restored.stderr);
  assert.equal(psql(`SELECT count(*) FROM information_schema.columns WHERE table_schema='${f.schema}' AND table_name='item' AND column_name='note'`), "0");
  const back = await startService(f.appPath, f.configPath);
  try {
    const rows = await (await fetch(`http://${back.address}/read`, {
      method: "POST", headers: { "content-type": "application/json", authorization: `Bearer ${f.tokens.alice}`, "x-aip-contract": f.fingerprint },
      body: JSON.stringify({ query: { read: "Item", select: ["id", "checked"] } }),
    })).json();
    assert.equal(rows.ok, true, JSON.stringify(rows));
    assert.equal(rows.rows.find((r) => String(r.id) === "11").checked, true, "the write made before the dump is part of the restored state");
  } finally { await stopService(back); }
});
