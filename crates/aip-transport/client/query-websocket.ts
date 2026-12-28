/** Internal read-only browser query WebSocket transport. Event cursor
 * semantics remain in websocket.ts and are deliberately not shared here. */
import { validJson } from "./json-validation.ts";
import { failure } from "./request-id.ts";

export type ReadWebSocketOptions = Readonly<{
  signal?: AbortSignal;
  WebSocket?: typeof WebSocket;
  authTimeoutMs?: number;
}>;

export type ReadWebSocketUpdate = Readonly<{
  type: "snapshot" | "changed";
  rows: unknown[];
}>;

const MAX_FRAME_BYTES = 256 * 1024;
const MAX_SUBSCRIPTION_BYTES = 16 * 1024;
const MAX_PENDING_FRAMES = 16;
const MAX_PENDING_BYTES = 1024 * 1024;
const FINGERPRINT = /^[a-f0-9]{64}$/;

export function querySocketUrl(base: string): string {
  let url: URL;
  try { url = new URL(base.replace(/\/+$/u, "") + "/events/socket"); }
  catch { throw failure("WIRE.BAD_VALUE", "Invalid query WebSocket service URL"); }
  if (url.protocol === "https:") url.protocol = "wss:";
  else if (url.protocol === "http:") url.protocol = "ws:";
  else throw failure("WIRE.BAD_VALUE", "Query WebSocket expects an HTTP service URL");
  if (url.username || url.password || url.hash || url.search ||
      (url.protocol === "ws:" && !["localhost", "127.0.0.1", "[::1]"].includes(url.hostname))) {
    throw failure("WIRE.BAD_VALUE", "Query WebSocket requires TLS (or loopback) without credentials, query or fragment");
  }
  return url.toString();
}

/** Auth first, then precisely one query subscription. No raw socket access,
 * no event cursor, no reconnect, and no arbitrary messaging. */
