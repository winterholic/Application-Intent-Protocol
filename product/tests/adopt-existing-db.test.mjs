// FINAL-14: the "adopt an existing PostgreSQL schema" walkthrough of GETTING-STARTED.md runs for real.
// introspect -> review the draft -> check -> adopt-external (plan, then apply the acknowledged digest) -> provision ->
// principal bind -> serve -> read and apply through the contract; the legacy table itself is the storage.
// Needs a dedicated test PostgreSQL (see the guard); only a new, uniquely named database is created and dropped.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { test } from "node:test";
import { requireTestDatabase, withDatabase } from "../test-support/postgres-guard.mjs";

const root = resolve(import.meta.dirname, "../..");
const bin = resolve(process.env.AIP_BIN ?? resolve(root, process.env.CARGO_TARGET_DIR || "target", "debug/aip"));
const example = join(root, "product/examples/adopt-legacy-shop");
const admin = requireTestDatabase({ admin: true }).raw;

function run(command, args, { cwd = root, env = {} } = {}) {
  const result = spawnSync(command, args, { cwd, env: { ...process.env, ...env }, encoding: "utf8", timeout: 120_000, maxBuffer: 8 << 20 });
  assert.equal(result.status, 0, `${command} ${args.join(" ")}\n${result.stdout}\n${result.stderr}`);
  return result.stdout;
}

test("an existing PostgreSQL schema is introspected, reviewed, adopted and served in place", { timeout: 240_000 }, async () => {
  const temp = mkdtempSync(join(tmpdir(), "aip-adopt-doc-"));
  const dbname = `aip_test_adopt_${process.pid}`;
  const sql = (text, db = dbname) => {
    const file = join(temp, "fixture.sql");
    writeFileSync(file, text);
    return run("psql", ["-X", "-q", "-v", "ON_ERROR_STOP=1", "-d", withDatabase(admin, db), "-f", file]);
  };
  const dsn = withDatabase(admin, dbname);
  const env = { AIP_ADOPT_DB: dsn };
  let server;
  try {
    sql(`CREATE DATABASE ${dbname};`, "postgres");
    sql(readFileSync(join(example, "legacy.sql"), "utf8"));
    const idp = join(temp, "dev-idp");
    const token = run(process.execPath, [join(root, "product/tools/dev-jwt.mjs"), "--dir", idp, "--subject", "user-1"]).trim();
    const config = join(temp, "service.json");
    const settings = {
      schema: "aip_shop", database_url_env: "AIP_ADOPT_DB", listen: "127.0.0.1:0", wire: "decimal",
      auth: { issuer: "https://issuer.example", audience: "aip-api", jwks: { kind: "file", path: join(idp, "jwks.json") } },
    };
    writeFileSync(config, JSON.stringify(settings));
    const aip = (...args) => JSON.parse(run(bin, ["service", ...args], { cwd: temp, env }));

    // The draft denies every read and names the actor `principal` (a name the developer replaces), as the guide says.
    const draftPath = join(temp, "draft.aip");
    const mapping = join(temp, "mapping.json");
    assert.equal(aip("introspect", "--config", config, "--source-schema", "shop_legacy", "--out", draftPath, "--mapping-out", mapping).ok, true);
    const draft = readFileSync(draftPath, "utf8");
    assert.match(draft, /actor principal/);
    assert.equal((draft.match(/rows read when false/g) ?? []).length, 2);
    assert.match(draft, /status: Text default database/);
    assert.equal(aip("check", draftPath).ok, true);

    const app = join(example, "app.aip");
    assert.equal(aip("check", app).ok, true);
    writeFileSync(config, JSON.stringify({ ...settings, external_mapping: mapping }));
    const plan = aip("adopt-external", app, "--config", config);
    assert.deepEqual(plan.businessDDL, []);
    assert.equal(aip("adopt-external", app, "--config", config, "--apply", plan.digest).ok, true);
    assert.equal(aip("provision", "--config", config).ok, true);
    assert.equal(aip("principal", "--config", config, "bind", "--subject", "user-1", "--actor", "1").ok, true);

    const generated = join(temp, "binding.ts");
    assert.equal(aip("gen", app, "--wire", "decimal", "--out", generated).ok, true);
    const fingerprint = /^export const contractFingerprint = "([0-9a-f]{64})";/mu.exec(readFileSync(generated, "utf8"))?.[1];
    assert.ok(fingerprint, "binding.ts carries the contract fingerprint line the guide greps for");

    server = spawn(bin, ["service", "serve", app, "--config", config], { cwd: temp, env: { ...process.env, ...env }, stdio: ["ignore", "pipe", "pipe"] });
    let stderr = "";
    server.stderr.on("data", (chunk) => { stderr += chunk; });
    const lines = createInterface({ input: server.stdout });
    const started = await Promise.race([
      once(lines, "line").then(([line]) => JSON.parse(line)),
      once(server, "exit").then(([code]) => { throw new Error(`serve exited ${code}: ${stderr}`); }),
      new Promise((_, reject) => setTimeout(() => reject(new Error(`serve did not start: ${stderr}`)), 30_000)),
    ]);
    const post = async (route, body) => (await fetch(`http://${started.address}${route}`, {
      method: "POST", body: JSON.stringify(body),
      headers: { authorization: `Bearer ${token}`, "x-aip-contract": fingerprint, "content-type": "application/json" },
    })).json();

    const read = await post("/read", { query: { read: "Orders", select: ["id", "status", "total_cents"] } });
    assert.deepEqual(read.rows, [{ id: "10", status: "new", total_cents: 1200 }], "only the caller's own order is visible");
    const cancel = await post("/apply", { key: "adopt-cancel-10", request: { apply: "Orders.cancel", target: { ids: ["10"] } } });
    assert.deepEqual([cancel.ok, cancel.changed], [true, ["10"]]);
    assert.equal((await post("/apply", { key: "adopt-cancel-11", request: { apply: "Orders.cancel", target: { ids: ["11"] } } })).ok, false);
    assert.match(sql("SELECT id || ':' || status FROM shop_legacy.orders ORDER BY id;"), /10:cancelled\s+11:paid/u, "the legacy table is the storage");
  } finally {
    if (server && server.exitCode === null) {
      const ended = once(server, "exit");
      server.kill("SIGTERM");
      await ended;
    }
    try { sql(`DROP DATABASE IF EXISTS ${dbname} WITH (FORCE);`, "postgres"); } catch { /* the database may not exist */ }
    rmSync(temp, { recursive: true, force: true });
  }
});
