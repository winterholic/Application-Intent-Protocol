import { isCachePreservingJobState, isIdWire, validateRecord, validRequestKey } from "./transport.ts";
import { failure, retryOf } from "./request-id.ts";
import { validContentType } from "./infrastructure.ts";
import { encodeRequestJson, freezeDataTree, snapshotJsonValue } from "./json-validation.ts";
import type { DeepReadonly, ExtensionContractShape, IdWireKind, OperationDescriptors, ScalarDescriptor } from "../engine/generic.ts";

export type JobsTransport = (route: string, body: unknown, signal?: AbortSignal) => Promise<unknown>;
export type JobsBinding<O extends ExtensionContractShape<O>> = {
  readonly fingerprint: string;
  readonly idWire: IdWireKind;
  readonly operations: OperationDescriptors<O>;
};
export type JobStatus = "QUEUED" | "RUNNING" | "CANCEL_REQUESTED" | "SUCCEEDED" | "FAILED" | "CANCELLED";
export type EnqueueOptions = { readonly key: string; readonly delayMs?: number };
/**
 * The business reason an extension gave with `ctx.reject(code, message)`. Present on a `FAILED` receipt whose `error` is
 * `WIRE.EXTENSION_REJECTED` and only while the server keeps the result (it is removed with the payloads). `appCode` is the
 * extension's own code (`[A-Z][A-Z0-9_]*`, at most 48 bytes); `message` is at most 200 characters the author meant the caller to read.
 * Any other failure of a job is a platform code in `error` and carries no reason.
 */
export type JobRejection = DeepReadonly<{ appCode: string; message: string }>;
/** One undo step of a workflow's compensation. `PENDING` also covers a step waiting for its turn; `RUNNING` is its compensating job. */
export type JobCompensationStepState = "PENDING" | "RUNNING" | "SUCCEEDED" | "FAILED" | "UNKNOWN" | "SKIPPED" | "WAIVED";
/**
 * `job` is the compensating job (null until one exists). `error` (only on `FAILED`) is the failure code. `unknown` (only on
 * `UNKNOWN`) says whose outcome is unknown: the forward `"step"` or the `"compensation"` job itself. `reason` (only on `SKIPPED`)
 * says why nothing was undone (`when_false`, `step_failed`, `step_cancelled`, `not_reached`, `settled_not_applied`).
 * Codes and ids only: never an input or an output.
 */
export type JobCompensationStep = DeepReadonly<{
  step: string;
  state: JobCompensationStepState;
  job: string | null;
  error?: string | null;
  unknown?: "step" | "compensation";
  reason?: string | null;
}>;
/**
 * The undo (saga compensation) of a workflow that ended without success, reported beside the workflow's own unchanged `status`
 * and `error`. Only on a `FAILED` or `CANCELLED` workflow that declares compensation, and only to its owner. `steps` are in
 * execution order (reverse declaration). `HALTED` means an operator must act (`aip service jobs compensation`): `reason`
 * `UNKNOWN` (an outcome nobody observed, code `WIRE.EFFECT_UNKNOWN`), `FAILED` (an undo failed, code `WIRE.COMPENSATION_FAILED`)
 * or `HELD` (the owner's principal can no longer authorize the undo, code `WIRE.UNAUTHENTICATED`).
 */
export type JobCompensation = DeepReadonly<{
  state: "RUNNING" | "HALTED" | "COMPLETED";
  reason?: "UNKNOWN" | "FAILED" | "HELD";
  code?: "WIRE.EFFECT_UNKNOWN" | "WIRE.COMPENSATION_FAILED" | "WIRE.UNAUTHENTICATED";
  steps: readonly JobCompensationStep[];
}>;
export type JobReceipt = DeepReadonly<{ id: string; status: JobStatus; error?: string; rejection?: JobRejection; compensation?: JobCompensation }>;
/** What a workflow signal returned: `replayed` is true when the same key and payload had already been accepted. */
export type SignalReceipt = DeepReadonly<{ accepted: true; replayed: boolean }>;
export type SignalPayload = Readonly<Record<string, string | number | boolean | null>>;
export type JobResult<O extends ExtensionContractShape<O>, K extends keyof O> = DeepReadonly<O[K]["output"]>;
export type EventPage = DeepReadonly<{
  events: readonly { cursor: string; payload: unknown }[];
  cursor: string;
}>;
export type JobEvent = DeepReadonly<{ cursor: string; payload: unknown }>;
export type EventWatchOptions = { readonly after?: string; readonly signal?: AbortSignal; readonly intervalMs?: number };
/** A principal's own link to an external OAuth provider (HTTP-06). Never carries a token. */
export type OAuthLink = DeepReadonly<{ provider: string; scopes: readonly string[]; expiresAt: number; needsReauthorization: boolean }>;
export type OAuthBegin = DeepReadonly<{ authorizeUrl: string; expiresInSeconds: number }>;
export type OAuthUnlink = DeepReadonly<{ unlinked: boolean; revoked: boolean | null }>;
export type FileMetadata = DeepReadonly<{ id: string; bucket: string; name: string; mediaType: string; size: number }>;
/** Metadata is immutable; each download owns a fresh native byte buffer for the caller. */
export type RetrievedFile = Readonly<{ id: string; bucket: string; name: string; mediaType: string; size: number; bytes: Uint8Array }>;
type JobRun = { id: string; state?: JobStatus; status?: JobStatus; operation: string; attempt: number; error?: string | null; rejection?: { appCode: string; message: string }; compensation?: JobCompensation };

