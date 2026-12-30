import assert from "node:assert/strict";
import { connect } from "@aip/sdk";
import { contract } from "./binding.js";
import { baseUrl, scenario, sql, schema, tokens } from "./check.js";

const client = (subject: string) => connect(baseUrl, tokens[subject]!, contract);
const lina = () => client("lina"), omar = () => client("omar");
const rae = () => client("rae"), sol = () => client("sol");
const values = (slot: number, requester = "1", instrument = "1") => ({
  instrument, requester, slot, purpose: "reference check", privateNote: "synthetic private note",
  state: "REQUESTED" as const, version: 0,
});
const create = (who: ReturnType<typeof client>, slot: number, key: string, requester = "1", instrument = "1") =>
  who.bundle({ atomic: [{ create: "Calibration", values: values(slot, requester, instrument) }] }, { key });
const count = (slot: number) => Number(sql(`SELECT count(*) FROM ${schema}.calibration WHERE slot=${slot}`));
function success<T extends { ok: boolean }>(r: T): asserts r is T & { ok: true } {
  assert.equal(r.ok, true, JSON.stringify(r));
}
function denied(r: { ok: boolean; code?: string }, expected?: string) {
  assert.equal(r.ok, false, JSON.stringify(r));
  if (expected) assert.equal(r.code, expected, JSON.stringify(r));
}
async function fresh(slot: number) {
  const r = await create(lina(), slot, `cal-create-${slot}`);
  success(r);
  return r.created[0]!.id;
}
const row = (id: string) => sql(`SELECT purpose||'|'||state||'|'||version FROM ${schema}.calibration WHERE id=${id}`);

await scenario("C1-principal-and-reference-boundary", async () => {
  assert.deepEqual(await lina().session(), { actorId: "1" });
  assert.deepEqual(await sol().session(), { actorId: "4" });
  const result = await lina().read({ read: "Instrument", select: ["id", "label"], sort: [{ field: "id", dir: "asc" }] });
  assert.deepEqual(result.rows.map(r => r.label), ["Optical bench"]);
  denied(await create(lina(), 1, "cal-cross-lab", "1", "2"));
  denied(await create(lina(), 2, "cal-forged-requester", "2"));
  denied(await create(rae(), 3, "cal-reviewer-create", "3"));
  assert.deepEqual([count(1), count(2), count(3)], [0, 0, 0]);
});
await scenario("C2-row-and-field-visibility", async () => {
  const id = await fresh(10);
  const read = (who: ReturnType<typeof client>) => who.read({
    read: "Calibration", select: ["id", "privateNote"], filter: [{ field: "id", op: "eq", value: id }],
  });
  assert.equal((await read(lina())).rows[0]?.privateNote, "synthetic private note");
  const reviewer = (await read(rae())).rows;
  assert.equal(reviewer.length, 1);
  assert.equal(reviewer[0]?.privateNote, null);
  assert.equal((await read(omar())).rows.length, 0);
  assert.equal((await read(sol())).rows.length, 0);
});
await scenario("C3-concurrent-unique-slot-one-winner", async () => {
  const results = await Promise.all([
    create(lina(), 20, "cal-race-a"), create(omar(), 20, "cal-race-b", "2"),
    create(lina(), 20, "cal-race-c"), create(omar(), 20, "cal-race-d", "2"),
  ]);
  assert.equal(results.filter(r => r.ok).length, 1, JSON.stringify(results));
  assert.equal(count(20), 1);
  assert.equal(sql(`SELECT count(*) FROM ${schema}.calibration WHERE slot=20 AND state='REQUESTED' AND version=0`), "1");
});
await scenario("C4-atomic-bundle-rolls-back-before-duplicate", async () => {
  await fresh(30);
  denied(await lina().bundle({ atomic: [
    { create: "Calibration", values: values(31) },
    { create: "Calibration", values: values(30) },
  ] }, { key: "cal-rollback" }));
  assert.equal(count(30), 1);
  assert.equal(count(31), 0);
});
await scenario("C5-idempotent-create-replay-and-body-mismatch", async () => {
  const first = await create(lina(), 40, "cal-replay");
  success(first);
  const again = await create(lina(), 40, "cal-replay");
  success(again);
  assert.equal(again.replayed, true);
  assert.deepEqual(again.created, first.created);
  denied(await create(lina(), 41, "cal-replay"), "WIRE.IDEMPOTENCY_MISMATCH");
  assert.equal(count(40), 1);
  assert.equal(count(41), 0);
});
await scenario("C6-partial-edit-and-stale-version", async () => {
  const id = await fresh(50);
  success(await lina().apply({ apply: "Calibration.edit", target: { ids: [id] }, values: { purpose: "revised" }, expect: { version: 0 } }, { key: "cal-edit" }));
  denied(await lina().apply({ apply: "Calibration.edit", target: { ids: [id] }, values: { purpose: "stale" }, expect: { version: 0 } }, { key: "cal-stale" }), "WIRE.CONFLICT");
  assert.equal(row(id), "revised|REQUESTED|1");
  assert.equal(sql(`SELECT private_note FROM ${schema}.calibration WHERE id=${id}`), "synthetic private note");
});
await scenario("C7-role-and-state-guarded-lifecycle", async () => {
  const id = await fresh(60);
  const approve = (who: ReturnType<typeof client>, key: string) =>
    who.apply({ apply: "Calibration.approve", target: { ids: [id] } }, { key });
  denied(await approve(lina(), "cal-self-approve"), "WIRE.FORBIDDEN");
  denied(await approve(sol(), "cal-other-lab-approve"), "WIRE.MISSING_TARGET");
  assert.equal(row(id), "reference check|REQUESTED|0");
  success(await approve(rae(), "cal-reviewer-approve"));
  denied(await approve(rae(), "cal-double-approve"));
  denied(await lina().apply({ apply: "Calibration.edit", target: { ids: [id] }, values: { purpose: "late" }, expect: { version: 1 } }, { key: "cal-late-edit" }));
  success(await lina().apply({ apply: "Calibration.cancel", target: { ids: [id] } }, { key: "cal-cancel" }));
  denied(await lina().apply({ apply: "Calibration.cancel", target: { ids: [id] } }, { key: "cal-double-cancel" }));
  assert.equal(row(id), "reference check|CANCELLED|2");
});
