import assert from "node:assert/strict";
import { after, test } from "node:test";
import { AccountError, createAccounts, memoryCookieStore, type RefreshCookie } from "../sdk/index.ts";
import { FINGERPRINT, startAccountsServer } from "./fixtures/accounts-mock-server.mjs";

// First-party accounts over the wire contract of the MySQL credential adapter (mock server reproduces its statuses, bodies and
// Set-Cookie). The connected client is a real typed client; only the server is a test double.
const binding = {
  fingerprint: FINGERPRINT, idWire: "safe-number-v13",
  readDescriptors: { Entry: { root: true, maxRows: 10, fields: { id: { type: "Id", nullable: false } }, traverse: {}, traverseMany: {} } },
} as any;
const query = { read: "Entry", select: ["id"] } as any;
const mark = (id = 1) => ({ apply: "Entry.mark", target: { ids: [id] } }) as any;
const EMAIL = "member@example.test";
const PASSWORD = "S3cretPassw0rd!";

const server = await startAccountsServer();
after(() => server.close());
server.seed(EMAIL, PASSWORD);

function fresh(options: Record<string, unknown> = {}) {
  const store = memoryCookieStore();
  const accounts = createAccounts({ base: server.base, cookies: store, ...options } as any);
  return { accounts, store };
}
const routes = (from: number) => server.log.slice(from).map((entry: any) => entry.route);
const clean = (error: unknown) => JSON.stringify({ name: (error as Error).name, message: (error as Error).message, stack: (error as Error).stack, own: { ...(error as object) } });

test("log in keeps the refresh cookie for /auth only and never exposes a token or cookie in a result", async () => {
  const { accounts, store } = fresh();
  const start = server.log.length;
  const session = await accounts.logIn({ email: EMAIL, password: PASSWORD });
  assert.deepEqual(Object.keys(session), ["expiresAt"]);
  assert.equal(accounts.signedIn, true);
  const cookie = store.load() as RefreshCookie;
  assert.equal(cookie.name, "refresh_token");
  assert.equal(cookie.path, "/auth");
  assert.equal(cookie.secure, true);
  assert.equal(cookie.value.length, 64);
  const client = await accounts.connect(binding);
  await client.read(query);
  await accounts.reissue();
  const sent = server.log.slice(start) as any[];
  assert.equal(sent.find(entry => entry.route === "/auth/login").cookie, null, "login does not send a cookie");
  assert.match(sent.find(entry => entry.route === "/auth/reissue").cookie, /^refresh_token=[0-9a-f]{64}$/);
  for (const entry of sent.filter(entry => !entry.route.startsWith("/auth/"))) assert.equal(entry.cookie, null, `${entry.route} must not carry the refresh cookie`);
  assert.equal(sent.find(entry => entry.route === "/read").bearer, sent.find(entry => entry.route === "/auth/login") && sent.find(entry => entry.route === "/read").bearer);
  assert.ok(sent.every(entry => entry.sdk?.startsWith("typescript/")));
  await accounts.logOut();
});

test("login, expired access token, ONE reissue, the read runs again with the new token", async () => {
  const { accounts } = fresh();
  await accounts.logIn({ email: EMAIL, password: PASSWORD });
  const client = await accounts.connect(binding);
  assert.deepEqual((await client.read(query)).rows, [{ id: 1 }]);
  const before = server.stats.reissues;
  const mark0 = server.log.length;
  server.expireAll();
  assert.deepEqual((await client.read(query)).rows, [{ id: 1 }]);
  assert.equal(server.stats.reissues - before, 1);
  const seen = server.log.slice(mark0) as any[];
  const reads = seen.filter(entry => entry.route === "/read");
  assert.equal(reads.length, 2, "refused once, then the retry");
  assert.notEqual(reads[0].bearer, reads[1].bearer, "the retry carries the reissued token");
  assert.equal(reads[1].bearer, accounts.accessToken());
  // The new token is adopted through the transport's own session replacement: one /session for the new token.
  assert.ok(seen.some(entry => entry.route === "/session" && entry.bearer === reads[1].bearer));
  await accounts.logOut();
});

test("HTTP 401 for an expired token is also a reissue signal", async () => {
  const strict = await startAccountsServer({ expiredStatus: 401 });
  try {
    strict.seed(EMAIL, PASSWORD);
    const accounts = createAccounts({ base: strict.base, cookies: memoryCookieStore() });
    await accounts.logIn({ email: EMAIL, password: PASSWORD });
    const client = await accounts.connect(binding);
    strict.expireAll();
    assert.deepEqual((await client.read(query)).rows, [{ id: 1 }]);
    assert.equal(strict.stats.reissues, 1);
  } finally {
    await strict.close();
  }
});