const MAX_FILE_BYTES = 768 * 1024 - 1024;
const JOB_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
const JOB_STATUSES = new Set<JobStatus>(["QUEUED", "RUNNING", "CANCEL_REQUESTED", "SUCCEEDED", "FAILED", "CANCELLED"]);
const RETRYABLE_EVENT_ERRORS = new Set(["WIRE.DB_UNAVAILABLE", "WIRE.REQUEST_TIMEOUT", "WIRE.COMMIT_UNKNOWN", "WIRE.WORKER_BUSY", "WIRE.INTERNAL", "CLIENT.OFFLINE", "CLIENT.NETWORK_ERROR", "CLIENT.SERVICE_UNAVAILABLE"]);

function error(code: string, message = code): Error & { code: string } {
  return Object.assign(new Error(message), { code });
}

function wait(ms: number, signal?: AbortSignal, scope?: AbortSignal): Promise<boolean> {
  if (signal?.aborted || scope?.aborted) return Promise.resolve(false);
  return new Promise(resolve => {
    const finish = () => {
      clearTimeout(timer);
      signal?.removeEventListener("abort", onAbort);
      scope?.removeEventListener("abort", onAbort);
      resolve(!signal?.aborted && !scope?.aborted);
    };
    const onAbort = () => finish();
    const timer = setTimeout(finish, ms);
    signal?.addEventListener("abort", onAbort, { once: true });
    scope?.addEventListener("abort", onAbort, { once: true });
  });
}

function retryableEventError(value: unknown): boolean {
  if (!value || typeof value !== "object") return false;
  const candidate = value as { code?: unknown; name?: unknown };
  if (candidate.name === "AbortError") return false;
  const guidance = retryOf(value);
  // Explicit stop/reauthentication guidance overrides the legacy allowlist.
  // `later` alone does not authorize retrying an unknown or terminal code.
  if (guidance !== undefined && guidance !== "later") return false;
  if (typeof candidate.code === "string") return RETRYABLE_EVENT_ERRORS.has(candidate.code);
  return value instanceof TypeError;
}

function deepFreeze<T>(value: T): DeepReadonly<T> {
  return freezeDataTree(value) as DeepReadonly<T>;
}

function validateJobRecord(value: unknown, fields: Readonly<Record<string, ScalarDescriptor>>, wire: IdWireKind, code: string): asserts value is Record<string, unknown> {
  // Retain the durable descriptor's mandatory nullable metadata while sharing the
  // scalar semantics with synchronous operations and extensions.
  if (!fields || typeof fields !== "object" || Array.isArray(fields) ||
      !Object.values(fields).every(d => d && typeof d.nullable === "boolean")) {
    throw error(code, "operation descriptor 형식이 잘못되었습니다");
  }
  validateRecord(value, fields, wire, code);
}

// Check the original JSON domain before cloning: structuredClone can erase
// class identity and symbol-keyed fields, or throw a raw DataCloneError.
function snapshotJobValue(value: unknown, code: string, response?: unknown): unknown {
  try {
    return snapshotJsonValue(value, Number.MAX_SAFE_INTEGER);
  } catch {
    throw failure(code, "job JSON 값이 잘못되었습니다", response);
  }
}

// Snapshot the receipt's own data field before validating or reading it again.
function snapshotReceiptField(response: Record<string, unknown>, key: string): unknown {
  const descriptor = Object.getOwnPropertyDescriptor(response, key);
  if (!descriptor || !descriptor.enumerable || !("value" in descriptor)) {
    throw failure("CLIENT.PROTOCOL_ERROR", "job 응답 데이터가 잘못되었습니다", response);
  }
  return snapshotJobValue(descriptor.value, "CLIENT.PROTOCOL_ERROR", response);
}

function snapshotOptions<T>(value: T): T {
  try {
    if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error("invalid options");
    return JSON.parse(encodeRequestJson(value)) as T;
  } catch {
    throw error("WIRE.BAD_VALUE", "job options 형식이 잘못되었습니다");
  }
}

// The cancellation signal is a live capability, not JSON. Snapshot its
// reference together with the plain options without invoking caller accessors.
function snapshotPollingOptions<T>(value: T, keys: readonly string[]): T {
  try {
    if (!value || typeof value !== "object" || Array.isArray(value) ||
        ![null, Object.prototype].includes(Object.getPrototypeOf(value)) ||
        Object.getOwnPropertySymbols(value).length !== 0) throw new Error("invalid options");
    const descriptors = Object.getOwnPropertyDescriptors(value);
    const snapshot: Record<string, unknown> = Object.create(null);
    for (const [key, descriptor] of Object.entries(descriptors)) {
      if (!descriptor.enumerable) continue;
      if (!("value" in descriptor)) throw new Error("invalid accessor");
      if (keys.includes(key)) snapshot[key] = descriptor.value;
    }
    // Brand-check the native capability without invoking an accessor supplied
    // by the options object. Undefined means absent; null is not a signal.
    if (snapshot.signal !== undefined) {
      Object.getOwnPropertyDescriptor(AbortSignal.prototype, "aborted")!.get!.call(snapshot.signal);
    }
    return snapshot as T;
  } catch {
    throw error("WIRE.BAD_VALUE", "polling options 형식이 잘못되었습니다");
  }
}

// Each observation owns its abort listener. Racing every poll against a
// single unresolved promise retains all previous reactions until cancellation.
async function observeWithAbort<T>(signal: AbortSignal, observe: () => Promise<T>): Promise<T> {
  signal.throwIfAborted();
  let rejectAbort: (() => void) | undefined;
  try {
    const cancelled = new Promise<never>((_, reject) => {
      rejectAbort = () => reject(signal.reason);
      signal.addEventListener("abort", rejectAbort, { once: true });
    });
    const result = await Promise.race([cancelled, observe()]);
    signal.throwIfAborted();
    return result;
  } finally {
    if (rejectAbort) signal.removeEventListener("abort", rejectAbort);
  }
}

