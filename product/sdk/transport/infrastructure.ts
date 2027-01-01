import { failure, rememberRequestId } from "./request-id.ts";
import { freezeDataTree as deepFreeze, snapshotJsonValue } from "./json-validation.ts";
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const MAX_OBJECT_BYTES = 5 * 1024 * 1024 * 1024;
const MAX_PAYLOAD_BYTES = 512 << 10;
const MAX_DLQ_ITEMS = 50;
const MAX_DLQ_PAGE_BYTES = 1 << 20;
const MAX_SSE_LINE_BYTES = 64 * 1024;
const MAX_SSE_EVENT_BYTES = 256 * 1024;
const MAX_UPLOAD_ID_LENGTH = 2048;
const QUEUE = /^[A-Za-z0-9_.-]{1,128}$/;
const MESSAGE_STATES = new Set(["READY", "CLAIMED", "ACKED", "DEAD"]);

export type ManagedSend = (route: string, body: unknown) => Promise<unknown>;

export type ObjectMethod = "PUT" | "GET" | "HEAD" | "DELETE";
export type SignedObject = Readonly<{
  id: string;
  method: ObjectMethod;
  url: string;
  headers: Readonly<Record<string, string>>;
  expiresIn: number;
}>;
export type MultipartUpload = Readonly<{ id: string; uploadId: string }>;
export type MultipartPart = Readonly<{ number: number; etag: string }>;
export type SignedPart = Readonly<{
  id: string;
  uploadId: string;
  partNumber: number;
  size: number;
  method: "PUT";
  url: string;
  headers: Readonly<Record<string, string>>;
  expiresIn: number;
}>;
export type Message = Readonly<{
  id: string;
  owner: string;
  queue: string;
  payload: unknown;
  state: "READY" | "CLAIMED" | "ACKED" | "DEAD";
  deliveries: number;
  maxDeliveries: number;
  lastError: string | null;
}>;
export type MessageLease = Readonly<{
  id: string;
  owner: string;
  queue: string;
  payload: unknown;
  deliveries: number;
  maxDeliveries: number;
  epoch: number;
  token: string;
  worker: string;
  leaseUntil: string;
}>;
export type DeadLetter = Readonly<{
  id: string;
  owner: string;
  queue: string;
  payload: unknown;
  deliveries: number;
  maxDeliveries: number;
  lastError: string | null;
  createdAt: string;
}>;
export type DeadLetterPage = Readonly<{ items: readonly DeadLetter[]; nextCursor: string | null }>;
export type SseEvent = Readonly<{ event: string; data: string; id?: string; retryMs?: number }>;

export type InfrastructureClient = Readonly<{
  objects: Readonly<{
    sign(input: { readonly method: ObjectMethod; readonly size?: number; readonly contentType?: string; readonly id?: string }): Promise<SignedObject>;
    confirm(input: { readonly id: string }): Promise<Readonly<{ id: string; size: number }>>;
    multipartStart(input: { readonly contentType: string }): Promise<MultipartUpload>;
    part(input: { readonly id: string; readonly uploadId: string; readonly partNumber: number; readonly size: number }): Promise<SignedPart>;
    complete(input: { readonly id: string; readonly uploadId: string; readonly parts: readonly MultipartPart[] }): Promise<Readonly<{ id: string; completed: true }>>;
    abort(input: { readonly id: string; readonly uploadId: string }): Promise<Readonly<{ id: string; aborted: true }>>;
  }>;
  messages: Readonly<{
    enqueue(input: { readonly queue: string; readonly key: string; readonly payload: unknown; readonly delayMs?: number; readonly ttlMs?: number; readonly maxDeliveries?: number }): Promise<Message>;
    claim(input: { readonly queue: string; readonly worker: string; readonly leaseMs?: number }): Promise<MessageLease | null>;
    ack(input: { readonly queue: string; readonly lease: MessageLease }): Promise<boolean>;
    nack(input: { readonly queue: string; readonly lease: MessageLease; readonly error?: string }): Promise<boolean>;
    dead(input: { readonly queue: string; readonly limit?: number; readonly cursor?: string }): Promise<DeadLetterPage>;
    redrive(input: { readonly queue: string; readonly id: string; readonly maxDeliveries?: number }): Promise<boolean>;
  }>;
}>;

