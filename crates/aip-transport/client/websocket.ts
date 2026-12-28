export type EventSubscription = Readonly<{
  stream: string;
  after: string;
  contractFingerprint: string;
}>;

export type RealtimeEvent = Readonly<{ cursor: string; payload: unknown }>;

export type BrowserEventSocketOptions = Readonly<{
  url: string;
  token: string;
  sessionExpiresAtMs: number;
  subscription: EventSubscription;
  signal?: AbortSignal;
  WebSocket?: typeof WebSocket;
  authTimeoutMs?: number;
  /** A returned promise is awaited before lastCursor advances. Rejection closes the connection. */
  onEvent?: (event: RealtimeEvent) => unknown;
  onError?: (error: Error & { code: string }) => void;
  onSessionStale?: (code: string) => void;
}>;

export type BrowserEventSocket = Readonly<{
  socket: WebSocket;
  readonly lastCursor: string;
  close(): void;
}>;

const CURSOR = /^(0|[1-9][0-9]{0,18})$/;
const MAX_CURSOR = 9_223_372_036_854_775_807n;
function validCursor(value: unknown): value is string {
  return typeof value === "string" && CURSOR.exec(value)?.[0] === value && BigInt(value) <= MAX_CURSOR;
}
const FINGERPRINT = /^[a-f0-9]{64}$/;
const MAX_TOKEN_LENGTH = 4096;
const MAX_AUTH_TIMEOUT_MS = 30_000;
const MAX_PENDING_EVENTS = 16;
const MAX_PENDING_BYTES = 1024 * 1024;

function clientError(code: string, message = code): Error & { code: string } {
  return Object.assign(new Error(message), { code });
}

function websocketUrl(value: string): string {
  let url: URL;
  try { url = new URL(value); } catch { throw clientError("WIRE.BAD_VALUE", "WebSocket 주소가 잘못되었습니다"); }
  if (url.protocol === "https:") url.protocol = "wss:";
  else if (url.protocol === "http:") url.protocol = "ws:";
  if (!(["ws:", "wss:"].includes(url.protocol)) || url.username || url.password || url.hash || url.search) {
    throw clientError("WIRE.BAD_VALUE", "WebSocket 주소는 query, 자격 증명과 fragment 없이 ws 또는 wss여야 합니다");
  }
  if (url.protocol === "ws:" && !["localhost", "127.0.0.1", "[::1]"].includes(url.hostname)) {
    throw clientError("WIRE.BAD_VALUE", "원격 WebSocket은 TLS가 필요합니다");
  }
  return url.toString();
}

/**
 * Open one browser WebSocket using a bounded first-frame auth exchange.
 * Reconnect explicitly with `lastCursor`; no background retry can silently replay work.
 */