function receiptData(response: Record<string, unknown>, key: string): unknown {
  const descriptor = Object.getOwnPropertyDescriptor(response, key);
  return descriptor && descriptor.enumerable && "value" in descriptor ? descriptor.value : undefined;
}

function contractResponse<T extends Record<string, unknown>>(value: unknown, fingerprint: string): T {
  if (!value || typeof value !== "object" || Array.isArray(value)) throw error("CLIENT.PROTOCOL_ERROR", "jobs 응답 형식이 잘못되었습니다");
  const response = value as Record<string, unknown>;
  const ok = receiptData(response, "ok");
  const code = receiptData(response, "code");
  if (ok === false && typeof code === "string") {
    const message = receiptData(response, "msg");
    throw failure(code, typeof message === "string" ? message : code, response);
  }
  if (ok !== true) throw failure("CLIENT.PROTOCOL_ERROR", "jobs 응답 형식이 잘못되었습니다", response);
  if (receiptData(response, "contractFingerprint") !== fingerprint) throw failure("WIRE.CONTRACT_MISMATCH", "서버와 생성 계약이 다릅니다", response);
  return response as T;
}

function validJobId(value: unknown): value is string {
  return typeof value === "string" && JOB_ID.exec(value)?.[0] === value;
}

function validEventStream(value: unknown): value is string {
  return typeof value === "string" && /^[A-Za-z][A-Za-z0-9_.-]{0,127}$/.exec(value)?.[0] === value;
}

function validOAuthProvider(value: unknown): value is string {
  return typeof value === "string" && /^[A-Za-z0-9_-]{1,64}$/.test(value);
}

/** `state` is 32 random bytes in unpadded base64url. */
function validOAuthState(value: unknown): value is string {
  return typeof value === "string" && /^[A-Za-z0-9_-]{43}$/.test(value);
}

function validOAuthCode(value: unknown): value is string {
  return typeof value === "string" && /^[\x21-\x7e]{1,2048}$/.test(value);
}

function oauthLink(value: unknown, response: Record<string, unknown>, expectedProvider?: string): OAuthLink {
  const link = value as Record<string, unknown> | null;
  if (!link || typeof link !== "object" || Array.isArray(link) || Object.keys(link).sort().join() !== "expiresAt,needsReauthorization,provider,scopes"
    || !validOAuthProvider(link.provider) || (expectedProvider !== undefined && link.provider !== expectedProvider)
    || !Number.isSafeInteger(link.expiresAt) || typeof link.needsReauthorization !== "boolean"
    || !Array.isArray(link.scopes) || link.scopes.length > 32 || !link.scopes.every(scope => typeof scope === "string" && scope.length <= 128)) {
    throw failure("CLIENT.PROTOCOL_ERROR", "OAuth 연결 응답이 잘못되었습니다", response);
  }
  return deepFreeze(link) as OAuthLink;
}

function validEventCursor(value: unknown): value is string {
  if (typeof value !== "string" || value.length > 1024) return false;
  for (const ch of value) {
    const cp = ch.codePointAt(0)!;
    if (cp >= 0xd800 && cp <= 0xdfff) return false;
  }
  return true;
}

function validateStatus(value: unknown, response: unknown): asserts value is JobRun {
  if (!value || typeof value !== "object" || Array.isArray(value)) throw failure("CLIENT.PROTOCOL_ERROR", "job 상태 응답이 잘못되었습니다", response);
  const job = value as Record<string, unknown>;
  const status = job.status ?? job.state;
  if (!validJobId(job.id) || typeof status !== "string" || !JOB_STATUSES.has(status as JobStatus) ||
      (job.state !== undefined && job.status !== undefined && job.state !== job.status) ||
      !validText(job.operation) || !job.operation.trim() ||
      (job.error != null && (!validText(job.error, 256) || !job.error.trim())) ||
      (status === "SUCCEEDED" && job.error != null) ||
      !Number.isSafeInteger(job.attempt) || (job.attempt as number) < 0 ||
      (job.rejection !== undefined && !(status === "FAILED" && job.error === "WIRE.EXTENSION_REJECTED" && validRejection(job.rejection))) ||
      (job.compensation !== undefined && !((status === "FAILED" || status === "CANCELLED") && validCompensation(job.compensation)))) {
    throw failure("CLIENT.PROTOCOL_ERROR", "job 상태 응답이 잘못되었습니다", response);
  }
}

/** The limits the server applies before it stores a reason (`valid_app_code`, `valid_reject_message`), checked again on receipt. */
function validRejection(value: unknown): value is { appCode: string; message: string } {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const keys = Object.keys(value);
  const { appCode, message } = value as Record<string, unknown>;
  return keys.length === 2 && keys.includes("appCode") && keys.includes("message") &&
    typeof appCode === "string" && appCode.length <= 48 && /^[A-Z][A-Z0-9_]*$/.test(appCode) &&
    typeof message === "string" && message.trim().length > 0 && [...message].length <= 200 &&
    !/[\p{Cc}\u00AD\u061C\u180E\u200B-\u200F\u2028-\u202E\u2060-\u206F\uFEFF\u{E0000}-\u{E007F}]/u.test(message) && validEventCursor(message);
}

const COMPENSATION_STATES = new Set(["RUNNING", "HALTED", "COMPLETED"]);
const COMPENSATION_HALTS: Readonly<Record<string, string>> = { UNKNOWN: "WIRE.EFFECT_UNKNOWN", FAILED: "WIRE.COMPENSATION_FAILED", HELD: "WIRE.UNAUTHENTICATED" };
const COMPENSATION_STEP_STATES = new Set<string>(["PENDING", "RUNNING", "SUCCEEDED", "FAILED", "UNKNOWN", "SKIPPED", "WAIVED"]);
const COMPENSATION_DONE = new Set<string>(["SUCCEEDED", "SKIPPED", "WAIVED"]);
const COMPENSATION_STEP_KEYS = new Set(["step", "state", "job", "error", "unknown", "reason"]);
const MAX_COMPENSATION_STEPS = 256;

