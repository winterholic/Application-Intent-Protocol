import assert from "node:assert/strict";
import { after, test } from "node:test";
import { AccountError, createAccounts, memoryCookieStore, type RefreshCookie } from "../sdk/index.ts";
import { FINGERPRINT, startCookieAccountsServer } from "./fixtures/accounts-cookie-mock-server.mjs";
import { startAccountsServer } from "./fixtures/accounts-mock-server.mjs";

// Server-session cookie mode (`accounts.session.mode = "cookie"`): no access token, one HttpOnly cookie that is the whole credential, and the
// `X-AIP-Session: 1` header on every call. The wire is a test double of the service (fixtures/accounts-cookie-mock-server.mjs); the connected
// client is the real typed client.
const binding = {
  fingerprint: FINGERPRINT, idWire: "safe-number-v13",
  readDescriptors: { Entry: { root: true, maxRows: 10, fields: { id: { type: "Id", nullable: false } }, traverse: {}, traverseMany: {} } },
} as any;
const query = { read: "Entry", select: ["id"] } as any;
const EMAIL = "member@example.test";
const PASSWORD = "S3cretPassw0rd!";

const server = await startCookieAccountsServer();
after(() => server.close());
server.seed(EMAIL, PASSWORD);

function fresh(options: Record<string, unknown> = {}) {
  const store = memoryCookieStore();
  const accounts = createAccounts({ base: server.base, session: "cookie", cookies: store, ...options } as any);
  return { accounts, store };
}
const clean = (error: unknown) => JSON.stringify({ name: (error as Error).name, message: (error as Error).message, stack: (error as Error).stack, own: { ...(error as object) } });

test("login keeps one session cookie for the whole service, returns no token and marks every call", async () => {
  const { accounts, store } = fresh();
  const start = server.log.length;
  assert.equal(accounts.sessionMode, "cookie");
  const session = await accounts.logIn({ email: EMAIL, password: PASSWORD });
  assert.deepEqual(Object.keys(session), ["expiresAt"]);
  assert.equal(accounts.signedIn, true);
  assert.equal(accounts.accessToken(), null, "there is no access token to hand out");
  assert.equal(accounts.expiresAt, session.expiresAt);
  const cookie = store.load() as RefreshCookie;
  assert.deepEqual({ name: cookie.name, path: cookie.path, secure: cookie.secure, length: cookie.value.length }, { name: "__Host-aip_session", path: "/", secure: true, length: 64 });
  const client = await accounts.connect(binding);
  assert.deepEqual((await client.read(query)).rows, [{ id: 1001 }], "the cookie alone is the account's credential");
  await accounts.reissue();
  const sent = server.log.slice(start) as any[];
  // A call carries the session header exactly when it acts with the session cookie: login, signup and recovery carry neither.
  assert.ok(sent.every(entry => (entry.cookie === null) === (entry.marker === null) && (entry.cookie === null || entry.marker === "1")), "marker and cookie go together");
  assert.equal(sent.find(entry => entry.route === "/auth/login").marker, null);
  assert.ok(sent.every(entry => entry.bearer === null), "no request carries a bearer");
  assert.equal(sent.find(entry => entry.route === "/auth/login").cookie, null, "login does not send a cookie");
  for (const route of ["/session", "/read", "/auth/reissue"]) assert.match(sent.find(entry => entry.route === route).cookie, /^__Host-aip_session=[0-9a-f]{64}$/, route);
  assert.ok(sent.every(entry => entry.sdk?.startsWith("typescript/")));
  await accounts.logOut();
});

test("reissue only checks and slides the session: it mints nothing and does not rotate the cookie", async () => {
  const { accounts, store } = fresh();
  await accounts.logIn({ email: EMAIL, password: PASSWORD });
  const before = (store.load() as RefreshCookie).value;
  const checks = server.stats.statusChecks;
  server.control.idleEnds += 100;
  const session = await accounts.reissue();
  assert.equal(server.stats.statusChecks - checks, 1);
  assert.equal(session.expiresAt, server.control.idleEnds, "the reported end of the idle window moves");
  assert.equal(accounts.expiresAt, server.control.idleEnds);
  assert.equal((store.load() as RefreshCookie).value, before, "the cookie is not rotated");
  assert.equal(accounts.accessToken(), null);
  // Concurrent checks share one request.
  const mark = server.log.length;
  await Promise.all([accounts.reissue(), accounts.reissue(), accounts.reissue()]);
  assert.equal(server.log.slice(mark).filter((entry: any) => entry.route === "/auth/reissue").length, 1);
  await accounts.logOut();
});