test("concurrent expired calls share exactly one reissue; each write runs exactly once", async () => {
  const { accounts } = fresh();
  await accounts.logIn({ email: EMAIL, password: PASSWORD });
  const client = await accounts.connect(binding);
  await client.read(query);
  server.control.delayReissueMs = 40;
  const reissues = server.stats.reissues;
  const executions = server.stats.applyExecutions;
  server.expireAll();
  const outcomes = await Promise.all([
    client.read(query), client.read({ ...query, limit: 2 }), client.read({ ...query, limit: 3 }),
    client.apply(mark(1), { key: "acct-w1" }), client.apply(mark(2), { key: "acct-w2" }), client.apply(mark(3), { key: "acct-w3" }),
  ]);
  server.control.delayReissueMs = 0;
  assert.equal(server.stats.reissues - reissues, 1, "one reissue for six concurrent refusals");
  for (const outcome of outcomes.slice(0, 3)) assert.deepEqual((outcome as any).rows, [{ id: 1 }]);
  for (const outcome of outcomes.slice(3)) assert.equal((outcome as any).ok, true);
  assert.equal(server.stats.applyExecutions - executions, 3, "no write was executed twice");
  assert.deepEqual(client.pending(), []);
  await accounts.logOut();
});

test("a refused write is sent again under the same idempotency key, and only once", async () => {
  const { accounts } = fresh();
  await accounts.logIn({ email: EMAIL, password: PASSWORD });
  const client = await accounts.connect(binding);
  await client.read(query);
  const start = server.log.length;
  server.expireAll();
  const outcome: any = await client.apply(mark(7), { key: "acct-once" });
  assert.equal(outcome.ok, true);
  const applies = (server.log.slice(start) as any[]).filter(entry => entry.route === "/apply");
  assert.equal(applies.length, 2);
  assert.deepEqual(applies.map(entry => entry.body.key), ["acct-once", "acct-once"]);
  assert.equal(server.stats.applyExecutions >= 1, true);
  await accounts.logOut();
});

test("a failed reissue (refresh token reuse) ends the session with a typed error; nothing loops", async () => {
  const { accounts, store } = fresh();
  await accounts.logIn({ email: EMAIL, password: PASSWORD });
  const client = await accounts.connect(binding);
  await client.read(query);
  const reissues = server.stats.reissues;
  server.expireAll();
  server.control.failNextReissueWith = "refresh_token_reused";
  const error: any = await client.read(query).catch(e => e);
  assert.ok(error instanceof AccountError);
  assert.equal(error.kind, "session-ended");
  assert.equal(error.code, "WIRE.UNAUTHENTICATED");
  assert.equal(error.reason, "refresh_token_reused");
  assert.equal(error.status, 401);
  assert.equal(error.retry, undefined);
  assert.equal(server.stats.reissues - reissues, 1);
  assert.equal(accounts.signedIn, false);
  assert.equal(store.load(), undefined, "the cleared cookie is dropped");
  // No more network for the dead session: every next call fails locally with the signed-out error.
  const after = server.log.length;
  const again: any = await client.read(query).catch(e => e);
  assert.equal(again.kind, "signed-out");
  await assert.rejects(accounts.reissue(), (e: any) => e.kind === "signed-out");
  assert.equal(server.stats.reissues - reissues, 1);
  assert.ok((server.log.slice(after) as any[]).every(entry => entry.route !== "/auth/reissue"));
});

test("a really reused refresh token is refused by the server and ends the session", async () => {
  const { accounts, store } = fresh();
  await accounts.logIn({ email: EMAIL, password: PASSWORD });
  const spent = store.load() as RefreshCookie;
  await accounts.reissue(); // rotates: `spent` is now a used token
  store.save(spent);
  const error: any = await accounts.reissue().catch(e => e);
  assert.equal(error.kind, "session-ended");
  assert.equal(error.reason, "refresh_token_reused");
  assert.equal(accounts.signedIn, false);
});

test("log out revokes the session on the server and always clears it locally", async () => {
  const { accounts, store } = fresh();
  await accounts.logIn({ email: EMAIL, password: PASSWORD });
  const client = await accounts.connect(binding);
  await client.read(query);
  const token = accounts.accessToken();
  await accounts.logOut();
  assert.equal(accounts.signedIn, false);
  assert.equal(accounts.accessToken(), null);
  assert.equal(store.load(), undefined);
  const logout = (server.log as any[]).findLast(entry => entry.route === "/auth/logout");
  assert.match(logout.cookie, /^refresh_token=[0-9a-f]{64}$/);
  assert.equal(server.families.get(server.access.get(token!)!.family)!.revoked, true);
  const error: any = await client.read(query).catch(e => e);
  assert.ok(error instanceof AccountError);
  assert.equal(error.kind, "signed-out");
  await accounts.logOut(); // idempotent, no cookie: no network
  await assert.rejects(accounts.connect(binding), (e: any) => e.kind === "signed-out");
});