function plainKeys(value: unknown, allowed: ReadonlySet<string>): value is Record<string, unknown> {
  if (!value || typeof value !== "object" || Array.isArray(value) || Object.getPrototypeOf(value) !== Object.prototype) return false;
  return Object.keys(value).every(key => allowed.has(key));
}

/** Only known keys and states, ids and codes; the server sends nothing else, so anything else is a protocol error. */
function validCompensationStep(value: unknown): value is Record<string, unknown> {
  if (!plainKeys(value, COMPENSATION_STEP_KEYS)) return false;
  const { step, state, job, error, unknown, reason } = value;
  return validText(step, 128) && typeof state === "string" && COMPENSATION_STEP_STATES.has(state) &&
    (job === null || validJobId(job)) &&
    (error === undefined || (state === "FAILED" && (error === null || validText(error, 256)))) &&
    (state !== "UNKNOWN" || unknown === "step" || unknown === "compensation") &&
    (unknown === undefined || state === "UNKNOWN") &&
    (reason === undefined || (state === "SKIPPED" && (reason === null || validText(reason, 256))));
}

function validCompensation(value: unknown): value is JobCompensation {
  if (!plainKeys(value, new Set(["state", "reason", "code", "steps"]))) return false;
  const { state, reason, code, steps } = value;
  if (typeof state !== "string" || !COMPENSATION_STATES.has(state) || !Array.isArray(steps) || steps.length > MAX_COMPENSATION_STEPS) return false;
  // A halt names its reason and the code that goes with it; a run that is not halted names neither.
  if (state === "HALTED" ? typeof reason !== "string" || COMPENSATION_HALTS[reason] !== code : reason !== undefined || code !== undefined) return false;
  if (!steps.every(validCompensationStep)) return false;
  const names = (steps as { step: string }[]).map(step => step.step);
  if (new Set(names).size !== names.length) return false;
  return state !== "COMPLETED" || (steps as { state: string }[]).every(step => COMPENSATION_DONE.has(step.state));
}

function receiptCompensation(value: JobCompensation): JobCompensation {
  return {
    state: value.state,
    ...(value.reason !== undefined ? { reason: value.reason } : {}),
    ...(value.code !== undefined ? { code: value.code } : {}),
    steps: value.steps.map(step => ({
      step: step.step,
      state: step.state,
      job: step.job,
      ...(step.error !== undefined ? { error: step.error } : {}),
      ...(step.unknown !== undefined ? { unknown: step.unknown } : {}),
      ...(step.reason !== undefined ? { reason: step.reason } : {}),
    })),
  };
}

function receiptOf(run: JobRun): JobReceipt {
  return deepFreeze({
    id: run.id,
    status: jobStatus(run),
    ...(run.error ? { error: run.error } : {}),
    ...(run.rejection ? { rejection: { appCode: run.rejection.appCode, message: run.rejection.message } } : {}),
    ...(run.compensation ? { compensation: receiptCompensation(run.compensation) } : {}),
  });
}

function jobStatus(value: JobRun): JobStatus {
  return (value.status ?? value.state) as JobStatus;
}

function validText(value: unknown, max = 512): value is string {
  return typeof value === "string" && value.length > 0 && value.length <= max && !value.includes("\0") && validEventCursor(value);
}

function validFileComponent(value: unknown): value is string {
  return typeof value === "string" && value.length <= 128 && value !== "." && value !== ".." && /^[A-Za-z0-9_.-]+$/.exec(value)?.[0] === value;
}

// Read genuine typed-array slots, not user-overridable accessors or methods.
// A fixed-length view bounds the copy even if a shared buffer can grow.
const typedArrayPrototype = Object.getPrototypeOf(Uint8Array.prototype);
const byteLengthOf = Object.getOwnPropertyDescriptor(typedArrayPrototype, "byteLength")!.get!;
const byteOffsetOf = Object.getOwnPropertyDescriptor(typedArrayPrototype, "byteOffset")!.get!;
const bufferOf = Object.getOwnPropertyDescriptor(typedArrayPrototype, "buffer")!.get!;
const typedArrayTagOf = Object.getOwnPropertyDescriptor(typedArrayPrototype, Symbol.toStringTag)!.get!;

function snapshotFileBytes(value: unknown): Uint8Array {
  try {
    if (!ArrayBuffer.isView(value) || !(value instanceof Uint8Array) || typedArrayTagOf.call(value) !== "Uint8Array") throw new Error();
    // An out-of-bounds or detached view reports zero length. Validate its
    // availability before accepting legitimate zero-byte files.
    Uint8Array.prototype.values.call(value);
    const length = byteLengthOf.call(value);
    if (length > MAX_FILE_BYTES) throw new Error();
    const bounded = new Uint8Array(bufferOf.call(value), byteOffsetOf.call(value), length);
    return new Uint8Array(bounded);
  } catch {
    throw error("WIRE.BAD_VALUE", "파일 정보가 유효하지 않거나 업로드 크기가 허용 범위를 초과했습니다");
  }
}

function encodeBase64(bytes: Uint8Array): string {
  let binary = "";
  for (let offset = 0; offset < bytes.length; offset += 0x8000) binary += String.fromCharCode(...bytes.subarray(offset, offset + 0x8000));
  return btoa(binary);
}