test("a session the server ended is a session-ended sign-out, for a connected client and for the account calls", async () => {
  const { accounts, store } = fresh();
  await accounts.logIn({ email: EMAIL, password: PASSWORD });
  const client = await accounts.connect(binding);
  assert.equal((await client.read(query)).rows.length, 1);
  await fetch(`${server.base}/__test/end-sessions`, { method: "POST", body: "{}" });
  const mark = server.log.length;
  await assert.rejects(client.read(query), (error: any) => error instanceof AccountError && error.kind === "session-ended");
  assert.equal(server.log.slice(mark).filter((entry: any) => entry.route === "/read").length, 1, "a refused read is not repeated: there is nothing to renew");
  assert.equal(accounts.signedIn, false);
  assert.equal(store.load(), undefined, "the dead cookie is dropped");
  await assert.rejects(accounts.reissue(), (error: any) => error.kind === "signed-out");
  await assert.rejects(accounts.connect(binding), (error: any) => error.kind === "signed-out");

  // The status check of a dead session clears the client; resume() simply finds no session.
  await accounts.logIn({ email: EMAIL, password: PASSWORD });
  await fetch(`${server.base}/__test/end-sessions`, { method: "POST", body: "{}" });
  await assert.rejects(accounts.reissue(), (error: any) => error.kind === "session-ended" && error.reason === "session_ended" && error.status === 401);
  assert.equal(accounts.signedIn, false);
  const again = fresh();
  await again.accounts.logIn({ email: EMAIL, password: PASSWORD });
  await fetch(`${server.base}/__test/end-sessions`, { method: "POST", body: "{}" });
  const resumed = createAccounts({ base: server.base, session: "cookie", cookies: again.store } as any);
  assert.equal(await resumed.resume(), null);
  assert.equal(again.store.load(), undefined);
});

test("resume turns a surviving cookie into a session and nothing into null", async () => {
  const first = fresh();
  await first.accounts.logIn({ email: EMAIL, password: PASSWORD });
  const second = createAccounts({ base: server.base, session: "cookie", cookies: first.store } as any);
  assert.equal(second.signedIn, false);
  const resumed = await second.resume();
  assert.deepEqual(Object.keys(resumed as object), ["expiresAt"]);
  assert.equal(second.signedIn, true);
  assert.equal((await (await second.connect(binding)).read(query)).rows.length, 1);
  await second.logOut();
  assert.equal(await createAccounts({ base: server.base, session: "cookie", cookies: memoryCookieStore() } as any).resume(), null, "no cookie, no session");
});

test("logout ends the session on the server and retires connected clients; a new login never revives them", async () => {
  const { accounts, store } = fresh();
  await accounts.logIn({ email: EMAIL, password: PASSWORD });
  const client = await accounts.connect(binding);
  const cookie = (store.load() as RefreshCookie).value;
  const mark = server.log.length;
  await accounts.logOut();
  const out = server.log.slice(mark).find((entry: any) => entry.route === "/auth/logout") as any;
  assert.equal(out.marker, "1");
  assert.equal(out.cookie, `__Host-aip_session=${cookie}`);
  assert.equal(accounts.signedIn, false);
  assert.equal(store.load(), undefined);
  assert.equal(server.sessions.get(cookie).revoked, true);
  await assert.rejects(client.read(query), (error: any) => error instanceof AccountError && error.kind === "principal-changed");
  // Logging in again (possibly as someone else) gives the old client a cookie that is not its own: it stays retired.
  await accounts.logIn({ email: EMAIL, password: PASSWORD });
  await assert.rejects(client.read(query), (error: any) => error.kind === "principal-changed");
  assert.equal((await (await accounts.connect(binding)).read(query)).rows.length, 1, "a new client for the new login works");
  await accounts.logOut();
});

test("the account routes act with the cookie, and a dead session on them is a sign-out", async () => {
  const { accounts } = fresh();
  await assert.rejects(accounts.sendEmailVerification(), (error: any) => error.kind === "signed-out");
  await accounts.logIn({ email: EMAIL, password: PASSWORD });
  const mark = server.log.length;
  await accounts.sendEmailVerification();
  await accounts.verifyEmail({ code: "123456" });
  const sent = server.log.slice(mark) as any[];
  assert.deepEqual(sent.map(entry => entry.route), ["/auth/email/verification", "/auth/email/verify"]);
  assert.ok(sent.every(entry => /^__Host-aip_session=[0-9a-f]{64}$/.test(entry.cookie) && entry.marker === "1" && entry.bearer === null));
  await assert.rejects(accounts.verifyEmail({ code: "000000" }), (error: any) => error.kind === "verification-invalid");
  assert.equal(accounts.signedIn, true, "a wrong code does not end the session");
  await fetch(`${server.base}/__test/end-sessions`, { method: "POST", body: "{}" });
  await assert.rejects(accounts.sendEmailVerification(), (error: any) => error.kind === "session-ended");
  assert.equal(accounts.signedIn, false);
});