export function connectEventWebSocket(options: BrowserEventSocketOptions): BrowserEventSocket {
  if (!options || typeof options !== "object") throw clientError("WIRE.BAD_VALUE", "WebSocket options are invalid");
  // Read each caller option once, then validate and send those exact values.
  // Re-reading accessors after validation could substitute credentials or a cursor.
  const { token, sessionExpiresAtMs, signal, onEvent, onError, onSessionStale, url } = options;
  const source = options.subscription;
  if (!source || typeof source !== "object") throw clientError("WIRE.BAD_VALUE", "WebSocket subscription is invalid");
  const subscription = Object.freeze({ stream: source.stream, after: source.after, contractFingerprint: source.contractFingerprint });
  if (typeof token !== "string" || token.length === 0 || token.length > MAX_TOKEN_LENGTH || /[\s\p{Cc}\uD800-\uDFFF]/u.test(token) ||
      !Number.isSafeInteger(sessionExpiresAtMs) || sessionExpiresAtMs <= Date.now() ||
      typeof subscription.stream !== "string" || /^[A-Za-z][A-Za-z0-9_.-]{0,127}$/.exec(subscription.stream)?.[0] !== subscription.stream ||
      !validCursor(subscription.after) ||
      typeof subscription.contractFingerprint !== "string" || FINGERPRINT.exec(subscription.contractFingerprint)?.[0] !== subscription.contractFingerprint ||
      typeof url !== "string") {
    throw clientError(sessionExpiresAtMs <= Date.now() ? "WIRE.TOKEN_EXPIRED" : "WIRE.BAD_VALUE", "WebSocket 인증 또는 구독 값이 잘못되었습니다");
  }
  const authTimeoutMs = options.authTimeoutMs ?? 5_000;
  if (!Number.isSafeInteger(authTimeoutMs) || authTimeoutMs < 100 || authTimeoutMs > MAX_AUTH_TIMEOUT_MS) {
    throw clientError("WIRE.BAD_VALUE", "WebSocket 인증 제한 시간이 잘못되었습니다");
  }
  if (signal?.aborted) throw signal.reason ?? new DOMException("연결이 취소되었습니다", "AbortError");
  const Constructor = options.WebSocket ?? globalThis.WebSocket;
  if (typeof Constructor !== "function") throw clientError("WIRE.NOT_AVAILABLE", "WebSocket을 사용할 수 없습니다");
  const socket = new Constructor(websocketUrl(url));
  let cursor = subscription.after;
  let receivedCursor = cursor;
  let consuming = false;
  let pendingBytes = 0;
  const pending: { event: RealtimeEvent; bytes: number }[] = [];
  let closed = false;
  let authSent = false;
  let authenticated = false;
  let authTimer: ReturnType<typeof setTimeout> | undefined;
  let expiryTimer: ReturnType<typeof setTimeout> | undefined;

  const report = (code: string, message = code) => onError?.(clientError(code, message));
  const clearTimers = () => {
    pending.length = 0;
    pendingBytes = 0;
    if (authTimer !== undefined) clearTimeout(authTimer);
    if (expiryTimer !== undefined) clearTimeout(expiryTimer);
    authTimer = undefined;
    expiryTimer = undefined;
  };
  const removeAbort = () => signal?.removeEventListener("abort", onAbort);
  const finish = () => {
    if (closed) return false;
    closed = true;
    clearTimers();
    removeAbort();
    return true;
  };
  const close = () => {
    if (finish()) socket.close(1000, "client closed");
  };
  const stale = (code: string) => {
    if (!finish()) return;
    // A client may only close with 1000 or 3000-4999 (WHATWG); 1008 throws InvalidAccessError in browsers and Node, which would
    // escape the message handler after the terminal outcome was already decided.
    try { onSessionStale?.(code); } finally { try { socket.close(1000, code); } catch { /* terminal outcome already reported */ } }
  };
  const onAbort = () => close();
  signal?.addEventListener("abort", onAbort, { once: true });
  const fail = (code: string, message = code) => {
    // Mark terminal before user callbacks, which may synchronously reenter.
    if (!finish()) return;
    try { report(code, message); } finally { socket.close(1000, "client closed"); }
  };
  const active = () => {
    if (closed) return false;
    // The exposed native socket can be closed before its close event arrives.
    if (socket.readyState >= 2) { finish(); return false; }
    if (signal?.aborted) { close(); return false; }
    if (sessionExpiresAtMs <= Date.now()) { stale("WIRE.TOKEN_EXPIRED"); return false; }
    return true;
  };
  const send = (frame: object) => {
    if (!active()) return;
    try { socket.send(JSON.stringify(frame)); }
    catch { fail("CLIENT.NETWORK_ERROR", "WebSocket 프레임 전송 실패"); }
  };

  // A socket frame is delivery, not consumption. Serialize callbacks and
  // publish a resume checkpoint only after the application accepts the event.
  // A slow asynchronous consumer cannot accumulate an unbounded queue.
  const drain = () => {
    while (!consuming && pending.length && active()) {
      const item = pending.shift()!;
      pendingBytes -= item.bytes;
      consuming = true;
      try {
        const result = onEvent?.(item.event);
        if (result !== null && (typeof result === "object" || typeof result === "function") &&
            typeof (result as { then?: unknown }).then === "function") {
          void Promise.resolve(result).then(() => {
            if (!active()) return;
            cursor = item.event.cursor;
            consuming = false;
            drain();
          }, () => fail("CLIENT.CONSUMER_ERROR", "WebSocket 이벤트 처리 실패"));
          return;
        }
        if (!active()) return;
        cursor = item.event.cursor;
        consuming = false;
      } catch {
        fail("CLIENT.CONSUMER_ERROR", "WebSocket 이벤트 처리 실패");
        return;
      }
    }
  };

  const expiryDelay = sessionExpiresAtMs - Date.now();
  const scheduleExpiry = () => {
    const remaining = sessionExpiresAtMs - Date.now();
    if (remaining <= 0) stale("WIRE.TOKEN_EXPIRED");
    else expiryTimer = setTimeout(scheduleExpiry, Math.min(remaining, 2_147_483_647));
  };
  expiryTimer = setTimeout(scheduleExpiry, Math.min(expiryDelay, 2_147_483_647));
  authTimer = setTimeout(() => {
    if (!authenticated && !closed) {
      if (active()) fail("CLIENT.AUTH_TIMEOUT", "WebSocket 인증 ACK 제한 시간 초과");
    }
  }, authTimeoutMs);

  socket.addEventListener("open", () => {
    if (!active()) return;
    authSent = true;
    send({ type: "auth", token });
  }, { once: true });
  socket.addEventListener("message", event => {
    if (!active()) return;
    const bytes = typeof event.data === "string" && event.data.length <= 256 * 1024 ? new TextEncoder().encode(event.data).byteLength : Infinity;
    if (bytes > 256 * 1024) {
      fail("CLIENT.PROTOCOL_ERROR", "WebSocket 프레임 형식 또는 크기가 잘못되었습니다");
      return;
    }
    let message: unknown;
    try {
      message = JSON.parse(event.data, (key, value: unknown) => {
        if (/[\uD800-\uDFFF]/u.test(key) || (typeof value === "string" && /[\uD800-\uDFFF]/u.test(value))) throw new Error("invalid Unicode scalar");
        if (typeof value === "number" && !Number.isFinite(value)) throw new Error("nonfinite JSON number");
        return value;
      });
    } catch { fail("CLIENT.PROTOCOL_ERROR", "WebSocket JSON 응답이 잘못되었습니다"); return; }
    if (!message || typeof message !== "object" || Array.isArray(message)) {
      fail("CLIENT.PROTOCOL_ERROR", "WebSocket 응답 객체가 필요합니다");
      return;
    }
    const value = message as Record<string, unknown>;
    if (value.type === "error" && typeof value.code === "string") {
      if (["WIRE.TOKEN_EXPIRED", "WIRE.UNAUTHENTICATED", "WIRE.DEPLOYMENT_CHANGED"].includes(value.code)) stale(value.code);
      else fail(value.code);
      return;
    }
    if (!authenticated) {
      if (!authSent || value.type !== "authenticated") { fail("CLIENT.PROTOCOL_ERROR", "인증 완료 응답이 필요합니다"); return; }
      authenticated = true;
      if (authTimer !== undefined) clearTimeout(authTimer);
      authTimer = undefined;
      send({ type: "subscribe", ...subscription });
      return;
    }
    if (value.type !== "event" || !validCursor(value.cursor) || !Object.hasOwn(value, "payload")) {
      fail("CLIENT.PROTOCOL_ERROR", "WebSocket 이벤트 응답이 잘못되었습니다");
      return;
    }
    if (BigInt(value.cursor) !== BigInt(receivedCursor) + 1n) {
      fail("CLIENT.PROTOCOL_ERROR", "WebSocket 이벤트 cursor가 연속하지 않음");
      return;
    }
    if (pending.length >= MAX_PENDING_EVENTS || pendingBytes + bytes > MAX_PENDING_BYTES) {
      fail("CLIENT.CONSUMER_ERROR", "WebSocket 이벤트 처리 대기 한도 초과");
      return;
    }
    receivedCursor = value.cursor;
    pending.push({ event: Object.freeze({ cursor: receivedCursor, payload: value.payload }), bytes });
    pendingBytes += bytes;
    drain();
  });
  socket.addEventListener("error", () => fail("CLIENT.NETWORK_ERROR", "WebSocket 연결 오류"));
  socket.addEventListener("close", finish, { once: true });

  // A supplied WebSocket constructor may have aborted the signal synchronously.
  active();
  return Object.freeze({ socket, get lastCursor() { return cursor; }, close });
}

