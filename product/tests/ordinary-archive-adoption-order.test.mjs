// Independent ordinary archive adoption: imported ordering and allocation survive native service restart.
// SQL creates the disposable source fixture. AIP adopts it in place, not a general-purpose import executor.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, readFileSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { test } from "node:test";
import { requireTestDatabase, withDatabase } from "../test-support/postgres-guard.mjs";

const root = resolve(import.meta.dirname, "../..");
const bin = resolve(process.env.AIP_BIN ?? join(root, "target/debug/aip"));
const admin = requireTestDatabase({ admin: true }).raw;

// The source manifest is authored independently of the database, including deliberate sparse ordinal gaps
// and public identifiers whose lexical order differs from the catalog order.
const manifest = Object.freeze([
  { ordinal: 20, uuid: "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee", label: "basalt" },
  { ordinal: 45, uuid: "11111111-1111-4111-8111-111111111111", label: "quartz" },
  { ordinal: 77, uuid: "88888888-8888-4888-8888-888888888888", label: "mica" },
]);
const floor = 120;
const definition = `
actor Archivist
resource Archivist { fields { id: Id } rows read when true }
resource ArchiveRecord {
  fields { id: Uuid; label: Text }
  rows read when true
  expose read { select id, label; budget { rows 20; depth 1; cost 100; deadline 2s } }
  expose create { allow actor != null; fields label }
}
resource CatalogEntry {
  fields { id: Id; record: ArchiveRecord }
  rows read when true
  unique record
  expose create { allow actor != null; fields record }
  expose read {
    select id
    traverse record { select id, label }
    sort id
    budget { rows 20; depth 2; cost 200; deadline 2s }
  }
}
`;

function run(command, args, cwd, env = {}) {
  const result = spawnSync(command, args, {
    cwd, env: { ...process.env, ...env }, encoding: "utf8", timeout: 120_000, maxBuffer: 8 << 20,
  });
  assert.equal(result.status, 0, `${command} ${args.join(" ")}\n${result.stdout}\n${result.stderr}`);
  return result.stdout;
}

