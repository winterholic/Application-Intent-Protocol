// The account clients (TypeScript and Python) against a REAL `aip service serve` with an `accounts` section on a real PostgreSQL:
// no mock. Sign up (signup open) -> log in -> a read through the generated binding as the account's own actor -> an access token that
// really expires -> ONE automatic reissue -> a server-side session end -> log out -> an API key read; plus the logged-out password
// recovery, the typed refusals of the provider's new reasons, and the same journey from the Python SDK. A second service runs
// `accounts.session.mode = "cookie"` (server-session cookie, no access token) for the cookie-mode journey of both SDKs.
//
// Needs a dedicated test PostgreSQL (postgres-guard) and the product binary (AIP_BIN, or $CARGO_TARGET_DIR/debug/aip):
//   AIP_TEST_DATABASE_URL="host=127.0.0.1 port=<port> dbname=aip_test_<x> user=$USER" CARGO_TARGET_DIR=<target> \
//     node --test product/tests/sdk-accounts-service.test.mjs
// Each run creates its own schema pair (`aip_sdkacct_<hex>` and its infrastructure schema) and drops only those.
import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, randomBytes } from "node:crypto";
import { spawn, spawnSync } from "node:child_process";
import { createServer } from "node:http";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { after, before, test } from "node:test";
import { AccountError, createAccounts, memoryCookieStore } from "../sdk/index.ts";
import { requireTestDatabase } from "../test-support/postgres-guard.mjs";

const root = resolve(import.meta.dirname, "../..");
const bin = resolve(process.env.AIP_BIN ?? resolve(root, process.env.CARGO_TARGET_DIR || "target", "debug/aip"));
const database = requireTestDatabase().raw;
const temp = mkdtempSync(join(tmpdir(), "aip-accounts-service-"));
const PASSWORD = "correct horse battery";
const NEW_PASSWORD = "an0ther horse battery";
const APP = `
resource Member {
  fields { id: Id; email: Text; name: Text }
  rows read when true
  expose read { select id, name; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
actor Member
resource Note {
  fields { id: Id; owner: Member; body: Text }
  rows read when owner = actor
  expose read { select id, body; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
`;
const sleep = ms => new Promise(done => setTimeout(done, ms));
const run = (program, args, { cwd = root, env = {} } = {}) => {
  const result = spawnSync(program, args, { cwd, encoding: "utf8", timeout: 120_000, maxBuffer: 8 << 20, env: { ...process.env, AIP_TEST_DATABASE: database, ...env } });
  assert.equal(result.error, undefined, `${program}: ${result.error?.message}`);
  assert.equal(result.status, 0, `${program} ${args.join(" ")}\n${result.stdout}\n${result.stderr}`);
  return result.stdout.trim();
};

// Asynchronous, for a child that talks to a server living in this process (the mail stand-in): spawnSync would block that server.
const runAsync = (program, args) => new Promise((done, reject) => {
  const child = spawn(program, args, { stdio: ["ignore", "pipe", "pipe"] });
  let stdout = "";
  let stderr = "";
  child.stdout.on("data", chunk => { stdout += chunk; });
  child.stderr.on("data", chunk => { stderr += chunk; });
  const timer = setTimeout(() => child.kill("SIGKILL"), 120_000);
  child.once("exit", code => { clearTimeout(timer); code === 0 ? done(stdout.trim()) : reject(new Error(`${program} exited ${code}\n${stdout}\n${stderr}`)); });
});

/** A recording stand-in for the mail provider: every JSON body it is sent is kept, and it answers 200. */
async function startMailer() {
  const sent = [];
  const server = createServer((request, response) => {
    if (request.method === "GET") { // test control for the Python script: the newest code mailed to ?to=
      const to = new URL(request.url, "http://x").searchParams.get("to");
      response.writeHead(200, { "content-type": "application/json" });
      response.end(JSON.stringify({ code: sent.findLast(mail => mail.to === to)?.code ?? null }));
      request.resume();
      return;
    }
    const chunks = [];
    request.on("data", chunk => chunks.push(chunk));
    request.on("end", () => {
      try { sent.push(JSON.parse(Buffer.concat(chunks).toString("utf8"))); } catch { /* not JSON: not recorded */ }
      response.writeHead(200, { "content-type": "application/json" });
      response.end("{}");
    });
  });
  await new Promise(done => server.listen(0, "127.0.0.1", done));
  return {
    port: server.address().port,
    sent,
    close: () => new Promise(done => { server.closeAllConnections(); server.close(done); }),
    async codeFor(to, { after: count = 0 } = {}) {
      for (let i = 0; i < 100; i++) {
        const mails = sent.filter(mail => mail.to === to);
        if (mails.length > count) return mails.at(-1).code;
        await sleep(50);
      }
      throw new Error(`no mail reached ${to}`);
    },
  };
}

