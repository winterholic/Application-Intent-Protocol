// The TypeScript and Python account clients in cookie mode run one scenario against two instances of the same wire double and must send
// the same requests (route, cookie and marker presence, no bearer, body) and surface the same results and typed errors.
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { promisify } from "node:util";
import { createAccounts, memoryCookieStore } from "../sdk/index.ts";
import { FINGERPRINT, startCookieAccountsServer } from "./fixtures/accounts-cookie-mock-server.mjs";

const EMAIL = "parity@example.test";
const PASSWORD = "S3cretPassw0rd!";
const binding = {
  fingerprint: FINGERPRINT, idWire: "legacy",
  readDescriptors: { Entry: { root: true, maxRows: 10, fields: { id: { type: "Id", nullable: false } }, traverse: {}, traverseMany: {} } },
};
const QUERY = { read: "Entry", select: ["id"] };
const shape = entry => ({
  route: entry.route,
  cookie: entry.cookie === null ? null : /^__Host-aip_session=[0-9a-f]{64}$/.test(entry.cookie) ? "session" : "other",
  marker: entry.marker,
  bearer: entry.bearer,
  body: entry.body,
});

async function typescript(server) {
  const transcript = [];
  const step = async (name, run) => {
    try { transcript.push({ step: name, ok: true, value: (await run()) ?? null }); }
    catch (error) { transcript.push({ step: name, ok: false, kind: error.kind ?? null, code: error.code, reason: error.reason ?? null, status: error.status ?? null }); }
  };
  const endSessions = () => fetch(`${server.base}/__test/end-sessions`, { method: "POST", headers: { "content-type": "application/json" }, body: "{}" }).then(r => r.text());
  const jar = memoryCookieStore();
  const accounts = createAccounts({ base: server.base, cookies: jar, session: "cookie" });
  const holder = {};
  await step("mode", () => accounts.sessionMode);
  await step("signed-out-connect", () => accounts.connect(binding));
  await step("bad-login", () => accounts.logIn({ email: EMAIL, password: "wrong-password-1" }));
  await step("login", async () => Object.keys(await accounts.logIn({ email: EMAIL, password: PASSWORD })).sort());
  await step("token", () => accounts.accessToken());
  holder.client = await accounts.connect(binding);
  await step("read", async () => (await holder.client.read(QUERY)).rows);
  await step("reissue", async () => Object.keys(await accounts.reissue()).sort());
  await step("email-code", () => accounts.sendEmailVerification());
  await step("wrong-code", () => accounts.verifyEmail({ code: "000000" }));
  await step("resumed", async () => Object.keys(await createAccounts({ base: server.base, cookies: jar, session: "cookie" }).resume()).sort());
  await endSessions();
  await step("read-after-end", () => holder.client.read(QUERY));
  await step("signed-in-after-end", () => accounts.signedIn);
  await step("reissue-after-end", () => accounts.reissue());
  await step("login-again", async () => Object.keys(await accounts.logIn({ email: EMAIL, password: PASSWORD })).sort());
  holder.second = await accounts.connect(binding);
  await step("read-second", async () => (await holder.second.read(QUERY)).rows);
  await step("logout", () => accounts.logOut());
  await step("read-after-logout", () => holder.second.read(QUERY));
  await step("resume-nothing", () => createAccounts({ base: server.base, cookies: memoryCookieStore(), session: "cookie" }).resume());
  return transcript;
}

test("TypeScript and Python cookie-mode account clients send the same requests and surface the same results", async () => {
  const root = resolve(import.meta.dirname, "../..");
  const ts = await startCookieAccountsServer();
  const py = await startCookieAccountsServer();
  try {
    ts.seed(EMAIL, PASSWORD);
    py.seed(EMAIL, PASSWORD);
    const tsTranscript = await typescript(ts);
    const { stdout } = await promisify(execFile)("python3", ["-I", join(root, "product/tests/sdk_accounts_cookie_parity_driver.py"), py.base, EMAIL, PASSWORD, FINGERPRINT], { encoding: "utf8" });
    const pyTranscript = JSON.parse(stdout);
    assert.deepEqual(JSON.parse(JSON.stringify(tsTranscript)), pyTranscript);
    assert.deepEqual(ts.log.map(shape), py.log.map(shape));
    assert.ok(ts.log.every(entry => entry.sdk.startsWith("typescript/")) && py.log.every(entry => entry.sdk.startsWith("python/")));
    // The scenario really exercised the interesting paths, and a request carries the marker exactly when it carries the cookie.
    assert.ok(ts.log.every(entry => entry.bearer === null && (entry.cookie === null) === (entry.marker === null)), "a call is marked exactly when it carries the cookie; none has a bearer");
    const kinds = tsTranscript.map(item => item.kind ?? "ok");
    assert.deepEqual(kinds, ["ok", "signed-out", "invalid-credentials", "ok", "ok", "ok", "ok", "ok", "verification-invalid", "ok", "session-ended",
      "ok", "signed-out", "ok", "ok", "ok", "principal-changed", "ok"]);
    assert.equal(ts.stats.statusChecks, py.stats.statusChecks);
  } finally {
    await ts.close();
    await py.close();
  }
});
