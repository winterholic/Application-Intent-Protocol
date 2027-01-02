// An in-process HTTP server that reproduces the wire of a service running `accounts.session.mode = "cookie"`
// (crates/aip-service/src/pg_accounts.rs, engine/aip-transport/src/session_cookie.rs): login and signup answer `{ok, token_type: "Cookie",
// expires_at}` and set one HttpOnly `__Host-aip_session` cookie for the whole service; no access token exists. A cookie is a credential for a
// request only together with the header `X-AIP-Session: 1`; without it the request is the anonymous one. `/auth/reissue` is the session
// status check, `/auth/logout` and the mailbox routes act for the session, and a dead cookie with the marker is refused. It is a test
// double: it stores plain values and implements only what the SDK tests use.
import { createServer } from "node:http";
import { randomBytes } from "node:crypto";

const NAME = "__Host-aip_session";
const SET_COOKIE = (value, maxAge) => `${NAME}=${value}; Max-Age=${maxAge}; Path=/; HttpOnly; Secure; SameSite=Lax`;
const ROUTES = new Set(["/auth/check-email", "/auth/signup", "/auth/login", "/auth/reissue", "/auth/logout", "/auth/email/verification",
  "/auth/email/verify", "/auth/password/verification", "/auth/password"]);
const fail = (status, code, reason, extra = {}) => ({ status, body: { ok: false, code, reason }, ...extra });
const ok = (status, body, extra = {}) => ({ status, body: { ok: true, ...body }, ...extra });

export const FINGERPRINT = "a".repeat(64);