/** One real service: its own schema pair, account config and process. `accounts` is merged over the declaration below. */
async function startService(label, accounts = {}) {
  const dir = join(temp, label);
  mkdirSync(join(dir, "extensions"), { recursive: true });
  const schema = `aip_sdkacct_${randomBytes(12).toString("hex")}`;
  const infra = `aip_infra_${createHash("sha256").update(schema).digest("hex").slice(0, 52)}`;
  const mailer = await startMailer();
  writeFileSync(join(dir, "app.aip"), APP);
  const { privateKey, publicKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
  writeFileSync(join(dir, "signing.pem"), privateKey.export({ type: "pkcs8", format: "pem" }));
  const jwk = Object.assign(publicKey.export({ format: "jwk" }), { kid: "acct", use: "sig", alg: "RS256" });
  writeFileSync(join(dir, "jwks.json"), JSON.stringify({ keys: [jwk] }));
  const declaration = {
    actor: "Member", signing_key_file: "signing.pem", kid: "acct", signup: "open", actor_fields: { email: "email", display_name: "name" },
    // A three second access token that really expires (its lifetime is 2 to 3 seconds depending on where in the second it was issued); a resend interval long enough to hit `resend_too_soon`, short enough to wait out.
    session: { access_ttl_secs: 3 }, api_keys: { enabled: true },
    mail: { integration: "mail_send", max_attempts: 3, resend_interval_secs: 3 }, rate_limit: { per_email_per_minute: 1000 },
    ...accounts,
  };
  // A `null` override removes the default (cookie mode refuses the signing key, its kid and the access token lifetime).
  for (const [key, value] of Object.entries(declaration)) if (value === null) delete declaration[key];
  const configPath = join(dir, "service.json");
  writeFileSync(configPath, JSON.stringify({
    schema, database_url_env: "AIP_TEST_DATABASE", listen: "127.0.0.1:0", wire: "decimal", rate_limit: null,
    auth: { issuer: "https://issuer.example", audience: "aip-api", jwks: { kind: "file", path: "jwks.json" } },
    workers: { directory: "extensions", language: "python", integrations: [
      { name: "mail_send", url: `http://127.0.0.1:${mailer.port}/send`, method: "POST", timeout_ms: 3000, max_request_bytes: 4096, max_response_bytes: 4096, allow_loopback: true }] },
    accounts: declaration,
  }));
  const service = (...args) => run(bin, ["service", ...args], { cwd: dir });
  const serviceWith = (env, ...args) => run(bin, ["service", ...args], { cwd: dir, env });
  service("init", "app.aip", "--config", configPath);
  service("provision", "--config", configPath);
  service("gen", "app.aip", "--wire", "decimal", "--out", "binding.ts", "--sdk-import", join(root, "product/sdk/index.ts"));
  service("gen", "app.aip", "--lang", "python", "--wire", "decimal", "--out", "binding.py");
  const child = spawn(bin, ["service", "serve", "app.aip", "--config", configPath], { cwd: dir, env: { ...process.env, AIP_TEST_DATABASE: database }, stdio: ["ignore", "pipe", "pipe"] });
  let stderr = "";
  child.stderr.setEncoding("utf8");
  child.stderr.on("data", chunk => { stderr += chunk; });
  const listening = await new Promise((resolveListening, reject) => {
    const timeout = setTimeout(() => reject(new Error(`service start timeout: ${stderr}`)), 30_000);
    let text = "";
    child.stdout.setEncoding("utf8");
    child.stdout.on("data", chunk => {
      text += chunk;
      if (!text.includes("\n")) return;
      clearTimeout(timeout);
      const line = JSON.parse(text.split("\n")[0]);
      if (line.event === "listening") resolveListening(line); else reject(new Error(`startup refused: ${text}\n${stderr}`));
    });
    child.once("exit", code => { clearTimeout(timeout); reject(new Error(`service exited ${code}: ${text}\n${stderr}`)); });
  });
  const sql = statement => run("psql", [database, "-X", "-q", "-v", "ON_ERROR_STOP=1", "-At", "-c", statement.replaceAll("{schema}", schema).replaceAll("{infra}", infra)]);
  return {
    dir, schema, infra, mailer, configPath, sql, base: `http://${listening.address}`, fingerprint: listening.fingerprint, serviceCli: service, serviceWith,
    get stderr() { return stderr; },
    /** The actor row behind an account (the id `owner = actor` compares against), found by the principal the account is bound to. */
    actorOf: email => sql(`SELECT p.actor_id FROM {schema}.aip_principals p JOIN {infra}.aip_accounts a ON a.id::text = p.subject WHERE a.email = '${email}'`),
    subjectOf: email => sql(`SELECT id::text FROM {infra}.aip_accounts WHERE email = '${email}'`),
    /** Refresh tokens issued for the account's login sessions: one per login plus one per reissue. */
    refreshTokensOf: email => Number(sql(`SELECT count(*) FROM {infra}.aip_auth_refresh_tokens r JOIN {infra}.aip_auth_sessions s ON s.family = r.family JOIN {infra}.aip_accounts a ON a.id::text = s.subject WHERE a.email = '${email}'`)),
    async stop() {
      if (child.exitCode === null && child.signalCode === null) await new Promise(done => { child.once("exit", done); child.kill("SIGTERM"); });
      await mailer.close();
      sql(`DROP SCHEMA IF EXISTS {schema} CASCADE; DROP SCHEMA IF EXISTS {infra} CASCADE`);
    },
  };
}

/** The account client with a fetch that counts every call by route, so a test can say "exactly one reissue". */
function counted(service, options = {}) {
  const calls = [];
  const store = memoryCookieStore();
  const accounts = createAccounts({
    base: service.base, cookies: store, ...options,
    fetch: (input, init) => { calls.push(new URL(String(input)).pathname); return globalThis.fetch(input, init); },
  });
  return { accounts, store, calls, count: route => calls.filter(path => path === route).length };
}

let service;
let binding;
before(async () => {
  service = await startService("main");
  binding = (await import(join(service.dir, "binding.ts"))).contract;
});
after(async () => {
  await service?.stop();
  rmSync(temp, { recursive: true, force: true });
});

const unique = tag => `${tag}-${randomBytes(4).toString("hex")}@example.com`;
// The service tells the client how long a read may be served from its cache, so every call here asks a slightly different question
// (`limit`) to make sure the request really goes to the server, where the token is checked.
let asked = 0;
const notes = async client => (await client.read({ read: "Note", select: ["id", "body"], limit: 1 + (asked++ % 19) })).rows.map(row => row.body);

test("signUp, logIn, a read as the account's own actor, a really expired token renewed once, logOut", { timeout: 120_000 }, async () => {
  const email = unique("alice");
  const other = unique("bob");
  const { accounts, store, calls, count } = counted(service);
  const session = await accounts.signUp({ email, password: PASSWORD, name: "Alice" });
  assert.deepEqual(Object.keys(session), ["expiresAt"]);
  assert.equal(store.load().name, "refresh_token");
  // Two accounts, one note each: the policy `owner = actor` shows the caller only their own.
  const bob = counted(service);
  await bob.accounts.signUp({ email: other, password: PASSWORD, name: "Bob" });
  service.sql(`INSERT INTO {schema}.note(owner_id, body) VALUES (${service.actorOf(email)}, 'alice-note'), (${service.actorOf(other)}, 'bob-note')`);
  await accounts.logOut();
  assert.equal(accounts.signedIn, false);
  await accounts.logIn({ email, password: PASSWORD });
  const client = await accounts.connect(binding);
  assert.deepEqual(await notes(client), ["alice-note"], "the normal read path runs as the account's own actor");
  assert.equal((await client.read({ read: "Member", select: ["id", "name"] })).rows.length >= 2, true);
  // The access token lives three seconds at most. Wait it out, then read again: the SDK reissues exactly once and the read runs once more.
  const before = { reissues: count("/auth/reissue"), tokens: service.refreshTokensOf(email), token: accounts.accessToken() };
  await sleep(3400);
  assert.deepEqual(await notes(client), ["alice-note"]);
  assert.equal(count("/auth/reissue") - before.reissues, 1, "one automatic reissue");
  assert.equal(service.refreshTokensOf(email) - before.tokens, 1, "the server rotated the refresh token exactly once");
  assert.notEqual(accounts.accessToken(), before.token, "the client holds the renewed token");
  // Concurrent reads after a second expiry share one reissue.
  await sleep(3400);
  const many = await Promise.all([notes(client), notes(client), notes(client), notes(client)]);
  assert.deepEqual(many, Array(4).fill(["alice-note"]));
  assert.equal(count("/auth/reissue") - before.reissues, 2, "four concurrent expired reads caused one more reissue");
  // Log out: the server ends the session, the client forgets it and refuses to send anything.
  const cookie = store.load();
  await accounts.logOut();
  assert.equal(accounts.signedIn, false);
  const afterLogout = await notes(client).catch(error => error);
  assert.ok(afterLogout instanceof AccountError && afterLogout.kind === "signed-out", String(afterLogout));
  const replay = await fetch(`${service.base}/auth/reissue`, { method: "POST", headers: { "content-type": "application/json", cookie: `${cookie.name}=${cookie.value}` }, body: "{}" });
  assert.equal(replay.status, 401, "the refresh token of a logged-out session is dead on the server");
  const cookieHeader = JSON.stringify(calls);
  assert.ok(!cookieHeader.includes(cookie.value), "no secret in the recorded call list");
});

test("a session ended on the server is reported as session-ended after ONE reissue attempt, and nothing loops", { timeout: 60_000 }, async () => {
  const email = unique("carol");
  const { accounts, count } = counted(service);
  await accounts.signUp({ email, password: PASSWORD, name: "Carol" });
  service.sql(`INSERT INTO {schema}.note(owner_id, body) VALUES (${service.actorOf(email)}, 'carol-note')`);
  const client = await accounts.connect(binding);
  assert.deepEqual(await notes(client), ["carol-note"]);
  // Server side: every login session of this account is revoked (what an administrator's `accounts disable` also does).
  service.sql(`UPDATE {infra}.aip_auth_sessions SET revoked_at = clock_timestamp() WHERE subject = '${service.subjectOf(email)}' AND revoked_at IS NULL`);
  const ended = await notes(client).catch(error => error);
  assert.ok(ended instanceof AccountError, String(ended));
  assert.deepEqual([ended.kind, ended.status], ["session-ended", 401]);
  assert.equal(count("/auth/reissue"), 1, "one reissue attempt, no retry loop");
  assert.equal(accounts.signedIn, false);
  const again = await notes(client).catch(error => error);
  assert.equal(again.kind, "signed-out");
  assert.equal(count("/auth/reissue"), 1, "after the end, calls fail locally without another request");
  await accounts.logIn({ email, password: PASSWORD });
  assert.deepEqual(await notes(await accounts.connect(binding)), ["carol-note"]);
  await accounts.logOut();
});

test("API key mode reads through the same binding, never reissues, and takes no login", { timeout: 60_000 }, async () => {
  const email = unique("dave");
  const { accounts } = counted(service);
  await accounts.signUp({ email, password: PASSWORD, name: "Dave" });
  service.sql(`INSERT INTO {schema}.note(owner_id, body) VALUES (${service.actorOf(email)}, 'dave-note')`);
  const issued = JSON.parse(service.serviceCli("api-key", "--config", service.configPath, "issue", "--subject", service.subjectOf(email), "--label", "sdk-test"));
  const key = issued.apiKey;
  assert.match(key, /^aipk_/);
  const keyed = counted(service, { cookies: undefined, apiKey: key });
  assert.equal(keyed.accounts.mode, "apiKey");
  const client = await keyed.accounts.connect(binding);
  assert.deepEqual(await notes(client), ["dave-note"], "the key acts as the account's principal");
  await sleep(3400); // the key outlives an access token
  assert.deepEqual(await notes(client), ["dave-note"]);
  assert.equal(keyed.count("/auth/reissue"), 0);
  await assert.rejects(keyed.accounts.logIn({ email, password: PASSWORD }), error => error.kind === "api-key-mode");
  assert.ok(!keyed.calls.includes("/auth/login"));
  // A revoked key is refused by the service and that refusal reaches the caller unchanged; nothing is reissued.
  service.serviceCli("api-key", "--config", service.configPath, "revoke", "--key-id", issued.keyId);
  const refused = await notes(client).catch(error => error);
  assert.ok(!(refused instanceof AccountError), "the service's own refusal, not an account error");
  assert.equal(refused.code, "WIRE.UNAUTHENTICATED");
  assert.equal(keyed.count("/auth/reissue"), 0);
  assert.ok(!JSON.stringify({ message: refused.message, own: { ...refused } }).includes(key));
});

test("logged-out password recovery against the real provider: 8 digit code, reset token, new password, old sessions end", { timeout: 120_000 }, async () => {
  const email = unique("erin");
  const signer = counted(service);
  await signer.accounts.signUp({ email, password: PASSWORD, name: "Erin" });
  service.sql(`INSERT INTO {schema}.note(owner_id, body) VALUES (${service.actorOf(email)}, 'erin-note')`);
  const phone = await signer.accounts.connect(binding);
  assert.deepEqual(await notes(phone), ["erin-note"]);
  const { accounts, calls } = counted(service);
  const unknown = unique("nobody");
  await accounts.requestPasswordRecovery({ email: unknown }); // the same success for an address with no account
  await accounts.requestPasswordRecovery({ email });
  const code = await service.mailer.codeFor(email);
  assert.match(code, /^[0-9]{8}$/, "a session-less recovery code has eight digits");
  assert.equal(service.mailer.sent.filter(mail => mail.to === unknown).length, 0, "no mail for an unknown address");
  const wrong = await accounts.verifyRecoveryCode({ email, code: code === "00000000" ? "00000001" : "00000000" }).catch(error => error);
  assert.deepEqual([wrong.kind, wrong.status, wrong.reason], ["verification-invalid", 400, "verification_invalid"]);
  const { resetToken } = await accounts.verifyRecoveryCode({ email, code });
  assert.match(resetToken, /^[0-9a-f]{64}$/);
  const badToken = await accounts.recoverPassword({ email, resetToken: "f".repeat(64), newPassword: NEW_PASSWORD }).catch(error => error);
  assert.deepEqual([badToken.kind, badToken.reason], ["verification-invalid", "reset_token_invalid"]);
  const short = await accounts.recoverPassword({ email, resetToken, newPassword: "short" }).catch(error => error);
  assert.deepEqual([short.kind, short.reason], ["invalid-input", "password_length"]);
  await accounts.recoverPassword({ email, resetToken, newPassword: NEW_PASSWORD });
  assert.equal(accounts.signedIn, false);
  const text = JSON.stringify([badToken, short, wrong].map(error => ({ message: error.message, own: { ...error }, stack: error.stack })));
  for (const secret of [email, code, resetToken, NEW_PASSWORD, PASSWORD]) assert.ok(!text.includes(secret), "an error carried a secret");
  await sleep(1200); // the reset raises the principal floor to the next second and answers after it
  const old = await accounts.logIn({ email, password: PASSWORD }).catch(error => error);
  assert.equal(old.kind, "invalid-credentials");
  await accounts.logIn({ email, password: NEW_PASSWORD });
  assert.deepEqual(await notes(await accounts.connect(binding)), ["erin-note"]);
  await accounts.logOut();
  // The session the user had on another device ended with the reset.
  const ended = await notes(phone).catch(error => error);
  assert.ok(ended instanceof AccountError && ended.kind === "session-ended", `${ended?.kind ?? ended}`);
  assert.equal(signer.accounts.signedIn, false);
  assert.ok(calls.filter(path => path.startsWith("/auth/")).length >= 7);
});

test("the provider's new reasons reach the caller as typed errors", { timeout: 120_000 }, async () => {
  const email = unique("frank");
  const { accounts } = counted(service);
  const expectError = async (run, kind, reason, status, secrets = []) => {
    const error = await run().catch(caught => caught);
    assert.ok(error instanceof AccountError, `${reason}: ${error?.message}`);
    assert.deepEqual([error.kind, error.reason, error.status], [kind, reason, status]);
    assert.match(error.requestId ?? "", /^req_/);
    const text = JSON.stringify({ message: error.message, own: { ...error }, stack: error.stack });
    for (const secret of secrets) assert.ok(!text.includes(secret), `${reason}: leaked`);
  };
  await expectError(() => accounts.signUp({ email, password: PASSWORD }), "invalid-input", "name_required", 422, [PASSWORD]);
  await accounts.signUp({ email, password: PASSWORD, name: "Frank" });
  // A code was just sent for the session's own address; asking again inside the interval is refused.
  await accounts.sendEmailVerification();
  await expectError(() => accounts.sendEmailVerification(), "resend-too-soon", "resend_too_soon", 429);
  // max_attempts is 3: three wrong codes lock this challenge, and the fourth answer is too-many-attempts even for the right code.
  const code = await service.mailer.codeFor(email);
  for (let i = 0; i < 3; i++) await accounts.verifyEmail({ code: code === "111111" ? "222222" : "111111" }).catch(() => undefined);
  await expectError(() => accounts.verifyEmail({ code }), "too-many-attempts", "too_many_attempts", 429, [code]);
  await accounts.logOut();
  await expectError(() => accounts.requestPasswordRecovery({ email: "not an address" }), "invalid-input", "email_invalid", 422);
  await expectError(() => accounts.signUp({ email: unique("x"), password: PASSWORD, name: "A" }), "invalid-input", "name_length", 422);
  await expectError(() => accounts.signUp({ email, password: PASSWORD, name: "Again" }), "email-taken", "duplicate_email", 409, [PASSWORD]);
  await expectError(() => accounts.logIn({ email, password: "wrong password here" }), "invalid-credentials", "invalid_credentials", 401, ["wrong password here"]);
});

test("a service with signup closed answers signup_closed as a typed error and still logs in accounts created by the operator", { timeout: 120_000 }, async () => {
  const closed = await startService("closed", { signup: "closed" });
  try {
    const email = unique("gina");
    const { accounts } = counted(closed);
    for (const run of [() => accounts.signUp({ email, password: PASSWORD, name: "Gina" }), () => accounts.checkEmail(email)]) {
      const error = await run().catch(caught => caught);
      assert.ok(error instanceof AccountError, String(error));
      assert.deepEqual([error.kind, error.code, error.reason, error.status], ["signup-closed", "WIRE.ACCESS_DENIED", "signup_closed", 403]);
      assert.ok(!JSON.stringify({ message: error.message, own: { ...error } }).includes(PASSWORD));
    }
    closed.serviceWith({ OPERATOR_PASSWORD: PASSWORD }, "accounts", "--config", closed.configPath, "create", "--email", email, "--name", "Gina", "--password-env", "OPERATOR_PASSWORD");
    await accounts.logIn({ email, password: PASSWORD });
    closed.sql(`INSERT INTO {schema}.note(owner_id, body) VALUES (${closed.actorOf(email)}, 'gina-note')`);
    assert.deepEqual(await notes(await accounts.connect(binding)), ["gina-note"], "the contract of both services is the same definition");
    await accounts.logOut();
  } finally {
    await closed.stop();
  }
});

test("Python SDK: the same journey against the same real service (log in, generated read, expiry, one reissue, log out, API key)", { timeout: 180_000 }, async () => {
  const email = unique("pyuser");
  const { accounts } = counted(service);
  await accounts.signUp({ email, password: PASSWORD, name: "Py User" });
  await accounts.logOut();
  service.sql(`INSERT INTO {schema}.note(owner_id, body) VALUES (${service.actorOf(email)}, 'py-note')`);
  const issued = JSON.parse(service.serviceCli("api-key", "--config", service.configPath, "issue", "--subject", service.subjectOf(email)));
  const recovering = unique("pyrecover");
  await accounts.signUp({ email: recovering, password: PASSWORD, name: "Py Recover" });
  await accounts.logOut();
  const script = join(service.dir, "journey.py");
  writeFileSync(script, `
import json, sys, time
sys.path.insert(0, ${JSON.stringify(join(root, "product/python"))})
sys.path.insert(0, ${JSON.stringify(service.dir)})
from aip_sdk import AccountError, MemoryCookieStore, create_accounts
from aip_sdk._accounts import _urllib_transport
from binding import CONTRACT_FINGERPRINT, read_note

base, email, password, key, recovering, new_password, mailer = sys.argv[1:8]
seen = []
def transport(url, headers, body, timeout):
    seen.append(url.removeprefix(base))
    return _urllib_transport(url, headers, body, timeout)
out = {}
accounts = create_accounts(base, cookies=MemoryCookieStore(), transport=transport)
accounts.log_in(email, password)
client = accounts.connect(CONTRACT_FINGERPRINT)
query = {"read": "Note", "select": ["id", "body"]}
out["first"] = [row["body"] for row in read_note(client, query)]
first_token = accounts.access_token()
time.sleep(3.4)
out["renewed"] = [row["body"] for row in read_note(client, query)]
out["reissues"] = seen.count("/auth/reissue")
out["token_changed"] = accounts.access_token() != first_token
accounts.log_out()
try:
    read_note(client, query)
    out["after_logout"] = "no error"
except AccountError as error:
    out["after_logout"] = error.kind
keyed = create_accounts(base, api_key=key)
out["key"] = [row["body"] for row in read_note(keyed.connect(CONTRACT_FINGERPRINT), query)]
try:
    keyed.log_in(email, password)
except AccountError as error:
    out["key_login"] = error.kind

# Logged-out recovery from Python: the code is read from the test's mail stand-in.
import urllib.request
recovery = create_accounts(base, cookies=MemoryCookieStore(), transport=transport)
recovery.request_password_recovery(recovering)
code = None
for _ in range(100):
    code = json.loads(urllib.request.urlopen(f"{mailer}/last?to={recovering}").read())["code"]
    if code:
        break
    time.sleep(0.05)
out["code_digits"] = len(code or "")
try:
    recovery.verify_recovery_code(recovering, "00000001" if code == "00000000" else "00000000")
except AccountError as error:
    out["wrong_code"] = [error.kind, error.reason, error.status]
token = recovery.verify_recovery_code(recovering, code)["resetToken"]
recovery.recover_password(recovering, token, new_password)
time.sleep(1.2)
try:
    recovery.log_in(recovering, password)
except AccountError as error:
    out["old_password"] = error.kind
recovery.log_in(recovering, new_password)
out["new_password"] = recovery.signed_in
print(json.dumps(out))
`);
  const before = service.refreshTokensOf(email);
  const out = JSON.parse(await runAsync("python3", ["-I", script, service.base, email, PASSWORD, issued.apiKey, recovering, NEW_PASSWORD, `http://127.0.0.1:${service.mailer.port}`]));
  assert.deepEqual(out, { first: ["py-note"], renewed: ["py-note"], reissues: 1, token_changed: true, after_logout: "signed-out", key: ["py-note"], key_login: "api-key-mode",
    code_digits: 8, wrong_code: ["verification-invalid", "verification_invalid", 400], old_password: "invalid-credentials", new_password: true });
  assert.equal(service.refreshTokensOf(email) - before, 2, "server side: the Python login and its one reissue each issued a refresh token");
});

/** A cookie-mode service: no signing key, kid or access token lifetime; one opaque session cookie is the whole credential. */
const COOKIE = { signing_key_file: null, kid: null, session: { mode: "cookie" } };

test("cookie mode, TypeScript: login, a read with the cookie alone as the account's actor, status check, idle end, logout and password reset end it", { timeout: 180_000 }, async () => {
  const cookieService = await startService("cookie", COOKIE);
  try {
    const cookieBinding = (await import(join(cookieService.dir, "binding.ts"))).contract;
    const email = unique("hana");
    const other = unique("ivan");
    const { accounts, store, calls, count } = counted(cookieService, { session: "cookie" });
    const session = await accounts.signUp({ email, password: PASSWORD, name: "Hana" });
    assert.deepEqual(Object.keys(session), ["expiresAt"]);
    assert.equal(accounts.accessToken(), null);
    const jar = store.load();
    assert.deepEqual([jar.name, jar.path, jar.value.length], ["__Host-aip_session", "/", 64]);
    const ivan = counted(cookieService, { session: "cookie" });
    await ivan.accounts.signUp({ email: other, password: PASSWORD, name: "Ivan" });
    cookieService.sql(`INSERT INTO {schema}.note(owner_id, body) VALUES (${cookieService.actorOf(email)}, 'hana-note'), (${cookieService.actorOf(other)}, 'ivan-note')`);
    const client = await accounts.connect(cookieBinding);
    assert.deepEqual(await notes(client), ["hana-note"], "the cookie alone makes the read run as the account's own actor");
    // Ordinary read, no SDK: the cookie without the session header is the anonymous caller, so it sees nothing.
    const raw = (headers = {}) => fetch(`${cookieService.base}/read`, { method: "POST", headers: { "content-type": "application/json", "x-aip-contract": cookieService.fingerprint, cookie: `${jar.name}=${jar.value}`, ...headers },
      body: JSON.stringify({ query: { read: "Note", select: ["id", "body"] } }) }).then(reply => reply.json());
    assert.deepEqual((await raw()).rows, [], "no header, no session");
    assert.deepEqual((await raw({ "x-aip-session": "1" })).rows.map(row => row.body), ["hana-note"]);
    // The status check slides the session and mints nothing.
    const before = store.load().value;
    const checked = await accounts.reissue();
    assert.ok(checked.expiresAt > Date.now() / 1000);
    assert.equal(store.load().value, before, "the cookie is not rotated");
    assert.equal(count("/auth/reissue"), 1);
    // Idle end: the server forgets a session that was not used; the next call is a sign-out, with no reissue loop.
    cookieService.sql(`UPDATE {infra}.aip_auth_refresh_tokens SET expires_at = clock_timestamp() - interval '1 second' WHERE family IN (SELECT family FROM {infra}.aip_auth_sessions WHERE subject = '${cookieService.subjectOf(email)}')`);
    const ended = await notes(client).catch(error => error);
    assert.ok(ended instanceof AccountError && ended.kind === "session-ended", String(ended));
    assert.equal(count("/auth/reissue"), 1, "a server session cannot be renewed, so nothing is retried");
    assert.equal(accounts.signedIn, false);
    // Log in again, log out: the cookie is dead on the server afterwards.
    await accounts.logIn({ email, password: PASSWORD });
    const second = store.load();
    const again = await accounts.connect(cookieBinding);
    assert.deepEqual(await notes(again), ["hana-note"]);
    await accounts.logOut();
    const dead = await fetch(`${cookieService.base}/auth/reissue`, { method: "POST", headers: { "content-type": "application/json", cookie: `${second.name}=${second.value}`, "x-aip-session": "1" }, body: "{}" });
    assert.equal(dead.status, 401);
    assert.equal((await dead.json()).reason, "session_ended");
    assert.ok(!JSON.stringify(calls).includes(second.value), "no secret in the recorded call list");
    // Password recovery ends every session of the account, including the one on another device.
    const device = counted(cookieService, { session: "cookie" });
    await device.accounts.logIn({ email, password: PASSWORD });
    const phone = await device.accounts.connect(cookieBinding);
    assert.deepEqual(await notes(phone), ["hana-note"]);
    const stranger = counted(cookieService, { session: "cookie" });
    await stranger.accounts.requestPasswordRecovery({ email });
    const code = await cookieService.mailer.codeFor(email);
    const { resetToken } = await stranger.accounts.verifyRecoveryCode({ email, code });
    await stranger.accounts.recoverPassword({ email, resetToken, newPassword: NEW_PASSWORD });
    const revoked = await notes(phone).catch(error => error);
    assert.ok(revoked instanceof AccountError && revoked.kind === "session-ended", String(revoked?.kind ?? revoked));
    assert.equal(device.accounts.signedIn, false);
    await sleep(1200);
    await accounts.logIn({ email, password: NEW_PASSWORD });
    assert.deepEqual(await notes(await accounts.connect(cookieBinding)), ["hana-note"]);
    await accounts.logOut();
    // A client of the other mode is refused plainly instead of half-working.
    const mismatch = counted(cookieService);
    const refused = await mismatch.accounts.logIn({ email, password: NEW_PASSWORD }).catch(error => error);
    assert.ok(refused instanceof AccountError && refused.kind === "protocol", String(refused?.kind ?? refused));
    assert.equal(mismatch.accounts.signedIn, false);
  } finally {
    await cookieService.stop();
  }
});

test("cookie mode, Python: the same journey against the same real cookie service", { timeout: 180_000 }, async () => {
  const cookieService = await startService("cookie-py", COOKIE);
  try {
    const email = unique("jun");
    const seed = counted(cookieService, { session: "cookie" });
    await seed.accounts.signUp({ email, password: PASSWORD, name: "Jun" });
    await seed.accounts.logOut();
    cookieService.sql(`INSERT INTO {schema}.note(owner_id, body) VALUES (${cookieService.actorOf(email)}, 'jun-note')`);
    const script = join(cookieService.dir, "journey.py");
    writeFileSync(script, `
import json, sys
sys.path.insert(0, ${JSON.stringify(join(root, "product/python"))})
sys.path.insert(0, ${JSON.stringify(cookieService.dir)})
from aip_sdk import AccountError, MemoryCookieStore, create_accounts
from binding import CONTRACT_FINGERPRINT, read_note

base, email, password = sys.argv[1:4]
out = {}
jar = MemoryCookieStore()
accounts = create_accounts(base, cookies=jar, session="cookie")
out["login"] = sorted(accounts.log_in(email, password))
out["token"] = accounts.access_token()
out["cookie"] = [jar.load().name, jar.load().path, len(jar.load().value)]
client = accounts.connect(CONTRACT_FINGERPRINT)
query = {"read": "Note", "select": ["id", "body"]}
out["first"] = [row["body"] for row in read_note(client, query)]
out["status"] = sorted(accounts.reissue())
out["resumed"] = sorted(create_accounts(base, cookies=jar, session="cookie").resume())
accounts.log_out()
try:
    read_note(client, query)
    out["after_logout"] = "no error"
except AccountError as error:
    out["after_logout"] = error.kind
out["resume_after_logout"] = create_accounts(base, cookies=jar, session="cookie").resume()
print(json.dumps(out))
`);
    const out = JSON.parse(await runAsync("python3", ["-I", script, cookieService.base, email, PASSWORD]));
    assert.deepEqual(out, { login: ["expiresAt"], token: null, cookie: ["__Host-aip_session", "/", 64], first: ["jun-note"], status: ["expiresAt"], resumed: ["expiresAt"],
      after_logout: "principal-changed", resume_after_logout: null });
  } finally {
    await cookieService.stop();
  }
});
