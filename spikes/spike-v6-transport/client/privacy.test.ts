import assert from "node:assert/strict";
import { test } from "node:test";
import { createPrivacyClient } from "./privacy.ts";

const fingerprint = "a".repeat(64);
test("privacy client sends the documented bodies, verifies the contract and rejects bad input locally", async () => {
  const calls: unknown[] = [];
  const privacy = createPrivacyClient(async (path, body) => {
    calls.push([path, body]);
    if (path === "/verify/start") return { ok: true, accepted: true, expiresInSecs: 600, contractFingerprint: fingerprint };
    if (path === "/privacy/erase") return { ok: true, complete: false, request: { id: 1, state: "FAILED", targets: [] }, contractFingerprint: fingerprint };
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