test("the mode of the client must match the service", async () => {
  // A cookie client against a token-mode service: the login reply has an access token and no Cookie type.
  const token = await startAccountsServer();
  try {
    token.seed(EMAIL, PASSWORD);
    const wrong = createAccounts({ base: token.base, session: "cookie", cookies: memoryCookieStore() });
    await assert.rejects(wrong.logIn({ email: EMAIL, password: PASSWORD }), (error: any) => error.kind === "protocol");
    assert.equal(wrong.signedIn, false);
  } finally {
    await token.close();
  }
  // A token client against a cookie-mode service.
  const mismatch = createAccounts({ base: server.base, cookies: memoryCookieStore() });
  await assert.rejects(mismatch.logIn({ email: EMAIL, password: PASSWORD }), (error: any) => error.kind === "protocol");
  assert.equal(mismatch.signedIn, false);
  assert.equal(mismatch.sessionMode, "token");
  // Bad options.
  assert.throws(() => createAccounts({ base: server.base, session: "server" } as any), (error: any) => error.kind === "protocol");
  assert.throws(() => createAccounts({ base: server.base, session: "cookie", apiKey: "aipk_parity0123456789" }), (error: any) => error.kind === "api-key-mode");
});

test("a dead cookie does not make login or recovery look like a refused session", async () => {
  const { accounts } = fresh();
  await accounts.logIn({ email: EMAIL, password: PASSWORD });
  await fetch(`${server.base}/__test/end-sessions`, { method: "POST", body: "{}" });
  const mark = server.log.length;
  const asked = await accounts.requestPasswordRecovery({ email: EMAIL }).catch(error => error);
  // The double has no recovery; what matters is what the client sent: no cookie and no marker, so the server reads it as anonymous.
  assert.ok(asked instanceof AccountError && asked.reason === "email_required", String(asked?.reason ?? asked));
  const sent = server.log.slice(mark) as any[];
  assert.deepEqual(sent.map(entry => [entry.route, entry.cookie, entry.marker]), [["/auth/email/verification", null, null]]);
});

test("in a browser the cookie travels by credentials: include and every session call carries the header", async () => {
  const calls: { url: string; init: RequestInit & { headers: Record<string, string> } }[] = [];
  const reply = (body: unknown, extra: Record<string, string> = {}) => new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json", ...extra } });
  const stub = (async (url: string, init: any) => {
    calls.push({ url, init });
    if (url.endsWith("/auth/login")) return reply({ ok: true, token_type: "Cookie", expires_at: 1_900_000_000 });
    if (url.endsWith("/session")) return reply({ ok: true, principal: { actorId: "7" }, remainingMs: 1000 });
    if (url.endsWith("/read")) return reply({ ok: true, contractFingerprint: FINGERPRINT, rows: [{ id: 7 }], deps: ["Entry"], maxAgeMs: 0 });
    return reply({ ok: true, message: "bye" });
  }) as unknown as typeof fetch;
  const accounts = createAccounts({ base: "https://app.example.test", session: "cookie", cookies: "browser", fetch: stub });
  await accounts.logIn({ email: EMAIL, password: PASSWORD });
  const client = await accounts.connect(binding);
  await client.read(query);
  await accounts.logOut();
  assert.ok(calls.length >= 4);
  for (const { url, init } of calls) {
    assert.equal(init.credentials, "include", url);
    assert.equal(init.headers["x-aip-session"], url.endsWith("/auth/login") ? undefined : "1", url);
    assert.equal(init.headers.cookie, undefined, `${url}: the browser attaches the HttpOnly cookie, the script never sees it`);
    assert.equal(init.headers.authorization, undefined, url);
  }
});

test("no cookie, token or password value ends up in an error", async () => {
  const { accounts, store } = fresh();
  await accounts.logIn({ email: EMAIL, password: PASSWORD });
  const secret = (store.load() as RefreshCookie).value;
  await fetch(`${server.base}/__test/end-sessions`, { method: "POST", body: "{}" });
  const failures: unknown[] = [];
  await accounts.reissue().catch(error => failures.push(error));
  await accounts.logIn({ email: EMAIL, password: "wrong-password" }).catch(error => failures.push(error));
  assert.equal(failures.length, 2);
  for (const error of failures) {
    assert.ok(error instanceof AccountError);
    assert.ok(!clean(error).includes(secret) && !clean(error).includes(PASSWORD) && !clean(error).includes("wrong-password"));
  }
});
