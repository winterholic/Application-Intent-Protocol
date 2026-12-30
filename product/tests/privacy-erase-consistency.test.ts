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
