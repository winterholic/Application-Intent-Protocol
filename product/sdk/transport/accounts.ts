// First-party account client: sign up, log in, reissue, log out, email code, password change, logged-out password recovery and API keys, over the routes a service's
// built-in account provider serves (`/auth/*`, all POST and JSON; the refresh token is an HttpOnly cookie, the access token is in the
// body). The server decides every outcome; this module only carries the credentials and keeps a connected client usable:
//  - an access token the server refuses as expired triggers ONE reissue (concurrent refusals share it) and the refused call runs once
//    more. A refusal is a definite "not executed" answer, and a write that is still in doubt is re-sent under its own idempotency key
//    by the existing transport, so this never runs a write twice;
//  - the connected client takes the new token through its own `replaceSession`, so the session generation fence, the same-principal
//    check and the pending-write recovery are the transport's, not a copy. A renewal that yields another principal retires the client;
//  - a failed reissue ends the session (typed `AccountError`), it is never retried into a loop.
// Token, refresh cookie and password values are never put in an error, a message or a log line.
//
// `session: "cookie"` is the service's opt-in server-session mode (`accounts.session.mode = "cookie"`): there is no access token and no
// reissue. The HttpOnly session cookie authenticates every call on its own, together with the `X-AIP-Session: 1` header this client adds
// to every request (the server ignores a cookie without it, which is its CSRF defense). `reissue()` then only asks whether the session
// is still live and slides its idle window; a refused call means the session ended, so the client signs out and raises `session-ended`.
// A connected client is bound to the login it was made under: a later login or logout retires it (`principal-changed`), because its
// cookie could now belong to someone else.
import { ScopeChanged } from "../engine/cache.ts";
import type { ApplyContractShape, ComposeContractShape, ContractShape, CreateContractShape, ExtensionContractShape } from "../engine/generic.ts";
import { SDK_IDENTITY } from "../version.ts";
import { encodeRequestJson } from "./json-validation.ts";
import { rememberRequestId, requestIdOf, retryOf, type RetryGuidance } from "./request-id.ts";
import { DEFAULT_MAX_RESPONSE_BYTES, ScopeConflict, WriteUnsettled, readJsonBounded } from "./transport.ts";
import { connectTypedExtensions, type TypedReadOptions } from "./typed.ts";

/** What went wrong, as a value to branch on. `code` keeps the registry vocabulary (`WIRE.*` from the server, client registry codes from the SDK). */
export type AccountErrorKind =
  | "invalid-credentials" | "email-taken" | "invalid-input" | "account-disabled" | "verification-invalid" | "too-many-attempts"
  | "rate-limited" | "signup-closed" | "resend-too-soon" | "not-enabled" | "unauthenticated" | "session-ended" | "signed-out" | "already-signed-in" | "api-key-mode"
  | "invalid-api-key" | "principal-changed" | "managed-session" | "unavailable" | "network" | "protocol" | "rejected";

const MESSAGES: Record<AccountErrorKind, string> = {
  "invalid-credentials": "The email or password is not correct",
  "email-taken": "An account with this email already exists",
  "invalid-input": "A value was refused by the account service",
  "account-disabled": "The account is disabled",
  "verification-invalid": "The code or reset token is wrong, expired or used",
  "too-many-attempts": "Too many wrong attempts; request a new code",
  "rate-limited": "The account service is busy; try again shortly",
  "signup-closed": "Sign-up is closed on this service",
  "resend-too-soon": "A code was sent a moment ago; wait before asking for another",
  "not-enabled": "This account feature is not enabled on the service",
  "unauthenticated": "The access token was refused",
  "session-ended": "The session has ended; log in again",
  "signed-out": "Not signed in",
  "already-signed-in": "Already signed in; log out first",
  "api-key-mode": "This client uses an API key; account login is not available",
  "invalid-api-key": "The API key is malformed",
  "principal-changed": "The session now belongs to another principal; create a new client",
  "managed-session": "The session of an account client is managed by the account client",
  "unavailable": "The account service is unavailable; try again later",
  "network": "The account service could not be reached",
  "protocol": "The account service answered with an unexpected reply",
  "rejected": "The account service refused the request",
};

