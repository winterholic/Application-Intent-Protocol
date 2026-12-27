// SEC-09: stored-field encryption on the served product path (`aip service init/serve/rekey`, PostgreSQL).
//
// Every assertion runs through the real binary, the generated TypeScript binding and installed `@aip/sdk` client, and then looks
// at the database directly: no plaintext at rest, only `$encrypted` markers in the audit, blind-index equality search and its
// uniqueness, online data-key promotion, KEK rewrap, restart with the key source, and pg_dump/pg_restore without the key.
//
//   cargo build -p aip-cli && node --test --test-concurrency=1 product/tests/encryption-served.test.mjs
import assert from "node:assert/strict";
import { createHash, randomBytes } from "node:crypto";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { startFixture, cleanupTemp, root, run, binary } from "../test-support/service-fixture.mjs";
import { withDatabase } from "../test-support/postgres-guard.mjs";

const sdkEntry = join(root, "product/sdk/index.ts");
const { connect } = await import(sdkEntry);
const definition = readFileSync(join(root, "product/tests/fixtures/encryption-served/app.aip"), "utf8");
const fixtures = [];
after(async () => {
  for (const f of fixtures) {
    // `restart` replaces the child the fixture knows about.
    if (f.child && f.child.exitCode === null) {
      f.child.kill("SIGTERM");
      await once(f.child, "exit");
    }
    await f.stop();
  }
  cleanupTemp();
});

const key = () => randomBytes(32).toString("base64");
const KEK = "AIP_SEC09_KEK";
const seed = `
INSERT INTO \${S}.member(id) VALUES (1),(2);
INSERT INTO \${S}.project(id) VALUES (1),(2),(3);
`;
const encryption = { encryption: { kind: "env", name: KEK, active: "k1" }, encryption_index: { key: "k1" } };