function error(code: string, message: string): Error & { code: string } {
  return Object.assign(new Error(message), { code });
}

function badValue(): never {
  throw error("WIRE.BAD_VALUE", "인프라 요청 값이 잘못되었습니다");
}

function protocolError(response?: unknown): never {
  throw failure("CLIENT.PROTOCOL_ERROR", "인프라 응답 형식이 잘못되었습니다", response);
}

/** Parse a `text/event-stream` response incrementally with bounded line and event buffers. */
export async function* readSse(response: Response, signal?: AbortSignal): AsyncGenerator<SseEvent, void, unknown> {
  const context = {};
  if (response instanceof Response) rememberRequestId(context, response);
  const discardBody = () => {
    if (response instanceof Response && response.body && !response.body.locked) {
      void response.body.cancel().catch(() => {});
    }
  };
  if (!(response instanceof Response) || !response.ok || !response.body || !/^text\/event-stream(?:\s*;|$)/i.test(response.headers.get("content-type") ?? "")) {
    discardBody();
    protocolError(context);
  }
  if (signal?.aborted) {
    discardBody();
    throw signal.reason ?? new DOMException("SSE 읽기가 취소되었습니다", "AbortError");
  }
  const reader = response.body.getReader();
  const decoder = new TextDecoder("utf-8", { fatal: true });
  let pending = "";
  let data: string[] = [];
  let eventName = "";
  let lastEventId: string | undefined;
  let retryMs: number | undefined;
  let eventBytes = 0;

  const dispatch = (): SseEvent | undefined => {
    if (data.length === 0) {
      eventName = "";
      retryMs = undefined;
      return undefined;
    }
    const event: SseEvent = {
      event: eventName || "message",
      data: data.join("\n"),
      ...(lastEventId === undefined ? {} : { id: lastEventId }),
      ...(retryMs === undefined ? {} : { retryMs }),
    };
    data = [];
    eventName = "";
    retryMs = undefined;
    eventBytes = 0;
    return Object.freeze(event);
  };

  const parseLine = (rawLine: string): SseEvent | undefined => {
    const line = rawLine.endsWith("\r") ? rawLine.slice(0, -1) : rawLine;
    if (new TextEncoder().encode(line).byteLength > MAX_SSE_LINE_BYTES) protocolError(context);
    if (line === "") return dispatch();
    if (line.startsWith(":")) return undefined;
    const colon = line.indexOf(":");
    const field = colon < 0 ? line : line.slice(0, colon);
    const value = colon < 0 ? "" : line.slice(colon + 1).replace(/^ /, "");
    switch (field) {
      case "data": {
        eventBytes += new TextEncoder().encode(value).byteLength + (data.length === 0 ? 0 : 1);
        if (eventBytes > MAX_SSE_EVENT_BYTES) protocolError(context);
        data.push(value);
        break;
      }
      case "event": eventName = value; break;
      case "id":
        if (!value.includes("\0")) lastEventId = value;
        break;
      case "retry":
        if (/^\d+$/.test(value)) {
          const valueMs = Number(value);
          if (Number.isSafeInteger(valueMs) && valueMs <= 2_147_483_647) retryMs = valueMs;
        }
        break;
    }
    return undefined;
  };

  const drainLines = (final = false): SseEvent[] => {
    const events: SseEvent[] = [];
    while (true) {
      const lf = pending.indexOf("\n");
      const cr = pending.indexOf("\r");
      const newline = lf < 0 ? cr : cr < 0 ? lf : Math.min(lf, cr);
      if (newline < 0 || (!final && pending[newline] === "\r" && newline === pending.length - 1)) break;
      const line = pending.slice(0, newline);
      const delimiterWidth = pending[newline] === "\r" && pending[newline + 1] === "\n" ? 2 : 1;
      pending = pending.slice(newline + delimiterWidth);
      const event = parseLine(line);
      if (event) events.push(event);
    }
    if (final && pending.length > 0) {
      const event = parseLine(pending);
      if (event) events.push(event);
      pending = "";
    }
    return events;
  };

  let cancellationRequested = false;
  const cancelReader = (reason?: unknown) => {
    if (cancellationRequested) return;
    cancellationRequested = true;
    // An underlying stream may defer or reject its cancellation promise.
    // Request disposal, observe its rejection, and never hold the caller's
    // protocol result or iterator return behind that external cleanup.
    void reader.cancel(reason).catch(() => {});
  };
  const onAbort = () => cancelReader(signal?.reason);
  signal?.addEventListener("abort", onAbort, { once: true });
  try {
    while (true) {
      if (signal?.aborted) throw signal.reason ?? new DOMException("SSE 읽기가 취소되었습니다", "AbortError");
      const { value, done } = await reader.read().catch(cause => {
        // Keep transport failure semantics aligned with the bounded JSON reader.
        // Cancellation remains authoritative, and clean EOF is not an error.
        if (signal?.aborted) throw signal.reason ?? new DOMException("SSE 읽기가 취소되었습니다", "AbortError");
        if (cause instanceof TypeError) throw failure("CLIENT.NETWORK_ERROR", "SSE 응답 본문 수신 실패", context);
        throw cause;
      });
      if (signal?.aborted) throw signal.reason ?? new DOMException("SSE 읽기가 취소되었습니다", "AbortError");
      if (done) break;
      for (let offset = 0; offset < value.byteLength; offset += 16 * 1024) {
        let decoded: string;
        try {
          decoded = decoder.decode(value.subarray(offset, Math.min(value.byteLength, offset + 16 * 1024)), { stream: true });
        } catch {
          protocolError(context);
        }
        pending += decoded!;
        for (const event of drainLines()) {
          if (signal?.aborted) throw signal.reason ?? new DOMException("SSE 읽기가 취소되었습니다", "AbortError");
          yield event;
        }
        // A trailing CR is a held delimiter, not part of the line's byte budget.
        const unfinishedLine = pending.endsWith("\r") ? pending.slice(0, -1) : pending;
        if (new TextEncoder().encode(unfinishedLine).byteLength > MAX_SSE_LINE_BYTES) protocolError(context);
      }
    }
    let tail: string;
    try {
      tail = decoder.decode();
    } catch {
      protocolError(context);
    }
    pending += tail!;
    for (const event of drainLines(true)) {
      if (signal?.aborted) throw signal.reason ?? new DOMException("SSE 읽기가 취소되었습니다", "AbortError");
      yield event;
    }
    // EOF is not a frame delimiter. A disconnect may have truncated a payload;
    // never publish an unterminated event or advance its resume cursor.
  } finally {
    signal?.removeEventListener("abort", onAbort);
    cancelReader();
    reader.releaseLock();
  }
}