export class AccountError extends Error {
  override readonly name = "AccountError";
  readonly kind: AccountErrorKind;
  /** `WIRE.*` of the server's refusal, or the SDK's own `WIRE.UNAUTHENTICATED`, `WIRE.BAD_VALUE`, client registry code. */
  readonly code: string;
  /** The server's short machine reason (`invalid_credentials`, `refresh_token_reused`, ...), when it sent a well-formed one. */
  readonly reason?: string;
  /** The HTTP status of the reply. */
  readonly status?: number;
  readonly requestId?: string;
  readonly retry?: RetryGuidance;
  constructor(kind: AccountErrorKind, code: string, extra: { reason?: string; status?: number; requestId?: string; retry?: RetryGuidance } = {}) {
    super(MESSAGES[kind]);
    this.kind = kind;
    this.code = code;
    if (extra.reason !== undefined) this.reason = extra.reason;
    if (extra.status !== undefined) this.status = extra.status;
    if (extra.requestId !== undefined) this.requestId = extra.requestId;
    if (extra.retry !== undefined) this.retry = extra.retry;
  }
}

/** The refresh cookie as the service set it. A caller-supplied store persists exactly this record. */
export type RefreshCookie = Readonly<{ name: string; value: string; path: string; expiresAt: number | null; secure: boolean }>;
/** Where a Node or script client keeps the refresh cookie. The default is memory only; nothing is written to disk. */
export interface RefreshCookieStore {
  load(): RefreshCookie | undefined;
  save(cookie: RefreshCookie | undefined): void;
}
export function memoryCookieStore(): RefreshCookieStore {
  let held: RefreshCookie | undefined;
  return { load: () => held, save: cookie => { held = cookie; } };
}

export type AccountsOptions = Readonly<{
  /** Base URL of the service, as for `connect`. */
  base: string;
  /**
   * `"token"` (default): a short access token plus a rotating refresh cookie, as the service's default session. `"cookie"`: the service runs
   * `accounts.session.mode = "cookie"`, where one opaque HttpOnly session cookie is the whole credential. Must match the service; a
   * mismatch is a `protocol` error at login. Cannot be combined with `apiKey`.
   */
  session?: "token" | "cookie";
  /** A built-in API key (`aipk_...`). Sent as the bearer value; reissue is off; login is refused. Cannot be combined with `cookies`. */
  apiKey?: string;
  /** `"browser"` lets the browser keep the HttpOnly cookie (`credentials: "include"`). Default: `"browser"` where `document` exists, else memory. */
  cookies?: "browser" | RefreshCookieStore;
  /** The fetch to use for every call. Default: the global `fetch`. */
  fetch?: typeof fetch;
  /** Sent as `Origin` by a non-browser client when the service allow-lists origins. */
  origin?: string;
  timeoutMs?: number;
  maxResponseBytes?: number;
  now?: () => number;
}>;
export type AccountSession = Readonly<{ expiresAt: number }>;
/** `name` is for services whose account has a display name (`name_required`, `name_length` otherwise); a service without one refuses it. */
export type SignUpInput = Readonly<{ email: string; password: string; name?: string; fields?: Readonly<Record<string, unknown>> }>;
export type LogInInput = Readonly<{ email: string; password: string }>;

type Binding<C extends ContractShape<C>, A extends ApplyContractShape<A>, E extends ExtensionContractShape<E>, W extends ExtensionContractShape<W>, O extends ExtensionContractShape<O>, Cr extends CreateContractShape<Cr>, Cp extends ComposeContractShape<Cp>> =
  Parameters<typeof connectTypedExtensions<C, A, E, W, O, Cr, Cp>>[2];
type Connected<C extends ContractShape<C>, A extends ApplyContractShape<A>, E extends ExtensionContractShape<E>, W extends ExtensionContractShape<W>, O extends ExtensionContractShape<O>, Cr extends CreateContractShape<Cr>, Cp extends ComposeContractShape<Cp>> =
  ReturnType<typeof connectTypedExtensions<C, A, E, W, O, Cr, Cp>>;