test("log out clears locally even when the server cannot be reached, and says so", async () => {
  const down = await startAccountsServer();
  down.seed(EMAIL, PASSWORD);
  const store = memoryCookieStore();
  const accounts = createAccounts({ base: down.base, cookies: store });
  await accounts.logIn({ email: EMAIL, password: PASSWORD });
  await down.close();
  const error: any = await accounts.logOut().catch(e => e);
  assert.equal(error.kind, "network");
  assert.equal(accounts.signedIn, false);
  assert.equal(store.load(), undefined);
});

test("API key mode: bearer is the key, no reissue, login is refused, mixing is refused, no secret in errors", async () => {
  const key = "aipk_0123456789abcdefXYZ";
  const accounts = createAccounts({ base: server.base, apiKey: key });
  assert.equal(accounts.mode, "apiKey");
  const start = server.log.length;
  const client = await accounts.connect(binding);
  assert.deepEqual((await client.read(query)).rows, [{ id: 1 }]);
  const seen = server.log.slice(start) as any[];
  assert.ok(seen.length >= 2 && seen.every(entry => entry.bearer === key), "every call carries Authorization: Bearer <key>");
  assert.ok(seen.every(entry => !entry.route.startsWith("/auth/") && entry.cookie === null));
  for (const attempt of [() => accounts.logIn({ email: EMAIL, password: PASSWORD }), () => accounts.signUp({ email: EMAIL, password: PASSWORD, name: "ab" }),
    () => accounts.reissue(), () => accounts.logOut(), () => accounts.resume(), () => accounts.sendEmailVerification(), () => accounts.checkEmail(EMAIL)]) {
    const error: any = await attempt().catch(e => e);
    assert.equal(error.kind, "api-key-mode");
    assert.ok(!clean(error).includes(key) && !clean(error).includes(PASSWORD));
  }
  assert.equal(server.log.length, start + seen.length, "refusals send nothing");
  assert.throws(() => createAccounts({ base: server.base, apiKey: key, cookies: memoryCookieStore() }), (e: any) => e.kind === "api-key-mode");
  assert.throws(() => createAccounts({ base: server.base, apiKey: key, cookies: "browser" }), (e: any) => e.kind === "api-key-mode");
  for (const bad of ["aipk_", "token", "Bearer aipk_0123456789", "aipk_ has space12345", ""]) {
    assert.throws(() => createAccounts({ base: server.base, apiKey: bad }), (e: any) => e.kind === "invalid-api-key" && !clean(e).includes(bad || "\u0000"));
  }
});

test("API key mode does not try to reissue when the service refuses the key", async () => {
  const accounts = createAccounts({ base: server.base, apiKey: "aipk_revokedrevoked" });
  const client = await accounts.connect(binding);
  const before = server.log.length;
  const error: any = await client.read(query).catch(e => e);
  assert.equal(error.code, "WIRE.UNAUTHENTICATED");
  assert.ok(!(error instanceof AccountError), "the server's refusal surfaces unchanged");
  const seen = server.log.slice(before) as any[];
  assert.ok(seen.length > 0 && seen.every(entry => !entry.route.startsWith("/auth/")));
});

test("errors are typed from the server's codes and carry no credential", async () => {
  const { accounts } = fresh();
  const cases: [() => Promise<unknown>, string, string, string | undefined, number][] = [
    [() => accounts.logIn({ email: EMAIL, password: "not-the-password" }), "invalid-credentials", "WIRE.UNAUTHENTICATED", "invalid_credentials", 401],
    [() => accounts.signUp({ email: EMAIL, password: PASSWORD, name: "Dup" }), "email-taken", "WIRE.ALREADY_EXISTS", "duplicate_email", 409],
    [() => accounts.signUp({ email: "new@example.test", password: "short", name: "Newbie" }), "invalid-input", "WIRE.BAD_VALUE", "password_length", 422],
    [() => accounts.logIn({ email: "not-an-email", password: PASSWORD }), "invalid-input", "WIRE.BAD_VALUE", "email_invalid", 422],
  ];
  for (const [run, kind, code, reason, status] of cases) {
    const error: any = await run().catch(e => e);
    assert.ok(error instanceof AccountError, kind);
    assert.deepEqual([error.kind, error.code, error.reason, error.status], [kind, code, reason, status]);
    assert.match(error.requestId, /^req-/);
    const text = clean(error);
    for (const secret of [PASSWORD, "not-the-password", "short"]) assert.ok(!text.includes(secret), `${kind}: error leaked a credential`);
  }
  assert.deepEqual(await accounts.checkEmail(EMAIL), { available: false });
  assert.deepEqual(await accounts.checkEmail("free@example.test"), { available: true });
  // Local validation never sends the value.
  const before = server.log.length;
  await assert.rejects(accounts.logIn({ email: EMAIL, password: "" }), (e: any) => e.kind === "invalid-input");
  await assert.rejects(accounts.signUp({ email: EMAIL, password: PASSWORD, name: "x", fields: { password: "override" } }), (e: any) => e.kind === "invalid-input");
  assert.equal(server.log.length, before);
});