test("archive manifest ordering and native allocation are preserved through adoption and restart", { timeout: 240_000 }, async () => {
  const temp = mkdtempSync(join(tmpdir(), "aip-archive-order-"));
  const dbname = `aip_test_archive_order_${process.pid}`;
  const dsn = withDatabase(admin, dbname);
  const env = { AIP_ARCHIVE_ORDER_DB: dsn };
  const source = "archive_source";
  const schema = "aip_archive_order";
  const config = join(temp, "service.json");
  const app = join(temp, "archive.aip");
  const mapping = join(temp, "mapping.json");
  const draft = join(temp, "draft.aip");
  const binding = join(temp, "binding.ts");
  const sql = (statement, database = dbname) =>
    run("psql", ["-X", "-q", "-A", "-t", "-v", "ON_ERROR_STOP=1", "-d", withDatabase(admin, database), "-c", statement], temp).trim();
  const aip = (...args) => JSON.parse(run(bin, ["service", ...args], temp, env));
  let server;
  let lines;

  async function stop() {
    if (server && server.exitCode === null && server.signalCode === null) {
      const ended = once(server, "exit");
      server.kill("SIGTERM");
      const [code] = await ended;
      assert.equal(code, 0, "native service shuts down cleanly");
    }
    lines?.close();
    server = undefined;
  }

  async function start() {
    server = spawn(bin, ["service", "serve", app, "--config", config], {
      cwd: temp, env: { ...process.env, ...env }, stdio: ["ignore", "pipe", "pipe"],
    });
    let stderr = "";
    server.stderr.on("data", (chunk) => { stderr += chunk; });
    lines = createInterface({ input: server.stdout });
    const deadline = new Promise((_, reject) => setTimeout(() => reject(new Error(`service startup timeout: ${stderr}`)), 30_000).unref());
    const event = await Promise.race([
      once(lines, "line").then(([line]) => JSON.parse(line)),
      once(server, "exit").then(([code]) => { throw new Error(`service exited: ${code} ${stderr}`); }),
      deadline,
    ]);
    assert.equal(event.event, "listening");
    return `http://${event.address}`;
  }

  function fromManifest(rows) {
    return rows.map(({ ordinal, uuid, label }) => ({ id: String(ordinal), record: { id: uuid, label } }));
  }

  function persisted() {
    const result = sql(`SELECT json_agg(json_build_object('id',c.ordinal::text,'record',json_build_object('id',r.record_uuid::text,'label',r.label)) ORDER BY c.ordinal)
      FROM ${source}.catalog_entry c JOIN ${source}.archive_record r ON r.record_uuid=c.record_id;`);
    return JSON.parse(result);
  }

  try {
    assert.equal(new Set(manifest.map((r) => r.ordinal)).size, manifest.length);
    assert.equal(new Set(manifest.map((r) => r.uuid)).size, manifest.length);
    assert.ok(manifest.every((r, i) => r.ordinal < floor && (i === 0 || r.ordinal > manifest[i - 1].ordinal)));
    assert.notDeepEqual(manifest.map((r) => r.uuid), manifest.map((r) => r.uuid).sort());

    sql(`CREATE DATABASE ${dbname} TEMPLATE template0 ENCODING 'UTF8';`, "postgres");
    sql(`
      CREATE SCHEMA ${source};
      CREATE TABLE ${source}.archivist (id bigint PRIMARY KEY);
      CREATE TABLE ${source}.archive_record (record_uuid uuid PRIMARY KEY DEFAULT gen_random_uuid(), label text NOT NULL);
      CREATE TABLE ${source}.catalog_entry (ordinal bigserial PRIMARY KEY, record_id uuid NOT NULL UNIQUE REFERENCES ${source}.archive_record(record_uuid));
      INSERT INTO ${source}.archivist(id) VALUES (1);
      INSERT INTO ${source}.archive_record(record_uuid,label) VALUES
        ${manifest.map((r) => `('${r.uuid}','${r.label}')`).join(",")};
      INSERT INTO ${source}.catalog_entry(ordinal,record_id) VALUES
        ${manifest.map((r) => `(${r.ordinal},'${r.uuid}')`).reverse().join(",")};
      SELECT setval(pg_get_serial_sequence('${source}.catalog_entry','ordinal'),${floor},true);
    `);
    assert.deepEqual(persisted(), fromManifest(manifest));

    const idp = join(temp, "idp");
    const token = run(process.execPath, [join(root, "product/tools/dev-jwt.mjs"), "--dir", idp, "--subject", "archivist-1"], temp).trim();
    const settings = {
      schema, database_url_env: "AIP_ARCHIVE_ORDER_DB", listen: "127.0.0.1:0", wire: "decimal",
      auth: { issuer: "https://issuer.example", audience: "aip-api", jwks: { kind: "file", path: join(idp, "jwks.json") } },
    };
    writeFileSync(config, JSON.stringify(settings));
    assert.equal(aip("introspect", "--config", config, "--source-schema", source, "--out", draft, "--mapping-out", mapping).ok, true);
    const map = JSON.parse(readFileSync(mapping, "utf8"));
    assert.equal(map.schema, source);
    assert.deepEqual(map.tables.ArchiveRecord.columns, { id: "record_uuid", label: "label" });
    assert.deepEqual(map.tables.CatalogEntry.columns, { id: "ordinal", record: "record_id" });
    writeFileSync(app, definition);
    assert.equal(aip("check", app).ok, true);
    writeFileSync(config, JSON.stringify({ ...settings, external_mapping: mapping }));
    const plan = aip("adopt-external", app, "--config", config);
    assert.deepEqual(plan.businessDDL, []);
    assert.equal(aip("adopt-external", app, "--config", config, "--apply", plan.digest).ok, true);
    assert.equal(aip("adopt-external", app, "--config", config, "--apply", plan.digest).alreadyApplied, true);
    assert.deepEqual(persisted(), fromManifest(manifest));
    assert.equal(aip("provision", "--config", config).ok, true);
    assert.equal(aip("principal", "--config", config, "bind", "--subject", "archivist-1", "--actor", "1").ok, true);
    assert.equal(aip("gen", app, "--wire", "decimal", "--out", binding).ok, true);
    const fingerprint = /^export const contractFingerprint = "([0-9a-f]{64})";/mu.exec(readFileSync(binding, "utf8"))?.[1];
    assert.ok(fingerprint);

    let base = await start();
    const post = async (route, body) => {
      const response = await fetch(`${base}${route}`, {
        method: "POST", body: JSON.stringify(body),
        headers: { authorization: `Bearer ${token}`, "x-aip-contract": fingerprint, "content-type": "application/json" },
        signal: AbortSignal.timeout(15_000),
      });
      const result = await response.json();
      assert.equal(response.ok, true, JSON.stringify(result));
      return result;
    };
    const read = () => post("/read", { query: {
      read: "CatalogEntry", select: ["id", { record: { select: ["id", "label"] } }], sort: [{ field: "id" }],
    } });
    const create = (label, key) => post("/apply", { key, request: { atomic: [
      { create: "ArchiveRecord", values: { label } },
      { create: "CatalogEntry", values: {}, refs: { record: { created: 0 } } },
    ] } });
    assert.deepEqual((await read()).rows, fromManifest(manifest));
    const first = await create("granite", "catalog-first");
    assert.equal(first.ok, true, JSON.stringify(first));
    assert.equal(first.created.length, 2);
    const firstRecord = first.created[0].id;
    const firstOrdinal = Number(first.created[1].id);
    assert.ok(firstOrdinal > floor);
    assert.ok(!manifest.some((r) => r.uuid === firstRecord));
    const firstExpected = [...manifest, { uuid: firstRecord, ordinal: firstOrdinal, label: "granite" }];
    assert.deepEqual((await read()).rows, fromManifest(firstExpected));
    assert.deepEqual(persisted(), fromManifest(firstExpected));

    await stop();
    base = await start();
    assert.deepEqual((await read()).rows, fromManifest(firstExpected));
    const replay = await create("granite", "catalog-first");
    assert.equal(replay.replayed, true, JSON.stringify(replay));
    assert.deepEqual(replay.created, first.created);
    assert.deepEqual(persisted(), fromManifest(firstExpected));

    const second = await create("schist", "catalog-second");
    assert.equal(second.ok, true, JSON.stringify(second));
    assert.equal(second.created.length, 2);
    const nextOrdinal = Number(second.created[1].id);
    const nextRecord = second.created[0].id;
    assert.ok(nextOrdinal > firstOrdinal);
    assert.ok(nextRecord !== firstRecord && !manifest.some((r) => r.uuid === nextRecord));
    const expected = fromManifest([...firstExpected, { ordinal: nextOrdinal, uuid: nextRecord, label: "schist" }]);
    assert.deepEqual((await read()).rows, expected);
    assert.deepEqual(persisted(), expected);
    assert.equal(Number(sql(`SELECT count(*) FROM ${source}.archive_record;`)), expected.length);
    assert.equal(Number(sql(`SELECT last_value FROM ${source}.catalog_entry_ordinal_seq;`)), nextOrdinal);
  } finally {
    try { await stop(); } finally {
      sql(`DROP DATABASE IF EXISTS ${dbname} WITH (FORCE);`, "postgres");
      rmSync(temp, { recursive: true, force: true });
    }
  }
});