/** Explicit, total (not per-event) reconnect budget. The default one-shot
 * helper remains unchanged. Only the existing event stream accepts resume. */
export type EventReconnectPolicy = Readonly<{
  maxReconnects: number;
  initialDelayMs: number;
  maxDelayMs: number;
}>;
export type ResumingEventSocketOptions = Readonly<
  Omit<BrowserEventSocketOptions, "onEvent" | "onError" | "onSessionStale"> & {
    onEvent: (event: RealtimeEvent) => unknown;
    reconnect: EventReconnectPolicy;
  }
>;
export type EventResumeError = Error & { readonly code: string; readonly lastCursor: string };

const RESUME_TRANSIENT = new Set(["CLIENT.NETWORK_ERROR", "WIRE.DB_UNAVAILABLE", "WIRE.SERVER_BUSY"]);

/** Consume one owner event stream with explicitly enabled bounded reconnect.
 * The caller must abort on session replacement and persist its own idempotent
 * consumption/checkpoint. Retention expiry requires application-state resync;
 * there is deliberately no guessed cursor or automatic resync. */
export async function consumeEventWebSocket(options: ResumingEventSocketOptions): Promise<string> {
  if (!options || typeof options !== "object") throw clientError("WIRE.BAD_VALUE");
  const { url, token, sessionExpiresAtMs, signal, WebSocket: Constructor, authTimeoutMs, onEvent } = options;
  const source = options.subscription;
  const policy = options.reconnect;
  if (!source || typeof source !== "object" || !policy || typeof policy !== "object" || typeof onEvent !== "function") {
    throw clientError("WIRE.BAD_VALUE", "Explicit event subscription, consumption and reconnect policy required");
  }
  const subscription = Object.freeze({ stream: source.stream, after: source.after, contractFingerprint: source.contractFingerprint });
  const { maxReconnects, initialDelayMs, maxDelayMs } = policy;
  if (!validCursor(subscription.after) || !Number.isSafeInteger(maxReconnects) || maxReconnects < 1 || maxReconnects > 5
      || !Number.isSafeInteger(initialDelayMs) || initialDelayMs < 50
      || !Number.isSafeInteger(maxDelayMs) || maxDelayMs < initialDelayMs || maxDelayMs > 5000) {
    throw clientError("WIRE.BAD_VALUE", "Invalid event cursor or reconnect policy");
  }
  let cursor = subscription.after;
  const errorAt = (code: string): EventResumeError => Object.assign(clientError(code), { lastCursor: cursor });
  const delay = (ms: number) => new Promise<void>(resolve => {
    const finish = () => { clearTimeout(timer); signal?.removeEventListener("abort", finish); resolve(); };
    const timer = setTimeout(finish, ms);
    signal?.addEventListener("abort", finish, { once: true });
    if (signal?.aborted) finish();
  });
  for (let attempt = 0; ; attempt++) {
    if (signal?.aborted) return cursor;
    if (sessionExpiresAtMs <= Date.now()) throw errorAt("WIRE.TOKEN_EXPIRED");
    const outcome = await new Promise<{ code: string; unsettled: boolean }>(resolve => {
      let connection: BrowserEventSocket | undefined;
      let settled = false;
      let pendingCursor: string | undefined;
      const finish = (code: string) => {
        if (settled) return;
        settled = true;
        signal?.removeEventListener("abort", onAbort);
        connection?.socket.removeEventListener("close", onClose);
        cursor = connection?.lastCursor ?? cursor;
        const unsettled = pendingCursor !== undefined && pendingCursor !== cursor;
        connection?.close();
        resolve({ code, unsettled });
      };
      const onAbort = () => finish("ABORTED");
      const onClose = (event: CloseEvent) => {
        // Lifetime/going-away/abrupt network close can reopen only within
        // the selected policy. Policy/protocol/unknown closure fails closed.
        finish([1000, 1001, 1006].includes(event.code) ? "CLIENT.NETWORK_ERROR" : "CLIENT.PROTOCOL_ERROR");
      };
      try {
        connection = connectEventWebSocket({
          url, token, sessionExpiresAtMs, signal, WebSocket: Constructor, authTimeoutMs,
          subscription: { ...subscription, after: cursor },
          onEvent: event => { pendingCursor = event.cursor; return onEvent(event); },
          onError: error => finish(error.code),
          onSessionStale: finish,
        });
        connection.socket.addEventListener("close", onClose, { once: true });
        signal?.addEventListener("abort", onAbort, { once: true });
        if (signal?.aborted) onAbort();
      } catch (error) {
        finish(signal?.aborted ? "ABORTED" : (typeof error === "object" && error !== null && "code" in error
          && typeof error.code === "string" ? error.code : "CLIENT.PROTOCOL_ERROR"));
      }
    });
    if (signal?.aborted || outcome.code === "ABORTED") return cursor;
    // A delivered callback may have committed an effect without the socket's
    // consumption checkpoint advancing. Never automatically replay it.
    if (RESUME_TRANSIENT.has(outcome.code) && outcome.unsettled) throw errorAt("CLIENT.CONSUMER_ERROR");
    if (!RESUME_TRANSIENT.has(outcome.code) || attempt >= maxReconnects) throw errorAt(outcome.code);
    const remaining = sessionExpiresAtMs - Date.now();
    const backoff = Math.min(maxDelayMs, initialDelayMs * 2 ** attempt);
    // A reconnect that would begin at or after expiry never starts. Waiting out the remainder instead left a race
    // between the backoff timer and the expiry check: a wake-up a millisecond early opened one more socket.
    if (remaining <= backoff) throw errorAt("WIRE.TOKEN_EXPIRED");
    await delay(backoff);
  }
}
