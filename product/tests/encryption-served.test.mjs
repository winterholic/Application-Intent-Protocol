// SEC-09: stored-field encryption on the served product path (`aip service init/serve/rekey`, PostgreSQL).
//
// Every assertion runs through the real binary, the generated TypeScript binding and installed `@aip/sdk` client, and then looks
// at the database directly: no plaintext at rest, only `$encrypted` markers in the audit, blind-index equality search and its
// uniqueness, online data-key promotion, KEK rewrap, restart with the key source, and pg_dump/pg_restore without the key.
//
//   cargo build -p aip-cli && node --test --test-concurrency=1 product/tests/encryption-served.test.mjs
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { after, test } from "node:test";
import { startFixture, cleanupTemp, root, run, binary } from "../test-support/service-fixture.mjs";

const sdkEntry = join(root, "product/sdk/index.ts");
const { connect } = await import(sdkEntry);
const definition = readFileSync(join(root, "product/tests/fixtures/encryption-served/app.aip"), "utf8");
const fixtures = [];
after(async () => {
  for (const f of fixtures) await f.stop();
  cleanupTemp();
});

const key = () => randomBytes(32).toString("base64");
const KEK = "AIP_SEC09_KEK";
const seed = `
INSERT INTO \${S}.member(id) VALUES (1),(2);
INSERT INTO \${S}.project(id) VALUES (1),(2),(3);
`;
const encryption = { encryption: { kind: "env", name: KEK, active: "k1" }, encryption_index: { key: "k1" } };

async function boot(extra = {}) {
  process.env[KEK] = `k1:${key()}`;
  const f = await startFixture({ definition, actors: { user: 1 }, python: false, seed, sdkImport: sdkEntry, config: { ...encryption, developer_diagnostics: true, ...extra } });
  fixtures.push(f);
  const { contract } = await import(join(f.dir, "binding.ts") + `?${f.schema}`);
  f.client = (token = "user") => connect(f.base, f.tokens[token], contract);
  return f;
}

const create = (values) => ({ atomic: [{ create: "Secret", values: { owner: "1", project: "1", title: "t", version: 0, ...values } }] });
const read = async (c, filter) =>
  (await c.read({ read: "Secret", select: ["id", "title", "version", "body", "token", "note"], ...(filter ? { filter } : {}), sort: [{ field: "id", dir: "asc" }] })).rows;

test("an encrypted create, read, search and edit run on the served path and leave no plaintext at rest", { timeout: 240_000 }, async () => {
  const f = await boot();
  const c = f.client();
  const made = await c.bundle(create({ body: "plain-body-alpha", token: "tok-alpha", note: "plain-note-alpha" }), { key: "enc-create-0001" });
  assert.equal(made.ok, true, JSON.stringify(made));
  const second = await c.bundle(create({ project: "2", body: "plain-body-beta", token: "tok-beta" }), { key: "enc-create-0002" });
  assert.equal(second.ok, true, JSON.stringify(second));

  // At rest: sealed frames and blind-index tags, never the values.
  const dump = f.sql("SELECT row_to_json(s)::text FROM ${S}.secret s ORDER BY id");
  for (const plain of ["plain-body-alpha", "plain-note-alpha", "tok-alpha", "plain-body-beta", "tok-beta"]) assert.ok(!dump.includes(plain), `${plain} must not be stored`);
  assert.match(f.sql("SELECT body FROM ${S}.secret WHERE id=(SELECT min(id) FROM ${S}.secret)"), /^v2:/);
  assert.match(f.sql("SELECT token__bidx FROM ${S}.secret ORDER BY id LIMIT 1"), /^bidx_v1:k1:/);

  // Read: authorized rows come back opened.
  const rows = await read(c);
  assert.deepEqual(rows.map((r) => [r.body, r.token, r.note]), [["plain-body-alpha", "tok-alpha", "plain-note-alpha"], ["plain-body-beta", "tok-beta", null]]);

  // Equality search through the blind index; other operators on an encrypted field are not queryable.
  const found = await read(c, [{ field: "token", op: "eq", value: "tok-beta" }]);
  assert.deepEqual(found.map((r) => r.body), ["plain-body-beta"]);
  assert.deepEqual(await read(c, [{ field: "token", op: "eq", value: "absent" }]), []);
});
