// An in-process HTTP server that reproduces the route contract of the MySQL credential adapter (crates/aip-service/src/mysql_auth.rs)
// and the PostgreSQL built-in provider's additions (crates/aip-service/src/pg_accounts.rs): the statuses, the `{ok, code, reason}`
// refusals, the token reply and the refresh cookie's exact Set-Cookie form, the session-less recovery variants of the email and
// password routes (eight digit codes; a request is the same 200 for every address), and the extra reasons `signup_closed`,
// `resend_too_soon`, `rate_limited`, `email_required`, `name_required`. It is shared by the TypeScript and Python SDK tests, so both
// clients are checked against one wire. It is a test double: it stores plain values.
import { createServer } from "node:http";
import { randomBytes } from "node:crypto";

const SET_COOKIE = (token, maxAge) => `refresh_token=${token}; Max-Age=${maxAge}; Path=/auth; HttpOnly; Secure; SameSite=None`;
const ROUTES = new Set(["/auth/check-email", "/auth/signup", "/auth/login", "/auth/reissue", "/auth/logout", "/auth/email/verification",
  "/auth/email/verify", "/auth/password/verification", "/auth/password"]);
const fail = (status, code, reason, extra = {}) => ({ status, body: { ok: false, code, reason }, ...extra });
const ok = (status, body, extra = {}) => ({ status, body: { ok: true, ...body }, ...extra });

export const FINGERPRINT = "a".repeat(64);

