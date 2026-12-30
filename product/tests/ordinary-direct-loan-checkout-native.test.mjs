// R01: one exposed declared business action consumes a validated numeric input and
// creates its internal record atomically. Actual CLI, SDKs, database and replay.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { after, test } from "node:test";
import { cleanupTemp, root, startFixture } from "../test-support/service-fixture.mjs";
import { pythonRun, sdkEntry, tsClient } from "./final-support.mjs";

const definition = readFileSync(join(root, "product/tests/fixtures/ordinary-direct-loan-checkout/app.aip"), "utf8");
const seed = "INSERT INTO ${S}.borrower(id) VALUES(1),(2); INSERT INTO ${S}.stock(id,owner_id,available) VALUES(1,1,4),(2,2,4); INSERT INTO ${S}.account(id,owner_id,balance) VALUES(1,1,10.00),(2,2,10.00)";
after(cleanupTemp);
for (const wire of ["decimal", "safe"]) test("ordinary direct internal numeric create (" + wire + ")", { timeout: 120000 }, async () => {
  const f = await startFixture({ definition, seed, wire, actors: { alice: 1, bob: 2 }, sdkImport: sdkEntry });
  try {
    const id = n => wire === "safe" ? n : String(n);
    const request = (n, qty) => ({ apply: "Stock.checkout", target: { ids: [id(n)] }, input: { qty } });
    const infra = "aip_infra_" + createHash("sha256").update(f.schema).digest("hex").slice(0,52);
    const snapshot = () => JSON.parse(f.sql("SELECT json_build_array((SELECT json_agg(available ORDER BY id) FROM ${S}.stock),(SELECT count(*) FROM ${S}.loan),(SELECT count(*) FROM " + infra + ".aip_audit),(SELECT json_agg(balance::text ORDER BY id) FROM ${S}.account),(SELECT count(*) FROM ${S}.fee))"));
    const initial = snapshot();
    assert.deepEqual(initial, [[4,4],0,0,["10.00","10.00"],0]);
    const alice = await tsClient(f, "alice");
    const bad = await alice.apply(request(1, 3), { key: "target-range" });
    assert.equal(bad.ok, false, JSON.stringify(bad)); assert.equal(bad.code, "WIRE.BAD_VALUE");
    assert.deepEqual(snapshot(), initial);
    const hidden = await alice.apply(request(2, 1), { key: "hidden-stock" });
    assert.equal(hidden.ok, false, JSON.stringify(hidden)); assert.equal(hidden.code, "WIRE.MISSING_TARGET");
    assert.deepEqual(snapshot(), initial);
    const direct = await alice.bundle({ atomic: [{ create: "Loan", values: { stock: id(1), borrower: id(1), quantity: 1 } }] }, { key: "direct-create-refused" });
    assert.equal(direct.ok, false, JSON.stringify(direct)); assert.equal(direct.code, "WIRE.NOT_EXPOSED");
    assert.deepEqual(snapshot(), initial);
    const atomic = await alice.bundle({ atomic: [request(1,1), request(1,3)] }, { key: "atomic-failure" });
    assert.equal(atomic.ok, false, JSON.stringify(atomic)); assert.equal(atomic.code, "WIRE.BAD_VALUE");
    assert.deepEqual(snapshot(), initial);
    const first = await alice.apply(request(1,2), { key: "alice-checkout" });
    assert.equal(first.ok, true, JSON.stringify(first)); assert.deepEqual(first.changed, [id(1)]); assert.deepEqual(first.unchanged, []);
    assert.deepEqual([...first.tags].sort(), ["Loan","Stock"]);
    assert.deepEqual(snapshot(), [[2,4],1,1,["10.00","10.00"],0]);
    // A fresh generated SDK instance must obtain the persisted server receipt,
    // rather than merely returning the prior client's in-process outcome.
    await f.restart();
    const replay = await (await tsClient(f, "alice")).apply(request(1,2), { key: "alice-checkout" });
    assert.equal(replay.ok, true, JSON.stringify(replay)); assert.equal(replay.replayed, true);
    assert.deepEqual(replay.changed, first.changed); assert.deepEqual(replay.unchanged, first.unchanged);
    assert.deepEqual(snapshot(), [[2,4],1,1,["10.00","10.00"],0]);
    const loans = (await (await tsClient(f,"alice")).read({read:"Loan",select:["id","stock","quantity"]})).rows;
    assert.equal(loans.length,1); assert.equal(loans[0].stock,id(1)); assert.equal(loans[0].quantity,2);
    assert.ok(loans[0].id); // child identity is obtained from the documented read, not fabricated in parent receipt.
    const charged = await (await tsClient(f,"alice")).apply({apply:"Account.charge",target:{ids:[id(1)]},input:{amount:"1.25"}},{key:"alice-charge"});
    assert.equal(charged.ok,true,JSON.stringify(charged)); assert.deepEqual(charged.changed,[id(1)]);
    const fees = (await (await tsClient(f,"alice")).read({read:"Fee",select:["id","amount"]})).rows;
    assert.equal(fees.length,1); assert.equal(fees[0].amount,"1.25");
    assert.deepEqual(snapshot(), [[2,4],1,2,["8.75","10.00"],1]);
    const py = pythonRun(f,`
from aip_sdk import connect
i=2 if binding.ID_WIRE=="safe-number-v13" else "2"
target={"ids":[i]}
bad=binding.apply_stock_checkout(client,target,input={"qty":3},key="bob-target-range")
first=binding.apply_stock_checkout(client,target,input={"qty":2},key="bob-checkout")
fresh=connect(os.environ["AIP_BASE"],os.environ["AIP_TOKEN"],binding.CONTRACT_FINGERPRINT)
again=binding.apply_stock_checkout(fresh,target,input={"qty":2},key="bob-checkout")
charge=binding.apply_account_charge(fresh,target,input={"amount":"1.25"}, key="bob-charge")
again_charge=binding.apply_account_charge(connect(os.environ["AIP_BASE"],os.environ["AIP_TOKEN"],binding.CONTRACT_FINGERPRINT),target,input={"amount":"1.25"},key="bob-charge")
loans=binding.read_loan(fresh,{"read":"Loan","select":["id","stock","quantity"]})
fees=binding.read_fee(fresh,{"read":"Fee","select":["id","amount"]})
assert not hasattr(binding,"create_loan") and not hasattr(binding,"create_fee")
print(json.dumps({"bad":bad,"first":first,"again":again,"charge":charge,"againCharge":again_charge,"loans":loans,"fees":fees}))
`, {token:"bob"});
    assert.equal(py.bad.ok,false); assert.equal(py.bad.code,"WIRE.BAD_VALUE");
    for (const result of [py.first,py.again,py.charge,py.againCharge]) {
      assert.equal(result.ok,true,JSON.stringify(result)); assert.deepEqual(result.changed,[id(2)]); assert.deepEqual(result.unchanged,[]);
    }
    assert.equal(py.again.replayed,true); assert.equal(py.againCharge.replayed,true);
    assert.equal(py.loans.length,1); assert.equal(py.loans[0].stock,id(2)); assert.equal(py.loans[0].quantity,2); assert.ok(py.loans[0].id);
    assert.equal(py.fees.length,1); assert.equal(py.fees[0].amount,"1.25");
    assert.deepEqual(snapshot(), [[2,2],2,4,["8.75","8.75"],2]);
    console.log(JSON.stringify({wire,typedTs:first,typedPython:py.first,serverReplay:[replay.replayed,py.again.replayed,py.againCharge.replayed],children:[loans[0],py.loans[0]],final:snapshot()}));
  } finally { await f.stop(); }
});