export interface Accounts {
  readonly mode: "session" | "apiKey";
  /** `"cookie"` for a client made with `session: "cookie"`; `"token"` otherwise (also with an API key). */
  readonly sessionMode: "token" | "cookie";
  /** True with an access token (or an API key), or in cookie mode after a login or a successful `resume`. */
  readonly signedIn: boolean;
  /** Epoch seconds at which the current access token expires, as the server reported it. In cookie mode: when the session ends if it is not used. */
  readonly expiresAt: number | null;
  /** The bearer value, for a transport this client does not manage (a WebSocket). Treat it as a secret. Always `null` in cookie mode: the credential is the HttpOnly cookie. */
  accessToken(): string | null;
  checkEmail(email: string): Promise<{ available: boolean }>;
  signUp(input: SignUpInput): Promise<AccountSession>;
  logIn(input: LogInInput): Promise<AccountSession>;
  /** Exchanges the refresh cookie for a new access token (single-flight). A refusal ends the session. In cookie mode it mints nothing: it confirms the session is live and slides its idle window. */
  reissue(): Promise<AccountSession>;
  /** After a page reload or restart: a session from a surviving refresh cookie, or `null` when there is none. */
  resume(): Promise<AccountSession | null>;
  /** Ends the session on the server and always clears it locally. */
  logOut(): Promise<void>;
  sendEmailVerification(): Promise<void>;
  verifyEmail(input: { code: string }): Promise<void>;
  /** Sends a code by email (the same message as `sendEmailVerification`); `confirmPasswordReset` turns it into a reset token. */
  requestPasswordReset(): Promise<void>;
  confirmPasswordReset(input: { code: string }): Promise<{ resetToken: string }>;
  changePassword(input: { resetToken: string; newPassword: string }): Promise<void>;
  /**
   * Logged-out "forgot password", step 1. Asks the service to mail an (eight digit) code to `email`. The service answers the same success
   * for every well-formed address, known or not, so a resolved promise only means the request was accepted, never that a mail was sent.
   * No session is needed and none is used; a signed-in client keeps its own session untouched.
   */
  requestPasswordRecovery(input: { email: string }): Promise<void>;
  /** Step 2. Exchanges the mailed code (six or eight digits) for a one-time reset token. A wrong, spent, locked or unknown-address code is one `verification-invalid`. */
  verifyRecoveryCode(input: { email: string; code: string }): Promise<{ resetToken: string }>;
  /**
   * Step 3. Sets the new password. The service ends every session of the account, so a client that was signed in to it finds out at
   * its next call (`session-ended`). It does not sign in: call `logIn` afterwards.
   */
  recoverPassword(input: { email: string; resetToken: string; newPassword: string }): Promise<void>;
  /** A typed client whose calls carry the current access token, reissue once on an expired one and keep the session fence. */
  connect<C extends ContractShape<C>, A extends ApplyContractShape<A>, E extends ExtensionContractShape<E> = {}, W extends ExtensionContractShape<W> = {}, O extends ExtensionContractShape<O> = {}, Cr extends CreateContractShape<Cr> = {}, Cp extends ComposeContractShape<Cp> = {}>(
    binding: Binding<C, A, E, W, O, Cr, Cp>, options?: TypedReadOptions,
  ): Promise<Connected<C, A, E, W, O, Cr, Cp>>;
}

const REFUSAL = new Set(["WIRE.TOKEN_EXPIRED", "WIRE.UNAUTHENTICATED"]);
const refusedError = (e: unknown): boolean => typeof e === "object" && e !== null && typeof (e as { code?: unknown }).code === "string" &&
  REFUSAL.has((e as { code: string }).code);
const refusedOutcome = (v: unknown): boolean => typeof v === "object" && v !== null && (v as { ok?: unknown }).ok === false &&
  typeof (v as { code?: unknown }).code === "string" && REFUSAL.has((v as { code: string }).code);
const isThenable = (v: unknown): v is PromiseLike<unknown> => v !== null && (typeof v === "object" || typeof v === "function") &&
  typeof (v as { then?: unknown }).then === "function";
const LOCAL = new Set<PropertyKey>(["pending", "discardPending", "eventScope", "invalidateMutationReceipt", "size"]);
const REASON = /^[a-z][a-z0-9_]{0,63}$/u;
const WIRE_CODE = /^WIRE\.[A-Z][A-Z0-9_]*$/u;
const API_KEY = /^aipk_[A-Za-z0-9_-]{8,500}$/u;

function parseSetCookie(header: string, routePath: string, now: number): { set: RefreshCookie } | { clear: string } | undefined {
  const [pair, ...attributes] = header.split(";").map(part => part.trim());
  const eq = pair.indexOf("=");
  if (eq <= 0) return undefined;
  const name = pair.slice(0, eq).trim();
  const value = pair.slice(eq + 1).trim();
  if (!/^[A-Za-z0-9_-]{1,64}$/u.test(name) || !/^[\x21-\x7e]{0,4096}$/u.test(value)) return undefined;
  let path = routePath.slice(0, Math.max(1, routePath.lastIndexOf("/")));
  let maxAge: number | undefined;
  let expires: number | undefined;
  let secure = false;
  for (const attribute of attributes) {
    const at = attribute.indexOf("=");
    const key = (at < 0 ? attribute : attribute.slice(0, at)).trim().toLowerCase();
    const text = at < 0 ? "" : attribute.slice(at + 1).trim();
    if (key === "path" && text.startsWith("/")) path = text;
    else if (key === "max-age" && /^-?[0-9]{1,12}$/u.test(text)) maxAge = Number(text);
    else if (key === "expires" && Number.isFinite(Date.parse(text))) expires = Date.parse(text);
    else if (key === "secure") secure = true;
  }
  if (value === "" || (maxAge !== undefined && maxAge <= 0)) return { clear: name };
  const expiresAt = maxAge !== undefined ? now + maxAge * 1000 : expires ?? null;
  if (expiresAt !== null && expiresAt <= now) return { clear: name };
  return { set: { name, value, path, expiresAt, secure } };
}