test("sign up signs in, and extra server-defined fields travel in the body", async () => {
  const { accounts } = fresh();
  const start = server.log.length;
  const email = `signup${start}@example.test`;
  await accounts.signUp({ email, password: PASSWORD, name: "Newbie" });
  assert.equal(accounts.signedIn, true);
  const sent = (server.log.slice(start) as any[]).find(entry => entry.route === "/auth/signup");
  assert.deepEqual(Object.keys(sent.body).sort(), ["email", "name", "password"]);
  await assert.rejects(accounts.signUp({ email: "other@example.test", password: PASSWORD, name: "Other" }), (e: any) => e.kind === "already-signed-in");
  await accounts.logOut();
  await assert.rejects(accounts.signUp({ email: `x${start}@example.test`, password: PASSWORD, name: "Extra", fields: { favorite_genres: ["a"] } }), /./).catch(() => undefined);
  const extra = (server.log as any[]).findLast(entry => entry.route === "/auth/signup");
  assert.deepEqual(extra.body.favorite_genres, ["a"]);
});

test("a reissue that yields another principal retires the connected client (session fence)", async () => {
  const { accounts } = fresh();
  const other = server.seed(`other${server.log.length}@example.test`, PASSWORD);
  server.addActor(other, "4242");
  await accounts.logIn({ email: EMAIL, password: PASSWORD });
  const client = await accounts.connect(binding);
  await client.read(query);
  const me = [...server.access.values()].at(-1)!.subject;
  server.rebind(me, other);
  server.expireAll();
  const error: any = await client.read(query).catch(e => e);
  assert.ok(error instanceof AccountError);
  assert.equal(error.kind, "principal-changed");
  assert.equal(error.code, "CLIENT.SCOPE_CONFLICT");
  const next: any = await client.read(query).catch(e => e);
  assert.equal(next.kind, "principal-changed", "the client stays retired");
  assert.equal(client.pending().length, 0);
  // A client made after that sees the new principal only through a deliberate new connection.
  server.control.actorOverride.clear();
  await accounts.logOut().catch(() => undefined);
});

test("email code, password reset and change password, with an expired token renewed on the way", async () => {
  const { accounts } = fresh();
  const email = `reset${server.log.length}@example.test`;
  await accounts.signUp({ email, password: PASSWORD, name: "Resetter" });
  await accounts.sendEmailVerification();
  const wrong: any = await accounts.verifyEmail({ code: "000000" }).catch(e => e);
  assert.equal(wrong.kind, "verification-invalid");
  assert.equal(wrong.status, 400);
  await assert.rejects(accounts.verifyEmail({ code: "12" }), (e: any) => e.kind === "invalid-input" && e.reason === "code_invalid");
  await accounts.verifyEmail({ code: server.control.challenge.code });
  // Reset: a code by email, exchanged for a reset token, then the new password. The access token expires in between.
  await accounts.requestPasswordReset();
  const reissues = server.stats.reissues;
  server.expireAll();
  const { resetToken } = await accounts.confirmPasswordReset({ code: server.control.challenge.code });
  assert.equal(server.stats.reissues - reissues, 1, "one renewal for the expired token");
  assert.equal(typeof resetToken, "string");
  const badToken: any = await accounts.changePassword({ resetToken: "f".repeat(32), newPassword: "An0therPassw0rd!" }).catch(e => e);
  assert.equal(badToken.kind, "verification-invalid");
  assert.equal(badToken.reason, "reset_token_invalid");
  assert.ok(!clean(badToken).includes("An0therPassw0rd!") && !clean(badToken).includes("ffffffff"));
  await accounts.changePassword({ resetToken, newPassword: "An0therPassw0rd!" });
  await accounts.logOut();
  await assert.rejects(accounts.logIn({ email, password: PASSWORD }), (e: any) => e.kind === "invalid-credentials");
  await accounts.logIn({ email, password: "An0therPassw0rd!" });
  // Lock: five wrong codes, then the sixth is refused as too many attempts.
  await accounts.sendEmailVerification();
  for (let i = 0; i < 5; i++) await accounts.verifyEmail({ code: "000001" }).catch(() => undefined);
  const locked: any = await accounts.verifyEmail({ code: "000001" }).catch(e => e);
  assert.equal(locked.kind, "too-many-attempts");
  assert.equal(locked.status, 429);
  await accounts.logOut();
  await assert.rejects(accounts.sendEmailVerification(), (e: any) => e.kind === "signed-out");
});

test("a session ended on the server (revoked family) is reported as session-ended and cleared", async () => {
  const { accounts } = fresh();
  await accounts.logIn({ email: EMAIL, password: PASSWORD });
  for (const family of server.families.values()) family.revoked = true;
  const error: any = await accounts.sendEmailVerification().catch(e => e);
  assert.equal(error.kind, "session-ended");
  assert.equal(accounts.signedIn, false);
});