function plainRecord(value: unknown): value is Record<string, unknown> {
  if (value === null || typeof value !== "object" || Array.isArray(value)) return false;
  const prototype = Object.getPrototypeOf(value);
  return prototype === Object.prototype || prototype === null;
}

// Object upload admission accepts scalar data fields. Read each own field
// descriptor once, before validation or dispatch, without invoking getters.
// Optional explicit undefined remains equivalent to omission; unrelated
// properties are not sent. The scalar validators still enforce the bounds.
function objectUploadInput<T extends object>(input: T, keys: readonly (keyof T)[]): T {
  try {
    if (!plainRecord(input)) badValue();
    const snapshot = Object.create(null);
    for (const key of keys) {
      const descriptor = Object.getOwnPropertyDescriptor(input, key);
      if (!descriptor) continue;
      if (!("value" in descriptor)) badValue();
      snapshot[key] = descriptor.value;
    }
    return snapshot;
  } catch {
    badValue();
  }
}

function isUuid(value: unknown): value is string {
  return typeof value === "string" && UUID.exec(value)?.[0] === value;
}

function isBoundedText(value: unknown, max: number, allowEmpty = false): value is string {
  return typeof value === "string" && value.length <= max && new TextEncoder().encode(value).byteLength <= max && (allowEmpty || value.length > 0) && !/[\u0000-\u001f\u007f-\u009f\uD800-\uDFFF]/u.test(value);
}