function decodeBase64(value: unknown, response: unknown): Uint8Array {
  if (typeof value !== "string" || value.length > Math.ceil(MAX_FILE_BYTES / 3) * 4 || !/^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/.test(value)) {
    throw failure("CLIENT.PROTOCOL_ERROR", "파일 응답의 base64가 잘못되었습니다", response);
  }
  let binary: string;
  try { binary = atob(value); }
  catch { throw failure("CLIENT.PROTOCOL_ERROR", "파일 응답의 base64가 잘못되었습니다", response); }
  if (binary.length > MAX_FILE_BYTES) throw failure("CLIENT.PROTOCOL_ERROR", "파일 응답이 허용 크기를 초과했습니다", response);
  const bytes = Uint8Array.from(binary, char => char.charCodeAt(0));
  if (encodeBase64(bytes) !== value) throw failure("CLIENT.PROTOCOL_ERROR", "파일 응답의 base64가 정규 형식이 아닙니다", response);
  return bytes;
}

/** User OAuth (HTTP-06) needs the existing managed transport and fingerprint,
 * not a generated durable job descriptor. Provider availability remains a server decision. */
export function createOAuthClient(post: JobsTransport, fingerprint: string) {
  if (typeof post !== "function" || typeof fingerprint !== "string" || /^[a-f0-9]{64}$/.exec(fingerprint)?.[0] !== fingerprint) {
    throw error("CLIENT.PROTOCOL_ERROR", "생성 OAuth 계약 형식이 잘못되었습니다");
  }
  async function send<T extends Record<string, unknown>>(route: string, body: unknown): Promise<T> {
    return contractResponse<T>(await post(route, body), fingerprint);
  }
  return {
    async begin(provider: string): Promise<OAuthBegin> {
      if (!validOAuthProvider(provider)) throw error("WIRE.BAD_VALUE", "OAuth provider 이름이 잘못되었습니다");
      const response = await send<Record<string, unknown>>("/oauth/begin", { provider });
      const url = receiptData(response, "authorizeUrl");
      const ttl = receiptData(response, "expiresInSeconds");
      if (typeof url !== "string" || !/^https?:\/\/[^\s]+$/.test(url) || url.length > 4096 || !Number.isSafeInteger(ttl) || (ttl as number) <= 0) {
        throw failure("CLIENT.PROTOCOL_ERROR", "OAuth begin 응답이 잘못되었습니다", response);
      }
      return deepFreeze({ authorizeUrl: url, expiresInSeconds: ttl as number });
    },
    async complete(state: string, code: string): Promise<OAuthLink> {
      if (!validOAuthState(state) || !validOAuthCode(code)) throw error("WIRE.BAD_VALUE", "OAuth state 또는 code 형식이 잘못되었습니다");
      const response = await send<Record<string, unknown>>("/oauth/complete", { state, code });
      return oauthLink(receiptData(response, "link"), response);
    },
    async status(provider: string): Promise<OAuthLink | null> {
      if (!validOAuthProvider(provider)) throw error("WIRE.BAD_VALUE", "OAuth provider 이름이 잘못되었습니다");
      const response = await send<Record<string, unknown>>("/oauth/status", { provider });
      const link = receiptData(response, "link");
      return link === null ? null : oauthLink(link, response, provider);
    },
    async unlink(provider: string): Promise<OAuthUnlink> {
      if (!validOAuthProvider(provider)) throw error("WIRE.BAD_VALUE", "OAuth provider 이름이 잘못되었습니다");
      const response = await send<Record<string, unknown>>("/oauth/unlink", { provider });
      const unlinked = receiptData(response, "unlinked");
      const revoked = receiptData(response, "revoked");
      if (typeof unlinked !== "boolean" || (revoked !== null && typeof revoked !== "boolean")) {
        throw failure("CLIENT.PROTOCOL_ERROR", "OAuth unlink 응답이 잘못되었습니다", response);
      }
      return deepFreeze({ unlinked, revoked: revoked as boolean | null });
    },
  };
}