export async function startAccountsServer({ expiredStatus = 200 } = {}) {
  const users = new Map(); // email -> { id, password, name }
  const refresh = new Map(); // cookie value -> { family, subject, used }
  const families = new Map(); // family -> { subject, revoked }
  const access = new Map(); // access token -> { subject, family, expired }
  const actors = new Map(); // subject -> actor id the session route reports
  const log = [];
  const stats = { reissues: 0, applyExecutions: 0, logins: 0, recoveryMails: 0 };
  const applied = new Map(); // idempotency key -> stored receipt
  const recovery = new Map(); // email -> { code, attempts } (the "mail": tests read the code here)
  const recoveryTokens = new Map(); // email -> reset token
  const control = {
    delayReissueMs: 0, actorOverride: new Map(), challenge: { code: null, attempts: 0 }, resetToken: null, counter: 0, failNextReissueWith: null,
    signupOpen: true,
    /** false: the actor has no display name, so the service refuses a `name` like any other unknown field. */
    signupTakesName: true,
    /** route -> { status, code, reason }: the next call of that route is refused like this, once (rate limit, resend interval, ...). */
    failNext: new Map(),
  };
  let serial = 0;

  const mint = (subject, family) => {
    const token = `at.${++serial}.${randomBytes(6).toString("hex")}`;
    access.set(token, { subject, family, expired: false });
    return token;
  };
  const opened = (subject, status) => {
    const family = `f${++control.counter}`;
    families.set(family, { subject, revoked: false });
    return tokens(subject, family, status);
  };
  const tokens = (subject, family, status) => {
    const value = randomBytes(32).toString("hex");
    refresh.set(value, { family, subject, used: false });
    return ok(status, { access_token: mint(subject, family), expires_at: 1_900_000_000 + serial, token_type: "Bearer" }, { cookie: SET_COOKIE(value, 604800) });
  };
  const refreshFrom = header => {
    let found = null;
    for (const part of String(header ?? "").split(";").map(p => p.trim())) {
      if (part.startsWith("refresh_token=")) {
        const value = part.slice("refresh_token=".length);
        if (found !== null || value.length !== 64 || !/^[0-9a-f]+$/i.test(value)) return null;
        found = value;
      }
    }
    return found;
  };
  const bearerOf = request => {
    const value = request.headers.authorization;
    return typeof value === "string" && value.startsWith("Bearer ") ? value.slice(7) : null;
  };
  const session = token => {
    // A built-in API key is a bearer value bound to a service principal; it never expires here and never reissues.
    if (typeof token === "string" && token.startsWith("aipk_") && !token.startsWith("aipk_revoked")) return { state: "live", entry: { subject: "svc", family: "key", expired: false } };
    const entry = token === null ? undefined : access.get(token);
    if (!entry) return { state: "unknown" };
    if (families.get(entry.family)?.revoked) return { state: "revoked" };
    return entry.expired ? { state: "expired", entry } : { state: "live", entry };
  };
  const only = (body, keys) => body !== null && typeof body === "object" && Object.keys(body).every(key => keys.includes(key));
  const validEmail = email => typeof email === "string" && /^[^@\s]+@[^@\s.]+\.[^@\s]+$/.test(email);

  async function auth(route, body, request) {
    const clear = { cookie: SET_COOKIE("", 0) };
    const forced = control.failNext.get(route);
    if (forced) { control.failNext.delete(route); return fail(forced.status, forced.code, forced.reason); }
    switch (route) {
      case "/auth/check-email": {
        if (!control.signupOpen) return fail(403, "WIRE.ACCESS_DENIED", "signup_closed");
        if (!only(body, ["email"])) return fail(422, "WIRE.BAD_VALUE", "unknown_field");
        if (!validEmail(body.email)) return fail(422, "WIRE.BAD_VALUE", "email_invalid");
        const duplicate = users.has(body.email);
        return ok(200, { is_duplicate: duplicate, message: duplicate ? "이미 가입된 이메일입니다." : "사용 가능한 이메일입니다." });
      }
      case "/auth/signup": {
        if (!control.signupOpen) return fail(403, "WIRE.ACCESS_DENIED", "signup_closed");
        if (!only(body, control.signupTakesName ? ["email", "password", "name", "favorite_genres"] : ["email", "password", "favorite_genres"])) return fail(422, "WIRE.BAD_VALUE", "unknown_field");
        if (!validEmail(body.email)) return fail(422, "WIRE.BAD_VALUE", "email_invalid");
        if (typeof body.password !== "string" || body.password.length < 8 || body.password.length > 128) return fail(422, "WIRE.BAD_VALUE", "password_length");
        if (control.signupTakesName && typeof body.name !== "string") return fail(422, "WIRE.BAD_VALUE", "name_required");
        if (control.signupTakesName && (body.name.length < 2 || body.name.length > 10)) return fail(422, "WIRE.BAD_VALUE", "name_length");
        if (users.has(body.email)) return fail(409, "WIRE.ALREADY_EXISTS", "duplicate_email");
        const id = `u${users.size + 1}`;
        users.set(body.email, { id, password: body.password, name: body.name });
        actors.set(id, String(1000 + users.size));
        return opened(id, 201);
      }
      case "/auth/login": {
        if (!only(body, ["email", "password"])) return fail(422, "WIRE.BAD_VALUE", "unknown_field");
        if (!validEmail(body.email)) return fail(422, "WIRE.BAD_VALUE", "email_invalid");
        const user = users.get(body.email);
        if (typeof body.password !== "string" || !user || user.password !== body.password) return fail(401, "WIRE.UNAUTHENTICATED", "invalid_credentials");
        stats.logins++;
        return opened(user.id, 200);
      }
      case "/auth/reissue": {
        stats.reissues++;
        if (control.delayReissueMs) await new Promise(resolve => setTimeout(resolve, control.delayReissueMs));
        const presented = refreshFrom(request.headers.cookie);
        const denied = reason => ({ ...fail(401, "WIRE.UNAUTHENTICATED", reason), ...clear });
        if (control.failNextReissueWith) { const reason = control.failNextReissueWith; control.failNextReissueWith = null; return denied(reason); }
        if (presented === null) return denied("refresh_token_missing");
        const held = refresh.get(presented);
        if (!held) return denied("refresh_token_invalid");
        if (held.used) { families.get(held.family).revoked = true; return denied("refresh_token_reused"); }
        if (families.get(held.family).revoked) return denied("session_revoked");
        held.used = true;
        const subject = control.actorOverride.get(held.subject) ?? held.subject;
        return tokens(subject, held.family, 200);
      }
      case "/auth/logout": {
        const presented = refreshFrom(request.headers.cookie);
        const held = presented && refresh.get(presented);
        if (held) families.get(held.family).revoked = true;
        return ok(200, { message: "로그아웃되었습니다." }, clear);
      }
      default:
    }
    if (bearerOf(request) === null) {
      // The session-less variants: the PostgreSQL provider reads "no bearer" as account recovery for the address in the body.
      const address = () => {
        if (typeof body.email !== "string") return fail(422, "WIRE.BAD_VALUE", "email_required");
        return validEmail(body.email) ? null : fail(422, "WIRE.BAD_VALUE", "email_invalid");
      };
      switch (route) {
        case "/auth/email/verification": {
          if (!only(body, ["email"])) return fail(422, "WIRE.BAD_VALUE", "unknown_field");
          const refused = address();
          if (refused) return refused;
          // The same 200 whether or not the address has an account; the mail only exists for a known address.
          if (users.has(body.email)) {
            recovery.set(body.email, { code: String(10_000_000 + (++control.counter * 7919) % 90_000_000), attempts: 0 });
            stats.recoveryMails++;
          }
          return ok(200, { message: "인증번호가 발송되었습니다." });
        }
        case "/auth/password/verification": {
          if (!only(body, ["email", "code"])) return fail(422, "WIRE.BAD_VALUE", "unknown_field");
          const refused = address();
          if (refused) return refused;
          if (typeof body.code !== "string" || !/^([0-9]{6}|[0-9]{8})$/.test(body.code)) return fail(422, "WIRE.BAD_VALUE", "code_invalid");
          const held = recovery.get(body.email);
          // Wrong, locked and unknown address all answer alike: the route is no oracle.
          if (!held || held.attempts >= 5 || held.code !== body.code) { if (held) held.attempts++; return fail(400, "WIRE.BAD_VALUE", "verification_invalid"); }
          recovery.delete(body.email);
          const token = randomBytes(16).toString("hex");
          recoveryTokens.set(body.email, token);
          return ok(200, { reset_token: token, message: "비밀번호 재설정 토큰이 생성되었습니다." });
        }
        case "/auth/password": {
          if (!only(body, ["email", "reset_token", "new_password"])) return fail(422, "WIRE.BAD_VALUE", "unknown_field");
          if (typeof body.reset_token !== "string" || body.reset_token === "") return fail(422, "WIRE.BAD_VALUE", "reset_token_required");
          if (typeof body.new_password !== "string") return fail(422, "WIRE.BAD_VALUE", "password_required");
          if (body.new_password.length < 8 || body.new_password.length > 128) return fail(422, "WIRE.BAD_VALUE", "password_length");
          const refused = address();
          if (refused) return refused;
          const user = users.get(body.email);
          if (!user || recoveryTokens.get(body.email) !== body.reset_token) return fail(400, "WIRE.BAD_VALUE", "reset_token_invalid");
          recoveryTokens.delete(body.email);
          user.password = body.new_password;
          // Every session of the account ends, like `revoke_subject` and the raised `min_iat` floor.
          for (const family of families.values()) if (family.subject === user.id) family.revoked = true;
          return ok(200, { message: "비밀번호가 변경되었습니다." });
        }
        default:
      }
    }
    // The routes below act for a logged-in account: the bearer is verified first, like `caller()` in the adapter.
    const current = session(bearerOf(request));
    if (current.state !== "live") return fail(401, "WIRE.UNAUTHENTICATED", "token_invalid");
    const subject = current.entry.subject;
    switch (route) {
      case "/auth/email/verification": {
        if (!only(body, [])) return fail(422, "WIRE.BAD_VALUE", "unknown_field");
        control.challenge = { code: String(100000 + (++control.counter % 900000)), attempts: 0 };
        return ok(200, { message: "인증번호가 발송되었습니다." });
      }
      case "/auth/email/verify":
      case "/auth/password/verification": {
        if (!only(body, ["code"])) return fail(422, "WIRE.BAD_VALUE", "unknown_field");
        if (typeof body.code !== "string" || !/^([0-9]{6}|[0-9]{8})$/.test(body.code)) return fail(422, "WIRE.BAD_VALUE", "code_invalid");
        if (control.challenge.attempts >= 5) return fail(429, "WIRE.RATE_LIMITED", "too_many_attempts");
        if (control.challenge.code === null || control.challenge.code !== body.code) { control.challenge.attempts++; return fail(400, "WIRE.BAD_VALUE", "verification_invalid"); }
        control.challenge.code = null;
        if (route === "/auth/email/verify") return ok(200, { message: "이메일 인증이 완료되었습니다." });
        control.resetToken = randomBytes(16).toString("hex");
        return ok(200, { reset_token: control.resetToken, message: "비밀번호 재설정 토큰이 생성되었습니다." });
      }
      case "/auth/password": {
        if (!only(body, ["reset_token", "new_password"])) return fail(422, "WIRE.BAD_VALUE", "unknown_field");
        if (typeof body.new_password !== "string" || body.new_password.length < 8) return fail(422, "WIRE.BAD_VALUE", "password_length");
        if (control.resetToken === null || body.reset_token !== control.resetToken) return fail(400, "WIRE.BAD_VALUE", "reset_token_invalid");
        control.resetToken = null;
        for (const user of users.values()) if (user.id === subject) user.password = body.new_password;
        return ok(200, { message: "비밀번호가 변경되었습니다." });
      }
      default:
        return fail(404, "WIRE.NOT_FOUND", "unknown_route");
    }
  }

  // The data routes answer an expired access token the way the service does: HTTP 200 and `{ok:false, code:"WIRE.TOKEN_EXPIRED"}`.
  function data(route, body, request) {
    const token = bearerOf(request);
    const refused = code => ({ status: expiredStatus, body: { ok: false, code }, raw: true });
    const current = session(token);
    if (route === "/session") {
      if (token === null) return { status: 200, body: { ok: true, principal: { actorId: null }, remainingMs: null }, raw: true };
      if (current.state === "expired") return refused("WIRE.TOKEN_EXPIRED");
      if (current.state !== "live") return refused("WIRE.UNAUTHENTICATED");
      const subject = current.entry.subject;
      return { status: 200, body: { ok: true, principal: { actorId: subject === "svc" ? "9" : actors.get(subject) ?? "1" }, remainingMs: 60_000 }, raw: true };
    }
    if (current.state === "expired") return refused("WIRE.TOKEN_EXPIRED");
    if (current.state !== "live") return refused("WIRE.UNAUTHENTICATED");
    if (route === "/read") {
      return { status: 200, body: { ok: true, contractFingerprint: FINGERPRINT, rows: [{ id: 1 }], deps: ["Entry"], maxAgeMs: 0 }, raw: true };
    }
    if (route === "/apply") {
      const key = body?.key;
      if (!applied.has(key)) { stats.applyExecutions++; applied.set(key, { ok: true, changed: [...(body?.request?.target?.ids ?? [1])], unchanged: [], tags: ["Entry"] }); return { status: 200, body: applied.get(key), raw: true }; }
      return { status: 200, body: { ...applied.get(key), replayed: true }, raw: true };
    }
    return { status: 200, body: { ok: false, code: "WIRE.NOT_FOUND" }, raw: true };
  }

  const server = createServer((request, response) => {
    const chunks = [];
    request.on("data", chunk => chunks.push(chunk));
    request.on("end", async () => {
      const route = new URL(request.url, "http://x").pathname;
      const text = Buffer.concat(chunks).toString("utf8");
      let body = {};
      let reply;
      try {
        body = text === "" ? {} : JSON.parse(text);
      } catch {
        reply = { status: 400, body: { ok: false, code: "WIRE.BAD_REQUEST" }, raw: true };
      }
      if (route === "/__test/recovery-code") { // test control: the "mail" a recovery request sent to `email`, or null
        response.writeHead(200, { "content-type": "application/json" });
        response.end(JSON.stringify({ ok: true, code: recovery.get(body?.email)?.code ?? null }));
        return;
      }
      if (route === "/__test/expire-all") { // test control, not part of the service: lets a client under test end its access token
        for (const entry of access.values()) entry.expired = true;
        response.writeHead(200, { "content-type": "application/json" });
        response.end('{"ok":true}');
        return;
      }
      log.push({ method: request.method, route, bearer: bearerOf(request), cookie: request.headers.cookie ?? null, origin: request.headers.origin ?? null,
        sdk: request.headers["x-aip-sdk"] ?? null, contentType: request.headers["content-type"] ?? null, body });
      if (!reply) {
        if (ROUTES.has(route)) {
          reply = request.method !== "POST" ? { status: 405, body: { ok: false, code: "WIRE.BAD_REQUEST" }, raw: true }
            : !String(request.headers["content-type"] ?? "").toLowerCase().startsWith("application/json") && text !== ""
              ? { status: 400, body: { ok: false, code: "WIRE.BAD_REQUEST" }, raw: true }
              : await auth(route, body, request);
        } else reply = data(route, body, request);
      }
      const headers = { "content-type": "application/json", "cache-control": "no-store", "x-request-id": `req-${log.length.toString().padStart(8, "0")}` };
      if (reply.cookie) headers["set-cookie"] = reply.cookie;
      response.writeHead(reply.status, headers);
      response.end(JSON.stringify(reply.body));
    });
  });
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address();
  return {
    base: `http://127.0.0.1:${port}`,
    log, stats, control, users, access, families, refresh, recovery,
    /** Every access token issued so far now answers as expired. */
    expireAll() { for (const entry of access.values()) entry.expired = true; },
    /** The next reissue of `from` yields a token of the account `to` (a principal change the client must not follow silently). */
    rebind(from, to) { control.actorOverride.set(from, to); },
    seed(email, password, name = "Tester") {
      const id = `u${users.size + 1}`;
      users.set(email, { id, password, name });
      actors.set(id, String(1000 + users.size));
      return id;
    },
    actorOf: subject => actors.get(subject),
    addActor(subject, actor) { actors.set(subject, actor); },
    close: () => new Promise(resolve => { server.closeAllConnections(); server.close(resolve); }),
  };
}