export async function startCookieAccountsServer() {
  const users = new Map(); // email -> { id, password }
  const sessions = new Map(); // cookie value -> { subject, revoked }
  const actors = new Map(); // subject -> actor id the session route reports
  const log = [];
  const stats = { logins: 0, statusChecks: 0 };
  const control = { challenge: null, idleEnds: 1_900_000_000 };
  const clear = { cookie: SET_COOKIE("", 0) };

  const cookieOf = request => {
    let found = null;
    for (const part of String(request.headers.cookie ?? "").split(";").map(p => p.trim())) {
      if (part.startsWith(`${NAME}=`)) {
        const value = part.slice(NAME.length + 1);
        if (found !== null || !/^[0-9a-f]{64}$/.test(value)) return null;
        found = value;
      }
    }
    return found;
  };
  const marked = request => request.headers["x-aip-session"] === "1";
  // The session a request is authenticated as: the cookie counts only with the marker (the server's CSRF defense).
  const credential = request => {
    const value = marked(request) ? cookieOf(request) : null;
    if (value === null) return { state: "anonymous" };
    const held = sessions.get(value);
    return held && !held.revoked ? { state: "live", held, value } : { state: "dead" };
  };
  const opened = (subject, status) => {
    const value = randomBytes(32).toString("hex");
    sessions.set(value, { subject, revoked: false });
    return ok(status, { token_type: "Cookie", expires_at: control.idleEnds }, { cookie: SET_COOKIE(value, 2_592_000) });
  };
  const only = (body, keys) => body !== null && typeof body === "object" && Object.keys(body).every(key => keys.includes(key));
  const validEmail = email => typeof email === "string" && /^[^@\s]+@[^@\s.]+\.[^@\s]+$/.test(email);

  function auth(route, body, request) {
    const current = credential(request);
    switch (route) {
      case "/auth/check-email":
        if (!only(body, ["email"]) || !validEmail(body.email)) return fail(422, "WIRE.BAD_VALUE", "email_invalid");
        return ok(200, { is_duplicate: users.has(body.email) });
      case "/auth/signup": {
        if (!only(body, ["email", "password", "name"])) return fail(422, "WIRE.BAD_VALUE", "unknown_field");
        if (!validEmail(body.email)) return fail(422, "WIRE.BAD_VALUE", "email_invalid");
        if (users.has(body.email)) return fail(409, "WIRE.ALREADY_EXISTS", "duplicate_email");
        const id = `u${users.size + 1}`;
        users.set(body.email, { id, password: body.password });
        actors.set(id, String(1000 + users.size));
        return opened(id, 201);
      }
      case "/auth/login": {
        const user = users.get(body?.email);
        if (!only(body, ["email", "password"]) || !user || user.password !== body.password) return fail(401, "WIRE.UNAUTHENTICATED", "invalid_credentials");
        stats.logins++;
        return opened(user.id, 200);
      }
      case "/auth/reissue": {
        // The status check: no token is minted and the cookie is not rotated.
        if (!marked(request)) return fail(403, "WIRE.FORBIDDEN", "session_header_required");
        stats.statusChecks++;
        const value = cookieOf(request);
        if (value === null) return { ...fail(401, "WIRE.UNAUTHENTICATED", "session_missing"), ...clear };
        return current.state === "live" ? ok(200, { token_type: "Cookie", expires_at: control.idleEnds }) : { ...fail(401, "WIRE.UNAUTHENTICATED", "session_ended"), ...clear };
      }
      case "/auth/logout": {
        if (!marked(request)) return fail(403, "WIRE.FORBIDDEN", "session_header_required");
        if (current.state === "live") current.held.revoked = true;
        return ok(200, { message: "로그아웃되었습니다." }, clear);
      }
      default:
    }
    // The mailbox routes of a logged-in account: the marked cookie stands in for the bearer. Without one this double has no recovery.
    if (current.state === "anonymous") return fail(422, "WIRE.BAD_VALUE", "email_required");
    if (current.state !== "live") return fail(401, "WIRE.UNAUTHENTICATED", "token_invalid");
    switch (route) {
      case "/auth/email/verification":
        control.challenge = { code: "123456", attempts: 0 };
        return ok(200, { message: "인증번호가 발송되었습니다." });
      case "/auth/email/verify":
        if (!only(body, ["code"]) || body.code !== control.challenge?.code) return fail(400, "WIRE.BAD_VALUE", "verification_invalid");
        control.challenge = null;
        return ok(200, { message: "이메일 인증이 완료되었습니다." });
      default:
        return fail(404, "WIRE.NOT_FOUND", "unknown_route");
    }
  }

  // The data routes answer in the service's envelope: HTTP 200 and `{ok:false, code}` for a refused credential.
  function data(route, request) {
    const current = credential(request);
    if (current.state === "dead") return { status: 200, body: { ok: false, code: "WIRE.UNAUTHENTICATED" }, raw: true };
    const actor = current.state === "live" ? actors.get(current.held.subject) ?? "1" : null;
    if (route === "/session") return { status: 200, body: { ok: true, principal: { actorId: actor }, remainingMs: current.state === "live" ? 60_000 : null }, raw: true };
    if (route === "/read") {
      // Anonymous callers see none of the account's rows.
      return { status: 200, body: { ok: true, contractFingerprint: FINGERPRINT, rows: current.state === "live" ? [{ id: Number(actor) }] : [], deps: ["Entry"], maxAgeMs: 0 }, raw: true };
    }
    return { status: 200, body: { ok: false, code: "WIRE.NOT_FOUND" }, raw: true };
  }

  const server = createServer((request, response) => {
    const chunks = [];
    request.on("data", chunk => chunks.push(chunk));
    request.on("end", () => {
      const route = new URL(request.url, "http://x").pathname;
      const text = Buffer.concat(chunks).toString("utf8");
      let body = {};
      let reply;
      try {
        body = text === "" ? {} : JSON.parse(text);
      } catch {
        reply = { status: 400, body: { ok: false, code: "WIRE.BAD_REQUEST" }, raw: true };
      }
      if (route === "/__test/end-sessions") { // test control: the operator ended every session (disable, reset, revoke)
        for (const held of sessions.values()) held.revoked = true;
        response.writeHead(200, { "content-type": "application/json" });
        response.end('{"ok":true}');
        return;
      }
      log.push({
        method: request.method, route, cookie: request.headers.cookie ?? null, marker: request.headers["x-aip-session"] ?? null,
        bearer: request.headers.authorization ?? null, origin: request.headers.origin ?? null, sdk: request.headers["x-aip-sdk"] ?? null, body,
      });
      reply ??= ROUTES.has(route) ? (request.method === "POST" ? auth(route, body, request) : { status: 405, body: { ok: false, code: "WIRE.BAD_REQUEST" }, raw: true }) : data(route, request);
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
    log, stats, control, sessions, users,
    seed(email, password) {
      const id = `u${users.size + 1}`;
      users.set(email, { id, password });
      actors.set(id, String(1000 + users.size));
      return id;
    },
    close: () => new Promise(resolve => { server.closeAllConnections(); server.close(resolve); }),
  };
}
