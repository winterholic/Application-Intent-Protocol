import assert from "node:assert/strict";
import { test } from "node:test";
import { createPrivacyClient } from "./privacy.ts";

const fingerprint = "a".repeat(64);
test("privacy client sends the documented bodies, verifies the contract and rejects bad input locally", async () => {
  const calls: unknown[] = [];
  const privacy = createPrivacyClient(async (path, body) => {
    calls.push([path, body]);
    if (path === "/verify/start") return { ok: true, accepted: true, expiresInSecs: 600, contractFingerprint: fingerprint };
    if (path === "/privacy/erase") return { ok: true, complete: false, request: { id: 1, actorId: 1, state: "FAILED", createdAt: "2026-12-31 00:00:00+00", completedAt: null, targets: [{target:"synthetic",state:"FAILED",attempts:1,code:"WIRE.BAD_VALUE"}] }, contractFingerprint: fingerprint };
    if (path === "/verify/confirm") return { ok: false, code: "WIRE.VERIFICATION_FAILED", msg: "x", retry: "never" };
    return { ok: true, consents: [], contractFingerprint: "b".repeat(64) };
  }, fingerprint);
  assert.deepEqual(await privacy.verify.start("contact_email", "a@example.com"), { expiresInSecs: 600 });
  const result = await privacy.erase();
  assert.equal(result.complete, false);
  await assert.rejects(privacy.verify.confirm("contact_email", "a@example.com", "123456"), { code: "WIRE.VERIFICATION_FAILED" });
  await assert.rejects(privacy.consent.list(), { code: "WIRE.CONTRACT_MISMATCH" });
  assert.deepEqual(calls[1], ["/privacy/erase", { confirm: "erase-my-data" }]);
  const before = calls.length;
  for (const bad of [
    () => privacy.verify.start("Bad Purpose", "a@example.com"),
    () => privacy.verify.start("contact_email", ""),
    () => privacy.verify.confirm("contact_email", "a@example.com", "x".repeat(17)),
    () => privacy.consent.give("marketing", "v\n1"),
    () => privacy.getExport("x".repeat(37)),
  ]) await assert.rejects(bad(), { code: "WIRE.BAD_VALUE" });
  assert.equal(calls.length, before, "nothing is sent for rejected input");
});

test("privacy receipt validation matches the shared native-contract corpus", async () => {
  const { readFileSync } = await import("node:fs");
  const rows = JSON.parse(readFileSync(new URL("../../../product/tests/fixtures/privacy-receipt-parity.json", import.meta.url), "utf8"));
  for (const row of rows) {
    const client = createPrivacyClient(async () => ({ok:true, contractFingerprint:fingerprint, requestId:"privacy-trace-1", ...row.reply}), fingerprint);
    const actions: Record<string, () => Promise<unknown>> = {
      "/verify/start": () => client.verify.start("contact_email","a@example.com"),
      "/verify/status": () => client.verify.status(),
      "/privacy/consents": () => client.consent.list(),
      "/privacy/export": () => client.exportData(),
      "/privacy/export/get": () => client.getExport("00000000-0000-4000-8000-000000000000"),
    };
    if (row.valid) await actions[row.path]();
    else await assert.rejects(actions[row.path](), {code:"CLIENT.PROTOCOL_ERROR", requestId:"privacy-trace-1"});
  }
});

test("privacy request length is measured in native UTF-8 bytes", async () => {
  const client = createPrivacyClient(async () => { throw Error("unexpected dispatch"); }, fingerprint);
  await assert.rejects(client.verify.start("contact_email", "한".repeat(85)), {code:"WIRE.BAD_VALUE"});
  await assert.rejects(client.verify.confirm("contact_email", "a@example.com", "한".repeat(6)), {code:"WIRE.BAD_VALUE"});
  await assert.rejects(client.consent.give("marketing", "한".repeat(11)), {code:"WIRE.BAD_VALUE"});
  await assert.rejects(client.verify.start("contact_email\n", "a@example.com"), {code:"WIRE.BAD_VALUE"});
});

test("privacy mutation receipt matches the requested purpose, version and action without retry", async () => {
  const {readFileSync}=await import("node:fs");
  const rows=JSON.parse(readFileSync(new URL("../../../product/tests/fixtures/privacy-mutation-receipt-parity.json",import.meta.url),"utf8"));
  for (const row of rows) {
    const calls: unknown[]=[];
    const c=createPrivacyClient(async(path,body)=>{
      calls.push([path,body]);
      return {ok:true,contractFingerprint:fingerprint,requestId:"privacy-trace-2",...row.reply};
    },fingerprint);
    const b=row.body;
    const invoke=()=>row.path==="/verify/confirm" ? c.verify.confirm(b.purpose,"a@example.com","123456")
      : b.action==="give" ? c.consent.give(b.purpose,b.version) : c.consent.withdraw(b.purpose,b.version);
    if(row.valid) await invoke();
    else await assert.rejects(invoke(),{code:"CLIENT.PROTOCOL_ERROR",requestId:"privacy-trace-2"});
    const body=row.path==="/verify/confirm"?{...b,target:"a@example.com",code:"123456"}:b;
    assert.deepEqual(calls,[[row.path,body]]);
  }
});