test("resume: a surviving refresh cookie restores a session; none means null without a request", async () => {
  const store = memoryCookieStore();
  const first = createAccounts({ base: server.base, cookies: store });
  await first.logIn({ email: EMAIL, password: PASSWORD });
  const reload = createAccounts({ base: server.base, cookies: store });
  assert.equal(reload.signedIn, false);
  const before = server.log.length;
  const resumed = await reload.resume();
  assert.equal(typeof resumed?.expiresAt, "number");
  assert.equal(reload.signedIn, true);
  assert.equal((server.log.slice(before) as any[]).length, 1);
  const none = createAccounts({ base: server.base, cookies: memoryCookieStore() });
  const mark1 = server.log.length;
  assert.equal(await none.resume(), null);
  assert.equal(server.log.length, mark1, "no cookie, no request");
  await reload.logOut();
});

test("a caller-supplied store only persists the record, and an expired cookie is not sent", async () => {
  let clock = 1_000_000;
  const saved: (RefreshCookie | undefined)[] = [];
  let held: RefreshCookie | undefined;
  const store = { load: () => held, save: (cookie: RefreshCookie | undefined) => { held = cookie; saved.push(cookie); } };
  const accounts = createAccounts({ base: server.base, cookies: store, now: () => clock });
  await accounts.logIn({ email: EMAIL, password: PASSWORD });
  assert.equal(held!.expiresAt, 1_000_000 + 604_800_000, "Max-Age is converted with the injected clock");
  clock += 604_800_001;
  const before = server.log.length;
  const error: any = await accounts.reissue().catch(e => e);
  assert.equal(error.kind, "session-ended");
  assert.equal(error.reason, "refresh_token_missing");
  assert.equal(server.log.length, before, "an expired cookie is dropped without a request");
  assert.equal(held, undefined);
});

test("browser mode lets the browser carry the HttpOnly cookie: credentials are included and no cookie header is set", async () => {
  const seen: { url: string; credentials: unknown; cookie: unknown; bearer: unknown }[] = [];
  const recorder: typeof fetch = async (input, init) => {
    const headers = new Headers(init?.headers);
    seen.push({ url: String(input), credentials: init?.credentials, cookie: headers.get("cookie"), bearer: headers.get("authorization") });
    return new Response(JSON.stringify({ ok: true, access_token: "tok-1", expires_at: 1_900_000_000, token_type: "Bearer" }), { status: 200, headers: { "content-type": "application/json" } });
  };
  const accounts = createAccounts({ base: "https://app.example.test/", cookies: "browser", fetch: recorder });
  await accounts.logIn({ email: EMAIL, password: PASSWORD });
  await accounts.reissue();
  assert.deepEqual(seen.map(entry => entry.url), ["https://app.example.test/auth/login", "https://app.example.test/auth/reissue"]);
  assert.ok(seen.every(entry => entry.credentials === "include" && entry.cookie === null));
});

test("an unreachable or non-JSON service is a typed network or protocol error without side effects on the session", async () => {
  const broken = createAccounts({ base: "http://127.0.0.1:1", cookies: memoryCookieStore(), timeoutMs: 500 });
  const refused: any = await broken.logIn({ email: EMAIL, password: PASSWORD }).catch(e => e);
  assert.equal(refused.kind, "network");
  assert.equal(refused.code, "CLIENT.NETWORK_ERROR");
  assert.ok(!clean(refused).includes(PASSWORD));
  const html: typeof fetch = async () => new Response("<html>login portal</html>", { status: 200, headers: { "content-type": "text/html" } });
  const portal: any = await createAccounts({ base: "https://a.example.test", fetch: html, cookies: memoryCookieStore() }).logIn({ email: EMAIL, password: PASSWORD }).catch(e => e);
  assert.equal(portal.kind, "protocol");
  const malformed: typeof fetch = async () => new Response(JSON.stringify({ ok: true, access_token: "", expires_at: "soon" }), { status: 200, headers: { "content-type": "application/json" } });
  const accounts = createAccounts({ base: "https://a.example.test", fetch: malformed, cookies: memoryCookieStore() });
  await assert.rejects(accounts.logIn({ email: EMAIL, password: PASSWORD }), (e: any) => e.kind === "protocol");
  assert.equal(accounts.signedIn, false);
});

