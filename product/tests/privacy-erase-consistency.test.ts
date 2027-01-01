import assert from "node:assert/strict";
import { test } from "node:test";
import { createPrivacyClient } from "../sdk/index.ts";
const fp = "a".repeat(64);
const target = (state: string) => ({target:"synthetic", state, attempts:1, code:state==="DONE"?null:"WIRE.BAD_VALUE"});
const privacy = (complete: boolean, state: string, targets: unknown[]) => createPrivacyClient(async()=>({ok:true,contractFingerprint:fp,complete,request:{id:1,actorId:1,state,createdAt:"2026-01-01T00:00:00Z",completedAt:null,targets}}),fp);
test("contradictory complete receipt never succeeds", async () => {
  await assert.rejects(privacy(true,"FAILED",[target("FAILED")]).erase(), {code:"CLIENT.PROTOCOL_ERROR"});
});
test("a DONE request with any failed target never succeeds", async () => {
  await assert.rejects(privacy(true,"DONE",[target("FAILED")]).erase(), {code:"CLIENT.PROTOCOL_ERROR"});
});
test("coherent complete and incomplete receipts preserve behavior", async () => {
  assert.equal((await privacy(true,"DONE",[target("DONE")]).erase()).complete,true);
  assert.equal((await privacy(false,"FAILED",[target("FAILED")]).erase()).complete,false);
});

test("native erase status and complete agree for both SDK paths", async () => {
  const {readFileSync} = await import("node:fs");
  const rows = JSON.parse(readFileSync(new URL("./fixtures/erase-receipt-parity.json", import.meta.url),"utf8"));
  for (const row of rows) {
    const request = {id:1, actorId:1, state:row.state, createdAt:"2026-12-31 00:00:00+00", completedAt:null,
      targets:row.targets.map((state:string,i:number)=>({target:"target_"+i,state,attempts:1,code:state==="FAILED"?"WIRE.BAD_VALUE":null})), ...row.patch};
    const c = createPrivacyClient(async()=>({ok:true,contractFingerprint:fp,requestId:"erase-trace-1",complete:row.complete,request}),fp);
    if (row.valid) assert.deepEqual((await c.erase()).request,request);
    else await assert.rejects(c.erase(),{code:"CLIENT.PROTOCOL_ERROR",requestId:"erase-trace-1"});
    if (row.statusValid ?? row.valid) assert.deepEqual(await c.eraseStatus(),request);
    else await assert.rejects(c.eraseStatus(),{code:"CLIENT.PROTOCOL_ERROR",requestId:"erase-trace-1"});
  }
});

test("erase and eraseStatus return independently owned deeply readonly receipts", async () => {
  const request={id:1,actorId:1,state:"DONE",createdAt:"2026-12-31 00:00:00+00",completedAt:null,targets:[target("DONE")]};
  const c=createPrivacyClient(async()=>({ok:true,contractFingerprint:fp,complete:true,request}),fp);
  const first=(await c.erase()).request;
  const second=await c.eraseStatus();
  assert.deepEqual(first,request);
  assert.deepEqual(second,request);
  assert.notEqual(first,request);
  assert.notEqual(first.targets,second.targets);
  assert.notEqual(first.targets[0],second.targets[0]);
  for(const result of [first,second]){
    assert.equal(Object.isFrozen(result),true);
    assert.equal(Object.isFrozen(result.targets),true);
    assert.equal(Object.isFrozen(result.targets[0]),true);
  }
  request.targets[0].attempts=2;
  assert.equal(first.targets[0].attempts,1);
  assert.equal(second.targets[0].attempts,1);
  assert.equal((await c.eraseStatus()).targets[0].attempts,2);
});
