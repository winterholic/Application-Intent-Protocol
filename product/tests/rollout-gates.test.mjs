// OPS-11 on the product path: the real `aip service serve` and `aip service rollout` binaries, JWT identities and PostgreSQL.
// Gates only restrict: a gated operation is refused for callers outside the cohort, ungated operations never change, a flag
// cannot admit what the policy refuses, and a server that loses the rollout table fails closed on gated targets only.
//   cargo build -p aip-cli && AIP_BIN=<path to aip> node --test product/tests/rollout-gates.test.mjs
import assert from "node:assert/strict";
import { after, test } from "node:test";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { binary, cleanupTemp, psql, run, startFixture } from "../test-support/service-fixture.mjs";

const definition = `
actor Member
resource Member { fields { id: Id } rows read when id = actor }
operation read measure { input { label: Text } output { n: Int } allow actor != null effect none deadline 2s implementation "r.measure" }
operation read plain { input { label: Text } output { n: Int } allow actor != null effect none deadline 2s implementation "r.plain" }
operation read sealed { input { label: Text } output { n: Int } allow false effect none deadline 2s implementation "r.plain" }
`;
const extension = `
export function measure(input) { return { n: input.label.length }; }
export function plain(input) { return { n: input.label.length }; }
`;
const body = (operation) => ({ operation, input: { label: "abc" } });
const until = async (what, check) => {
  for (let i = 0; i < 150; i++) { if (await check()) return; await new Promise((r) => setTimeout(r, 100)); }
  assert.fail(`timed out waiting for ${what}`);
};

let infra;
let f;
after(async () => {
  await f?.stop();
  if (infra) psql(`DROP SCHEMA IF EXISTS ${infra} CASCADE`);
  cleanupTemp();
});

test("aip service rollout gates an operation per caller, never grants, and fails closed only for gated targets", { timeout: 240_000 }, async () => {
  let configPath;
  const cli = (...args) => JSON.parse(run(binary, ["service", "rollout", "--config", configPath, ...args]));
  f = await startFixture({
    definition, actors: { alice: 1, bob: 2 }, extensions: { "r.mjs": extension }, python: false,
    seed: "INSERT INTO ${S}.member(id) VALUES (1),(2);",
    config: { rollout: { refresh_secs: 1, max_staleness_secs: 3 } },
    beforeServe: (context) => { configPath = context.configPath; cli("enable"); },
  });
  infra = psql("SELECT table_schema FROM information_schema.tables WHERE table_name = 'aip_rollout_generation'").split("\n")[0];
  const call = (token, operation) => f.post("/operation", body(operation), { token });

  // Generation 0 (no document): nothing is gated.
  for (const operation of ["measure", "plain"]) assert.equal((await call("alice", operation)).body.ok, true, operation);
  const refusedByPolicy = (await call("alice", "sealed")).body;
  assert.equal(refusedByPolicy.ok, false);

  // The same document carries a typo: the operator refuses it before any server could see it.
  const documentPath = join(f.dir, "rollout.json");
  const apply = (document, ...extra) => {
    writeFileSync(documentPath, JSON.stringify(document));
    return run(binary, ["service", "rollout", "--config", configPath, "apply", "--file", documentPath, ...extra], { allowFail: true });
  };
  const typo = apply({ version: "aip-rollout/1", flags: { beta: { enabled: true } }, gates: { "operation:measur": "beta" } });
  assert.notEqual(typo.status, 0);
  assert.equal(JSON.parse(typo.stdout || typo.stderr).code ?? JSON.parse(typo.stderr).code, "BAD_ROLLOUT");

  const document = {
    version: "aip-rollout/1",
    flags: { beta: { enabled: true, percent: 0, allow: [2] }, everyone: { enabled: true } },
    gates: { "operation:measure": "beta", "operation:sealed": "everyone" },
  };
  const applied = apply(document, "--expect-generation", "0", "--actor", "release-bot", "--note", "beta for actor 2");
  assert.equal(applied.status, 0, applied.stderr);
  assert.equal(JSON.parse(applied.stdout).generation, 1);
  await until("gate", async () => (await call("alice", "measure")).body.code === "WIRE.FEATURE_DISABLED");

  const refused = await call("alice", "measure");
  assert.deepEqual({ ok: refused.body.ok, code: refused.body.code, retry: refused.body.retry }, { ok: false, code: "WIRE.FEATURE_DISABLED", retry: "never" });
  assert.equal(refused.body.output, undefined);
  assert.equal((await call("bob", "measure")).body.output.n, 3, "allow-listed actor");
  assert.equal((await call("alice", "plain")).body.ok, true, "an ungated operation is unchanged");
  // A flag that is fully on still cannot admit what the policy refuses; the answer is the policy's own.
  const sealed = (await call("bob", "sealed")).body;
  assert.equal(sealed.code, refusedByPolicy.code);
  // An unauthenticated caller is not helped by being on the allow list: authentication runs first.
  assert.equal((await f.post("/operation", body("measure"), { token: "" })).body.code, "WIRE.UNAUTHENTICATED");

  // Operator reads: history, status, show.
  assert.equal(cli("history").generations[0].actor, "release-bot");
  await until("instance heartbeat", () => cli("status").converged === true);
  assert.equal(cli("show").generation, 1);

  // The server loses the table (outage, failed migration, revoked privilege): gated targets fail closed, ungated ones keep serving.
  psql(`ALTER TABLE ${infra}.aip_rollout_generation RENAME TO aip_rollout_generation_away`);
  await until("fail closed", async () => (await call("bob", "measure")).body.code === "WIRE.ROLLOUT_UNAVAILABLE");
  assert.equal((await call("alice", "plain")).body.ok, true);
  psql(`ALTER TABLE ${infra}.aip_rollout_generation_away RENAME TO aip_rollout_generation`);
  await until("recovery", async () => (await call("bob", "measure")).body.ok === true);

  // Rollback is a new generation; history is never edited.
  const rolled = cli("apply", "--file", (writeFileSync(documentPath, JSON.stringify({ version: "aip-rollout/1" })), documentPath));
  assert.equal(rolled.generation, 2);
  await until("open", async () => (await call("alice", "measure")).body.ok === true);
  assert.equal(cli("rollback", "--to", "1").generation, 3);
  await until("closed again", async () => (await call("alice", "measure")).body.code === "WIRE.FEATURE_DISABLED");
  assert.deepEqual(cli("history").generations.map((g) => g.generation), [3, 2, 1]);

  // The runtime role cannot write a generation: only the migration role does. (This database user is both, so the append-only
  // trigger is the guard under test here; the role split is covered by the Rust test.)
  assert.throws(() => psql(`UPDATE ${infra}.aip_rollout_generation SET note = 'x' WHERE generation = 1`), /append-only/);
});