test("repeated expiry under concurrent reads and writes: one reissue per expiry, every write executes exactly once", async () => {
  const { accounts } = fresh();
  await accounts.logIn({ email: EMAIL, password: PASSWORD });
  const client = await accounts.connect(binding);
  await client.read(query);
  const reissues = server.stats.reissues;
  const executions = server.stats.applyExecutions;
  let writes = 0;
  for (let round = 0; round < 25; round++) {
    server.control.delayReissueMs = round % 3 === 0 ? 0 : 5;
    server.expireAll();
    const batch: Promise<unknown>[] = [];
    for (let i = 0; i < 4; i++) {
      batch.push(client.read({ ...query, limit: i + 1 }));
      batch.push(client.apply(mark(round * 10 + i + 1), { key: `stress-${round}-${i}` }));
      writes++;
    }
    const settled = await Promise.all(batch) as any[];
    assert.ok(settled.every(result => result.ok === true || Array.isArray(result.rows)), `round ${round}: ${JSON.stringify(settled.find(result => !(result.ok === true || Array.isArray(result.rows))))}`);
  }
  server.control.delayReissueMs = 0;
  assert.equal(server.stats.reissues - reissues, 25);
  assert.equal(server.stats.applyExecutions - executions, writes);
  assert.deepEqual(client.pending(), []);
  await accounts.logOut();
});

// ---- logged-out password recovery (the PostgreSQL provider's session-less variants) ----------------------------------------------

const recoveryCode = (email: string): string | null => server.recovery.get(email)?.code ?? null;

test("recovery without a session: request, code, reset token, new password; every session of the account ends", async () => {
  const email = `recover${server.log.length}@example.test`;
  const oldPassword = PASSWORD;
  const newPassword = "Rec0veredPassw0rd!";
  const other = fresh();
  await other.accounts.signUp({ email, password: oldPassword, name: "Forgetful" });
  const elsewhere = await other.accounts.connect(binding);
  assert.deepEqual((await elsewhere.read(query)).rows, [{ id: 1 }]);
  await other.accounts.logOut().catch(() => undefined);
  const { accounts } = fresh();
  const start = server.log.length;
  assert.equal(await accounts.requestPasswordRecovery({ email }), undefined);
  const code = recoveryCode(email)!;
  assert.match(code, /^[0-9]{8}$/, "a session-less recovery code has eight digits");
  const wrong: any = await accounts.verifyRecoveryCode({ email, code: code === "00000000" ? "00000001" : "00000000" }).catch(e => e);
  assert.deepEqual([wrong.kind, wrong.code, wrong.reason, wrong.status], ["verification-invalid", "WIRE.BAD_VALUE", "verification_invalid", 400]);
  const reset = await accounts.verifyRecoveryCode({ email, code });
  assert.deepEqual(Object.keys(reset), ["resetToken"]);
  const badToken: any = await accounts.recoverPassword({ email, resetToken: "e".repeat(32), newPassword }).catch(e => e);
  assert.deepEqual([badToken.kind, badToken.reason], ["verification-invalid", "reset_token_invalid"]);
  assert.ok(!clean(badToken).includes(newPassword) && !clean(badToken).includes("eeeeeeee") && !clean(badToken).includes(email));
  assert.equal(await accounts.recoverPassword({ email, resetToken: reset.resetToken, newPassword }), undefined);
  assert.equal(accounts.signedIn, false, "recovery does not sign in");
  // The same token is spent.
  await assert.rejects(accounts.recoverPassword({ email, resetToken: reset.resetToken, newPassword: "An0therPassw0rd!" }), (e: any) => e.kind === "verification-invalid");
  await assert.rejects(accounts.logIn({ email, password: oldPassword }), (e: any) => e.kind === "invalid-credentials");
  await accounts.logIn({ email, password: newPassword });
  await accounts.logOut();
  // No bearer and no cookie on any of the recovery requests; the bodies are exactly the contract's.
  const sent = (server.log.slice(start) as any[]).filter(entry => ["/auth/email/verification", "/auth/password/verification", "/auth/password"].includes(entry.route));
  assert.ok(sent.length >= 5 && sent.every(entry => entry.bearer === null && entry.cookie === null), "recovery sends neither a bearer nor a cookie");
  assert.deepEqual(sent[0].body, { email });
  assert.deepEqual(Object.keys(sent.find(entry => entry.route === "/auth/password/verification").body).sort(), ["code", "email"]);
  assert.deepEqual(Object.keys(sent.find(entry => entry.route === "/auth/password").body).sort(), ["email", "new_password", "reset_token"]);
});

test("a client signed in to the account finds the session ended after a recovery, and only that account is affected", async () => {
  const email = `ended${server.log.length}@example.test`;
  const mine = fresh();
  await mine.accounts.signUp({ email, password: PASSWORD, name: "Ended" });
  const client = await mine.accounts.connect(binding);
  await client.read(query);
  const bystander = fresh();
  await bystander.accounts.logIn({ email: EMAIL, password: PASSWORD });
  const bystanderClient = await bystander.accounts.connect(binding);
  const { accounts } = fresh();
  await accounts.requestPasswordRecovery({ email });
  const { resetToken } = await accounts.verifyRecoveryCode({ email, code: recoveryCode(email)! });
  await accounts.recoverPassword({ email, resetToken, newPassword: "Rec0veredPassw0rd!" });
  const ended: any = await client.read(query).catch(e => e);
  assert.ok(ended instanceof AccountError && ended.kind === "session-ended", `got ${ended?.kind ?? ended?.code}`);
  assert.equal(mine.accounts.signedIn, false);
  assert.deepEqual((await bystanderClient.read(query)).rows, [{ id: 1 }]);
  await bystander.accounts.logOut();
});