// RFC 6265 path-match against the route path below the base, so a reverse proxy's prefix does not hide the cookie's scope.
function pathMatches(routePath: string, cookiePath: string): boolean {
  if (routePath === cookiePath) return true;
  return routePath.startsWith(cookiePath) && (cookiePath.endsWith("/") || routePath[cookiePath.length] === "/");
}
const LOOPBACK = new Set(["localhost", "127.0.0.1", "[::1]", "::1"]);

function declared(fetcher: typeof fetch): typeof fetch {
  return (input, init) => {
    const headers = new Headers(init?.headers);
    headers.set("x-aip-sdk", SDK_IDENTITY);
    return fetcher(input, { ...init, headers: Object.fromEntries(headers.entries()) });
  };
}

export function createAccounts(options: AccountsOptions): Accounts {
  if (options === null || typeof options !== "object" || typeof options.base !== "string") {
    throw new AccountError("protocol", "WIRE.BAD_VALUE");
  }
  const base = options.base.replace(/\/+$/u, "");
  let baseUrl: URL;
  try { baseUrl = new URL(base); } catch { throw new AccountError("protocol", "WIRE.BAD_VALUE"); }
  if (baseUrl.protocol !== "https:" && baseUrl.protocol !== "http:") throw new AccountError("protocol", "WIRE.BAD_VALUE");
  const apiKey = options.apiKey;
  if (apiKey !== undefined) {
    if (typeof apiKey !== "string" || !API_KEY.test(apiKey)) throw new AccountError("invalid-api-key", "CLIENT.INVALID_TOKEN");
    if (options.cookies !== undefined) throw new AccountError("api-key-mode", "WIRE.BAD_VALUE");
  }
  if (options.session !== undefined && options.session !== "token" && options.session !== "cookie") throw new AccountError("protocol", "WIRE.BAD_VALUE");
  const cookieMode = options.session === "cookie";
  if (cookieMode && apiKey !== undefined) throw new AccountError("api-key-mode", "WIRE.BAD_VALUE");
  const timeoutMs = options.timeoutMs ?? 30_000;
  const maxBytes = options.maxResponseBytes ?? DEFAULT_MAX_RESPONSE_BYTES;
  const now = options.now ?? (() => Date.now());
  const rawFetch: typeof fetch = options.fetch ?? ((input, init) => globalThis.fetch(input, init));
  const dataFetch = declared(rawFetch);
  const browser = options.cookies === "browser" || (options.cookies === undefined && apiKey === undefined && typeof (globalThis as { document?: unknown }).document !== "undefined");
  const jar: RefreshCookieStore | undefined = apiKey !== undefined || browser ? undefined : (options.cookies as RefreshCookieStore | undefined) ?? memoryCookieStore();

  // `live` is the signed-in flag of cookie mode, where no token is held. `version` changes when the login changes, never on a renewal there.
  // Cookie mode: every data call carries the marker header, and the cookie travels by the browser (`credentials: "include"`) or from the jar.
  const SESSION_STAND_IN = "aip-session-cookie";
  const sessionFetch: typeof fetch = (input, init) => {
    const headers = new Headers(init?.headers);
    headers.set("x-aip-sdk", SDK_IDENTITY);
    headers.set("x-aip-session", "1");
    // The typed client needs a credential to treat the session as authenticated; the cookie is the real one, so the stand-in never leaves.
    headers.delete("authorization");
    if (!browser) {
      const held = cookieHeader("/read");
      if (held !== undefined) headers.set("cookie", held);
    }
    return rawFetch(input, { ...init, headers: Object.fromEntries(headers.entries()), ...(browser ? { credentials: "include" as const } : {}) });
  };
  const state: { token: string | null; live: boolean; expiresAt: number | null; version: number } = { token: apiKey ?? null, live: false, expiresAt: null, version: 0 };
  const signed = (): boolean => cookieMode ? state.live : state.token !== null;
  let starting = false;
  let reissueFlight: Promise<void> | undefined;

  const signedOut = () => new AccountError("signed-out", "WIRE.UNAUTHENTICATED");
  function sessionMode(): void {
    if (apiKey !== undefined) throw new AccountError("api-key-mode", "WIRE.BAD_VALUE");
  }
  function clearSession(): void {
    state.token = null;
    state.live = false;
    state.expiresAt = null;
    state.version++;
    jar?.save(undefined);
  }

  function cookieHeader(routePath: string): string | undefined {
    const held = jar?.load();
    if (!held) return undefined;
    if (held.expiresAt !== null && held.expiresAt <= now()) { jar?.save(undefined); return undefined; }
    if (held.secure && baseUrl.protocol !== "https:" && !LOOPBACK.has(baseUrl.hostname)) return undefined;
    return pathMatches(routePath, held.path) ? `${held.name}=${held.value}` : undefined;
  }
  function absorbCookies(response: Response, routePath: string): void {
    if (!jar) return;
    const headers = response.headers as Headers & { getSetCookie?: () => string[] };
    const lines = typeof headers.getSetCookie === "function" ? headers.getSetCookie() : [response.headers.get("set-cookie") ?? ""];
    for (const line of lines) {
      if (!line) continue;
      const parsed = parseSetCookie(line, routePath, now());
      if (!parsed) continue;
      if ("set" in parsed) jar.save(parsed.set);
      else if (jar.load()?.name === parsed.clear) jar.save(undefined);
    }
  }

  function refusal(route: string, status: number, body: any): AccountError {
    const code = typeof body?.code === "string" && WIRE_CODE.test(body.code) ? body.code : "CLIENT.PROTOCOL_ERROR";
    const reason = typeof body?.reason === "string" && REASON.test(body.reason) ? body.reason : undefined;
    const extra = { ...(reason !== undefined ? { reason } : {}), status, ...(requestIdOf(body) !== undefined ? { requestId: requestIdOf(body)! } : {}),
      ...(retryOf(body) !== undefined ? { retry: retryOf(body)! } : {}) };
    let kind: AccountErrorKind;
    if (code === "CLIENT.PROTOCOL_ERROR") kind = "protocol";
    else if (status === 401) {
      kind = route === "/auth/reissue" || reason === "account_inactive" ? "session-ended" : reason === "invalid_credentials" ? "invalid-credentials" : "unauthenticated";
    } else if (status === 403) kind = reason === "account_disabled" ? "account-disabled" : reason === "signup_closed" ? "signup-closed" : "rejected";
    else if (status === 409) kind = "email-taken";
    else if (status === 404) kind = "not-enabled";
    else if (status === 429) kind = reason === "too_many_attempts" ? "too-many-attempts" : reason === "resend_too_soon" ? "resend-too-soon" : "rate-limited";
    else if (status === 400 || status === 422) kind = reason === "verification_invalid" || reason === "reset_token_invalid" ? "verification-invalid" : "invalid-input";
    else if (status >= 500) kind = "unavailable";
    else kind = "rejected";
    return new AccountError(kind, code, extra);
  }

  async function call(route: string, body: unknown, use: { bearer?: string | null; cookie?: boolean }): Promise<any> {
    const headers: Record<string, string> = { "content-type": "application/json", "x-aip-sdk": SDK_IDENTITY };
    if (use.bearer) headers.authorization = `Bearer ${use.bearer}`;
    // Only a call that acts for the cookie session carries the marker. Login, signup and the session-less recovery routes do not: a dead
    // cookie (idle end, reset elsewhere) must not make the server read them as a refused session.
    if (cookieMode && use.cookie) headers["x-aip-session"] = "1";
    if (options.origin !== undefined && !browser) headers.origin = options.origin;
    const cookie = use.cookie ? cookieHeader(route) : undefined;
    if (cookie !== undefined) headers.cookie = cookie;
    let response: Response;
    try {
      response = await rawFetch(base + route, {
        method: "POST", headers, body: encodeRequestJson(body), redirect: "error", credentials: browser ? "include" : "omit",
        signal: AbortSignal.timeout(timeoutMs),
      });
    } catch {
      throw new AccountError("network", "CLIENT.NETWORK_ERROR", { retry: "later" });
    }
    absorbCookies(response, route);
    let parsed: any;
    try {
      parsed = await readJsonBounded(response, maxBytes);
    } catch {
      throw new AccountError("protocol", "CLIENT.PROTOCOL_ERROR", { status: response.status });
    }
    if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) throw new AccountError("protocol", "CLIENT.PROTOCOL_ERROR", { status: response.status });
    rememberRequestId(parsed, response);
    if (parsed.ok === true && response.status >= 200 && response.status < 300) return parsed;
    throw refusal(route, response.status, parsed);
  }

  function adopt(reply: any): AccountSession {
    const token = reply?.access_token;
    const expiresAt = reply?.expires_at;
    if (typeof token !== "string" || !/^[\x21-\x7e]{1,4096}$/u.test(token) || !Number.isSafeInteger(expiresAt) || expiresAt <= 0 ||
        (reply.token_type !== undefined && reply.token_type !== "Bearer")) {
      throw new AccountError("protocol", "CLIENT.PROTOCOL_ERROR");
    }
    state.token = token;
    state.expiresAt = expiresAt;
    state.version++;
    return Object.freeze({ expiresAt });
  }
  // A cookie-mode reply carries no token: the cookie set with it is the credential. The version is not bumped by a status check, only by a
  // login (adopt is its only caller there), so a connected client stays valid while the same login lives.
  function adoptCookie(reply: any, newLogin: boolean): AccountSession {
    const expiresAt = reply?.expires_at;
    if (reply?.token_type !== "Cookie" || reply.access_token !== undefined || !Number.isSafeInteger(expiresAt) || expiresAt <= 0) {
      throw new AccountError("protocol", "CLIENT.PROTOCOL_ERROR");
    }
    state.live = true;
    state.expiresAt = expiresAt;
    if (newLogin) state.version++;
    return Object.freeze({ expiresAt });
  }
  function shown(): AccountSession {
    return Object.freeze({ expiresAt: state.expiresAt as number });
  }

  function text(value: unknown): string {
    if (typeof value !== "string" || value === "" || value.length > 4096) throw new AccountError("invalid-input", "WIRE.BAD_VALUE");
    return value;
  }
  async function begin(route: "/auth/login" | "/auth/signup", body: Record<string, unknown>): Promise<AccountSession> {
    sessionMode();
    if (signed() || starting) throw new AccountError("already-signed-in", "WIRE.BAD_VALUE");
    starting = true;
    try {
      const reply = await call(route, body, {});
      return cookieMode ? adoptCookie(reply, true) : adopt(reply);
    } finally {
      starting = false;
    }
  }

  async function reissueOnce(): Promise<void> {
    if (!browser && cookieHeader("/auth/reissue") === undefined) {
      clearSession();
      throw new AccountError("session-ended", "WIRE.UNAUTHENTICATED", { reason: "refresh_token_missing", status: 401 });
    }
    try {
      const reply = await call("/auth/reissue", {}, { cookie: true });
      if (cookieMode) adoptCookie(reply, false); else adopt(reply);
    } catch (error) {
      // A refusal is definite: the refresh token is spent or gone. A lost connection or a busy server is not, so the session stays.
      if (error instanceof AccountError && error.kind === "session-ended") clearSession();
      throw error;
    }
  }
  function runReissue(): Promise<void> {
    reissueFlight ??= reissueOnce().finally(() => { reissueFlight = undefined; });
    return reissueFlight;
  }
  // Called with the version of the token a refused call used. Another caller may already have renewed it.
  async function renew(staleVersion: number): Promise<void> {
    if (!signed()) throw signedOut();
    if (state.version !== staleVersion) return;
    // A server session cannot be renewed: a refused call means the session is over, so this client is signed out.
    if (cookieMode) {
      clearSession();
      throw new AccountError("session-ended", "WIRE.UNAUTHENTICATED", { reason: "session_ended", status: 401 });
    }
    await runReissue();
  }

  // The routes that act for the signed-in account: the bearer in token mode, the marked cookie in cookie mode.
  async function cookieCall(route: string, body: unknown): Promise<any> {
    if (!state.live) throw signedOut();
    try {
      return await call(route, body, { cookie: true });
    } catch (error) {
      if (error instanceof AccountError && (error.kind === "session-ended" || error.kind === "unauthenticated")) {
        clearSession();
        throw new AccountError("session-ended", "WIRE.UNAUTHENTICATED", { reason: error.reason ?? "session_ended", status: 401 });
      }
      throw error;
    }
  }

  async function bearerCall(route: string, body: unknown): Promise<any> {
    sessionMode();
    if (cookieMode) return cookieCall(route, body);
    if (state.token === null) throw signedOut();
    const version = state.version;
    try {
      return await call(route, body, { bearer: state.token });
    } catch (error) {
      if (error instanceof AccountError && error.kind === "session-ended") clearSession();
      if (!(error instanceof AccountError) || error.kind !== "unauthenticated") throw error;
    }
    await renew(version);
    return call(route, body, { bearer: state.token });
  }

  function bind<T extends object>(client: T, version: number): T {
    let loaded = version;
    let retired: AccountError | undefined;
    let syncing: Promise<void> | undefined;
    const sync = async (): Promise<void> => {
      for (;;) {
        if (retired) throw retired;
        if (loaded === state.version) return;
        if (state.token === null) throw signedOut();
        if (syncing) { await syncing.catch(() => undefined); continue; }
        const target = { token: state.token, version: state.version };
        const run = (async () => {
          try {
            await (client as unknown as { replaceSession(token: string): Promise<unknown> }).replaceSession(target.token);
            loaded = target.version;
          } catch (error) {
            if (error instanceof ScopeConflict || (error as { code?: unknown } | null)?.code === "CLIENT.SCOPE_CONFLICT") {
              retired = new AccountError("principal-changed", "CLIENT.SCOPE_CONFLICT");
              throw retired;
            }
            throw error;
          }
        })();
        syncing = run.finally(() => { syncing = undefined; });
        await syncing;
        return;
      }
    };
    const again = async (dispatched: number, repeat: () => unknown): Promise<unknown> => {
      await renew(dispatched);
      await sync();
      return repeat();
    };
    const guard = (first: PromiseLike<unknown>, repeat: () => unknown): Promise<unknown> => {
      const dispatched = loaded;
      return (async () => {
        let value: unknown;
        try {
          value = await first;
        } catch (error) {
          // A newer token while the call ran also ends it as ScopeChanged or WriteUnsettled; both are safe to send again.
          const settledElsewhere = (error instanceof ScopeChanged || error instanceof WriteUnsettled) && state.version !== dispatched;
          if (!refusedError(error) && !settledElsewhere) throw error;
          return again(dispatched, repeat);
        }
        return refusedOutcome(value) ? again(dispatched, repeat) : value;
      })();
    };
    const wrappers = new WeakMap<object, Map<PropertyKey, { original: unknown; wrapper: unknown }>>();
    const wrap = <O extends object>(target: O): O => new Proxy(target, {
      get(owner, property) {
        const value = Reflect.get(owner, property, owner);
        const descriptor = Reflect.getOwnPropertyDescriptor(owner, property);
        if (descriptor && !descriptor.configurable && descriptor.writable === false) return value;
        if (property === "replaceSession" && typeof value === "function") {
          return () => { throw new AccountError("managed-session", "WIRE.BAD_VALUE"); };
        }
        const isPlain = typeof value === "object" && value !== null && !Array.isArray(value) &&
          (Object.getPrototypeOf(value) === Object.prototype || Object.getPrototypeOf(value) === null);
        if (typeof value !== "function" && !isPlain) return value;
        let cache = wrappers.get(owner);
        if (!cache) wrappers.set(owner, cache = new Map());
        const held = cache.get(property);
        if (held && held.original === value) return held.wrapper;
        const made = typeof value === "function"
          ? (...args: unknown[]) => {
            // In cookie mode the client holds no token to compare principals with, so a change of login (a logout, a new login) retires it.
            if (cookieMode && !retired && loaded !== state.version) retired = new AccountError("principal-changed", "CLIENT.SCOPE_CONFLICT");
            // A retired client sends nothing more; its local accessors (`pending`, `discardPending`) still answer.
            if (retired && !LOCAL.has(property)) return Promise.reject(retired);
            const repeat = () => Reflect.apply(value, owner, args);
            const out = repeat();
            return isThenable(out) ? guard(out, repeat) : out;
          }
          : wrap(value as object);
        cache.set(property, { original: value, wrapper: made });
        return made;
      },
    });
    return wrap(client);
  }

  const accounts: Accounts = {
    mode: apiKey !== undefined ? "apiKey" : "session",
    sessionMode: cookieMode ? "cookie" : "token",
    get signedIn() { return signed(); },
    get expiresAt() { return state.expiresAt; },
    accessToken: () => state.token,
    async checkEmail(email) {
      sessionMode();
      const reply = await call("/auth/check-email", { email: text(email) }, {});
      if (typeof reply.is_duplicate !== "boolean") throw new AccountError("protocol", "CLIENT.PROTOCOL_ERROR");
      return Object.freeze({ available: !reply.is_duplicate });
    },
    signUp(input) {
      const body: Record<string, unknown> = {};
      try {
        for (const [key, value] of Object.entries(input?.fields ?? {})) body[key] = value;
        if (["email", "password", "name"].some(key => Object.hasOwn(body, key))) throw new Error("reserved");
        body.email = text(input?.email);
        body.password = text(input?.password);
        if (input?.name !== undefined) body.name = text(input.name);
        encodeRequestJson(body);
      } catch {
        return Promise.reject(new AccountError("invalid-input", "WIRE.BAD_VALUE"));
      }
      return begin("/auth/signup", body);
    },
    logIn(input) {
      let body: Record<string, unknown>;
      try { body = { email: text(input?.email), password: text(input?.password) }; } catch (error) { return Promise.reject(error); }
      return begin("/auth/login", body);
    },
    async reissue() {
      sessionMode();
      if (!signed()) throw signedOut();
      await runReissue();
      return shown();
    },
    async resume() {
      sessionMode();
      if (signed()) return shown();
      if (starting) throw new AccountError("already-signed-in", "WIRE.BAD_VALUE");
      starting = true;
      try {
        await runReissue();
        return shown();
      } catch (error) {
        // No cookie, or one the server no longer honors: there is simply no session to resume.
        if (error instanceof AccountError && error.kind === "session-ended") return null;
        throw error;
      } finally {
        starting = false;
      }
    },
    async logOut() {
      sessionMode();
      let failure: unknown;
      if (browser || cookieHeader("/auth/logout") !== undefined) {
        try { await call("/auth/logout", {}, { cookie: true }); } catch (error) { failure = error; }
      }
      clearSession();
      if (failure !== undefined && !(failure instanceof AccountError && failure.kind === "session-ended")) throw failure;
    },
    async sendEmailVerification() { await bearerCall("/auth/email/verification", {}); },
    async verifyEmail(input) { await bearerCall("/auth/email/verify", { code: text(input?.code) }); },
    async requestPasswordReset() { await bearerCall("/auth/email/verification", {}); },
    async confirmPasswordReset(input) {
      const reply = await bearerCall("/auth/password/verification", { code: text(input?.code) });
      if (typeof reply.reset_token !== "string" || reply.reset_token === "") throw new AccountError("protocol", "CLIENT.PROTOCOL_ERROR");
      return Object.freeze({ resetToken: reply.reset_token as string });
    },
    async changePassword(input) {
      await bearerCall("/auth/password", { reset_token: text(input?.resetToken), new_password: text(input?.newPassword) });
    },
    async requestPasswordRecovery(input) {
      sessionMode();
      await call("/auth/email/verification", { email: text(input?.email) }, {});
    },
    async verifyRecoveryCode(input) {
      sessionMode();
      const reply = await call("/auth/password/verification", { email: text(input?.email), code: text(input?.code) }, {});
      if (typeof reply.reset_token !== "string" || reply.reset_token === "") throw new AccountError("protocol", "CLIENT.PROTOCOL_ERROR");
      return Object.freeze({ resetToken: reply.reset_token as string });
    },
    async recoverPassword(input) {
      sessionMode();
      await call("/auth/password", { email: text(input?.email), reset_token: text(input?.resetToken), new_password: text(input?.newPassword) }, {});
    },
    async connect(binding, typed) {
      if (apiKey !== undefined) return connectTypedExtensions(base, apiKey, binding, dataFetch, typed);
      if (cookieMode) {
        if (!state.live) throw signedOut();
        const target = state.version;
        const client = connectTypedExtensions(base, SESSION_STAND_IN, binding, sessionFetch, typed);
        try {
          // The principal is established now, with the cookie alone, so the typed client has something to compare against.
          await client.session();
        } catch (error) {
          if (refusedError(error)) await renew(target);
          throw error;
        }
        return bind(client, target);
      }
      if (state.token === null) throw signedOut();
      for (let attempt = 0; ; attempt++) {
        const target = { token: state.token as string, version: state.version };
        const client = connectTypedExtensions(base, target.token, binding, dataFetch, typed);
        try {
          // The bound principal is established while the token is fresh, so a later renewal has something to compare against.
          await client.session();
        } catch (error) {
          if (attempt === 0 && refusedError(error)) { await renew(target.version); continue; }
          throw error;
        }
        return bind(client, target.version);
      }
    },
  };
  return accounts;
}