// Multipart completion has a nested data array, unlike scalar upload input.
// Validate and send the same bounded dense own-data snapshot; do not invoke
// caller-defined array iteration or accessors while constructing the body.
function snapshotCompletedParts(value: unknown): MultipartPart[] {
  try {
    if (!Array.isArray(value) || Object.getPrototypeOf(value) !== Array.prototype) badValue();
    const length = Object.getOwnPropertyDescriptor(value, "length")?.value;
    if (!Number.isSafeInteger(length) || length < 1 || length > 10_000) badValue();
    const parts: MultipartPart[] = [];
    let previous = 0;
    for (let index = 0; index < length; index++) {
      const descriptor = Object.getOwnPropertyDescriptor(value, String(index));
      if (!descriptor || !("value" in descriptor)) badValue();
      const part = objectUploadInput<MultipartPart>(descriptor.value, ["number", "etag"]);
      if (!Number.isSafeInteger(part.number) || part.number <= previous || part.number > 10_000 || !isBoundedText(part.etag, 256)) badValue();
      previous = part.number;
      parts.push({ number: part.number, etag: part.etag });
    }
    return parts;
  } catch {
    badValue();
  }
}

/** The same bare type/subtype contract as the server; no MIME sniffing. */
export function validContentType(value: unknown): value is string {
  return typeof value === "string" && value.length <= 127 && /^[A-Za-z0-9.+-]+\/[A-Za-z0-9.+-]+$/.exec(value)?.[0] === value;
}