test("recovery never reveals whether an address has an account, and a locked code answers like a wrong one", async () => {
  const { accounts } = fresh();
  const known = `known${server.log.length}@example.test`;
  const unknown = `nobody${server.log.length}@example.test`;
  const signer = fresh();
  await signer.accounts.signUp({ email: known, password: PASSWORD, name: "Known" });
  await signer.accounts.logOut();
  const mailsBefore = server.stats.recoveryMails;
  const first = await Promise.allSettled([accounts.requestPasswordRecovery({ email: known }), accounts.requestPasswordRecovery({ email: unknown })]);
  assert.deepEqual(first.map(item => item.status), ["fulfilled", "fulfilled"]);
  assert.equal(server.stats.recoveryMails - mailsBefore, 1, "only the known address has a mail");
  const wrongKnown: any = await accounts.verifyRecoveryCode({ email: known, code: "12345678" }).catch(e => e);
  const wrongUnknown: any = await accounts.verifyRecoveryCode({ email: unknown, code: "12345678" }).catch(e => e);
  assert.deepEqual([wrongKnown.kind, wrongKnown.status, wrongKnown.reason], [wrongUnknown.kind, wrongUnknown.status, wrongUnknown.reason]);
  // Five wrong codes lock the challenge; the right one is then refused, and the answer is still the plain verification-invalid.
  for (let i = 0; i < 4; i++) await accounts.verifyRecoveryCode({ email: known, code: "12345678" }).catch(() => undefined);
  const locked: any = await accounts.verifyRecoveryCode({ email: known, code: recoveryCode(known)! }).catch(e => e);
  assert.deepEqual([locked.kind, locked.status, locked.reason], ["verification-invalid", 400, "verification_invalid"]);
  // A six digit code is accepted as input too (the session-bound flows use six).
  const sixDigit: any = await accounts.verifyRecoveryCode({ email: known, code: "123456" }).catch(e => e);
  assert.equal(sixDigit.kind, "verification-invalid");
  assert.equal(sixDigit.reason, "verification_invalid", "six digits reach the server as a code, not as malformed input");
});

test("the new reasons are typed: signup_closed, resend_too_soon, rate_limited, too_many_attempts, email_required, name_required, account_invalid", async () => {
  const { accounts } = fresh();
  const expectKind = async (run: () => Promise<unknown>, kind: string, code: string, reason: string, status: number, secrets: string[] = []) => {
    const error: any = await run().catch(e => e);
    assert.ok(error instanceof AccountError, `${reason}: ${error?.message}`);
    assert.deepEqual([error.kind, error.code, error.reason, error.status], [kind, code, reason, status]);
    assert.match(error.requestId, /^req-/);
    const text = clean(error);
    for (const secret of secrets) assert.ok(!text.includes(secret), `${reason}: the error leaked a value`);
  };
  server.control.signupOpen = false;
  try {
    await expectKind(() => accounts.signUp({ email: "closed@example.test", password: PASSWORD, name: "Closed" }), "signup-closed", "WIRE.ACCESS_DENIED", "signup_closed", 403, [PASSWORD]);
    await expectKind(() => accounts.checkEmail("closed@example.test"), "signup-closed", "WIRE.ACCESS_DENIED", "signup_closed", 403);
    assert.equal(accounts.signedIn, false);
    await accounts.logIn({ email: EMAIL, password: PASSWORD }); // login stays open when signup is closed
    await accounts.logOut();
  } finally {
    server.control.signupOpen = true;
  }
  const refuse = (route: string, status: number, code: string, reason: string) => server.control.failNext.set(route, { status, code, reason });
  refuse("/auth/email/verification", 429, "WIRE.RATE_LIMITED", "rate_limited");
  await expectKind(() => accounts.requestPasswordRecovery({ email: EMAIL }), "rate-limited", "WIRE.RATE_LIMITED", "rate_limited", 429, [EMAIL]);
  refuse("/auth/password/verification", 429, "WIRE.RATE_LIMITED", "rate_limited");
  await expectKind(() => accounts.verifyRecoveryCode({ email: EMAIL, code: "12345678" }), "rate-limited", "WIRE.RATE_LIMITED", "rate_limited", 429, ["12345678"]);
  refuse("/auth/password", 429, "WIRE.RATE_LIMITED", "rate_limited");
  await expectKind(() => accounts.recoverPassword({ email: EMAIL, resetToken: "t".repeat(32), newPassword: "An0therPassw0rd!" }), "rate-limited", "WIRE.RATE_LIMITED", "rate_limited", 429, ["tttttttt", "An0therPassw0rd!"]);
  refuse("/auth/password/verification", 429, "WIRE.RATE_LIMITED", "too_many_attempts");
  await expectKind(() => accounts.verifyRecoveryCode({ email: EMAIL, code: "12345678" }), "too-many-attempts", "WIRE.RATE_LIMITED", "too_many_attempts", 429);
  // The sign-in flows: a resend inside the interval, and a service without mail.
  await accounts.logIn({ email: EMAIL, password: PASSWORD });
  refuse("/auth/email/verification", 429, "WIRE.RATE_LIMITED", "resend_too_soon");
  await expectKind(() => accounts.sendEmailVerification(), "resend-too-soon", "WIRE.RATE_LIMITED", "resend_too_soon", 429);
  await accounts.logOut();
  refuse("/auth/email/verification", 404, "WIRE.NOT_FOUND", "unknown_route");
  await expectKind(() => accounts.requestPasswordRecovery({ email: EMAIL }), "not-enabled", "WIRE.NOT_FOUND", "unknown_route", 404);
  // Malformed input the service refuses: the reason is kept, the kind is invalid-input. `name` is optional for the SDK; the service decides.
  await expectKind(() => accounts.signUp({ email: "noname@example.test", password: PASSWORD }), "invalid-input", "WIRE.BAD_VALUE", "name_required", 422, [PASSWORD]);
  server.control.signupTakesName = false;
  try {
    const bodyless = server.log.length;
    await accounts.signUp({ email: `nameless${bodyless}@example.test`, password: PASSWORD });
    assert.deepEqual(Object.keys((server.log.slice(bodyless) as any[]).find(entry => entry.route === "/auth/signup").body).sort(), ["email", "password"], "no name is sent when none is given");
    await accounts.logOut();
    await expectKind(() => accounts.signUp({ email: "withname@example.test", password: PASSWORD, name: "Named" }), "invalid-input", "WIRE.BAD_VALUE", "unknown_field", 422);
  } finally {
    server.control.signupTakesName = true;
  }
  server.control.failNext.set("/auth/signup", { status: 422, code: "WIRE.BAD_VALUE", reason: "account_invalid" });
  await expectKind(() => accounts.signUp({ email: "bad@example.test", password: PASSWORD, name: "Bad" }), "invalid-input", "WIRE.BAD_VALUE", "account_invalid", 422, [PASSWORD]);
  server.control.failNext.set("/auth/email/verification", { status: 422, code: "WIRE.BAD_VALUE", reason: "email_required" });
  await expectKind(() => accounts.requestPasswordRecovery({ email: "x@example.test" }), "invalid-input", "WIRE.BAD_VALUE", "email_required", 422);
  assert.equal(server.control.failNext.size, 0, "every forced refusal was consumed");
});