/** Create a typed client for durable jobs and the accompanying event and file routes. */
export function createJobsClient<O extends ExtensionContractShape<O>>(post: JobsTransport, binding: JobsBinding<O>, eventScope?: () => AbortSignal, invalidateMutationReceipt?: () => void) {
  if (!binding || typeof binding.fingerprint !== "string" || /^[a-f0-9]{64}$/.exec(binding.fingerprint)?.[0] !== binding.fingerprint || !isIdWire(binding.idWire) ||
      !binding.operations || typeof binding.operations !== "object" || Array.isArray(binding.operations)) {
    throw error("CLIENT.PROTOCOL_ERROR", "생성 jobs 계약 형식이 잘못되었습니다");
  }
  const fingerprint = binding.fingerprint;
  const wire = binding.idWire;
  const operations = structuredClone(binding.operations);
  async function send<T extends Record<string, unknown>>(route: string, body: unknown, signal?: AbortSignal): Promise<T> {
    return contractResponse<T>(await (signal ? post(route, body, signal) : post(route, body)), fingerprint);
  }

  async function mutationReceipt(route: string, body: unknown, check: (run: JobRun, response: unknown) => void): Promise<JobReceipt> {
    const scope = eventScope?.();
    const response = await send<Record<string, unknown>>(route, body);
    const original = receiptData(response, "run");
    const state = original && typeof original === "object" ? receiptData(original as Record<string, unknown>, "state") : undefined;
    const status = original && typeof original === "object" ? receiptData(original as Record<string, unknown>, "status") : undefined;
    const cachePreserved = isCachePreservingJobState(state, status);
    try {
      const run = snapshotReceiptField(response, "run");
      validateStatus(run, response);
      check(run, response);
      return receiptOf(run);
    } catch (cause) {
      // The raw transport already invalidates uncertain or terminal states.
      // Rejecting an otherwise nonterminal typed receipt also makes the cache
      // uncertain, but must never affect a replacement session.
      if (cachePreserved && !scope?.aborted) invalidateMutationReceipt?.();
      throw cause;
    }
  }

  async function readStatus(id: string, signal?: AbortSignal): Promise<JobReceipt> {
    if (!validJobId(id)) throw error("WIRE.BAD_VALUE", "job id 형식이 잘못되었습니다");
    const response = await send<Record<string, unknown>>("/jobs/status", { id }, signal);
    const run = snapshotReceiptField(response, "run");
    validateStatus(run, response);
    if (run.id !== id || !Object.hasOwn(operations, run.operation) || operations[run.operation as keyof O].lifetime !== "durable") throw failure("CLIENT.PROTOCOL_ERROR", "응답 job id 또는 operation이 요청과 다릅니다", response);
    return receiptOf(run);
  }

  async function status(id: string): Promise<JobReceipt> {
    return readStatus(id);
  }

  const ACTIVE = new Set<JobStatus>(["QUEUED", "RUNNING", "CANCEL_REQUESTED"]);
  /**
   * Polls `status` until the job is no longer queued, running or cancel-requested, or until `timeoutMs` (default 30000) has passed,
   * and returns the last observation. A job still active at the deadline is returned as such, not an error. Never starts another
   * request once the budget is spent. The Python SDK's `jobs.wait(id, timeout, interval)` takes seconds instead of milliseconds.
   */
  async function waitForJob(id: string, options: { readonly timeoutMs?: number; readonly intervalMs?: number; readonly signal?: AbortSignal } = {}): Promise<JobReceipt> {
    options = snapshotPollingOptions(options, ["timeoutMs", "intervalMs", "signal"]);
    const timeoutMs = options.timeoutMs === undefined ? 30_000 : options.timeoutMs;
    const intervalMs = options.intervalMs === undefined ? 200 : options.intervalMs;
    if (typeof timeoutMs !== "number" || typeof intervalMs !== "number" || !Number.isFinite(timeoutMs) || !Number.isFinite(intervalMs) || timeoutMs < 0 || intervalMs <= 0) {
      throw error("WIRE.BAD_VALUE", "job wait 시간이 잘못되었습니다");
    }
    const signal = options.signal;
    const scope = eventScope?.();
    const controller = new AbortController();
    const abortCaller = () => controller.abort(signal?.reason);
    const abortScope = () => controller.abort(scope?.reason);
    const stop = controller.signal;
    signal?.addEventListener("abort", abortCaller, { once: true });
    scope?.addEventListener("abort", abortScope, { once: true });
    if (signal?.aborted) abortCaller();
    if (scope?.aborted) abortScope();
    const deadline = performance.now() + timeoutMs;
    try {
      // Race each transport observation as well: injected transports need
      // not honor AbortSignal. A wait belongs to its original session scope.
      for (;;) {
        const receipt = await observeWithAbort(stop, () => readStatus(id, stop));
        const remaining = deadline - performance.now();
        if (!ACTIVE.has(receipt.status) || remaining <= 0) return receipt;
        const wakeAt = performance.now() + Math.min(intervalMs, remaining);
        // A finite polling interval can exceed the platform's maximum timer
        // delay. Sleep in bounded chunks instead of accidentally polling in
        // a tight loop when the platform truncates an oversized delay.
        while (performance.now() < wakeAt) {
          const delay = Math.min(wakeAt - performance.now(), 2_147_483_647);
          if (!await wait(delay, stop)) stop.throwIfAborted();
        }
        stop.throwIfAborted();
        if (performance.now() >= deadline) return receipt;
      }
    } finally {
      signal?.removeEventListener("abort", abortCaller);
      scope?.removeEventListener("abort", abortScope);
    }
  }

  async function cancel(id: string): Promise<JobReceipt> {
    if (!validJobId(id)) throw error("WIRE.BAD_VALUE", "job id 형식이 잘못되었습니다");
    return mutationReceipt("/jobs/cancel", { id }, (run, response) => {
      if (run.id !== id || !Object.hasOwn(operations, run.operation) || operations[run.operation as keyof O].lifetime !== "durable") throw failure("CLIENT.PROTOCOL_ERROR", "응답 job id 또는 operation이 요청과 다릅니다", response);
    });
  }

  /**
   * Satisfies a workflow's wait step. The server decides who may signal from the wait step's declared policy and answers
   * `WIRE.NOT_FOUND` for every refusal, so a caller cannot probe which runs exist. Retrying the same `key` and payload is safe.
   */
  async function signal(id: string, name: string, payload: SignalPayload, options: { readonly key: string }): Promise<SignalReceipt> {
    if (!validJobId(id)) throw error("WIRE.BAD_VALUE", "job id 형식이 잘못되었습니다");
    if (typeof name !== "string" || !/^[A-Za-z][A-Za-z0-9_]{0,63}$/.test(name)) throw error("WIRE.BAD_VALUE", "signal 이름 형식이 잘못되었습니다");
    const snapshot = snapshotJobValue(payload, "WIRE.BAD_VALUE");
    if (!snapshot || typeof snapshot !== "object" || Array.isArray(snapshot) ||
        !Object.values(snapshot as Record<string, unknown>).every(v => v === null || ["string", "number", "boolean"].includes(typeof v))) {
      throw error("WIRE.BAD_VALUE", "signal payload는 스칼라 값의 객체여야 합니다");
    }
    options = snapshotOptions(options);
    if (!validRequestKey(options.key)) throw error("WIRE.BAD_VALUE", "signal key 형식이 잘못되었습니다");
    const response = await send<Record<string, unknown>>("/jobs/signal", { id, signal: name, key: options.key, payload: snapshot });
    if (receiptData(response, "accepted") !== true || typeof receiptData(response, "replayed") !== "boolean") {
      throw failure("CLIENT.PROTOCOL_ERROR", "signal 응답이 잘못되었습니다", response);
    }
    return deepFreeze({ accepted: true as const, replayed: receiptData(response, "replayed") as boolean });
  }

  async function readEvents(stream: string, options: { readonly after?: string; readonly limit?: number } = {}, signal?: AbortSignal): Promise<EventPage> {
    options = snapshotOptions(options);
    const after = options.after === undefined ? "0" : options.after;
    const limit = options.limit === undefined ? 100 : options.limit;
    if (!validEventStream(stream) || !validEventCursor(after) || !Number.isSafeInteger(limit) || limit < 1 || limit > 100) {
      throw error("WIRE.BAD_VALUE", "event cursor 또는 limit 형식이 잘못되었습니다");
    }
    const response = await send<Record<string, unknown>>("/events/read", { stream, after, limit }, signal);
    const events = snapshotReceiptField(response, "events");
    const cursor = snapshotReceiptField(response, "cursor");
    if (!Array.isArray(events) || events.length > limit || !validEventCursor(cursor) ||
        !events.every(event => !!event && typeof event === "object" && !Array.isArray(event) &&
          validEventCursor((event as any).cursor) && Object.hasOwn(event, "payload"))) {
      throw failure("CLIENT.PROTOCOL_ERROR", "event 응답 형식이 잘못되었습니다", response);
    }
    // Cursor tokens are opaque; equality is sufficient to detect a repeated
    // event, a non-advancing page, or a page that rewinds to an earlier event.
    const seen = new Set<string>([after]);
    for (const event of events) {
      if (seen.has(event.cursor)) throw failure("CLIENT.PROTOCOL_ERROR", "event cursor가 중복되었습니다", response);
      seen.add(event.cursor);
    }
    if (events.length > 0 && seen.has(cursor) &&
        cursor !== events[events.length - 1].cursor) {
      throw failure("CLIENT.PROTOCOL_ERROR", "event page cursor가 진행하지 않았습니다", response);
    }
    return deepFreeze({ events, cursor }) as EventPage;
  }

  /** The cursor of the newest event of the caller's own stream ("0" if none). The way back from `WIRE.CURSOR_EXPIRED`: read the
   * head, then read the application state, then resume after the head. Events committed between the two reads are replayed, so
   * consumption has to be idempotent. */
  async function eventsHead(stream: string, signal?: AbortSignal): Promise<string> {
    if (!validEventStream(stream)) throw error("WIRE.BAD_VALUE", "event stream 형식이 잘못되었습니다");
    const response = await send<Record<string, unknown>>("/events/head", { stream }, signal);
    const cursor = snapshotReceiptField(response, "cursor");
    if (!validEventCursor(cursor)) throw failure("CLIENT.PROTOCOL_ERROR", "event head 응답이 잘못되었습니다", response);
    return cursor as string;
  }

  function watchEvents(stream: string, options: EventWatchOptions = {}): AsyncGenerator<JobEvent, void, unknown> {
    // Bind the iterator at creation, not its first next() after a session switch.
    let snapshot: EventWatchOptions;
    try { snapshot = snapshotPollingOptions(options, ["after", "intervalMs", "signal"]); }
    catch (cause) {
      // Preserve the iterator API: invalid options reject next(), not watch().
      return (async function* (): AsyncGenerator<JobEvent, void, unknown> { throw cause; })();
    }
    const scope = eventScope?.();
    return pollEvents(stream, snapshot, scope);
  }

  // Abort a single read at either boundary. Race the transport as well:
  // injected transports may not honor AbortSignal, but must not keep a watcher alive.
  async function pollPage(stream: string, after: string, signal?: AbortSignal, scope?: AbortSignal): Promise<EventPage> {
    const controller = new AbortController();
    const abort = () => controller.abort();
    signal?.addEventListener("abort", abort, { once: true });
    scope?.addEventListener("abort", abort, { once: true });
    try {
      if (signal?.aborted || scope?.aborted) abort();
      return await observeWithAbort(controller.signal, () => readEvents(stream, { after, limit: 100 }, controller.signal));
    } finally {
      signal?.removeEventListener("abort", abort);
      scope?.removeEventListener("abort", abort);
    }
  }

  async function* pollEvents(stream: string, options: EventWatchOptions, scope?: AbortSignal): AsyncGenerator<JobEvent, void, unknown> {
    let after = options.after === undefined ? "0" : options.after;
    const intervalMs = options.intervalMs === undefined ? 1000 : options.intervalMs;
    const signal = options.signal;
    if (!validEventStream(stream) || !validEventCursor(after) ||
        !Number.isSafeInteger(intervalMs) || intervalMs < 50 || intervalMs > 30_000 ||
        (signal !== undefined && (!signal || typeof signal.aborted !== "boolean" || typeof signal.addEventListener !== "function"))) {
      throw error("WIRE.BAD_VALUE", "event watch 인수가 잘못되었습니다");
    }
    let consecutiveFailures = 0;
    while (!signal?.aborted) {
      if (scope?.aborted) return;
      let page: EventPage;
      try {
        page = await pollPage(stream, after, signal, scope);
        consecutiveFailures = 0;
      } catch (cause) {
        if (signal?.aborted) return;
        if (scope?.aborted) return;
        if (!retryableEventError(cause) || consecutiveFailures >= 5) throw cause;
        consecutiveFailures++;
        const backoffMs = Math.min(intervalMs * 2 ** (consecutiveFailures - 1), 5000);
        if (!await wait(backoffMs, signal, scope)) return;
        continue;
      }
      if (signal?.aborted) return;
      if (scope?.aborted) return;
      if (page.events.length === 0) {
        after = page.cursor;
        if (!await wait(intervalMs, signal, scope)) return;
        continue;
      }
      for (const event of page.events) {
        if (signal?.aborted) return;
        if (scope?.aborted) return;
        after = event.cursor;
        yield deepFreeze(event) as JobEvent;
        if (signal?.aborted) return;
        if (scope?.aborted) return;
      }
      // The page cursor is authoritative after all events were delivered.
      after = page.cursor;
    }
  }

  return {
    async enqueue<const K extends keyof O & string>(operation: K, input: O[K]["input"], options: EnqueueOptions): Promise<JobReceipt> {
      if (!Object.hasOwn(operations, operation)) throw error("WIRE.NOT_EXPOSED", "생성 계약에 없는 operation입니다");
      const descriptor = operations[operation];
      if (descriptor.lifetime !== "durable") throw error("CLIENT.NOT_DURABLE", "durable로 선언되지 않은 operation입니다");
      const snapshot = snapshotJobValue(input, "WIRE.BAD_VALUE");
      validateJobRecord(snapshot, descriptor.input, wire, "WIRE.BAD_VALUE");
      options = snapshotOptions(options);
      const key = options.key;
      const delayMs = options.delayMs === undefined ? 0 : options.delayMs;
      if (!validRequestKey(key) || !Number.isSafeInteger(delayMs) || delayMs < 0 || delayMs > 86_400_000) throw error("WIRE.BAD_VALUE", "job key 또는 delayMs 형식이 잘못되었습니다");
      return mutationReceipt("/jobs/enqueue", { operation, input: snapshot, key, delayMs }, (run, response) => {
        if (run.operation !== operation) throw failure("CLIENT.PROTOCOL_ERROR", "응답 operation이 요청과 다릅니다", response);
      });
    },
    status,
    wait: waitForJob,
    cancel,
    signal,
    async result<const K extends keyof O & string>(id: string, operation: K): Promise<JobResult<O, K>> {
      if (!validJobId(id)) throw error("WIRE.BAD_VALUE", "job id 형식이 잘못되었습니다");
      if (!Object.hasOwn(operations, operation)) throw error("WIRE.NOT_EXPOSED", "생성 계약에 없는 operation입니다");
      if (operations[operation].lifetime !== "durable") throw error("CLIENT.NOT_DURABLE", "durable로 선언되지 않은 operation입니다");
      const response = await send<Record<string, unknown>>("/jobs/result", { id });
      if (receiptData(response, "id") !== id || receiptData(response, "operation") !== operation || !Object.hasOwn(response, "output")) throw failure("CLIENT.PROTOCOL_ERROR", "job 결과 응답이 잘못되었습니다", response);
      const output = snapshotReceiptField(response, "output");
      try { validateJobRecord(output, operations[operation].output, wire, "CLIENT.PROTOCOL_ERROR"); }
      catch (cause) {
        throw failure("CLIENT.PROTOCOL_ERROR", "job 결과가 생성 계약과 다릅니다", response);
      }
      return deepFreeze(output) as JobResult<O, K>;
    },
    events: { read: (stream: string, options?: { readonly after?: string; readonly limit?: number }) => readEvents(stream, options), head: (stream: string) => eventsHead(stream), watch: watchEvents },
    oauth: createOAuthClient(post, fingerprint),
    files: {
      async put(bucket: string, name: string, bytes: Uint8Array, mediaType: string): Promise<FileMetadata> {
        if (!validFileComponent(bucket) || !validFileComponent(name) || !validContentType(mediaType)) {
          throw error("WIRE.BAD_VALUE", "파일 정보가 유효하지 않거나 업로드 크기가 허용 범위를 초과했습니다");
        }
        const snapshot = snapshotFileBytes(bytes);
        const size = snapshot.byteLength;
        const response = await send<Record<string, unknown>>("/files/put", { bucket, name, mediaType, base64: encodeBase64(snapshot) });
        const file = snapshotReceiptField(response, "file") as Record<string, unknown> | undefined;
        if (!file || !validText(file.id) || file.bucket !== bucket || file.name !== name || file.mediaType !== mediaType || file.size !== size) throw failure("CLIENT.PROTOCOL_ERROR", "파일 응답 메타데이터가 잘못되었습니다", response);
        return deepFreeze({ id: file.id, bucket, name, mediaType, size });
      },
      async get(id: string): Promise<RetrievedFile> {
        if (!validText(id)) throw error("WIRE.BAD_VALUE", "파일 id 형식이 잘못되었습니다");
        const response = await send<Record<string, unknown>>("/files/get", { id });
        const file = snapshotReceiptField(response, "file") as Record<string, unknown> | undefined;
        if (!file || file.id !== id || !validFileComponent(file.bucket) || !validFileComponent(file.name) || !validContentType(file.mediaType)) throw failure("CLIENT.PROTOCOL_ERROR", "파일 메타데이터 응답이 잘못되었습니다", response);
        const bytes = decodeBase64(snapshotReceiptField(response, "base64"), response);
        if (file.size !== bytes.byteLength) throw failure("CLIENT.PROTOCOL_ERROR", "파일 크기 metadata와 본문 길이가 다릅니다", response);
        return Object.freeze({ id, bucket: file.bucket, name: file.name, mediaType: file.mediaType, size: bytes.byteLength, bytes });
      },
      async delete(id: string): Promise<boolean> {
        if (!validText(id)) throw error("WIRE.BAD_VALUE", "파일 id 형식이 잘못되었습니다");
        const response = await send<Record<string, unknown>>("/files/delete", { id });
        if (receiptData(response, "deleted") !== true) throw failure("CLIENT.PROTOCOL_ERROR", "파일 삭제 응답이 잘못되었습니다", response);
        return true;
      },
    },
  };
}