export async function* readQueryWebSocket(
  url: string, credential: string, expiry: number, fingerprint: string,
  query: object, signal: AbortSignal, Constructor: typeof WebSocket, authTimeoutMs: number,
  validate: (rows: unknown[]) => void,
): AsyncGenerator<ReadWebSocketUpdate, void, unknown> {
  signal.throwIfAborted();
  if (typeof credential !== "string" || credential.length === 0 || credential.length > 4096 ||
      /[\s\p{Cc}\uD800-\uDFFF]/u.test(credential) || FINGERPRINT.exec(fingerprint)?.[0] !== fingerprint ||
      !Number.isSafeInteger(expiry) || expiry <= Date.now()) {
    throw failure(expiry <= Date.now() ? "WIRE.TOKEN_EXPIRED" : "WIRE.BAD_VALUE", "Invalid query WebSocket authentication");
  }
  if (typeof Constructor !== "function") throw failure("WIRE.NOT_AVAILABLE", "WebSocket unavailable");
  if (!Number.isSafeInteger(authTimeoutMs) || authTimeoutMs < 100 || authTimeoutMs > 30_000) {
    throw failure("WIRE.BAD_VALUE", "Invalid query WebSocket authentication timeout");
  }
  const subscription = JSON.stringify({ type: "subscribe", query, contractFingerprint: fingerprint });
  // The existing server subscription parser and WebSocket inbound message cap are 16 KiB.
  if (new TextEncoder().encode(subscription).byteLength > MAX_SUBSCRIPTION_BYTES) {
    throw failure("WIRE.PAYLOAD_TOO_LARGE", "Query WebSocket subscription exceeds the wire limit");
  }
  let socket: WebSocket;
  try { socket = new Constructor(url); }
  catch { throw failure("CLIENT.NETWORK_ERROR", "Query WebSocket connection failed"); }
  let authSent = false;
  let authenticated = false;
  let terminal = false;
  let terminalError: unknown;
  let hasError = false;
  let lastDigest: string | undefined;
  let pendingBytes = 0;
  const pending: { frame: ReadWebSocketUpdate; bytes: number }[] = [];
  let notify: (() => void) | undefined;
  let authTimer: ReturnType<typeof setTimeout> | undefined;
  let expiryTimer: ReturnType<typeof setTimeout> | undefined;
  const wake = () => { const callback = notify; notify = undefined; callback?.(); };
  const clearTimers = () => {
    if (authTimer !== undefined) clearTimeout(authTimer);
    if (expiryTimer !== undefined) clearTimeout(expiryTimer);
    authTimer = expiryTimer = undefined;
  };
  const close = () => {
    try { if (socket.readyState < 2) socket.close(1000, "client closed"); } catch { /* terminal already decided */ }
  };
  const fail = (error: unknown) => {
    // A terminal refusal invalidates buffered frames; an expired/revoked
    // subscription must not continue delivering an older snapshot.
    if (terminal && hasError) return;
    terminal = hasError = true;
    terminalError = error;
    pending.length = 0;
    pendingBytes = 0;
    clearTimers();
    wake();
    close();
  };
  const active = () => {
    if (signal.aborted) { fail(signal.reason); return false; }
    if (expiry <= Date.now()) { fail(failure("WIRE.TOKEN_EXPIRED", "Query WebSocket session expired")); return false; }
    return !terminal;
  };
  const send = (value: string) => {
    if (!active()) return;
    try { socket.send(value); } catch { fail(failure("CLIENT.NETWORK_ERROR", "Query WebSocket frame send failed")); }
  };
  const onAbort = () => fail(signal.reason);
  const onOpen = () => {
    if (!active()) return;
    // A trusted custom constructor is allowed for tests and host integration,
    // but never send a bearer token to a different socket URL.
    if (socket.url !== url || authSent) {
      fail(failure("CLIENT.PROTOCOL_ERROR", "Query WebSocket URL or auth sequence changed"));
      return;
    }
    authSent = true;
    send(JSON.stringify({ type: "auth", token: credential }));
  };
  const onMessage = (event: MessageEvent) => {
    if (!active()) return;
    const bytes = typeof event.data === "string" && event.data.length <= MAX_FRAME_BYTES
      ? new TextEncoder().encode(event.data).byteLength : Infinity;
    if (bytes > MAX_FRAME_BYTES) {
      fail(failure("CLIENT.PROTOCOL_ERROR", "Invalid query WebSocket frame size or type")); return;
    }
    try {
      const value: unknown = JSON.parse(event.data);
      if (!validJson(value) || !value || typeof value !== "object" || Array.isArray(value)) {
        throw failure("CLIENT.PROTOCOL_ERROR", "Invalid query WebSocket JSON");
      }
      const frame = value as Record<string, unknown>;
      if (frame.type === "error" && typeof frame.code === "string") { fail(failure(frame.code, frame.code)); return; }
      if (!authenticated) {
        if (!authSent || frame.type !== "authenticated") throw failure("CLIENT.PROTOCOL_ERROR", "Missing query WebSocket authentication ACK");
        authenticated = true;
        if (authTimer !== undefined) clearTimeout(authTimer);
        authTimer = undefined;
        send(subscription);
        return;
      }
      const payload = frame.payload;
      const expected = lastDigest === undefined ? "snapshot" : "changed";
      if (frame.type !== "event" || typeof frame.cursor !== "string" || FINGERPRINT.exec(frame.cursor)?.[0] !== frame.cursor ||
          frame.cursor === lastDigest || !payload || typeof payload !== "object" || Array.isArray(payload)) {
        throw failure("CLIENT.PROTOCOL_ERROR", "Invalid query WebSocket snapshot event");
      }
      const record = payload as Record<string, unknown>;
      if (record.type !== expected || !Array.isArray(record.rows)) {
        throw failure("CLIENT.PROTOCOL_ERROR", "Invalid query WebSocket snapshot order");
      }
      validate(record.rows);
      if (!active()) return;
      if (pending.length >= MAX_PENDING_FRAMES || pendingBytes + bytes > MAX_PENDING_BYTES) {
        fail(failure("CLIENT.CONSUMER_ERROR", "Query WebSocket consumer queue exceeded its bound"));
        return;
      }
      lastDigest = frame.cursor;
      pending.push({ frame: { type: expected, rows: record.rows }, bytes });
      pendingBytes += bytes;
      wake();
    } catch (cause) {
      fail(cause instanceof Error && Object.hasOwn(cause, "code") ? cause : failure("CLIENT.PROTOCOL_ERROR", "Invalid query WebSocket response"));
    }
  };
  const onError = () => fail(failure("CLIENT.NETWORK_ERROR", "Query WebSocket connection interrupted"));
  const onClose = (event: CloseEvent) => {
    if (terminal) return;
    if (!event.wasClean || ![1000, 1001].includes(event.code)) {
      fail(failure("CLIENT.NETWORK_ERROR", "Query WebSocket closed abnormally"));
      return;
    }
    terminal = true;
    clearTimers();
    wake();
  };
  const scheduleExpiry = () => {
    const remaining = expiry - Date.now();
    if (remaining <= 0) fail(failure("WIRE.TOKEN_EXPIRED", "Query WebSocket session expired"));
    else expiryTimer = setTimeout(scheduleExpiry, Math.min(remaining, 2_147_483_647));
  };
  socket.addEventListener("open", onOpen, { once: true });
  socket.addEventListener("message", onMessage);
  socket.addEventListener("error", onError);
  socket.addEventListener("close", onClose, { once: true });
  signal.addEventListener("abort", onAbort, { once: true });
  authTimer = setTimeout(() => {
    if (!authenticated) fail(failure("CLIENT.AUTH_TIMEOUT", "Query WebSocket authentication ACK timed out"));
  }, authTimeoutMs);
  scheduleExpiry();
  try {
    while (true) {
      signal.throwIfAborted();
      if (expiry <= Date.now()) throw failure("WIRE.TOKEN_EXPIRED", "Query WebSocket session expired");
      if (hasError) throw terminalError;
      if (pending.length) {
        const item = pending.shift()!;
        pendingBytes -= item.bytes;
        yield item.frame;
        continue;
      }
      if (terminal) {
        if (lastDigest === undefined) throw failure("CLIENT.PROTOCOL_ERROR", "Query WebSocket snapshot missing");
        return;
      }
      await new Promise<void>(resolve => { notify = resolve; });
    }
  } finally {
    terminal = true;
    pending.length = 0;
    pendingBytes = 0;
    clearTimers();
    signal.removeEventListener("abort", onAbort);
    socket.removeEventListener("open", onOpen);
    socket.removeEventListener("message", onMessage);
    socket.removeEventListener("error", onError);
    socket.removeEventListener("close", onClose);
    close();
  }
}