function validateObjectUrl(value: unknown, response: unknown): asserts value is string {
  if (typeof value !== "string" || value.length > 8192 || /[\u0000-\u0020\u007f-\u009f\uD800-\uDFFF]/u.test(value)) protocolError(response);
  // Preserve the signed URL bytes; never repair a malformed authority or fragment.
  if (value.includes("\\") || value.includes("#") || value.startsWith("//")) protocolError(response);
  const relative = value.startsWith("/");
  if (!relative) {
    if (!/^https:\/\//i.test(value)) protocolError(response);
    const authority = value.slice(8).split(/[/?#]/, 1)[0] ?? "";
    if (!authority || authority.includes("@")) protocolError(response);
  }
  try {
    const url = relative ? new URL(value, "https://managed.invalid") : new URL(value);
    if (url.protocol !== "https:" || (relative && url.origin !== "https://managed.invalid") || !url.hostname || url.username || url.password || url.hash) protocolError(response);
  } catch {
    protocolError(response);
  }
}

const FORBIDDEN_SIGNED_HEADERS = new Set(["authorization", "proxy-authorization", "cookie"]);

function validateHeaders(value: unknown, response: unknown): Readonly<Record<string, string>> {
  if (value === undefined) return Object.freeze({});
  if (!plainRecord(value) || Object.keys(value).length > 32) protocolError(response);
  const headers: Record<string, string> = {};
  const seen = new Set<string>();
  for (const [name, header] of Object.entries(value)) {
    if (/^[!#$%&'*+.^_`|~0-9A-Za-z-]{1,128}$/.exec(name)?.[0] !== name || typeof header !== "string" || header.length > 4096 || /[\r\n\0\uD800-\uDFFF]/u.test(header)) protocolError(response);
    // A signed-request header list may carry content metadata, never credentials.
    const lower = name.toLowerCase();
    if (FORBIDDEN_SIGNED_HEADERS.has(lower) || seen.has(lower) || lower === "__proto__") protocolError(response);
    seen.add(lower);
    headers[lower] = header;
  }
  return Object.freeze(headers);
}

function snapshotJson(value: unknown, maxBytes: number, receipt = false, response?: unknown): unknown {
  try {
    return snapshotJsonValue(value, maxBytes);
  } catch {
    return receipt ? protocolError(response) : badValue();
  }
}

function validateQueue(value: unknown): asserts value is string {
  if (typeof value !== "string" || QUEUE.exec(value)?.[0] !== value) badValue();
}

function validateLease(value: unknown, queue: string, response?: unknown, input = false): MessageLease {
  if (!plainRecord(value) || !isUuid(value.id) || !isBoundedText(value.owner, 512) || value.queue !== queue ||
      !isBoundedText(value.queue, 128) || !Number.isSafeInteger(value.deliveries) || (value.deliveries as number) < 1 ||
      !Number.isSafeInteger(value.max_deliveries) || (value.max_deliveries as number) < 1 || (value.max_deliveries as number) > 100 ||
      (value.deliveries as number) > (value.max_deliveries as number) ||
      !Number.isSafeInteger(value.epoch) || (value.epoch as number) < 1 || !isUuid(value.token) || !isBoundedText(value.worker, 256) ||
      !isBoundedText(value.lease_until, 64) || !Number.isFinite(Date.parse(value.lease_until))) return input ? badValue() : protocolError(response);
  const payload = snapshotJson(value.payload, MAX_PAYLOAD_BYTES, !input, response);
  return deepFreeze({
    id: value.id.toLowerCase(), owner: value.owner, queue: value.queue, payload,
    deliveries: value.deliveries as number, maxDeliveries: value.max_deliveries as number,
    epoch: value.epoch as number, token: value.token.toLowerCase(), worker: value.worker, leaseUntil: value.lease_until,
  });
}

function leaseToWire(lease: MessageLease): Record<string, unknown> {
  return {
    id: lease.id,
    owner: lease.owner,
    queue: lease.queue,
    payload: snapshotJson(lease.payload, MAX_PAYLOAD_BYTES),
    deliveries: lease.deliveries,
    max_deliveries: lease.maxDeliveries,
    epoch: lease.epoch,
    token: lease.token,
    worker: lease.worker,
    lease_until: lease.leaseUntil,
  };
}

function normalizeMessage(value: unknown, queue: string, response: unknown): Message {
  if (!plainRecord(value) || !isUuid(value.id) || !isBoundedText(value.owner, 512) || value.queue !== queue ||
      !MESSAGE_STATES.has(value.state as string) || !Number.isSafeInteger(value.deliveries) || (value.deliveries as number) < 0 ||
      !Number.isSafeInteger(value.max_deliveries) || (value.max_deliveries as number) < 1 || (value.max_deliveries as number) > 100 ||
      (value.deliveries as number) > (value.max_deliveries as number) ||
      !(value.last_error === null || isBoundedText(value.last_error, 512))) protocolError(response);
  const payload = snapshotJson(value.payload, MAX_PAYLOAD_BYTES, true, response);
  return deepFreeze({
    id: value.id.toLowerCase(), owner: value.owner, queue, payload, state: value.state as Message["state"],
    deliveries: value.deliveries as number, maxDeliveries: value.max_deliveries as number,
    lastError: value.last_error as string | null,
  });
}

function normalizeDeadLetter(value: unknown, queue: string, response: unknown): DeadLetter {
  if (!plainRecord(value) || !isUuid(value.id) || !isBoundedText(value.owner, 512) || value.queue !== queue ||
      !Number.isSafeInteger(value.deliveries) || (value.deliveries as number) < 1 || !Number.isSafeInteger(value.max_deliveries) ||
      (value.max_deliveries as number) < 1 || (value.max_deliveries as number) > 100 ||
      !(value.last_error === null || isBoundedText(value.last_error, 512)) || !isBoundedText(value.created_at, 64) || !Number.isFinite(Date.parse(value.created_at))) protocolError(response);
  return deepFreeze({
    id: value.id.toLowerCase(), owner: value.owner, queue, payload: snapshotJson(value.payload, MAX_PAYLOAD_BYTES, true, response),
    deliveries: value.deliveries as number, maxDeliveries: value.max_deliveries as number,
    lastError: value.last_error as string | null, createdAt: value.created_at,
  });
}

/** Create object-storage and messaging helpers over the authenticated managed transport. */
export function createInfrastructureClient(send: ManagedSend, fingerprint: string): InfrastructureClient {
  if (typeof send !== "function" || typeof fingerprint !== "string" || /^[a-f0-9]{64}$/.exec(fingerprint)?.[0] !== fingerprint) {
    throw error("CLIENT.PROTOCOL_ERROR", "인프라 클라이언트 계약 지문 또는 transport가 잘못되었습니다");
  }

  async function call(route: string, body: unknown): Promise<Record<string, unknown>> {
    const value = await send(route, body);
    if (!plainRecord(value)) protocolError();
    if (value.ok === false && typeof value.code === "string") {
      throw failure(value.code, typeof value.msg === "string" ? value.msg : value.code, value);
    }
    if (value.ok !== true) protocolError(value);
    if (value.contractFingerprint !== fingerprint) throw failure("WIRE.CONTRACT_MISMATCH", "서버와 생성 계약이 다릅니다", value);
    return value;
  }

  const objects = {
    async confirm(input: { readonly id: string }): Promise<Readonly<{ id: string; size: number }>> {
      input = objectUploadInput(input, ["id"]);
      if (!isUuid(input.id)) badValue();
      const id = input.id.toLowerCase();
      const response = await call("/objects/confirm", { id });
      if (response.id !== id || !Number.isSafeInteger(response.size) || (response.size as number) < 0) protocolError(response);
      return deepFreeze({ id, size: response.size as number });
    },
    async sign(input: { readonly method: ObjectMethod; readonly size?: number; readonly contentType?: string; readonly id?: string }): Promise<SignedObject> {
      input = objectUploadInput(input, ["method", "size", "contentType", "id"]);
      if (!input || !["PUT", "GET", "HEAD", "DELETE"].includes(input.method)) badValue();
      if (input.method === "PUT") {
        if (!Number.isSafeInteger(input.size) || (input.size as number) < 0 || (input.size as number) > MAX_OBJECT_BYTES || !validContentType(input.contentType)) badValue();
        if (input.id !== undefined && !isUuid(input.id)) badValue();
      } else if (!isUuid(input.id) || input.size !== undefined || input.contentType !== undefined) badValue();
      const body = {
        method: input.method,
        ...(input.size === undefined ? {} : { size: input.size }),
        ...(input.contentType === undefined ? {} : { contentType: input.contentType }),
        ...(input.id === undefined ? {} : { id: input.id.toLowerCase() }),
      };
      const response = await call("/objects/sign", body);
      if (!isUuid(response.id) || response.id.toLowerCase() !== (body.id ?? response.id.toLowerCase()) || response.method !== body.method ||
          !Number.isSafeInteger(response.expiresIn) || (response.expiresIn as number) < 1 || (response.expiresIn as number) > 604800) protocolError(response);
      validateObjectUrl(response.url, response);
      const headers = validateHeaders(response.headers, response);
      if (body.method === "PUT" && (headers["content-length"] !== String(body.size) || headers["content-type"] !== body.contentType)) protocolError(response);
      return deepFreeze({ id: response.id.toLowerCase(), method: body.method, url: response.url, headers, expiresIn: response.expiresIn as number });
    },

    async multipartStart(input: { readonly contentType: string }): Promise<MultipartUpload> {
      input = objectUploadInput(input, ["contentType"]);
      if (!input || !validContentType(input.contentType)) badValue();
      const response = await call("/objects/multipart/start", { contentType: input.contentType });
      if (!isUuid(response.id) || !isBoundedText(response.uploadId, MAX_UPLOAD_ID_LENGTH)) protocolError(response);
      return deepFreeze({ id: response.id.toLowerCase(), uploadId: response.uploadId });
    },

    async part(input: { readonly id: string; readonly uploadId: string; readonly partNumber: number; readonly size: number }): Promise<SignedPart> {
      input = objectUploadInput(input, ["id", "uploadId", "partNumber", "size"]);
      if (!input || !isUuid(input.id) || !isBoundedText(input.uploadId, MAX_UPLOAD_ID_LENGTH) ||
          !Number.isSafeInteger(input.partNumber) || input.partNumber < 1 || input.partNumber > 10_000 ||
          !Number.isSafeInteger(input.size) || input.size < 1 || input.size > MAX_OBJECT_BYTES) badValue();
      const id = input.id.toLowerCase();
      const body = { id, uploadId: input.uploadId, partNumber: input.partNumber, size: input.size };
      const response = await call("/objects/multipart/part", body);
      if (!isUuid(response.id) || response.id.toLowerCase() !== id || response.partNumber !== body.partNumber || response.method !== "PUT") protocolError(response);
      validateObjectUrl(response.url, response);
      const headers = validateHeaders(response.headers, response);
      if (headers["content-length"] !== String(body.size)) protocolError(response);
      const expiresIn = response.expiresIn;
      if (!Number.isSafeInteger(expiresIn) || (expiresIn as number) < 1 || (expiresIn as number) > 604800) protocolError(response);
      return deepFreeze({ ...body, method: "PUT", url: response.url, headers, expiresIn: expiresIn as number });
    },

    async complete(input: { readonly id: string; readonly uploadId: string; readonly parts: readonly MultipartPart[] }): Promise<Readonly<{ id: string; completed: true }>> {
      input = objectUploadInput(input, ["id", "uploadId", "parts"]);
      if (!isUuid(input.id) || !isBoundedText(input.uploadId, MAX_UPLOAD_ID_LENGTH)) badValue();
      const parts = snapshotCompletedParts(input.parts);
      const id = input.id.toLowerCase();
      const response = await call("/objects/multipart/complete", { id, uploadId: input.uploadId, parts });
      if (!isUuid(response.id) || response.id.toLowerCase() !== id || response.completed !== true) protocolError(response);
      return deepFreeze({ id, completed: true as const });
    },

    async abort(input: { readonly id: string; readonly uploadId: string }): Promise<Readonly<{ id: string; aborted: true }>> {
      input = objectUploadInput(input, ["id", "uploadId"]);
      if (!isUuid(input.id) || !isBoundedText(input.uploadId, MAX_UPLOAD_ID_LENGTH)) badValue();
      const id = input.id.toLowerCase();
      const response = await call("/objects/multipart/abort", { id, uploadId: input.uploadId });
      if (!isUuid(response.id) || response.id.toLowerCase() !== id) protocolError(response);
      return deepFreeze({ id, aborted: true as const });
    },
  };

  const messages = {
    async enqueue(input: { readonly queue: string; readonly key: string; readonly payload: unknown; readonly delayMs?: number; readonly ttlMs?: number; readonly maxDeliveries?: number }): Promise<Message> {
      if (!input) badValue();
      // Keep structural readonly inputs (including computed properties), but
      // admit and send the same single observation of each known input.
      const queue = input.queue;
      validateQueue(queue);
      const key = input.key;
      if (!isBoundedText(key, 256)) badValue();
      const delayMs = input.delayMs;
      if (delayMs !== undefined && (!Number.isSafeInteger(delayMs) || delayMs < 0 || delayMs > 86_400_000)) badValue();
      const ttlMs = input.ttlMs;
      if (ttlMs !== undefined && (!Number.isSafeInteger(ttlMs) || ttlMs < 1 || ttlMs > 86_400_000)) badValue();
      const maxDeliveries = input.maxDeliveries;
      if (maxDeliveries !== undefined && (!Number.isSafeInteger(maxDeliveries) || maxDeliveries < 1 || maxDeliveries > 100)) badValue();
      const payload = snapshotJson(input.payload, MAX_PAYLOAD_BYTES);
      const body = {
        queue, key, payload,
        ...(delayMs === undefined ? {} : { delayMs }),
        ...(ttlMs === undefined ? {} : { ttlMs }),
        ...(maxDeliveries === undefined ? {} : { maxDeliveries }),
      };
      const response = await call("/messages/enqueue", body);
      return normalizeMessage(response.message, body.queue, response);
    },

    async claim(input: { readonly queue: string; readonly worker: string; readonly leaseMs?: number }): Promise<MessageLease | null> {
      if (!input) badValue();
      const queue = input.queue;
      validateQueue(queue);
      const worker = input.worker;
      if (!isBoundedText(worker, 256)) badValue();
      const leaseMs = input.leaseMs;
      if (leaseMs !== undefined && (!Number.isSafeInteger(leaseMs) || leaseMs < 100 || leaseMs > 300_000)) badValue();
      const body = { queue, worker, ...(leaseMs === undefined ? {} : { leaseMs }) };
      const response = await call("/messages/claim", body);
      if (response.lease === null) return null;
      const lease = validateLease(response.lease, body.queue, response);
      if (lease.worker !== body.worker) protocolError(response);
      return lease;
    },

    async ack(input: { readonly queue: string; readonly lease: MessageLease }): Promise<boolean> {
      if (!input) badValue();
      const queue = input.queue;
      validateQueue(queue);
      const rawLease = input.lease;
      if (!plainRecord(rawLease)) badValue();
      const lease = validateLease(leaseToWire(rawLease), queue, undefined, true);
      const response = await call("/messages/ack", { queue, lease: leaseToWire(lease) });
      if (typeof response.acknowledged !== "boolean") protocolError(response);
      return response.acknowledged;
    },

    async nack(input: { readonly queue: string; readonly lease: MessageLease; readonly error?: string }): Promise<boolean> {
      if (!input) badValue();
      const queue = input.queue;
      validateQueue(queue);
      const error = input.error;
      if (error !== undefined && !isBoundedText(error, 512)) badValue();
      const rawLease = input.lease;
      if (!plainRecord(rawLease)) badValue();
      const lease = validateLease(leaseToWire(rawLease), queue, undefined, true);
      const response = await call("/messages/nack", { queue, lease: leaseToWire(lease), ...(error === undefined ? {} : { error }) });
      if (typeof response.released !== "boolean") protocolError(response);
      return response.released;
    },

    async dead(input: { readonly queue: string; readonly limit?: number; readonly cursor?: string }): Promise<DeadLetterPage> {
      if (!input) badValue();
      const queue = input.queue;
      validateQueue(queue);
      const requestedLimit = input.limit;
      // Only omission uses the default; an explicit non-integer value is invalid.
      const limit = requestedLimit === undefined ? MAX_DLQ_ITEMS : requestedLimit;
      if (!Number.isSafeInteger(limit) || limit < 1 || limit > MAX_DLQ_ITEMS) badValue();
      const cursor = input.cursor;
      if (cursor !== undefined && !isUuid(cursor)) badValue();
      const body = { queue, limit, ...(cursor === undefined ? {} : { after: cursor.toLowerCase() }) };
      const response = await call("/messages/dead", body);
      if (!Array.isArray(response.items) || response.items.length > limit || !(response.next_cursor === null || isUuid(response.next_cursor))) protocolError(response);
      const items = response.items.map(item => normalizeDeadLetter(item, body.queue, response));
      let previous = body.after ?? "";
      for (const item of items) {
        if (item.id <= previous) protocolError(response);
        previous = item.id;
      }
      if (response.next_cursor !== null && (items.length === 0 || response.next_cursor.toLowerCase() !== previous)) protocolError(response);
      const bytes = new TextEncoder().encode(JSON.stringify(items)).byteLength;
      if (items.length > MAX_DLQ_ITEMS || bytes > MAX_DLQ_PAGE_BYTES) protocolError(response);
      return deepFreeze({ items, nextCursor: response.next_cursor === null ? null : response.next_cursor.toLowerCase() });
    },

    async redrive(input: { readonly queue: string; readonly id: string; readonly maxDeliveries?: number }): Promise<boolean> {
      if (!input) badValue();
      const queue = input.queue;
      validateQueue(queue);
      const id = input.id;
      if (!isUuid(id)) badValue();
      const maxDeliveries = input.maxDeliveries;
      if (maxDeliveries !== undefined && (!Number.isSafeInteger(maxDeliveries) || maxDeliveries < 1 || maxDeliveries > 100)) badValue();
      const response = await call("/messages/redrive", { queue, id: id.toLowerCase(), ...(maxDeliveries === undefined ? {} : { maxDeliveries }) });
      if (typeof response.redriven !== "boolean") protocolError(response);
      return response.redriven;
    },
  };

  return Object.freeze({ objects: Object.freeze(objects), messages: Object.freeze(messages) });
}