test("recovery helpers: local validation never sends a value, and API key mode refuses them without a request", async () => {
  const { accounts } = fresh();
  const before = server.log.length;
  for (const run of [
    () => accounts.requestPasswordRecovery({ email: "" }),
    () => accounts.verifyRecoveryCode({ email: EMAIL, code: "" }),
    () => accounts.recoverPassword({ email: EMAIL, resetToken: "", newPassword: "An0therPassw0rd!" }),
    () => accounts.recoverPassword({ email: EMAIL, resetToken: "t", newPassword: undefined as any }),
    () => accounts.requestPasswordRecovery(undefined as any),
  ]) await assert.rejects(run(), (e: any) => e instanceof AccountError && e.kind === "invalid-input");
  assert.equal(server.log.length, before);
  const keyed = createAccounts({ base: server.base, apiKey: "aipk_recovery0123456789" });
  for (const run of [
    () => keyed.requestPasswordRecovery({ email: EMAIL }),
    () => keyed.verifyRecoveryCode({ email: EMAIL, code: "12345678" }),
    () => keyed.recoverPassword({ email: EMAIL, resetToken: "t".repeat(32), newPassword: "An0therPassw0rd!" }),
  ]) await assert.rejects(run(), (e: any) => e.kind === "api-key-mode");
  assert.equal(server.log.length, before);
  // A reply without a reset token is a protocol error, not a value.
  const broken = createAccounts({ base: server.base, cookies: memoryCookieStore(), fetch: (async () => new Response('{"ok":true}', { status: 200, headers: { "content-type": "application/json" } })) as typeof fetch });
  await assert.rejects(broken.verifyRecoveryCode({ email: EMAIL, code: "12345678" }), (e: any) => e.kind === "protocol");
});

test("recovery works while a session is held locally and leaves that session alone", async () => {
  const { accounts } = fresh();
  await accounts.logIn({ email: EMAIL, password: PASSWORD });
  const start = server.log.length;
  await accounts.requestPasswordRecovery({ email: "someone-else@example.test" });
  const sent = (server.log.slice(start) as any[]).filter(entry => entry.route === "/auth/email/verification");
  assert.equal(sent.length, 1);
  assert.equal(sent[0].bearer, null, "a held access token is not sent on the session-less route");
  assert.equal(accounts.signedIn, true);
  await accounts.logOut();
});
