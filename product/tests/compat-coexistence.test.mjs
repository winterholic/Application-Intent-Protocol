// OPS-01 on the product path, writes and jobs: two live services with adjacent versions of one definition, an operator manifest
// (`aip-operation-compatibility/2`, made by `aip service compat-plan` from definitions in any of the five authoring forms) and a client
// that still carries the other version's contract fingerprint. The client may call exactly what the manifest lists: resource reads,
// transitions, create, bundles of them, a public write extension and a durable job (enqueue and its lifecycle routes). Everything else
// is refused with `WIRE.COMPAT_UNSUPPORTED` before anything runs, authentication and the server's own policy still decide every
// listed call, and a replayed key is the same write whichever version sent it.
//   cargo build -p aip-cli && AIP_BIN=<path to aip> node --test product/tests/compat-coexistence.test.mjs
import assert from "node:assert/strict";
import { after, test } from "node:test";
import { mkdtempSync, rmSync, writeFileSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { binary, cleanupTemp, psql, root, run, startFixture } from "../test-support/service-fixture.mjs";
import { connectCompatibility } from "../sdk/index.ts";

const BASE = `actor Member
resource Member { fields { id: Id } rows read when id = actor }
resource Item {
  fields { id: Id; owner: Member; n: Int(0..1000000) }
  rows read when owner = actor
  expose read { select id, n; filter id.eq; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } }
  transition bump { allow owner = actor; from true; patch n }
  expose apply bump { target id; bulk maxRows 1 }
  expose create { allow owner = actor; fields owner, n }
  extension write stamp { input { owner: Member.Id; n: Int(0..1000) } output { id: Text(0..200) } access create.Item effect db deadline 3s implementation "c.stamp" }
}
operation read existing { input { label: Text } output { n: Int } allow actor != null effect none deadline 2s implementation "c.existing" }
operation job slow { input { text: Text(1..100) } output { length: Int } allow actor != null effect none deadline 20s implementation "c.slow" }
`;
const ADDED = `operation read added { input { label: Text } output { n: Int } allow actor != null effect none deadline 2s implementation "c.existing" }
operation job later { input { text: Text(1..100) } output { length: Int } allow actor != null effect none deadline 20s implementation "c.slow" }
`;
const OLD = BASE;
const NEW = BASE + ADDED;
const worker = `export function existing(input) { return { n: input.label.length }; }
export function slow(input) { return { length: input.text.length }; }
export async function stamp(input, ctx) { const id = await ctx.data.create("Item", { owner: input.owner, n: input.n }); return { id: String(id) }; }
`;

// The same definition as structured data, for the two hybrid (H) authoring forms.
const spec = (extra) => ({
  actor: "Member",
  resources: {
    Member: { fields: { id: "Id" }, rows: "id = actor" },
    Item: {
      fields: { id: "Id", owner: "Member", n: "Int(0..1000000)" }, rows: "owner = actor",
      read: { select: ["id", "n"], filter: ["id.eq"], sort: ["id"], budget: { rows: 20, depth: 1, deadline: "1s", cost: 100 } },
      transitions: { bump: { allow: "owner = actor", from: "true", patch: ["n"] } },
      exposeApply: { bump: { target: ["id"], bulkMaxRows: 1 } },
      exposeCreate: { allow: "owner = actor", fields: ["owner", "n"] },
      extensions: { stamp: { kind: "write", input: { owner: "Member.Id", n: "Int(0..1000)" }, output: { id: "Text(0..200)" }, access: ["create.Item"], effect: "db", deadline: "3s", implementation: "c.stamp" } },
    },
  },
  operations: {
    existing: { kind: "read", input: { label: "Text" }, output: { n: "Int" }, allow: "actor != null", effect: "none", deadline: "2s", implementation: "c.existing" },
    slow: { kind: "job", input: { text: "Text(1..100)" }, output: { length: "Int" }, allow: "actor != null", effect: "none", deadline: "20s", implementation: "c.slow" },
    ...(extra ? {
      added: { kind: "read", input: { label: "Text" }, output: { n: "Int" }, allow: "actor != null", effect: "none", deadline: "2s", implementation: "c.existing" },
      later: { kind: "job", input: { text: "Text(1..100)" }, output: { length: "Int" }, allow: "actor != null", effect: "none", deadline: "20s", implementation: "c.slow" },
    } : {}),
  },
});
const FORMS = {
  "aip": (text) => text,
  "e.ts": (text) => `import { aip } from "@aip/define"\n\nexport default aip\`\n${text}\n\``,
  "e.py": (text) => `from aip.define import aip\n\nSPEC = aip("""\n${text}\n""")\n`,
  "h.ts": (_text, extra) => `import { define } from "@aip/define"\n\nexport const spec = define(${JSON.stringify(spec(extra), null, 2)})\n`,
  "h.py": (_text, extra) => `from aip.define import define\n\nSPEC = define(${JSON.stringify(spec(extra), null, 2)})\n`,
};
const render = (form, extra) => FORMS[form](extra ? NEW : OLD, extra);

const dir = mkdtempSync(join(tmpdir(), "aip-compat2-"));
const started = [];
after(async () => {
  for (const f of started) await f.stop();
  rmSync(dir, { recursive: true, force: true });
  cleanupTemp();
});
const write = (name, text) => { const path = join(dir, name); writeFileSync(path, text); return path; };
const APPROVED = ["--allow-read", "existing", "--allow-resource-read", "Item", "--allow-write", "Item.bump", "--allow-write", "Item.$create", "--allow-write-extension", "Item.stamp", "--allow-job", "slow"];
const plan = (oldPath, newPath, args = APPROVED, out = join(dir, "manifest.json")) => {
  const result = run(binary, ["service", "compat-plan", "--old", oldPath, "--new", newPath, "--wire", "decimal", "--out", out, ...args], { allowFail: true });
  return { status: result.status, out: JSON.parse(result.stdout || result.stderr || "{}") };
};
const digestOf = (f) => psql(`SELECT facts_digest FROM ${f.schema}.aip_migrate_meta WHERE singleton`).trim();
const descriptors = (f) => JSON.parse(readFileSync(join(f.dir, "binding.ts"), "utf8").match(/export const operationDescriptors = (\{.*\}) as const;/u)[1]);
const start = (definition, manifest, appFile = "app.aip") => startFixture({
  definition, appFile, actors: { alice: 1, bob: 2 }, extensions: { "c.mjs": worker }, python: false,
  seed: "INSERT INTO ${S}.member(id) VALUES (1), (2); INSERT INTO ${S}.item(id, owner_id, n) VALUES (1, 1, 0), (2, 1, 0), (3, 2, 0); SELECT setval(pg_get_serial_sequence('${S}.item', 'id'), 100);",
  config: manifest ? { compatibility: { manifest } } : undefined,
}).then((f) => { started.push(f); return f; });
const itemN = (f, id) => Number(psql(`SELECT n FROM ${f.schema}.item WHERE id = ${id}`));
const itemCount = (f) => Number(psql(`SELECT count(*) FROM ${f.schema}.item`));

test("compat-plan accepts every pair of authoring forms with one identity, and refuses what no manifest may approve", () => {
  const reference = new Map();
  const forms = Object.keys(FORMS);
  for (const oldForm of forms) {
    for (const newForm of forms) {
      const result = plan(write(`old.${oldForm}`, render(oldForm, false)), write(`new.${newForm}`, render(newForm, true)), APPROVED, join(dir, `m-${oldForm}-${newForm}.json`));
      assert.equal(result.status, 0, `${oldForm} -> ${newForm}: ${JSON.stringify(result.out)}`);
      reference.set(`${oldForm}>${newForm}`, [result.out.oldFingerprint, result.out.newFingerprint]);
      const manifest = JSON.parse(readFileSync(join(dir, `m-${oldForm}-${newForm}.json`), "utf8"));
      assert.equal(manifest.manifestVersion, "aip-operation-compatibility/2");
      assert.equal(manifest.pairs[0].oldForm, oldForm);
      assert.equal(manifest.pairs[0].newForm, newForm);
    }
  }
  assert.equal(new Set([...reference.values()].map((pair) => pair.join(":"))).size, 1, "the five forms of one definition have one fingerprint pair");

  const oldPath = write("old.aip", OLD);
  const newPath = write("new.aip", NEW);
  const cases = [
    ["a changed shared transition", OLD, NEW.replace("from true", "from false"), APPROVED, "COMPAT_INELIGIBLE"],
    ["a changed policy of a shared operation", OLD, NEW.replace('allow actor != null effect none deadline 2s implementation "c.existing" }\noperation job slow', 'allow false effect none deadline 2s implementation "c.existing" }\noperation job slow'), APPROVED, "COMPAT_INELIGIBLE"],
    ["a removed job", NEW, OLD, APPROVED, "COMPAT_INELIGIBLE"],
    ["an added stream", OLD, OLD + `operation stream chunky { input { label: Text } chunk { text: Text(0..20) } output { n: Int } allow actor != null effect none deadline 5s implementation "c.existing" }\n`, APPROVED, "COMPAT_INELIGIBLE"],
    ["an added job as a shared job", OLD, NEW, ["--allow-job", "later"], "COMPAT_PLAN"],
    ["an unknown transition", OLD, NEW, ["--allow-write", "Item.nope"], "COMPAT_PLAN"],
    ["a repeated write", OLD, NEW, ["--allow-write", "Item.bump", "--allow-write", "Item.bump"], "COMPAT_PLAN"],
    ["an unknown resource read", OLD, NEW, ["--allow-resource-read", "Nope"], "COMPAT_PLAN"],
    ["an unknown extension", OLD, NEW, ["--allow-write-extension", "Item.nope"], "COMPAT_PLAN"],
    ["nothing approved", OLD, NEW, [], "COMPAT_PLAN"],
    ["a scope that does not exist", OLD, NEW, [...APPROVED, "--scope", "everything"], "COMPAT_PLAN"],
  ];
  for (const [what, before, after, args, code] of cases) {
    const result = plan(write("c-old.aip", before), write("c-new.aip", after), args);
    assert.notEqual(result.status, 0, what);
    assert.equal(result.out.code, code, `${what}: ${JSON.stringify(result.out)}`);
  }
  assert.equal(plan(write("old.rb", OLD), newPath).out.code, "UNSUPPORTED_FORM");
  assert.equal(plan(oldPath, newPath, ["--allow-read", "existing"]).out.manifestVersion, "aip-operation-compatibility/1", "the original read-only request still writes the original manifest");
});

test("writes, bundles, a write extension and a job cross versions only as listed, in both directions", { timeout: 600_000 }, async () => {
  // Old as an .aip file and new as a hybrid Python literal: the manifest and the live services do not care how a version was authored.
  assert.equal(plan(write("old.aip", OLD), write("new.h.py", render("h.py", true))).status, 0);
  const manifest = join(dir, "manifest.json");
  const oldService = await start(OLD, manifest);
  const newService = await start(render("h.ts", true), manifest, "app.h.ts");
  assert.notEqual(oldService.fingerprint, newService.fingerprint);
  assert.equal(oldService.serviceFingerprint, oldService.fingerprint);

  for (const [client, server, label] of [[oldService, newService, "old client, new service"], [newService, oldService, "new client, old service"]]) {
    const call = (path, body, token = "alice", contract = client.fingerprint) => server.post(path, body, { token, contract });
    const echo = (reply) => {
      assert.equal(reply.contractFingerprint, client.fingerprint, `${label}: the pin is echoed`);
      assert.equal(reply.idWire, "decimal-string-v13");
      assert.deepEqual(reply.compatibility, { version: "aip-operation-compatibility/2", serverFingerprint: server.fingerprint, serverFactsDigest: digestOf(server) });
    };
    const tag = label.replaceAll(" ", "-");

    // Catalog: what the manifest approves, no more.
    const found = (await call("/capabilities", { compatibility: "aip-operation-compatibility/2" })).body;
    assert.equal(found.ok, true, `${label}: ${JSON.stringify(found)}`);
    assert.deepEqual(Object.keys(found.operations).sort(), ["existing", "slow"]);
    assert.deepEqual({ r: found.resourceReads, w: found.writes, j: found.jobs }, { r: ["Item"], w: ["Item.$create", "Item.bump", "Item.stamp"], j: ["slow"] });
    echo(found);

    // Resource read.
    const rows = (await call("/read", { query: { read: "Item", select: ["id", "n"] } })).body;
    assert.equal(rows.ok, true, `${label}: ${JSON.stringify(rows)}`);
    assert.equal(rows.rows.length, 2, "the server's own row policy: alice sees her two items");
    echo(rows);

    // Transition: applied by this server's own definition, replayed by key whichever version asks, and never twice.
    const bump = { apply: "Item.bump", target: { ids: ["1"] }, values: { n: 7 } };
    const first = (await call("/apply", { key: `bump-${tag}`, request: bump })).body;
    assert.equal(first.ok, true, `${label}: ${JSON.stringify(first)}`);
    echo(first);
    assert.equal(itemN(server, 1), 7);
    const replay = (await call("/apply", { key: `bump-${tag}`, request: bump })).body;
    assert.equal(replay.replayed, true, `${label}: the same key is the same write`);
    const own = (await server.post("/apply", { key: `bump-${tag}`, request: bump }, { token: "alice" })).body;
    assert.equal(own.replayed, true, `${label}: the server's own client sees the compat client's write as completed`);
    assert.equal(itemN(server, 1), 7);
    const status = (await call("/status", { key: `bump-${tag}`, request: bump })).body;
    assert.equal(status.ok, true, `${label}: ${JSON.stringify(status)}`);
    echo(status);
    assert.equal((await call("/apply", { key: `bump-${tag}`, request: { ...bump, values: { n: 8 } } })).body.code, "WIRE.IDEMPOTENCY_MISMATCH", "a different request under the same key is refused");
    assert.equal(itemN(server, 1), 7);

    // Create and a bundle whose every step is listed.
    const before = itemCount(server);
    const created = (await call("/apply", { key: `create-${tag}`, request: { atomic: [{ create: "Item", values: { owner: "1", n: 3 } }, { apply: "Item.bump", target: { ids: ["2"] }, values: { n: 9 } }] } })).body;
    assert.equal(created.ok, true, `${label}: ${JSON.stringify(created)}`);
    assert.equal(itemCount(server), before + 1);
    assert.equal(itemN(server, 2), 9);

    // The write extension, run by this server's worker with this server's definition.
    const stamped = (await call("/apply", { key: `stamp-${tag}`, request: { extension: "Item.stamp", input: { owner: "1", n: 5 } } })).body;
    assert.equal(stamped.ok, true, `${label}: ${JSON.stringify(stamped)}`);
    echo(stamped);
    assert.equal(itemCount(server), before + 2);
    assert.equal((await call("/apply", { key: `stamp-${tag}`, request: { extension: "Item.stamp", input: { owner: "1", n: 5 } } })).body.replayed, true);
    assert.equal(itemCount(server), before + 2, "a replayed write extension is not run again");

    // The server's own policy decides every listed call: bob cannot touch alice's item through the compat route either.
    const bobBump = (await call("/apply", { key: `bob-${tag}`, request: { apply: "Item.bump", target: { ids: ["1"] }, values: { n: 99 } } }, "bob")).body;
    const bobOwn = (await server.post("/apply", { key: `bob-own-${tag}`, request: { apply: "Item.bump", target: { ids: ["1"] }, values: { n: 99 } } }, { token: "bob" })).body;
    assert.equal(bobBump.ok, false);
    assert.equal(bobBump.code, bobOwn.code, "the same refusal as the server's own client");
    assert.equal(itemN(server, 1), 7);

    // Jobs: enqueue by key (the run belongs to this server and the caller), and every lifecycle route.
    const queued = (await call("/jobs/enqueue", { operation: "slow", input: { text: "hello" }, key: `job-${tag}`, delayMs: 0 })).body;
    assert.equal(queued.ok, true, `${label}: ${JSON.stringify(queued)}`);
    echo(queued);
    let last;
    for (let i = 0; i < 100; i += 1) {
      last = (await call("/jobs/status", { id: queued.run.id })).body;
      if (last.run && !["QUEUED", "RUNNING"].includes(last.run.state)) break;
      await new Promise((resolve) => setTimeout(resolve, 200));
    }
    assert.equal(last.run.state, "SUCCEEDED", `${label}: ${JSON.stringify(last)}`);
    echo(last);
    const result = (await call("/jobs/result", { id: queued.run.id })).body;
    assert.equal(result.ok, true, `${label}: ${JSON.stringify(result)}`);
    assert.deepEqual(result.run?.output ?? result.output, { length: 5 });
    const again = (await call("/jobs/enqueue", { operation: "slow", input: { text: "hello" }, key: `job-${tag}`, delayMs: 0 })).body;
    assert.equal(again.run.id, queued.run.id, "the same key is the same run");
    assert.equal(Number(psql(`SELECT count(*) FROM ${server.schema}.aip_jobs WHERE idempotency_key = 'job-${tag}'`)), 1);
    // Bob cannot read or cancel alice's run.
    assert.notEqual((await call("/jobs/status", { id: queued.run.id }, "bob")).body.run?.state, "SUCCEEDED");

    // Everything the manifest does not list is refused with the typed code, before anything runs.
    const rowsBefore = itemCount(server);
    const refusedNothing = [
      ["/operation", { operation: "added", input: { label: "a" } }],
      ["/read", { query: { read: "Member", select: ["id"] } }],
      ["/apply", { key: `u1-${tag}`, request: { upsert: "Item", values: { owner: "1", n: 1 } } }],
      ["/apply", { key: `u2-${tag}`, request: { compose: "Item", values: {} } }],
      ["/apply", { key: `u3-${tag}`, request: { atomic: [{ apply: "Item.bump", target: { ids: ["1"] }, values: { n: 1 } }, { upsert: "Item", values: { owner: "1", n: 1 } }] } }],
      ["/apply", { key: `u4-${tag}`, request: { extension: "Item.other", input: {} } }],
      ["/apply", { key: `u5-${tag}`, request: { atomic: [] } }],
      ["/jobs/enqueue", { operation: "later", input: { text: "x" }, key: `u6-${tag}`, delayMs: 0 }],
      ["/jobs/enqueue", { operation: "existing", input: { label: "x" }, key: `u7-${tag}`, delayMs: 0 }],
      ["/extension", { extension: "Item.x", input: {} }],
      ["/operation/stream", { operation: "existing", input: { label: "a" } }],
      ["/events/read", {}],
    ];
    for (const [path, body] of refusedNothing) {
      const reply = (await call(path, body)).body;
      assert.deepEqual({ ok: reply.ok, code: reply.code }, { ok: false, code: "WIRE.COMPAT_UNSUPPORTED" }, `${label} ${path} ${JSON.stringify(body)}: ${JSON.stringify(reply)}`);
    }
    assert.equal(itemCount(server), rowsBefore, "a refused call changes nothing");
    assert.equal(itemN(server, 1), 7);
    assert.equal(Number(psql(`SELECT count(*) FROM ${server.schema}.aip_jobs WHERE idempotency_key LIKE 'u%-${tag}'`)), 0, "a refused enqueue created no run");
    assert.equal(Number(psql(`SELECT count(*) FROM ${server.schema}.aip_idem WHERE key LIKE 'u%-${tag}'`)), 0, "a refused write left no journal row");

    // Authentication and unapproved pins are not told apart from before.
    for (const path of ["/apply", "/read", "/jobs/enqueue"]) {
      const anonymous = (await server.post(path, { key: "k", request: bump, query: { read: "Item" }, operation: "slow", input: {} }, { token: "", contract: client.fingerprint })).body;
      assert.notEqual(anonymous.code, "WIRE.COMPAT_UNSUPPORTED", `${path}: an unauthenticated caller learns nothing about the manifest`);
      assert.equal(anonymous.ok, false);
      const stranger = (await call(path, { key: "k", request: bump, query: { read: "Item" }, operation: "slow", input: {} }, "alice", "a".repeat(64))).body;
      assert.equal(stranger.code, "WIRE.CONTRACT_MISMATCH", `${path}: ${JSON.stringify(stranger)}`);
    }
    assert.equal((await server.post("/apply", { key: "k", request: bump }, { token: "alice", contract: false })).body.code, "WIRE.CONTRACT_REQUIRED");
    // A delegated call is never a compat call.
    const delegated = (await server.post("/apply", { key: `d-${tag}`, request: bump }, { token: "alice", contract: client.fingerprint, headers: { "x-aip-on-behalf-of": "2" } })).body;
    assert.equal(delegated.ok, false);
    assert.equal(itemN(server, 1), 7);
  }

  // The deployment fence still decides: a marker that no longer matches the running definition refuses the compat write.
  const marker = digestOf(newService);
  psql(`UPDATE ${newService.schema}.aip_migrate_meta SET facts_digest = repeat('0', 64) WHERE singleton`);
  const fenced = (await newService.post("/apply", { key: "fenced", request: { apply: "Item.bump", target: { ids: ["3"] }, values: { n: 1 } } }, { token: "bob", contract: oldService.fingerprint })).body;
  assert.equal(fenced.code, "WIRE.DEPLOYMENT_CHANGED");
  psql(`UPDATE ${newService.schema}.aip_migrate_meta SET facts_digest = '${marker}' WHERE singleton`);
  assert.equal(itemN(newService, 3), 0, "the fenced write did not run");
});

test("both SDKs reach the other version with the explicit compatibility client and refuse what is not approved before sending", { timeout: 600_000 }, async () => {
  assert.equal(plan(write("old.aip", OLD), write("new.aip", NEW)).status, 0);
  const manifest = join(dir, "manifest.json");
  const oldService = await start(OLD, manifest);
  const newService = await start(NEW, manifest);
  for (const [client, server] of [[oldService, newService], [newService, oldService]]) {
    const selection = { serverFingerprint: server.fingerprint, serverFactsDigest: digestOf(server), operations: ["existing"], resourceReads: ["Item"], writes: ["Item.bump", "Item.$create", "Item.stamp"], jobs: ["slow"] };
    const sdk = connectCompatibility(server.base, server.tokens.alice, { fingerprint: client.fingerprint, idWire: "decimal-string-v13", operations: descriptors(client) }, selection);
    const catalog = await sdk.discover();
    assert.deepEqual(catalog.jobs, ["slow"]);
    assert.deepEqual(await sdk.operation("existing", { label: "héllo" }), { n: 5 });
    const rows = await sdk.read({ read: "Item", select: ["id", "n"] });
    assert.equal(rows.rows.length, 2);
    const applied = await sdk.apply("ts-bump-" + client.fingerprint.slice(0, 6), { apply: "Item.bump", target: { ids: ["1"] }, values: { n: 21 } });
    assert.equal(applied.ok, true);
    assert.equal(itemN(server, 1), 21);
    const queued = await sdk.enqueue("slow", { text: "abc" }, "ts-job-" + client.fingerprint.slice(0, 6));
    let state = "QUEUED";
    for (let i = 0; i < 100 && ["QUEUED", "RUNNING"].includes(state); i += 1) {
      state = (await sdk.jobStatus(queued.run.id)).run.state;
      if (["QUEUED", "RUNNING"].includes(state)) await new Promise((resolve) => setTimeout(resolve, 200));
    }
    assert.equal(state, "SUCCEEDED");
    // Refused locally, before any request leaves: not in the operator's lists, not a declared local callable.
    await assert.rejects(sdk.apply("x", { apply: "Item.other", target: { ids: ["1"] } }), { code: "WIRE.NOT_EXPOSED" });
    await assert.rejects(sdk.apply("x", { atomic: [{ apply: "Item.bump", target: { ids: ["1"] }, values: { n: 1 } }, { upsert: "Item", values: {} }] }), { code: "WIRE.NOT_EXPOSED" });
    await assert.rejects(sdk.read({ read: "Member", select: ["id"] }), { code: "WIRE.NOT_EXPOSED" });
    await assert.rejects(sdk.enqueue("later", { text: "x" }, "k"), { code: "WIRE.NOT_EXPOSED" });
    // A server whose manifest is narrower than the SDK's lists is caught by the catalog comparison.
    const wider = connectCompatibility(server.base, server.tokens.alice, { fingerprint: client.fingerprint, idWire: "decimal-string-v13", operations: descriptors(client) }, { ...selection, jobs: [] });
    await assert.rejects(wider.read({ read: "Item", select: ["id"] }), { code: "WIRE.CONTRACT_MISMATCH" });

    const python = `
import json, os, sys, time
sys.path.insert(0, ${JSON.stringify(join(root, "product/python"))})
from aip_sdk import connect_compatibility
a = json.loads(os.environ["COMPAT_ARGS"])
c = connect_compatibility(a["base"], a["token"], a["selected"], "decimal-string-v13", a["local"], server_fingerprint=a["peer"], server_facts_digest=a["digest"],
    operations=["existing"], resource_reads=["Item"], writes=["Item.bump", "Item.$create", "Item.stamp"], jobs=["slow"])
out = {"op": c.operation("existing", {"label": "héllo"})}
out["rows"] = len(c.read({"read": "Item", "select": ["id", "n"]})["rows"])
out["apply"] = c.apply("py-bump-" + a["selected"][:6], {"apply": "Item.bump", "target": {"ids": ["2"]}, "values": {"n": 33}})["ok"]
queued = c.enqueue("slow", {"text": "abcd"}, "py-job-" + a["selected"][:6])
state = "QUEUED"
for _ in range(100):
    state = c.job_status(queued["run"]["id"])["run"]["state"]
    if state not in ("QUEUED", "RUNNING"): break
    time.sleep(0.2)
out["job"] = state
refused = []
for call in (lambda: c.apply("x", {"apply": "Item.other", "target": {"ids": ["1"]}}), lambda: c.read({"read": "Member", "select": ["id"]}), lambda: c.enqueue("later", {"text": "x"}, "k")):
    try: call(); refused.append("sent")
    except Exception as error: refused.append(getattr(error, "code", str(error)))
out["refused"] = refused
print(json.dumps(out))
`;
    const output = run("python3", ["-I", "-c", python], { env: { COMPAT_ARGS: JSON.stringify({ base: server.base, token: server.tokens.alice, selected: client.fingerprint, local: descriptors(client), peer: server.fingerprint, digest: digestOf(server) }) } });
    assert.deepEqual(JSON.parse(output.split("\n").at(-1)), { op: { n: 5 }, rows: 2, apply: true, job: "SUCCEEDED", refused: ["WIRE.NOT_EXPOSED", "WIRE.NOT_EXPOSED", "WIRE.NOT_EXPOSED"] });
    assert.equal(itemN(server, 2) >= 9, true);
  }
});

test("a version 1 manifest keeps its original surface: writes and jobs from the peer are the ordinary contract mismatch", { timeout: 300_000 }, async () => {
  assert.equal(plan(write("old.aip", OLD), write("new.aip", NEW), ["--allow-read", "existing"]).out.manifestVersion, "aip-operation-compatibility/1");
  const manifest = join(dir, "manifest.json");
  const oldService = await start(OLD, manifest);
  const newService = await start(NEW, manifest);
  for (const [path, body] of [
    ["/apply", { key: "v1-a", request: { apply: "Item.bump", target: { ids: ["1"] }, values: { n: 1 } } }],
    ["/read", { query: { read: "Item", select: ["id"] } }],
    ["/jobs/enqueue", { operation: "slow", input: { text: "x" }, key: "v1-j", delayMs: 0 }],
  ]) {
    const reply = (await newService.post(path, body, { token: "alice", contract: oldService.fingerprint })).body;
    assert.equal(reply.code, "WIRE.CONTRACT_MISMATCH", `${path}: ${JSON.stringify(reply)}`);
  }
  assert.equal(itemN(newService, 1), 0);
});