async function boot(extra = {}, kek = `k1:${key()}`) {
  if (kek === null) delete process.env[KEK];
  else process.env[KEK] = kek;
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

const audit = (f) => JSON.parse(run(binary, ["service", "audit", "--config", f.configPath, "list"])).audit;
const infraOf = (schema) => `aip_infra_${createHash("sha256").update(schema).digest("hex").slice(0, 52)}`;
const dumpAll = (f) =>
  f.sql("SELECT row_to_json(s)::text FROM ${S}.secret s") +
  f.sql(`SELECT row_to_json(a)::text FROM ${infraOf(f.schema)}.aip_audit a`) +
  f.sql("SELECT row_to_json(i)::text FROM ${S}.aip_idem i");

test("edits re-seal and re-index, uniqueness holds on the blind index, and audit and idempotency records carry no plaintext", { timeout: 240_000 }, async () => {
  const f = await boot();
  const c = f.client();
  const ids = [];
  for (const [n, values] of [["a", { body: "body-one-secret", token: "tok-one", note: "note-one-secret" }], ["b", { body: "body-two-secret", token: "tok-two" }]]) {
    const r = await c.bundle(create(values), { key: `enc-seed-000${n}` });
    assert.equal(r.ok, true, JSON.stringify(r));
  }
  const rows = await read(c);
  ids.push(...rows.map((r) => r.id));

  // Uniqueness is enforced on the index of the encrypted field, not on ciphertext (which is different every time).
  const dup = await c.bundle(create({ body: "other-body", token: "tok-one" }), { key: "enc-dup-0001" });
  assert.equal(dup.ok, false);
  assert.match(dup.code, /ALREADY_EXISTS/u, JSON.stringify(dup));
  assert.equal((await read(c)).length, 2);

  // A patch re-seals the changed cells and moves the index: the old value no longer finds the row, the new one does.
  const before = f.sql(`SELECT body || '|' || token || '|' || token__bidx FROM \${S}.secret WHERE id=${ids[0]}`);
  const edited = await c.apply({ apply: "Secret.revise", target: { ids: [ids[0]] }, values: { body: "body-one-edited", token: "tok-one-edited", note: null } }, { key: "enc-edit-0001" });
  assert.equal(edited.ok, true, JSON.stringify(edited));
  const after = f.sql(`SELECT body || '|' || token || '|' || token__bidx FROM \${S}.secret WHERE id=${ids[0]}`);
  assert.notEqual(before, after);
  assert.deepEqual(await read(c, [{ field: "token", op: "eq", value: "tok-one" }]), []);
  const moved = await read(c, [{ field: "token", op: "eq", value: "tok-one-edited" }]);
  assert.deepEqual(moved.map((r) => [r.body, r.note, r.version]), [["body-one-edited", null, 1]]);
  // The freed value can be taken again; the taken one cannot.
  assert.equal((await c.bundle(create({ body: "zz-reuse-value", token: "tok-one" }), { key: "enc-reuse-0001" })).ok, true);
  assert.equal((await c.bundle(create({ body: "zz-clash-value", token: "tok-one-edited" }), { key: "enc-reuse-0002" })).ok, false);
  // Clearing a nullable encrypted field stores NULL.
  assert.equal(f.sql(`SELECT note IS NULL FROM \${S}.secret WHERE id=${ids[0]}`), "t");

  // Replay of an applied key answers from the journal without running it again.
  const replay = await c.apply({ apply: "Secret.revise", target: { ids: [ids[0]] }, values: { body: "body-one-edited", token: "tok-one-edited", note: null } }, { key: "enc-edit-0001" });
  assert.equal(replay.replayed, true);
  assert.equal(f.sql(`SELECT version FROM \${S}.secret WHERE id=${ids[0]}`), "1");
  // The same key with another value is a different request, never a replay.
  const clash = await c.apply({ apply: "Secret.revise", target: { ids: [ids[0]] }, values: { body: "zz-different-value", token: "tok-one-edited", note: null } }, { key: "enc-edit-0001" });
  assert.equal(clash.ok, false);

  // compose over a plain transition on a row with encrypted cells leaves the cells alone.
  const composed = await f.post("/apply", { request: { compose: "Secret", targets: { ids: [ids[1]] }, steps: [{ transition: "retitle" }] }, key: "enc-compose-0001" });
  assert.equal(composed.body.ok, true, JSON.stringify(composed.body));
  assert.equal((await read(c)).find((r) => r.id === ids[1]).body, "body-two-secret");

  // Delete leaves no ciphertext or plaintext of that row behind.
  const erased = await c.apply({ apply: "Secret.erase", target: { ids: [ids[1]] } }, { key: "enc-erase-0001" });
  assert.equal(erased.ok, true, JSON.stringify(erased));
  assert.equal(f.sql(`SELECT count(*) FROM \${S}.secret WHERE id=${ids[1]}`), "0");

  // Audit and the idempotency journal: only `$encrypted` markers and keyed fingerprints, never a value.
  const text = dumpAll(f) + JSON.stringify(audit(f));
  for (const plain of ["body-one-secret", "note-one-secret", "tok-one", "body-one-edited", "tok-one-edited", "body-two-secret", "tok-two", "zz-different-value", "zz-reuse-value", "zz-clash-value"]) {
    assert.ok(!text.includes(plain), `${plain} must not appear in rows, audit or the journal`);
  }
  assert.ok(audit(f).some((r) => JSON.stringify(r).includes('"$encrypted":true')), "audit records carry the marker");
});

// Restarts the service of a fixture, optionally with another key source or index configuration. Resolves with the listening line,
// or with the refusal the process printed before it exited.
async function restart(f, { env = {}, config } = {}) {
  if (f.child && f.child.exitCode === null) {
    f.child.kill("SIGTERM");
    await once(f.child, "exit");
  }
  f.child = null;
  if (config) writeFileSync(f.configPath, JSON.stringify({ ...JSON.parse(readFileSync(f.configPath, "utf8")), ...config }));
  const child = spawn(binary, ["service", "serve", f.appPath, "--config", f.configPath], {
    cwd: root, env: { ...process.env, AIP_TEST_DATABASE: process.env.AIP_TEST_DATABASE_URL, ...env }, stdio: ["ignore", "pipe", "pipe"],
  });
  f.child = child;
  let out = "";
  let err = "";
  // `f.stderr` is a read-only view of the fixture's own first process (service-fixture.mjs), so a restarted process keeps its log in `err`.
  child.stderr.on("data", (chunk) => { err += chunk; });
  return new Promise((resolve) => {
    child.stdout.on("data", (chunk) => {
      out += chunk;
      if (!out.includes("\n")) return;
      const line = JSON.parse(out.split("\n")[0]);
      if (line.event === "listening") f.base = `http://${line.address}`;
      resolve(line);
    });
    // A refused start prints its typed error as one JSON line on stderr and exits.
    child.once("exit", () => {
      const line = (out || err).trim().split("\n").find((text) => text.startsWith("{"));
      resolve(line ? JSON.parse(line) : { ok: false, code: "EXITED" });
    });
  });
}
const post = async (f, path, body, token = "user") => {
  const response = await fetch(f.base + path, {
    method: "POST",
    headers: { "content-type": "application/json", authorization: `Bearer ${f.tokens[token]}`, "x-aip-contract": f.fingerprint },
    body: JSON.stringify(body),
  });
  return response.json();
};

test("a caller cannot choose ids, index values or frames, and tampered or swapped cells never open", { timeout: 240_000 }, async () => {
  const f = await boot();
  const c = f.client();
  for (const [n, extra] of [[1, { project: "1", body: "swap-one", token: "tok-swap-1" }], [2, { project: "2", body: "swap-two", token: "tok-swap-2" }]]) {
    assert.equal((await c.bundle(create(extra), { key: `enc-attack-000${n}` })).ok, true);
  }
  const ids = (await read(c)).map((r) => r.id);

  // The sealed id binds the cell; a client-chosen id or index value is not part of the create contract.
  const withId = await c.bundle(create({ id: "999", body: "x", token: "tok-x" }), { key: "enc-attack-id-1" });
  assert.equal(withId.ok, false);
  assert.equal(withId.code, "WIRE.FIELD_NOT_EXPOSED");
  const withIndex = await c.bundle(create({ body: "x", token: "tok-y", token__bidx: "bidx_v1:k1:AAAA" }), { key: "enc-attack-bidx-1" });
  assert.equal(withIndex.ok, false);
  assert.equal(withIndex.code, "WIRE.FIELD_NOT_EXPOSED");

  // Text that looks like a sealed frame is the caller's value: it is sealed like any other and read back verbatim.
  const framed = await c.bundle(create({ body: "v2:1:fake:1:AAAA", token: "tok-framed" }), { key: "enc-attack-frame-1" });
  assert.equal(framed.ok, true, JSON.stringify(framed));
  assert.equal((await read(c, [{ field: "token", op: "eq", value: "tok-framed" }]))[0].body, "v2:1:fake:1:AAAA");
  assert.notEqual(f.sql("SELECT body FROM ${S}.secret WHERE token__bidx=(SELECT token__bidx FROM ${S}.secret ORDER BY id DESC LIMIT 1)"), "v2:1:fake:1:AAAA");

  const readAll = (select) => f.post("/read", { query: { read: "Secret", select } });
  const column = (name, id) => f.sql(`SELECT ${name} FROM \${S}.secret WHERE id=${id}`);
  const put = (name, id, value) => f.sql(`UPDATE \${S}.secret SET ${name}='${value}' WHERE id=${id}`);

  // Swapping frames across scopes: the frame names another project's data key, which is not a key of this row's scope.
  const [body0, body1] = [column("body", ids[0]), column("body", ids[1])];
  put("body", ids[0], body1);
  const crossScope = await readAll(["id", "body"]);
  assert.equal(crossScope.body.ok, false);
  assert.match(crossScope.body.code, /^WIRE\.ENCRYPTION_(CORRUPTED|UNAVAILABLE)$/u);
  put("body", ids[0], body0);
  assert.equal((await readAll(["id", "body"])).body.ok, true, "restoring the original frame heals the read");

  // Swapping within one scope: the service-scope `token` cells share one data key, only the authenticated row identity tells them apart.
  const [token0, token1] = [column("token", ids[0]), column("token", ids[1])];
  put("token", ids[0], token1);
  const sameScope = await readAll(["id", "token"]);
  assert.equal(sameScope.body.code, "WIRE.ENCRYPTION_CORRUPTED");
  put("token", ids[0], token0);

  // Plaintext written behind the service's back is not served as if it were data.
  put("body", ids[1], "planted plaintext");
  assert.equal((await readAll(["id", "body"])).body.code, "WIRE.ENCRYPTION_CORRUPTED");
  put("body", ids[1], body1);
  assert.equal((await readAll(["id", "body", "token"])).body.ok, true);
});

test("what an encrypted field cannot do is refused: ordering, ranges, unlisted filters and aggregates", { timeout: 240_000 }, async () => {
  const f = await boot();
  const c = f.client();
  assert.equal((await c.bundle(create({ body: "b", token: "tok-q" }), { key: "enc-refuse-0001" })).ok, true);
  // Contract level: only `token.eq` is declared; the reply names what is not allowed.
  for (const query of [
    { read: "Secret", select: ["id"], filter: [{ field: "token", op: "like", value: "tok%" }] },
    { read: "Secret", select: ["id"], filter: [{ field: "body", op: "eq", value: "b" }] },
    { read: "Secret", select: ["id"], sort: [{ field: "token", dir: "asc" }] },
  ]) {
    const reply = await f.post("/read", { query });
    assert.equal(reply.body.ok, false, JSON.stringify(query));
    assert.match(reply.body.code, /^WIRE\./u);
  }
  // Definition level: the same intents are refused when the definition is checked, with typed codes, in the definition itself.
  const refusals = [
    ["filter token.eq", "filter token.eq, token.gt", "DEF.ENCRYPTED_FILTER_FORBIDDEN"],
    ["filter token.eq", "filter body.eq", "DEF.ENCRYPTED_FILTER_FORBIDDEN"],
    ["sort id", "sort token", "DEF.ENCRYPTED_SORT_FORBIDDEN"],
  ];
  for (const [from, to, code] of refusals) {
    const file = join(mkdtempSync(join(tmpdir(), "aip-sec09-def-")), "app.aip");
    writeFileSync(file, definition.replace(from, to));
    const checked = run(binary, ["service", "check", file], { allowFail: true });
    assert.notEqual(checked.status, 0, to);
    assert.ok(`${checked.stdout}${checked.stderr}`.includes(code), `${to}: ${checked.stdout}`);
  }
  const withAggregate = (over) => definition.replace("  unique token", `  aggregate total: Int { source Secret; sourceAccess anyone(actor); callerFilter none; rowOutput none; release sum(${over}) }\n  unique token`);
  const aggregate = join(mkdtempSync(join(tmpdir(), "aip-sec09-def-")), "app.aip");
  writeFileSync(aggregate, withAggregate("version"));
  assert.equal(run(binary, ["service", "check", aggregate], { allowFail: true }).status, 0, "an aggregate over a plain field is fine");
  writeFileSync(aggregate, withAggregate("body"));
  const refused = run(binary, ["service", "check", aggregate], { allowFail: true });
  assert.notEqual(refused.status, 0);
  assert.ok(`${refused.stdout}${refused.stderr}`.includes("DEF.ENCRYPTED_AGGREGATE_FORBIDDEN"), refused.stdout);
});

const cli = (f, args, env = {}) => run(binary, ["service", ...args], { env });
const infra = (f) => infraOf(f.schema);
const deks = (f, scope = "service") =>
  f.sql(`SELECT string_agg(version || ':' || state || ':' || kek_id, ',' ORDER BY version) FROM ${infra(f)}.aip_encryption_deks WHERE scope_kind LIKE '${scope}%'`);
const versions = (f, column) => f.sql(`SELECT string_agg(DISTINCT split_part(${column}, ':', 4), ',') FROM \${S}.secret WHERE ${column} IS NOT NULL`);
const secretTable = { table: "secret", id_column: "id", resource: "Secret" };
const serviceTargets = [{ ...secretTable, column: "token", field: "token" }, { ...secretTable, column: "note", field: "note" }];
const refTargets = [{ ...secretTable, column: "body", field: "body" }];
const rekeyOptions = (f, options) => {
  const path = join(mkdtempSync(join(tmpdir(), "aip-sec09-rekey-")), "options.json");
  writeFileSync(path, JSON.stringify({ holder_id: "operator-1", ...options }));
  return path;
};
const OPERATOR = "ops-alice";
const rekey = (f, options, env) =>
  JSON.parse(cli(f, ["rekey", "--config", f.configPath, "--options", rekeyOptions(f, options)], { AIP_OPERATOR: OPERATOR, ...env }));
const service = (action) => ({ action, scope_kind: "service", scope_id: "global", targets: serviceTargets });
const refs = (action) => ({ action, scope_kind: "ref", scope_resource: "Project", scope_id: "*", targets: refTargets });

test("key lifecycle while serving: data-key promotion and sweep, KEK rewrap, index key rotation, then the old KEK is dropped", { timeout: 420_000 }, async () => {
  const k1 = key();
  const k2 = key();
  const f = await boot({}, `k1:${k1}`);
  const c = () => f.client();
  const rows = [[1, "alpha"], [2, "beta"], [1, "gamma"]];
  for (const [project, name] of rows) {
    const r = await c().bundle(create({ project: String(project), body: `body-${name}`, token: `tok-${name}`, note: `note-${name}` }), { key: `life-seed-${name}-0001` });
    assert.equal(r.ok, true, JSON.stringify(r));
  }
  const expectAll = async (label) => {
    const read1 = await read(c());
    assert.deepEqual(read1.map((r) => [r.body, r.token]), [...rows.map(([, n]) => [`body-${n}`, `tok-${n}`]), ...extra], label);
    for (const [, name] of [...rows, ...extra.map((e) => [0, e[0].slice(5)])]) {
      assert.equal((await read(c(), [{ field: "token", op: "eq", value: `tok-${name}` }])).length, 1, `${label}: search ${name}`);
    }
  };
  const extra = [];
  await expectAll("initial");
  assert.equal(deks(f), "1:ACTIVE:k1");

  // 1. Promote the service data key while the service keeps answering; a write between the steps seals under the new generation.
  const promoted = rekey(f, service("promote"));
  assert.equal(promoted.outcome.promoted, 1, JSON.stringify(promoted));
  assert.equal(deks(f), "1:RETIRED:k1,2:ACTIVE:k1");
  assert.equal(versions(f, "token"), "2");
  assert.equal(versions(f, "note"), "2");
  const during = await c().bundle(create({ project: "1", body: "body-delta", token: "tok-delta", note: "note-delta" }), { key: "life-seed-delta-0001" });
  assert.equal(during.ok, true);
  extra.push(["body-delta", "tok-delta"]);
  assert.equal(versions(f, "token"), "2");
  await expectAll("after service promotion");
  // The sweep is repeatable and has nothing left.
  assert.deepEqual(rekey(f, service("sweep")).outcome.reports, []);

  // 2. Every project's data key, one scope at a time under one command.
  const projectKeys = rekey(f, refs("promote"));
  assert.equal(projectKeys.outcome.promoted, 2, JSON.stringify(projectKeys));
  assert.equal(versions(f, "body"), "2");
  await expectAll("after reference-scope promotion");

  // 3. KEK rotation: the key source gains k2 (active) and keeps k1; data keys are rewrapped, cells are untouched.
  const ring = `k2:${k2},k1:${k1}`;
  const cells = f.sql("SELECT md5(string_agg(body || token, '' ORDER BY id)) FROM ${S}.secret");
  await restart(f, { env: { [KEK]: ring }, config: { encryption: { kind: "env", name: KEK, active: "k2" } } });
  assert.equal(rekey(f, service("rewrap"), { [KEK]: ring }).outcome.rewrapped, 1, "the active service data key; the retired generation holds no cells");
  assert.equal(rekey(f, refs("rewrap"), { [KEK]: ring }).outcome.rewrapped, 2);
  assert.equal(f.sql(`SELECT string_agg(DISTINCT kek_id, ',') FROM ${infra(f)}.aip_encryption_deks WHERE state <> 'RETIRED'`), "k2");
  assert.equal(f.sql("SELECT md5(string_agg(body || token, '' ORDER BY id)) FROM ${S}.secret"), cells, "rewrap does not touch a cell");
  await expectAll("after KEK rewrap");

  // 4. Index key rotation: dual write, reindex, flip, then the live index key moves to k2.
  await restart(f, { env: { [KEK]: ring }, config: { encryption_index: { key: "k1", next: "k2" } } });
  const fresh = await c().bundle(create({ project: "2", body: "body-eps", token: "tok-eps", note: "note-eps" }), { key: "life-seed-eps-0001" });
  assert.equal(fresh.ok, true);
  extra.push(["body-eps", "tok-eps"]);
  assert.equal(f.sql("SELECT count(*) FILTER (WHERE token__bidx_next IS NOT NULL) || '/' || count(*) FROM ${S}.secret"), "1/5", "only the new row has its staged tag");
  await expectAll("while rotating");
  const reindexed = rekey(f, { action: "reindex" }, { [KEK]: ring });
  assert.equal(reindexed.outcome.columns[0].rows, 4, JSON.stringify(reindexed));
  assert.equal(f.sql("SELECT count(*) FILTER (WHERE token__bidx_next IS NOT NULL) FROM ${S}.secret"), "5");
  const flipped = rekey(f, { action: "flip" }, { [KEK]: ring });
  assert.equal(flipped.outcome.columns[0].rows, 5, JSON.stringify(flipped));
  await expectAll("after the flip while next is still configured");
  // SEC-11: every maintenance command so far is in the business audit, recorded before it ran and again with its outcome, under the
  // operator that ran it and one trace id per command (the id the command printed), with no actor and no row value.
  const operatorRows = f.sql(`SELECT string_agg(transition || ':' || operator || ':' || coalesce(actor_id::text, '-'), ',' ORDER BY id) FROM ${infra(f)}.aip_audit WHERE via = 'operator'`);
  const pair = () => `$rekey.begin:${OPERATOR}:-,$rekey.end:${OPERATOR}:-`;
  assert.equal(operatorRows, [1, 2, 3, 4, 5, 6, 7].map(pair).join(","), operatorRows);
  assert.match(promoted.traceId, /^[0-9a-f]{32}$/);
  assert.equal(f.sql(`SELECT string_agg(transition || ':' || (after->>'action'), ',' ORDER BY id) FROM ${infra(f)}.aip_audit WHERE trace_id = '${promoted.traceId}'`), "$rekey.begin:promote,$rekey.end:promote");
  assert.equal(f.sql(`SELECT after->>'dbRole' IS NOT NULL AND after::text NOT LIKE '%tok-%' FROM ${infra(f)}.aip_audit WHERE trace_id = '${promoted.traceId}' AND transition = '$rekey.end'`), "t");
  assert.equal(JSON.parse(cli(f, ["audit", "--config", f.configPath, "list", "--via", "operator", "--trace-id", promoted.traceId])).audit.length, 2);
  await restart(f, { env: { [KEK]: ring }, config: { encryption_index: { key: "k2" } } });
  assert.equal(f.sql("SELECT string_agg(DISTINCT split_part(token__bidx, ':', 2), ',') FROM ${S}.secret"), "k2");
  await expectAll("after the index key moved to k2");

  // 5. k1 is no longer referenced by a data key or an index: the key source drops it and everything still works.
  const only = `k2:${k2}`;
  const started = await restart(f, { env: { [KEK]: only }, config: { encryption: { kind: "env", name: KEK, active: "k2" } } });
  assert.equal(started.event, "listening", JSON.stringify(started));
  await expectAll("without k1");
  const last = await c().bundle(create({ body: "body-zeta", token: "tok-zeta" }), { key: "life-seed-zeta-0001" });
  assert.equal(last.ok, true);
});

test("startup refuses a missing, mismatched or unknown key source before binding", { timeout: 240_000 }, async () => {
  const k1 = key();
  const f = await boot({}, `k1:${k1}`);
  assert.equal((await c0(f).bundle(create({ body: "b", token: "tok-boot" }), { key: "boot-0001" })).ok, true);
  const refusal = async (env, config) => (await restart(f, { env, config })).code;
  // The source of the key is absent.
  assert.equal(await refusal({ [KEK]: "" }), "ENCRYPTION_KEY_UNAVAILABLE");
  // The key id is the right one, the key material is not (a restore next to another deployment's key).
  assert.equal(await refusal({ [KEK]: `k1:${key()}` }), "ENCRYPTION_KEY_MISMATCH");
  // The data keys name k1 and the key source no longer supplies it.
  assert.equal(await refusal({ [KEK]: `k9:${key()}` }, { encryption: { kind: "env", name: KEK, active: "k9" }, encryption_index: { key: "k9" } }), "ENCRYPTION_KEY_MISSING");
  // No encryption section at all.
  assert.equal(await refusal({}, { encryption: null }), "ENCRYPTION_CONFIG_REQUIRED");
  // lookup: eq without an index key.
  assert.equal(await refusal({ [KEK]: `k1:${k1}` }, { encryption: { kind: "env", name: KEK, active: "k1" }, encryption_index: null }), "ENCRYPTION_INDEX_KEY_REQUIRED");
  // Back to the right configuration: the data is intact.
  const ok = await restart(f, { env: { [KEK]: `k1:${k1}` }, config: { encryption_index: { key: "k1" } } });
  assert.equal(ok.event, "listening", JSON.stringify(ok));
  assert.equal((await read(c0(f))).length, 1);
});
const c0 = (f) => f.client();

test("backup and restore with the real pg_dump and pg_restore: ciphertext only in the dump; the restore needs its key source", { timeout: 300_000 }, async () => {
  const k1 = key();
  const f = await boot({}, `k1:${k1}`);
  const c = f.client();
  for (const [project, name] of [[1, "alpha"], [2, "beta"]]) {
    assert.equal((await c.bundle(create({ project: String(project), body: `dump-body-${name}`, token: `dump-tok-${name}`, note: `dump-note-${name}` }), { key: `dump-seed-${name}-0001` })).ok, true);
  }
  const source = process.env.AIP_TEST_DATABASE_URL;
  const admin = process.env.AIP_TEST_ADMIN_URL;
  const restored = `aip_test_sec09_restore_${process.pid}`;
  const dir = mkdtempSync(join(tmpdir(), "aip-sec09-dump-"));
  const archive = join(dir, "deployment.dump");
  const psqlAdmin = (sql) => run("psql", [admin, "-X", "-v", "ON_ERROR_STOP=1", "-q", "-c", sql]);
  try {
    run("pg_dump", ["-Fc", "-n", f.schema, "-n", infra(f), "-f", archive, source]);
    // The archive is what leaves the machine: it holds frames and tags, not one value.
    const text = run("pg_restore", ["-f", "-", archive], { timeout: 120_000 });
    assert.match(text, /v2:/u);
    assert.match(text, /bidx_v1:k1:/u);
    for (const plain of ["dump-body-alpha", "dump-tok-alpha", "dump-note-alpha", "dump-body-beta", "dump-tok-beta"]) assert.ok(!text.includes(plain), `${plain} must not be in the backup`);
    psqlAdmin(`CREATE DATABASE ${restored}`);
    const target = withDatabase(source, restored);
    run("pg_restore", ["--no-owner", "-d", target, archive]);
    const fromRestore = (env, config) => restart(f, { env: { AIP_TEST_DATABASE: target, ...env }, config });
    // Restored next to nothing, next to another deployment's key, or next to a key source that lacks the wrapping KEK: refused.
    assert.equal((await fromRestore({}, { encryption: null })).code, "ENCRYPTION_CONFIG_REQUIRED");
    assert.equal((await fromRestore({ [KEK]: `k1:${key()}` }, { encryption: { kind: "env", name: KEK, active: "k1" } })).code, "ENCRYPTION_KEY_MISMATCH");
    assert.equal((await fromRestore({ [KEK]: `k7:${key()}` }, { encryption: { kind: "env", name: KEK, active: "k7" }, encryption_index: { key: "k7" } })).code, "ENCRYPTION_KEY_MISSING");
    // Restored with the original key source: the data reads and searches, and writes continue.
    const started = await fromRestore({ [KEK]: `k1:${k1}` }, { encryption: { kind: "env", name: KEK, active: "k1" }, encryption_index: { key: "k1" } });
    assert.equal(started.event, "listening", JSON.stringify(started));
    const rows = await read(f.client());
    assert.deepEqual(rows.map((r) => [r.body, r.token, r.note]), [["dump-body-alpha", "dump-tok-alpha", "dump-note-alpha"], ["dump-body-beta", "dump-tok-beta", "dump-note-beta"]]);
    assert.equal((await read(f.client(), [{ field: "token", op: "eq", value: "dump-tok-beta" }])).length, 1);
    assert.equal((await f.client().bundle(create({ body: "after-restore", token: "dump-tok-new" }), { key: "dump-after-0001" })).ok, true);
  } finally {
    if (f.child && f.child.exitCode === null) {
      f.child.kill("SIGTERM");
      await once(f.child, "exit");
    }
    psqlAdmin(`DROP DATABASE IF EXISTS ${restored} WITH (FORCE)`);
  }
});

// The key source can be a Vault-compatible provider (SEC-10): the KEK never touches the service configuration or the environment.
// Needs AIP_TEST_VAULT_ADDR and AIP_TEST_VAULT_TOKEN (a dev-mode server).
test("the key source can be a Vault-compatible provider and the service never falls back to the environment", { timeout: 240_000, skip: !process.env.AIP_TEST_VAULT_ADDR }, async () => {
  const addr = process.env.AIP_TEST_VAULT_ADDR;
  const token = process.env.AIP_TEST_VAULT_TOKEN;
  const spec = `k1:${key()}`;
  const put = await fetch(`${addr}/v1/secret/data/aip/sec09/kek`, { method: "PUT", headers: { "x-vault-token": token, "content-type": "application/json" }, body: JSON.stringify({ data: { spec } }) });
  assert.ok(put.ok, `vault seed failed: ${put.status}`);
  process.env.AIP_SEC09_VAULT_TOKEN = token;
  const secrets = (address) => ({ provider: { kind: "vault", addr: address, token_env: "AIP_SEC09_VAULT_TOKEN", timeout_ms: 800 }, map: { [KEK]: { path: "aip/sec09/kek", key: "spec" } } });
  const f = await boot({ secrets: secrets(addr) }, null);
  assert.equal(process.env[KEK], undefined, "the KEK is not in the environment");
  assert.equal((await f.client().bundle(create({ body: "vault-body", token: "vault-tok" }), { key: "vault-seed-0001" })).ok, true);
  assert.ok(!readFileSync(f.configPath, "utf8").includes(spec.slice(3)), "the configuration holds no key material");
  // Restart: the key is resolved from the provider again.
  assert.equal((await restart(f)).event, "listening");
  assert.equal((await read(f.client()))[0].body, "vault-body");
  // A provider that cannot be reached stops the start even when the environment carries a key.
  const unreachable = await restart(f, { env: { [KEK]: spec }, config: { secrets: secrets("http://127.0.0.1:9") } });
  assert.match(unreachable.code, /SECRET_PROVIDER_UNAVAILABLE/u, JSON.stringify(unreachable));
});

test("the Python SDK round-trips encrypted fields through the generated binding", { timeout: 240_000 }, async () => {
  process.env[KEK] = `k1:${key()}`;
  const f = await startFixture({ definition, actors: { user: 1 }, python: true, seed, sdkImport: sdkEntry, config: { ...encryption, developer_diagnostics: true } });
  fixtures.push(f);
  const script = join(f.dir, "encrypted_roundtrip.py");
  writeFileSync(script, `
from aip_sdk import connect
from binding import CONTRACT_FINGERPRINT
c = connect(${JSON.stringify(f.base)}, ${JSON.stringify(f.tokens.user)}, CONTRACT_FINGERPRINT)
made = c.bundle([{"create": "Secret", "values": {"owner": "1", "project": "1", "title": "t", "version": 0, "body": "py-body", "token": "py-token", "note": None}}], key="py-enc-create-0001")
assert made["ok"] is True, made
rows = c.read({"read": "Secret", "select": ["id", "body", "token", "note"], "sort": [{"field": "id", "dir": "asc"}]})
assert [(r["body"], r["token"], r["note"]) for r in rows] == [("py-body", "py-token", None)], rows
found = c.read({"read": "Secret", "select": ["id", "body"], "filter": [{"field": "token", "op": "eq", "value": "py-token"}]})
assert [r["body"] for r in found] == ["py-body"], found
assert c.read({"read": "Secret", "select": ["id"], "filter": [{"field": "token", "op": "eq", "value": "nope"}]}) == []
edit = c.apply({"apply": "Secret.revise", "target": {"ids": [rows[0]["id"]]}, "values": {"body": "py-body-2", "token": "py-token-2", "note": "py-note"}}, key="py-enc-edit-0001")
assert edit["ok"] is True, edit
after = c.read({"read": "Secret", "select": ["id", "body", "token", "note"], "filter": [{"field": "token", "op": "eq", "value": "py-token-2"}]})
assert [(r["body"], r["note"]) for r in after] == [("py-body-2", "py-note")], after
print("python encrypted round trip ok")
`);
  // The generated module is named after the definition; import it as \`binding\`.
  const out = run("python3", [script], { cwd: f.dir, env: { PYTHONPATH: `${f.dir}:${join(root, "product/python")}` }, timeout: 90_000 });
  assert.match(out, /python encrypted round trip ok/u);
  assert.ok(!f.sql("SELECT row_to_json(s)::text FROM ${S}.secret s").includes("py-body"), "the Python client's values are not stored in the clear");
});
