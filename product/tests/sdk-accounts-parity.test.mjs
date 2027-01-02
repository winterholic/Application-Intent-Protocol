// The TypeScript and Python account clients run one scenario against two instances of the same wire double and must send the same
// requests (route, bearer and cookie presence, body) and surface the same results and typed errors.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { promisify } from "node:util";
import { createAccounts, memoryCookieStore } from "../sdk/index.ts";
import { FINGERPRINT, startAccountsServer } from "./fixtures/accounts-mock-server.mjs";

const EMAIL = "parity@example.test";
const PASSWORD = "S3cretPassw0rd!";
const binding = {
  fingerprint: FINGERPRINT, idWire: "legacy",
  readDescriptors: { Entry: { root: true, maxRows: 10, fields: { id: { type: "Id", nullable: false } }, traverse: {}, traverseMany: {} } },
};

// The code and the reset token are issued by the server, so each side has its own values; what must match is that they were sent at all.
const redact = body => body === null || typeof body !== "object" ? body
  : Object.fromEntries(Object.entries(body).map(([key, value]) => [key, key === "reset_token" || (key === "code" && /^[0-9]{8}$/.test(value)) ? `<${key}>` : value]));
const shape = entry => ({
  route: entry.route,
  bearer: entry.bearer === null ? null : entry.bearer.startsWith("aipk_") ? "key" : "access",
  cookie: entry.cookie === null ? null : /^refresh_token=[0-9a-f]{64}$/.test(entry.cookie) ? "refresh" : "other",
  body: redact(entry.body),
  json: String(entry.contentType).startsWith("application/json"),
});

const NEW_PASSWORD = "N3wPassw0rd!Parity";
const recoveryCodeOf = (base, email) => fetch(`${base}/__test/recovery-code`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ email }) })
  .then(r => r.json()).then(reply => reply.code);

async function typescript(server) {
  const transcript = [];
  const step = async (name, run) => {
    try { transcript.push({ step: name, ok: true, value: (await run()) ?? null }); }
    catch (error) { transcript.push({ step: name, ok: false, kind: error.kind ?? null, code: error.code, reason: error.reason ?? null, status: error.status ?? null }); }
  };
  const expire = () => fetch(`${server.base}/__test/expire-all`, { method: "POST", headers: { "content-type": "application/json" }, body: "{}" }).then(r => r.text());
  const accounts = createAccounts({ base: server.base, cookies: memoryCookieStore() });
  let client;
  await step("check-email", () => accounts.checkEmail(EMAIL));
  await step("bad-login", () => accounts.logIn({ email: EMAIL, password: "wrong-password-1" }));
  await step("login", async () => Object.keys(await accounts.logIn({ email: EMAIL, password: PASSWORD })).sort());
  client = await accounts.connect(binding);
  await step("read", async () => (await client.read({ read: "Entry", select: ["id"] })).rows);
  await expire();
  await step("read-after-expiry", async () => (await client.read({ read: "Entry", select: ["id"] })).rows);
  await expire();
  await step("write-after-expiry", async () => (await client.apply({ apply: "Entry.mark", target: { ids: [1] } }, { key: "parity-write" })).ok);
  await step("email-code", () => accounts.sendEmailVerification());
  await step("wrong-code", () => accounts.verifyEmail({ code: "000000" }));
  await step("logout", () => accounts.logOut());
  await step("read-after-logout", () => client.read({ read: "Entry", select: ["id"] }));
  const keyed = createAccounts({ base: server.base, apiKey: "aipk_parity0123456789" });
  await step("api-key-read", async () => (await (await keyed.connect(binding)).read({ read: "Entry", select: ["id"] })).rows);
  await step("api-key-login", () => keyed.logIn({ email: EMAIL, password: PASSWORD }));
  // Logged-out recovery: the same steps with no session, the code read from the double's "mailbox".
  await step("recovery-request-unknown", () => accounts.requestPasswordRecovery({ email: "nobody@example.test" }));
  await step("recovery-request", () => accounts.requestPasswordRecovery({ email: EMAIL }));
  const code = await recoveryCodeOf(server.base, EMAIL);
  await step("recovery-wrong-code", () => accounts.verifyRecoveryCode({ email: EMAIL, code: code === "00000000" ? "00000001" : "00000000" }));
  let resetToken;
  await step("recovery-verify", async () => { resetToken = (await accounts.verifyRecoveryCode({ email: EMAIL, code })).resetToken; return Object.keys({ resetToken }); });
  await step("recovery-wrong-token", () => accounts.recoverPassword({ email: EMAIL, resetToken: "f".repeat(32), newPassword: NEW_PASSWORD }));
  await step("recovery-reset", () => accounts.recoverPassword({ email: EMAIL, resetToken, newPassword: NEW_PASSWORD }));
  await step("recovery-old-password", () => accounts.logIn({ email: EMAIL, password: PASSWORD }));
  await step("recovery-new-password", async () => Object.keys(await accounts.logIn({ email: EMAIL, password: NEW_PASSWORD })).sort());
  await step("recovery-logout", () => accounts.logOut());
  return transcript;
}

test("TypeScript and Python account clients send the same requests and surface the same results", async () => {
  const root = resolve(import.meta.dirname, "../..");
  const ts = await startAccountsServer();
  const py = await startAccountsServer();
  try {
    ts.seed(EMAIL, PASSWORD);
    py.seed(EMAIL, PASSWORD);
    const tsTranscript = await typescript(ts);
    // Asynchronous: the Python client talks to a server that lives in this process.
    const { stdout } = await promisify(execFile)("python3", ["-I", join(root, "product/tests/sdk_accounts_parity_driver.py"), py.base, EMAIL, PASSWORD, FINGERPRINT], { encoding: "utf8" });
    const pyTranscript = JSON.parse(stdout);
    // Python rows are plain lists of dicts; TypeScript rows are the same JSON.
    assert.deepEqual(JSON.parse(JSON.stringify(tsTranscript)), pyTranscript);
    assert.deepEqual(ts.log.map(shape), py.log.map(shape));
    assert.ok(ts.log.every(entry => entry.sdk.startsWith("typescript/")) && py.log.every(entry => entry.sdk.startsWith("python/")));
    // The scenario really exercised the interesting paths.
    const kinds = tsTranscript.map(item => item.kind ?? "ok");
    assert.deepEqual(kinds, ["ok", "invalid-credentials", "ok", "ok", "ok", "ok", "ok", "verification-invalid", "ok", "signed-out", "ok", "api-key-mode",
      "ok", "ok", "verification-invalid", "ok", "verification-invalid", "ok", "invalid-credentials", "ok", "ok"]);
    assert.equal(ts.stats.recoveryMails, 1);
    assert.equal(py.stats.recoveryMails, 1);
    assert.equal(ts.stats.reissues, 2);
    assert.equal(py.stats.reissues, 2);
  } finally {
    await ts.close();
    await py.close();
  }
});
