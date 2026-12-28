// BIZ-03: ordinary named conditions in two domains, real worker-free native
// reads and writes. Only the shared availability rule changes between phases.
import assert from "node:assert/strict";
import { after, test } from "node:test";
import { cleanupTemp, startFixture } from "../test-support/service-fixture.mjs";

const rule = "predicate available(used: Int, capacity: Int) = used < capacity";
const definition = `
actor Operator
resource Operator { fields { id: Id } }
predicate fits(used: Int, capacity: Int) = used <= capacity
${rule}
predicate validBin(row: SupplyBin) = fits(row.used, row.capacity)
predicate canAdd(row: SupplyBin) = available(row.used, row.capacity)
predicate validSession(row: WorkshopSession) = fits(row.reserved, row.spaces)
predicate canReserve(row: WorkshopSession) = available(row.reserved, row.spaces)
resource SupplyBin {
  fields { id: Id; used: Int(0..100); capacity: Int(1..100) }
  rows read when true
  check withinCapacity when validBin(this)
  transition addUnit { allow actor != null; from canAdd(this); to used = this.used + 1 }
  expose apply addUnit { target id; bulk maxRows 1 }
}
resource WorkshopSession {
  fields { id: Id; reserved: Int(0..100); spaces: Int(1..100) }
  rows read when true
  check withinCapacity when validSession(this)
  transition reserveSeat { allow actor != null; from canReserve(this); to reserved = this.reserved + 1 }
  expose apply reserveSeat { target id; bulk maxRows 1 }
}
operation read supplyStatus {
  input { binId: SupplyBin.Id }
  output { available: Bool }
  allow validBin(this)
  effect none
  deadline 2s
  native keyed SupplyBin {
    key binId = id
    predicate available = canAdd
  }
}
operation read sessionStatus {
  input { sessionId: WorkshopSession.Id }
  output { available: Bool }
  allow validSession(this)
  effect none
  deadline 2s
  native keyed WorkshopSession {
    key sessionId = id
    predicate available = canReserve
  }
}
`;

const seed = `
INSERT INTO \${S}.operator(id) VALUES(1);
INSERT INTO \${S}.supply_bin(id,used,capacity) VALUES(1,1,2),(2,1,90),(3,2,2);
INSERT INTO \${S}.workshop_session(id,reserved,spaces) VALUES(1,1,2),(2,1,90),(3,2,2);
`;

const domains = [
  { resource: "SupplyBin", transition: "addUnit", operation: "supplyStatus", input: "binId", condition: "canAdd",
    check: "validBin", table: "supply_bin", used: "used", capacity: "capacity" },
  { resource: "WorkshopSession", transition: "reserveSeat", operation: "sessionStatus", input: "sessionId", condition: "canReserve",
    check: "validSession", table: "workshop_session", used: "reserved", capacity: "spaces" },
];

async function phase(wire, modified) {
  const source = modified ? definition.replace(rule, rule + " and capacity <= 80") : definition;
  assert.equal(definition.split(rule).length, 2, "one editable rule declaration");
  const f = await startFixture({ definition: source, seed, wire });
  const id = n => wire === "safe" ? n : String(n);
  try {
    assert.equal(f.serviceFingerprint, f.fingerprint);
    // Persisted facts from this disposable deployment are actual compiler output.
    const facts = JSON.parse(f.sql("SELECT facts FROM ${S}.aip_migrate_meta WHERE singleton"));
    const digest = f.sql("SELECT facts_digest FROM ${S}.aip_migrate_meta WHERE singleton");
    assert.match(digest, /^[0-9a-f]{64}$/u);
    for (const domain of domains) {
      const { resource, transition, operation, input, condition, check, table, used, capacity } = domain;
      const t = facts.resources[resource].transitions[transition];
      const op = facts.operations[operation];
      assert.equal(t.from.call, condition);
      assert.deepEqual(op.nativePlan.projections.available.value, t.from);
      assert.equal(op.nativePlan.projections.available.ty, "Bool");
      assert.equal(facts.resources[resource].checks.withinCapacity.call, check);
      assert.equal(facts.predicates[condition].body.call, "available");
      assert.equal(facts.predicates[check].body.call, "fits");
      assert.deepEqual(op.dependencies.worker, []);
      assert.equal(op.implementation, "");

      const status = async (n, expected) => {
        const { body } = await f.post("/operation", { operation, input: { [input]: id(n) } });
        assert.equal(body.ok, true, `${operation} #${n}: ${JSON.stringify(body)}`);
        assert.deepEqual(body.output, { available: expected });
      };
      const apply = async n => (await f.post("/apply", {
        key: `ordinary-rule-${resource}-${n}`, request: { apply: `${resource}.${transition}`, target: { ids: [id(n)] } },
      })).body;

      await status(1, true);
      await status(2, !modified);
      await status(3, false);
      assert.equal((await apply(1)).ok, true, "ordinary available unit accepted");
      await status(1, false);
      const second = await apply(2);
      if (modified) {
        assert.equal(second.ok, false, "ordinary condition rejects above the changed capacity limit");
        assert.equal(second.code, "WIRE.INVALID_STATE");
      } else {
        assert.equal(second.ok, true, JSON.stringify(second));
      }
      await status(2, !modified);
      assert.deepEqual(JSON.parse(f.sql(`SELECT json_agg(json_build_array(id,${used},${capacity}) ORDER BY id) FROM \${S}.${table}`)), [
        [1,2,2], [2,modified ? 1 : 2,90], [3,2,2],
      ]);
    }
    return { facts, digest };
  } finally {
    await f.stop();
  }
}

after(cleanupTemp);
for (const wire of ["decimal", "safe"]) test("native ordinary shared rule and one-source rule change (" + wire + ")", { timeout: 120_000 }, async () => {
  const before = await phase(wire, false);
  const after = await phase(wire, true);
  assert.notEqual(before.digest, after.digest);
  assert.notDeepEqual(before.facts.predicates.available.body, after.facts.predicates.available.body);
  after.facts.predicates.available = before.facts.predicates.available;
  assert.deepEqual(after.facts, before.facts, "all other deployed facts, reads, transitions and checks unchanged");
});
