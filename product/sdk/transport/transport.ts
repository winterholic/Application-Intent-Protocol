const MANAGED_PATHS = new Set(["/rag/search", "/rag/answer", "/rag/index", "/rag/delete", "/jobs/enqueue", "/jobs/status", "/jobs/cancel", "/jobs/signal", "/jobs/result", "/events/read", "/events/head", "/oauth/begin", "/oauth/complete", "/oauth/status", "/oauth/unlink", "/files/put", "/files/get", "/files/delete", "/objects/sign", "/objects/confirm", "/objects/multipart/start", "/objects/multipart/part", "/objects/multipart/complete", "/objects/multipart/abort", "/messages/enqueue", "/messages/claim", "/messages/ack", "/messages/nack", "/messages/dead", "/messages/redrive", "/verify/start", "/verify/confirm", "/verify/status", "/privacy/consent", "/privacy/consents", "/privacy/export", "/privacy/export/get", "/privacy/erase", "/privacy/erase/status"]);
const TERMINAL_JOB_STATES = new Set(["SUCCEEDED", "FAILED", "CANCELLED"]);
// Internal job receipt cache policy shared with the generated durable facade.
export function isCachePreservingJobState(state: unknown, status: unknown): boolean {
  const selected = state ?? status;
  return (selected === "QUEUED" || selected === "RUNNING" || selected === "CANCEL_REQUESTED") &&
    !(state !== undefined && status !== undefined && state !== status);
}
// V6 클라이언트(실험). 전송 + V5 캐시.
// 쓰기 응답을 확정하지 못하면(통신 실패, COMMIT_UNKNOWN·INTERNAL) 같은 키·같은 본문으로 다시 보낸다.
// 서버는 키 단위로 직렬화하므로 커밋됐으면 저장 결과, 진행 중이면 끝난 뒤 결과, 롤백됐으면 새 실행을 돌려준다.
// 확정 응답을 받기 전까지 그 키는 미확정으로 남고 캐시 저장도 보류된다(r7 R7-02·R7-03).
import { createCache, ScopeChanged } from "../engine/cache.ts";
import { sessionInfo, type SessionInfo } from "./session.ts";
import type { IdWireKind, ScalarDescriptor } from "../engine/generic.ts";
import { readSse } from "./infrastructure.ts";
import { querySocketUrl, readQueryWebSocket, type ReadWebSocketOptions } from "./query-websocket.ts";
import { encodeRequestJson, freezeDataTree, parseWireJson, unicodeScalarText, validJson } from "./json-validation.ts";
import { failure, headerRequestIdOf, rememberRequestId, requestIdOf, retryOf, type RetryGuidance } from "./request-id.ts";

export type ApplyOptions = { key?: string; dropResponse?: boolean; retries?: number };
export function isIdWire(value: unknown): value is IdWireKind {
  return value === "legacy" || value === "safe-number-v13" || value === "decimal-string-v13";
}

function canonicalUuid(value: unknown): value is string {
  return typeof value === "string" && value.length === 36 && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(value);
}

export function validResultId(value: unknown, wire: IdWireKind, kind: "uuid" | "bigint" = "bigint"): boolean {
  if (kind === "uuid") return canonicalUuid(value);
  if (wire === "decimal-string-v13") {
    return typeof value === "string" && value.length <= 19 && /^(0|[1-9][0-9]*)$/.exec(value)?.[0] === value && BigInt(value) <= (1n << 63n) - 1n;
  }
  if (wire === "safe-number-v13") return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
  return typeof value === "number" && Number.isInteger(value) && value >= -(2 ** 63) && value <= 2 ** 63;
}

// Shared product SDK value contract for reads, operations, extensions and durable jobs.
export function validTime(value: string): boolean {
  if (value.length < 20 || value.length > 35) return false;
  const m = /^(\d{4})-(\d{2})-(\d{2})[Tt](\d{2}):(\d{2}):(\d{2})(?:\.\d+)?(?:[Zz]|([+-])(\d{2}):(\d{2}))$/.exec(value);
  if (!m || m[0] !== value) return false;
  const [year, month, day, hour, minute, second] = m.slice(1, 7).map(Number);
  const leap = year % 4 === 0 && (year % 100 !== 0 || year % 400 === 0);
  const days = [31, leap ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
  return year > 0 && month >= 1 && month <= 12 && day >= 1 && day <= days[month - 1] && hour <= 23 && minute <= 59 && second <= 60 &&
    (!m[7] || Number(m[8]) <= 23 && Number(m[9]) <= 59);
}

function validEmail(value: string): boolean {
  if (value.includes("\0") || /\p{White_Space}/u.test(value)) return false;
  const at = value.indexOf("@");
  if (at <= 0 || at !== value.lastIndexOf("@")) return false;
  const domain = value.slice(at + 1);
  return domain.length > 0 && domain.includes(".") && !domain.startsWith(".") && !domain.endsWith(".");
}

function validDate(value: string): boolean {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(value);
  if (!m || m[0] !== value) return false;
  const [year, month, day] = m.slice(1).map(Number);
  if (year === 0 || month < 1 || month > 12) return false;
  const leap = year % 4 === 0 && (year % 100 !== 0 || year % 400 === 0);
  const days = [31, leap ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
  return day >= 1 && day <= days[month - 1];
}

export function validDecimal(value: string, type: string): boolean {
  const match = /^Decimal<(0|[1-9][0-9]*),(0|[1-9][0-9]*)>$/.exec(type);
  if (!match || match[0] !== type) return false;
  const precision = Number(match[1]);
  const scale = Number(match[2]);
  if (!Number.isInteger(precision) || precision < 1 || precision > 38 || !Number.isInteger(scale) || scale < 0 || scale > precision || value.length > 41) return false;
  const valueMatch = /^(-?)(0|[1-9][0-9]*)(?:\.([0-9]+))?$/.exec(value);
  if (!valueMatch || valueMatch[0] !== value) return false;
  const [, , integer, fraction] = valueMatch;
  if ((fraction?.length ?? 0) > scale || (scale === 0 && fraction !== undefined)) return false;
  const integerDigits = integer === "0" ? 0 : integer.length;
  return integerDigits <= precision - scale;
}

// Match the existing server key byte and character boundary.
export function validRequestKey(value: unknown): value is string {
  return typeof value === "string" && value.length > 0 && unicodeScalarText(value) &&
    new TextEncoder().encode(value).length <= 100 &&
    !/[\u0000-\u001f\u007f-\u009f\u00ad\u061c\u180e\u200b-\u200f\u2028-\u202e\u2060-\u206f\ufeff\u{e0000}-\u{e007f}]/u.test(value);
}

// JSON object member order is not part of the server's request identity.
function writeIdentity(snapshot: unknown): string {
  return JSON.stringify(snapshot, (_key, value) => value && typeof value === "object" && !Array.isArray(value)
    ? Object.fromEntries(Object.keys(value).sort().map(key => [key, value[key]]))
    : value);
}

// Parse the same bounded List descriptor for shape validation and value validation.
function boundedListDescriptor(type: string, maximum: number): RegExpExecArray | null {
  const match = /^List<(Text|Int|Bool),([1-9][0-9]?)>$/.exec(type);
  return match && match[0] === type && Number(match[2]) <= maximum ? match : null;
}

// Validate the whole bounded descriptor even when a nullable or optional value is absent.
// This mirrors the compiler's two Record levels, eight fields and nested List cap.
function validRecordDescriptor(d: ScalarDescriptor, depth: number): boolean {
  if (!d || typeof d !== "object" || Array.isArray(d) || typeof d.type !== "string") return false;
  if (d.type === "Record") {
    if (depth >= 2 || !d.fields || typeof d.fields !== "object" || Array.isArray(d.fields)) return false;
    const keys = Object.keys(d.fields);
    return keys.length >= 1 && keys.length <= 8 && keys.every(key =>
      /^[A-Za-z_][A-Za-z0-9_]{0,63}$/.exec(key)?.[0] === key &&
      !["__proto__", "constructor", "prototype"].includes(key) &&
      validRecordDescriptor(d.fields![key], depth + 1));
  }
  if (["Text", "Int", "Bool"].includes(d.type)) return true;
  return boundedListDescriptor(d.type, 8) !== null;
}

export function validScalar(value: unknown, d: ScalarDescriptor, wire: IdWireKind, depth = 0): boolean {
  if (!d || typeof d !== "object" || Array.isArray(d) || typeof d.type !== "string") return false;
  if (typeof value === "string" && !unicodeScalarText(value)) return false;
  if (d.type === "Record") {
    if (depth === 0 && !validRecordDescriptor(d, depth)) return false;
    if (depth >= 2 || !d.fields) return false;
    const keys = Object.keys(d.fields);
    if (value === null) return d.nullable === true;
    if (!value || typeof value !== "object" || Array.isArray(value)) return false;
    const prototype = Object.getPrototypeOf(value);
    if (prototype !== Object.prototype && prototype !== null) return false;
    if (Object.getOwnPropertySymbols(value).length !== 0 || Object.keys(value).some(key => !Object.hasOwn(d.fields!, key))) return false;
    const record = value as Record<string, unknown>;
    return keys.every(key => Object.hasOwn(record, key) ? validScalar(record[key], d.fields![key], wire, depth + 1) : d.fields![key]?.optional === true);
  }
  if (depth > 0 && !["Text", "Int", "Bool"].includes(d.type) && !d.type.startsWith("List<")) return false;
  if (depth > 0 && d.type === "Text" && value !== null) {
    return typeof value === "string" && !value.includes("\0") && new TextEncoder().encode(value).length <= 4096;
  }
  if (d.type.startsWith("List<")) {
    const match = boundedListDescriptor(d.type, depth > 0 ? 8 : 64);
    if (!match) return false;
    if (value === null) return d.nullable === true;
    if (!Array.isArray(value) || value.length > Number(match[2]) || Object.keys(value).length !== value.length) return false;
    for (let i = 0; i < value.length; i++) if (!Object.hasOwn(value, i)) return false;
    return value.every(item => {
      switch (match[1]) {
        case "Text": return typeof item === "string" && !item.includes("\0") && unicodeScalarText(item) && new TextEncoder().encode(item).length <= 4096;
        case "Int": return typeof item === "number" && Number.isSafeInteger(item);
        case "Bool": return typeof item === "boolean";
        default: return false;
      }
    });
  }
  if (value === null) return d.type === "Json" || d.nullable === true;
  if (d.range !== undefined) {
    if (!Array.isArray(d.range) || d.range.length !== 2 || !d.range.every(Number.isSafeInteger)) return false;
    const measured = typeof value === "string" ? [...value].length : typeof value === "number" ? value : NaN;
    if (!Number.isSafeInteger(measured) || measured < d.range[0] || measured > d.range[1]) return false;
  }
  if (d.type.startsWith("Decimal<")) return typeof value === "string" && validDecimal(value, d.type);
  switch (d.type) {
    case "Id": case "Ref":
      return wire === "legacy" ? typeof value === "string" && /^[0-9]+$/.exec(value)?.[0] === value : validResultId(value, wire);
    case "Uuid": return canonicalUuid(value);
    case "Bool": return typeof value === "boolean";
    // The JS decoder rejects an Int that cannot retain its exact integer value.
    case "Int": return typeof value === "number" && Number.isSafeInteger(value);
    case "Int64": {
      if (typeof value !== "string" || value.length > 20 || !/^(0|-?[1-9][0-9]*)$/.test(value)) return false;
      const n = BigInt(value);
      return n >= -9223372036854775808n && n <= 9223372036854775807n && n.toString() === value;
    }
    case "Float": return typeof value === "number" && Number.isFinite(value);
    case "Text": case "Url": return typeof value === "string" && !value.includes("\0");
    case "Email": return typeof value === "string" && validEmail(value);
    case "Date": return typeof value === "string" && validDate(value);
    case "Time": return typeof value === "string" && validTime(value);
    case "Json": return validJson(value);
    case "Enum": return typeof value === "string" && Array.isArray(d.values) && d.values.includes(value);
    default: return false;
  }
}

export function validateRecord(value: unknown, fields: Readonly<Record<string, ScalarDescriptor>>, wire: IdWireKind, code: string): asserts value is Record<string, unknown> {
  if (!value || typeof value !== "object" || Array.isArray(value) || !fields || typeof fields !== "object" || Array.isArray(fields)) {
    throw Object.assign(new Error("확장 값은 계약에 맞는 객체여야 함"), { code });
  }
  const record = value as Record<string, unknown>;
  if ((Object.getPrototypeOf(record) !== Object.prototype && Object.getPrototypeOf(record) !== null) ||
      Object.getOwnPropertySymbols(record).length !== 0 || Object.keys(record).length !== Object.keys(fields).length ||
      !Object.entries(fields).every(([key, d]) => Object.hasOwn(record, key) && d && validScalar(record[key], d, wire))) {
    throw Object.assign(new Error("확장 값이 생성 계약과 다름"), { code });
  }
}

// Untyped/legacy callers may receive either legacy numbers or decimal strings;
// preserve that compatibility without treating arbitrary JSON as a resource ID.
function validUntypedResultId(value: unknown): boolean {
  if (typeof value === "number") return validResultId(value, "legacy");
  if (typeof value !== "string") return false;
  if (validResultId(value, "legacy", "uuid")) return true;
  if (value.length > 20 || /^(0|-?[1-9][0-9]*)$/.exec(value)?.[0] !== value) return false;
  const n = BigInt(value);
  return n >= -(1n << 63n) && n < (1n << 63n);
}

function validWireErrorCode(value: unknown): value is string {
  return typeof value === "string" && /^WIRE\.[A-Z][A-Z0-9_]*$/.exec(value)?.[0] === value;
}

function validWriteResponse(res: any, wire?: IdWireKind, extensionWrite = false, request?: any, kinds?: Readonly<Record<string,"uuid"|"bigint">>): boolean {
  const valid = (v:unknown,res:string|undefined) => wire === undefined ? validUntypedResultId(v) : validResultId(v,wire,(res === undefined ? undefined : kinds?.[res]) ?? "bigint");
  const appliedIds = (row: any, resource: string | undefined, requested?: unknown, count?: number): boolean => {
    if (!row || !Array.isArray(row.changed) || !Array.isArray(row.unchanged)) return false;
    const seen = new Set<string>();
    for (const id of [...row.changed, ...row.unchanged]) {
      if (!valid(id, resource)) return false;
      // Legacy JSON numbers beyond JS's safe range can alias distinct i64s.
      // Do not infer identity equality from an inexact representation.
      if (typeof id === "number" && !Number.isSafeInteger(id)) continue;
      const key = String(id);
      if (seen.has(key)) return false;
      seen.add(key);
    }
    // The modern ID wires preserve exact identities. Legacy JS numbers may
    // alias distinct i64 values, so retain their existing compatibility.
    if (wire === "safe-number-v13" || wire === "decimal-string-v13") {
      const size = row.changed.length + row.unchanged.length;
      if (count !== undefined && size !== count) return false;
      if (Array.isArray(requested) && (size !== requested.length || new Set(requested.map(String)).size !== requested.length ||
          !requested.every(id => valid(id, resource) && seen.has(String(id))))) return false;
    }
    return true;
  };
  const metadata = wire === undefined || (res?.replayed === undefined || typeof res.replayed === "boolean") && (res?.recovered === undefined || typeof res.recovered === "boolean");
  if (!metadata) return false;
  // A malformed failure cannot settle a pending write. Accept future WIRE codes
  // by documented syntax rather than requiring a closed registry.
  if (res?.ok === false) return validWireErrorCode(res.code) &&
    (wire === undefined || res.msg === undefined || typeof res.msg === "string");
  if (res?.ok !== true || !Array.isArray(res.tags) || !res.tags.every((tag: unknown) => typeof tag === "string")) return false;
  if (extensionWrite) return res.output !== null && typeof res.output === "object" && !Array.isArray(res.output);
  if (typeof request?.upsert === "string") {
    // created: exactly the new row's id; updated: the one conflicting row, in changed or unchanged.
    if (res.applied !== undefined || res.ops !== undefined || !valid(res.id, request.upsert)) return false;
    if (res.outcome === "created") return res.created === res.id && res.changed === undefined && res.unchanged === undefined;
    return res.outcome === "updated" && res.created === undefined && appliedIds(res, request.upsert, [res.id], 1);
  }
  const atomic = Array.isArray(request?.atomic);
  const composed = typeof request?.compose === "string";
  // A successful bundle/compose has a different result shape from an apply.
  // Validate the operation order and cardinalities against the request, not merely
  // a partition of whatever rows happened to arrive in the response.
  if (atomic || composed || res.applied !== undefined || res.created !== undefined || res.ops !== undefined) {
    if ((!atomic && !composed) || !Array.isArray(res.applied) || !Array.isArray(res.created)) return false;
    const operations = atomic ? request.atomic : [request];
    if (operations.length === 0) return false;
    const spans = res.ops;
    if (spans !== undefined && (!atomic || !Array.isArray(spans) || spans.length !== operations.length)) return false;
    if (atomic && spans === undefined && operations.some((op: any) => typeof op?.compose === "string")) return false;
    let appliedEnd = 0, createdEnd = 0;
    const createdByOperation = new Map<number, {resource: string; id: unknown}>();
    const appliedRow = (resource: string, requested?: unknown, count?: number): boolean => appliedIds(res.applied[appliedEnd++], resource, requested, count);
    const createdRows = (resource: string, count: number): boolean => {
      if (count > res.created.length - createdEnd) return false;
      for (let i = 0; i < count; i++) {
        const row = res.created[createdEnd++];
        if (row === null || typeof row !== "object" || row.resource !== resource ||
            (row.id !== null && !valid(row.id, resource))) return false;
      }
      return true;
    };
    const exactSpan = (range: unknown, start: number, end: number): boolean =>
      Array.isArray(range) && range.length === 2 && range[0] === start && range[1] === end;
    for (const [index, op] of operations.entries()) {
      const a = appliedEnd, c = createdEnd;
      let kind: string;
      if (typeof op?.apply === "string") {
        kind = "apply";
        const resource = op.apply.split(".")[0];
        if (op.target && Object.hasOwn(op.target, "created")) {
          const index = op.target.created;
          const prior = Number.isSafeInteger(index) && index >= 0 ? createdByOperation.get(index) : undefined;
          if (!prior || prior.resource !== resource) return false;
          // A redacted create ID cannot prove the identity. Keep the one-row
          // bound. Exact modern wires can additionally match the visible ID.
          const requested = prior.id !== null ? [prior.id] : undefined;
          if (!appliedRow(resource, requested, 1)) return false;
        } else if (!appliedRow(resource, op.target?.ids)) return false;
      } else if (typeof op?.compose === "string") {
        kind = "compose";
        if (!Array.isArray(op.steps) || op.steps.length === 0 || !op.targets || typeof op.targets !== "object" || Array.isArray(op.targets)) return false;
        const fromCreated = Object.hasOwn(op.targets, "created");
        let ids = op.targets.ids;
        if (fromCreated) {
          // Only a nested atomic compose may reference a prior direct create.
          // The server's id-bearing referenced create must include its real
          // ID in the receipt. Never invent an ID or accept a null reference.
          if (!atomic || Object.keys(op.targets).length !== 1) return false;
          const reference = op.targets.created;
          const prior = Number.isSafeInteger(reference) && reference >= 0 ? createdByOperation.get(reference) : undefined;
          if (!prior || prior.resource !== op.compose || prior.id === null || !valid(prior.id, op.compose)) return false;
          ids = [prior.id];
        }
        if (!Array.isArray(ids) || ids.length === 0) return false;
        for (const step of op.steps) {
          if (typeof step?.transition === "string") {
            if (!appliedRow(op.compose, step.on === "self" ? undefined : ids, step.on === "self" || fromCreated ? 1 : undefined)) return false;
            // For the newly admitted singleton target, cardinality is exact
            // even on a legacy/untyped transport where unsafe IDs may alias.
            if (fromCreated && res.applied[appliedEnd - 1].changed.length + res.applied[appliedEnd - 1].unchanged.length !== 1) return false;
          } else if (typeof step?.create === "string") {
            if (!createdRows(step.create, ids.length)) return false;
          } else return false;
        }
      } else if (typeof op?.create === "string") {
        kind = "create";
        if (!createdRows(op.create, 1)) return false;
        createdByOperation.set(index, res.created[c]);
      } else return false;
      if (spans !== undefined && (spans[index]?.kind !== kind ||
          !exactSpan(spans[index]?.applied, a, appliedEnd) || !exactSpan(spans[index]?.created, c, createdEnd))) return false;
    }
    return appliedEnd === res.applied.length && createdEnd === res.created.length;
  }
  return appliedIds(res, typeof request?.apply === "string" ? request.apply.split(".")[0] : undefined, request?.target?.ids);
}

// A corrupted encrypted receipt can be a committed request whose fingerprint
// cannot be verified. Do not release its key as a definite rejection.
const UNSETTLED = new Set(["WIRE.COMMIT_UNKNOWN", "WIRE.INTERNAL", "WIRE.ENCRYPTION_CORRUPTED"]);
// 실행 전 거부나 이번 시도의 rollback은 같은 키의 이전 커밋 여부를 알려 주지 않는다. 서버가 멱등 기록을 보기 전에 돌려주는 코드(요청 한도,
// 배포 fence, 동시 실행 상한)도 여기 든다. 빠지면 응답 유실 뒤 재시도가 이 코드를 받을 때 이미 커밋된 쓰기를 실패로 보고한다.
const NOT_EXECUTED = new Set(["WIRE.TOKEN_EXPIRED", "WIRE.UNAUTHENTICATED", "WIRE.BAD_REQUEST", "WIRE.PAYLOAD_TOO_LARGE", "WIRE.NOT_FOUND", "WIRE.CONTRACT_MISMATCH", "WIRE.COMPAT_UNSUPPORTED", "WIRE.CONTRACT_REQUIRED", "WIRE.ORIGIN_NOT_ALLOWED", "WIRE.REQUEST_TIMEOUT", "WIRE.DB_UNAVAILABLE", "WIRE.WORKER_BUSY", "WIRE.DEADLINE_EXCEEDED", "WIRE.CONFLICT", "WIRE.RATE_LIMITED", "WIRE.SERVER_BUSY", "WIRE.CIRCUIT_OPEN", "WIRE.DEPLOYMENT_CHANGED", "WIRE.SCHEMA_MISMATCH", "WIRE.ENCRYPTION_UNAVAILABLE"]);

export class WriteUnsettled extends Error {
  /** spec/client-errors.md의 레지스트리 코드. Python SDK의 같은 이름 예외와 같은 값이다. */
  readonly code = "CLIENT.WRITE_UNSETTLED";
  key: string;
  request: unknown;
  /** 서버가 마지막으로 답한 요청의 ID. 한 번도 응답을 받지 못했으면 없다. */
  requestId?: string;
  retry?: RetryGuidance;
  constructor(key: string, request: unknown, requestId?: string, retry?: RetryGuidance) {
    super("쓰기 결과를 아직 확정하지 못함");
    this.key = key;
    this.request = request;
    if (requestId !== undefined) this.requestId = requestId;
    if (retry !== undefined) this.retry = retry;
  }
}

export class ScopeConflict extends Error {
  name = "ScopeConflict";
  readonly code = "CLIENT.SCOPE_CONFLICT";
}

type Pending = { request: unknown; attempts: number; outcome?: any; lastRequestId?: string; lastRetry?: RetryGuidance };
type AuthContext = { token: string | null; generation: number };

// 미확정 쓰기는 서버 검증 principal에, 캐시·진행 중 요청은 인증 세대에 귀속한다.
/** Largest response body the client will read; the server never answers with more than a few MiB. */
export const DEFAULT_MAX_RESPONSE_BYTES = 32 * 1024 * 1024;

// A reverse proxy or an auth portal answers with an HTML page, and a broken server can answer without end. Both must fail as
// a protocol error before the body is parsed, not as a SyntaxError or by exhausting memory. A missing or text/plain type is
// accepted (some stacks omit or default it); anything else that is not JSON is not an AIP response.
function encodeRequest(body: unknown): string {
  try {
    return encodeRequestJson(body);
  } catch {
    throw failure("WIRE.BAD_VALUE", "Invalid request JSON");
  }
}

// Cancel the caller's wait without canceling shared authentication work.
// Attach both promise handlers even when already aborted, so a late rejection
// from an injected transport is still observed.
function waitForSignal<T>(promise: Promise<T>, signal: AbortSignal, discard?: (value: T) => void): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const abort = () => reject(signal.reason);
    signal.addEventListener("abort", abort, { once: true });
    promise.then(value => {
      signal.removeEventListener("abort", abort);
      if (signal.aborted) {
        discard?.(value);
        reject(signal.reason);
      } else resolve(value);
    }, cause => {
      signal.removeEventListener("abort", abort);
      reject(cause);
    });
    if (signal.aborted) {
      signal.removeEventListener("abort", abort);
      abort();
    }
  });
}

async function fetchWithSignal(fetcher: typeof fetch, url: string, init: RequestInit, signal: AbortSignal): Promise<Response> {
  signal.throwIfAborted();
  // Dispose a late response at the same continuation that decides whether
  // to accept it; avoid a gap between separate promise handlers.
  return waitForSignal(fetcher(url, { ...init, signal }), signal, response => {
    void response.body?.cancel().catch(() => {});
  });
}

export async function readJsonBounded(response: Response, limit: number, signal?: AbortSignal): Promise<any> {
  if (signal?.aborted) {
    void response.body?.cancel().catch(() => {});
    signal.throwIfAborted();
  }
  // Even an undecodable response has a usable request-id header for diagnosis.
  const context = {};
  rememberRequestId(context, response);
  const media = (response.headers.get("content-type") ?? "").split(";")[0].trim().toLowerCase();
  if (media !== "" && media !== "application/json" && media !== "text/plain" && !media.endsWith("+json")) {
    void response.body?.cancel().catch(() => {});
    throw failure("CLIENT.PROTOCOL_ERROR", "응답이 JSON이 아님", context);
  }
  const declared = Number(response.headers.get("content-length"));
  if (Number.isFinite(declared) && declared > limit) {
    void response.body?.cancel().catch(() => {});
    throw failure("CLIENT.PROTOCOL_ERROR", "응답이 크기 상한을 넘음", context);
  }
  const reader = response.body?.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  const abort = () => { void reader?.cancel(signal?.reason).catch(() => {}); };
  signal?.addEventListener("abort", abort, { once: true });
  try {
    if (signal?.aborted) abort();
    while (reader) {
      signal?.throwIfAborted();
      const { done, value } = await reader.read().catch(cause => {
        // Fetch reports an incomplete response body as a TypeError. Keep the
        // safe response-header request ID and stable network classification,
        // but do not disguise explicit cancellation or other reader errors.
        signal?.throwIfAborted();
        if (cause instanceof TypeError) throw failure("CLIENT.NETWORK_ERROR", "응답 본문 수신 실패", context);
        throw cause;
      });
      signal?.throwIfAborted();
      if (done) break;
      total += value.byteLength;
      if (total > limit) {
        void reader.cancel().catch(() => {});
        throw failure("CLIENT.PROTOCOL_ERROR", "응답이 크기 상한을 넘음", context);
      }
      chunks.push(value);
    }
  } finally {
    signal?.removeEventListener("abort", abort);
    reader?.releaseLock();
  }
  signal?.throwIfAborted();
  const bytes = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, offset);
    offset += chunk.byteLength;
  }
  let parsed: any;
  try {
    parsed = parseWireJson(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
  } catch {
    throw failure("CLIENT.PROTOCOL_ERROR", "응답 본문이 JSON이 아님", context);
  }
  // A proxy/error status can carry an AIP refusal, but cannot certify a
  // successful read, event page or write receipt. Retain header correlation
  // without trusting a contradictory success envelope.
  if (parsed?.ok === true && (response.status < 200 || response.status >= 300)) {
    throw failure("CLIENT.PROTOCOL_ERROR", "HTTP 오류 상태의 성공 응답 거부", context);
  }
  return parsed;
}

/** 빈 문자열은 "토큰 없음"이 아니다. 서버는 이를 세션 오류로 답해 원인이 가려지므로 먼저 이름 붙여 거절한다. */
export function assertToken(token: unknown, what = "토큰"): void {
  if (token !== null && (typeof token !== "string" || token.trim() === "")) {
    throw failure("CLIENT.INVALID_TOKEN", `${what}이 비어 있습니다. 로그인하지 않은 호출은 빈 문자열이 아니라 null을 주세요`);
  }
}

export function connect(base: string, initialToken: string | null, fetchImpl: typeof fetch = fetch, options: { identityKinds?: Readonly<Record<string,"uuid"|"bigint">>; contractFingerprint?: string; idWire?: IdWireKind; maxResponseBytes?: number; validateRead?: (query: unknown, rows: unknown[]) => void; validateWrite?: (request: unknown, response: unknown, observational?: boolean) => void } = {}) {
  assertToken(initialToken);
  // A base is a route prefix, not a path with an extra separator. Preserve
  // the caller's prefix and origin while matching Python and compatibility
  // clients' treatment of copied deployment URLs.
  base = base.replace(/\/+$/u, "");
  const identityKinds = options.identityKinds === undefined ? undefined : structuredClone(options.identityKinds);
  if (identityKinds !== undefined && (identityKinds === null || typeof identityKinds !== "object" || Array.isArray(identityKinds) || Object.values(identityKinds).some(kind => kind !== "uuid" && kind !== "bigint"))) {
    throw failure("CLIENT.PROTOCOL_ERROR", "Id 종류 계약 형식 오류");
  }
  const expectedFingerprint = options.contractFingerprint;
  const resultWire = options.idWire;
  const validateRead = options.validateRead;
  const validateWrite = options.validateWrite;
  const maxResponseBytes = options.maxResponseBytes ?? DEFAULT_MAX_RESPONSE_BYTES;
  if (!Number.isSafeInteger(maxResponseBytes) || maxResponseBytes <= 0) {
    throw Object.assign(new Error("응답 크기 상한 형식 오류"), { code: "CLIENT.PROTOCOL_ERROR" });
  }
  if (resultWire !== undefined && !isIdWire(resultWire)) {
    throw Object.assign(new Error("Id wire 형식 오류"), { code: "CLIENT.PROTOCOL_ERROR" });
  }
  if (expectedFingerprint !== undefined && (typeof expectedFingerprint !== "string" || /^[a-f0-9]{64}$/.exec(expectedFingerprint)?.[0] !== expectedFingerprint)) {
    throw Object.assign(new Error("계약 식별값 형식 오류"), { code: "CLIENT.PROTOCOL_ERROR" });
  }
  let token = initialToken;
  let generation = 0;
  let streamScope = new AbortController();
  let principal: string | null | undefined;
  let principalChanged = false;
  let checking: Promise<SessionInfo & {expiresAt:number}> | undefined;
  let renewalQueue: Promise<unknown> = Promise.resolve();
  const cache = createCache();
  cache.setActor(`${generation}:${token}`);
  const pending = new Map<string, Pending>();
  const flights = new Map<string, { record: Pending; text: string; promise: Promise<any> }>();
  function freezeOutcome(res: any) {
    if (resultWire === undefined) return res;
    // Responses are already parsed, validated JSON. Freeze all nested receipt
    // fields, including compose spans and write-extension Record/Json output,
    // before sharing the outcome with another pending caller.
    return freezeDataTree(res);
  }
  async function postWithToken(path: string, body: unknown, credential: string | null, extra: Record<string, string> = {}, signal?: AbortSignal) {
    const headers: Record<string, string> = { "content-type": "application/json", ...extra };
    if (credential) headers["authorization"] = `Bearer ${credential}`;
    if (expectedFingerprint !== undefined && (["/read", "/apply", "/status", "/extension", "/operation", "/operation/stream"].includes(path) || MANAGED_PATHS.has(path))) {
      headers["x-aip-contract"] = expectedFingerprint;
    }
    // A service never redirects an API call; following one would resend the body (and for 307/308 the whole request) to another origin.
    signal?.throwIfAborted();
    const init: RequestInit = { method: "POST", headers, body: encodeRequest(body), redirect: "error", credentials: "omit" };
    const r = await (signal ? fetchWithSignal(fetchImpl, base + path, init, signal) : fetchImpl(base + path, init));
    const parsed = await readJsonBounded(r, maxResponseBytes, signal);
    signal?.throwIfAborted();
    // The body contract is untouched; the id travels in a header and is linked to the parsed body for the failures built from it.
    rememberRequestId(parsed, r);
    return parsed;
  }
  const post = (path: string, body: unknown, extra: Record<string, string> = {}) => postWithToken(path, body, token, extra);
  async function describe(credential: string | null): Promise<SessionInfo & {expiresAt:number}> {
    const started = performance.now();
    const res = await postWithToken("/session", {}, credential);
    if (res?.ok === false && typeof res.code === "string") throw failure(res.code, res.code, res);
    const info = sessionInfo(res, credential !== null);
    if (!info) throw failure("CLIENT.PROTOCOL_ERROR", "세션 응답 계약 오류", res);
    return {...info, expiresAt: info.remainingMs === null ? Infinity : started + info.remainingMs};
  }
  function advanceSession(expiresAt: number) {
    generation++;
    checking = undefined;
    const previousScope = streamScope;
    streamScope = new AbortController();
    cache.setActor(`${generation}:${token}`);
    cache.setDeadline(expiresAt);
    previousScope.abort(new ScopeChanged("구독 중 세션이 바뀜"));
  }
  function verifySession() {
    if (!checking) {
      const startedGeneration = generation;
      const credential = token;
      // A fresh session check must never expose a cached read while pending
      // or after failure. The remembered identity remains for safe renewal.
      cache.invalidate();
      cache.setDeadline(0);
      const flight = Promise.resolve().then(() => describe(credential)).then(info => {
        if (startedGeneration !== generation) throw new ScopeChanged("세션 확인 중 토큰이 바뀜");
        if (principal !== undefined && principal !== info.actorId) {
          principalChanged = true;
          advanceSession(0);
          throw failure("WIRE.UNAUTHENTICATED", "Verified session principal changed");
        }
        principalChanged = false;
        principal = info.actorId;
        cache.setDeadline(info.expiresAt);
        return info;
      }).finally(() => { if (checking === flight) checking = undefined; });
      checking = flight;
    }
    return checking;
  }
  async function ensurePrincipal() {
    if (principalChanged) throw failure("WIRE.UNAUTHENTICATED", "Verified session principal changed");
    if (principal !== undefined) return principal;
    return (await verifySession()).actorId;
  }
  async function send(record: Pending, key: string, auth: AuthContext, extra: Record<string, string> = {}) {
    if (auth.generation !== generation || principalChanged) return null;
    record.attempts++;
    try {
      const res = await postWithToken("/apply", { request: record.request, key }, auth.token, extra);
      if (auth.generation !== generation) return null;
      record.lastRetry = retryOf(res) ?? record.lastRetry;
      const attemptId = requestIdOf(res);
      if (attemptId !== undefined) record.lastRequestId = attemptId;
      const extensionWrite = record.request !== null && typeof record.request === "object" && Object.hasOwn(record.request, "extension");
      if (res?.ok === true && expectedFingerprint !== undefined && res.contractFingerprint !== undefined && res.contractFingerprint !== expectedFingerprint) return null;
      if (!validWriteResponse(res, resultWire, extensionWrite,record.request,identityKinds)) return null;
      if (res.ok && extensionWrite) {
        if (!validateWrite) return null;
        validateWrite(record.request, res);
      }
      return UNSETTLED.has(res.code) || (record.attempts > 1 && NOT_EXECUTED.has(res.code)) ? null : res;
    } catch (cause) {
      if (auth.generation === generation) {
        record.lastRequestId = requestIdOf(cause) ?? record.lastRequestId;
      }
      return null;
    }
  }
  function settle(key: string, record: Pending, res: any) {
    // A failed outcome names its request so that the rejection can be reported; a success carries nothing extra.
    const requestId = requestIdOf(res);
    if (res?.ok === false && res.requestId !== requestId) {
      res = { ...res };
      if (requestId === undefined) delete res.requestId;
      else res.requestId = requestId;
    }
    if (res?.ok === false && Object.hasOwn(res, "retry") && retryOf(res) === undefined) {
      res = { ...res };
      delete res.retry;
    }
    res = freezeOutcome(res);
    record.outcome = res;
    if (pending.get(key) === record) {
      pending.delete(key);
      cache.resolveUnknown();
    }
    if (res.ok) cache.onWrite({ status: "ok", changed: res.tags });
    return res;
  }
  async function runApply(record: Pending, key: string, auth: AuthContext, opts: ApplyOptions) {
    let res = await send(record, key, auth, opts.dropResponse ? { "x-spike-drop-response": "1" } : {});
    if (record.outcome) return record.outcome;
    if (res) {
      const outcome = settle(key, record, res);
      return record.attempts > 1 ? freezeOutcome({ ...outcome, recovered: true }) : outcome;
    }
    for (let i = 0; i < (opts.retries ?? 2); i++) {
      if (auth.generation !== generation) break;
      res = await send(record, key, auth);
      if (record.outcome) return record.outcome;
      if (res) return freezeOutcome({ ...settle(key, record, res), recovered: true });
    }
    throw new WriteUnsettled(key, structuredClone(record.request), record.lastRequestId, record.lastRetry);
  }
  async function apply(request: unknown, opts: ApplyOptions = {}) {
    // 전송 전 직렬화 오류는 미확정 쓰기가 아니다. JSON으로 고정해 호출자 변경과 재시도를 분리한다.
    let snapshot: unknown;
    let text: string;
    try {
      snapshot = JSON.parse(encodeRequestJson(request));
      if (!snapshot || typeof snapshot !== "object" || Array.isArray(snapshot) || !validJson(snapshot)) throw new Error("invalid JSON");
      text = writeIdentity(snapshot);
    } catch {
      throw failure("WIRE.BAD_VALUE", "Invalid write request JSON");
    }
    let options: ApplyOptions;
    try {
      if (!opts || typeof opts !== "object" || Array.isArray(opts)) throw new Error("invalid options");
      options = JSON.parse(encodeRequestJson(opts)) as ApplyOptions;
    } catch {
      throw failure("WIRE.BAD_VALUE", "Invalid write options");
    }
    if (options.dropResponse !== undefined && typeof options.dropResponse !== "boolean") {
      throw failure("WIRE.BAD_VALUE", "Invalid write response option");
    }
    if (options.key !== undefined && !validRequestKey(options.key)) {
      throw failure("WIRE.BAD_REQUEST", "Invalid write key");
    }
    if (options.retries !== undefined && (!Number.isSafeInteger(options.retries) || options.retries < 0)) {
      throw failure("WIRE.BAD_VALUE", "Invalid write retry count");
    }
    // Choose an implicit key only after authentication resolves. Concurrent
    // first calls must see the same pending record, not mint two write keys.
    const startedGeneration = generation;
    await ensurePrincipal();
    if (startedGeneration !== generation) throw new ScopeChanged("쓰기 시작 중 세션이 바뀜");
    return startApply(snapshot, text, options);
  }
  function startApply(snapshot: unknown, text: string, options: ApplyOptions) {
    // WriteUnsettled 뒤에 키 없이 같은 요청을 다시 부르면 새 키는 이미 커밋된 쓰기를 한 번 더 실행한다. 같은 본문의
    // 미확정 쓰기가 있으면 그 키를 쓴다. 같은 요청을 의도적으로 두 번 쓰려면 호출자가 서로 다른 key를 준다.
    let key = options.key;
    if (key === undefined) {
      for (const [pendingKey, record] of pending) {
        if (writeIdentity(record.request) === text) {
          key = pendingKey;
          break;
        }
      }
    }
    key ??= crypto.randomUUID();
    const flightKey = `${generation}:${key}`;
    const flight = flights.get(flightKey);
    let record = pending.get(key);
    if ((flight && flight.text !== text) || (record && writeIdentity(record.request) !== text)) {
      return freezeOutcome({ ok: false, code: "WIRE.IDEMPOTENCY_MISMATCH" });
    }
    if (flight) return flight.promise;
    if (!record) {
      record = { request: snapshot, attempts: 0 };
      pending.set(key, record);
      cache.onWrite({ status: "unknown" });
    }
    const promise = runApply(record, key, { token, generation }, options).finally(() => flights.delete(flightKey));
    flights.set(flightKey, { record, text, promise });
    return promise;
  }
  async function retryPending() {
    const out = [];
    const startedGeneration = generation;
    for (const [key, record] of [...pending]) {
      if (startedGeneration !== generation) break;
      try {
        await ensurePrincipal();
        if (startedGeneration !== generation) break;
        // The snapshot may outlive a concurrent discard or successful retry.
        // Recheck the exact record immediately before starting the next flight.
        if (pending.get(key) !== record) continue;
        out.push(freezeOutcome({ ...(await startApply(record.request, writeIdentity(record.request), { key, retries: 0 })), key }));
      } catch (e) {
        if (!(e instanceof WriteUnsettled)) throw e;
      }
    }
    return resultWire === undefined ? out : Object.freeze(out);
  }
  function replaceSession(nextToken: string) {
    if (nextToken === null) return Promise.reject(failure("CLIENT.INVALID_TOKEN", "새 토큰이 없습니다. replaceSession에는 갱신된 토큰 문자열이 필요합니다"));
    try { assertToken(nextToken, "새 토큰"); } catch (error) { return Promise.reject(error); }
    const operation = renewalQueue.then(async () => {
      const current = principal === undefined ? await ensurePrincipal() : principal;
      const next = await describe(nextToken);
      if (current === null || next.actorId !== current) throw new ScopeConflict("다른 사용자 세션으로 미확정 쓰기를 이관할 수 없음");
      token = nextToken;
      principalChanged = false;
      advanceSession(next.expiresAt);
      return retryPending();
    });
    renewalQueue = operation.catch(() => {});
    return operation;
  }
  async function callPure(path: "/extension" | "/operation", field: "extension" | "operation", name: string, input: unknown, validateOutput?: (output: unknown) => void): Promise<unknown> {
      const snapshot = JSON.parse(encodeRequest(input));
      const startedGeneration = generation;
      await ensurePrincipal();
      if (startedGeneration !== generation) throw new ScopeChanged("확장을 읽는 동안 세션이 바뀜");
      const auth = { token, generation };
      const r = await postWithToken(path, { [field]: name, input: snapshot }, auth.token);
      if (auth.generation !== generation) throw new ScopeChanged("확장을 읽는 동안 세션이 바뀜");
      if (r?.ok === false && typeof r.code === "string") {
        if (r.code === "WIRE.CONTRACT_MISMATCH") cache.invalidate();
        throw failure(r.code, r.code, r);
      }
      if (r?.ok !== true) throw failure("CLIENT.PROTOCOL_ERROR", "확장 응답 형식 오류", r);
      if (expectedFingerprint === undefined || r.contractFingerprint !== expectedFingerprint) {
        cache.invalidate();
        throw failure("WIRE.CONTRACT_MISMATCH", "생성 확장 계약과 서버 계약이 다름", r);
      }
      if (!Object.hasOwn(r, "output")) throw failure("CLIENT.PROTOCOL_ERROR", "확장 출력 누락", r);
      // Validate the generated result while the envelope's transport metadata is
      // still available. Do not trust diagnostics in the malformed success body.
      if (validateOutput) {
        try { validateOutput(r.output); }
        catch (error) {
          const id = headerRequestIdOf(r);
          if (id !== undefined && error instanceof Error && (error as Error & {code?: string}).code === "CLIENT.PROTOCOL_ERROR") {
            throw Object.assign(error, {requestId:id});
          }
          throw error;
        }
      }
      return r.output as unknown;
  }
  async function callManaged(path: string, body: unknown, signal?: AbortSignal): Promise<unknown> {
    if (!MANAGED_PATHS.has(path)) {
      throw Object.assign(new Error("지원하지 않는 관리 경로"), { code: "CLIENT.PROTOCOL_ERROR" });
    }
    const snapshot = JSON.parse(encodeRequest(body));
    const startedGeneration = generation;
    signal?.throwIfAborted();
    await (signal ? waitForSignal(ensurePrincipal(), signal) : ensurePrincipal());
    signal?.throwIfAborted();
    if (startedGeneration !== generation) throw new ScopeChanged("관리 요청 중 세션이 바뀜");
    const auth = { token, generation };
    const jobMutation = path === "/jobs/enqueue" || path === "/jobs/cancel" || path === "/jobs/signal";
    let response;
    try {
      response = await postWithToken(path, snapshot, auth.token, {}, signal);
    } catch (cause) {
      // Submission or cancellation may have committed despite a lost/malformed reply.
      // Do not retry automatically or invalidate a different session's cache.
      if (jobMutation && auth.generation === generation) cache.invalidate();
      throw cause;
    }
    if (auth.generation !== generation) throw new ScopeChanged("관리 요청 중 세션이 바뀜");
    if (response?.ok === false && typeof response.code === "string") {
      if (jobMutation || response.code === "WIRE.CONTRACT_MISMATCH") cache.invalidate();
      throw failure(response.code, response.code, response);
    }
    if (response?.ok !== true) {
      if (jobMutation) cache.invalidate();
      throw failure("CLIENT.PROTOCOL_ERROR", "관리 응답 형식 오류", response);
    }
    if (expectedFingerprint === undefined || response.contractFingerprint !== expectedFingerprint) {
      cache.invalidate();
      throw failure("WIRE.CONTRACT_MISMATCH", "생성 관리 계약과 서버 계약이 다름", response);
    }
    // A durable job writes on the server, where this client cannot know which resource tags changed, so its own writes' tag invalidation
    // does not see them. A job that reached a terminal state (or whose result is read) may have written; a failed one may have written
    // before it failed. Drop the cached reads, as an unknown write outcome would. A job still running leaves the cache alone.
    const state = response.run?.state ?? response.run?.status;
    // A malformed mutation receipt may conceal a terminal outcome. Typed receipt validation
    // happens above this transport, so conservatively discard cached reads on unknown state.
    if (path === "/jobs/result" || ((path === "/jobs/status" || jobMutation) && typeof state === "string" && TERMINAL_JOB_STATES.has(state)) ||
        (jobMutation && !isCachePreservingJobState(response.run?.state, response.run?.status))) {
      cache.invalidate();
    }
    return response;
  }
  return {
    cache,
    post,
    async session() {
      return Object.freeze({ actorId: principal === undefined ? await ensurePrincipal() : principal });
    },
    /** Fresh server observation; does not renew the token or change the bound actor. */
    async checkSession(): Promise<SessionInfo> {
      const startedGeneration = generation;
      const info = await verifySession();
      if (startedGeneration !== generation) throw new ScopeChanged("세션 확인 중 토큰이 바뀜");
      return Object.freeze({ actorId: info.actorId, remainingMs: info.remainingMs });
    },
    pending: () => [...pending.keys()],
    /**
     * Observes the committed result of a write key and identical request without sending the write again: the stored success or
     * committed rejection, or `WIRE.NOT_FOUND` when nothing is committed yet. It never settles a pending write and never starts a new one.
     */
    async status(request: unknown, key: string) {
      let snapshot: unknown;
      try {
        snapshot = JSON.parse(encodeRequestJson(request));
        if (!snapshot || typeof snapshot !== "object" || Array.isArray(snapshot) || !validJson(snapshot)) throw new Error("invalid JSON");
        writeIdentity(snapshot);
      } catch {
        throw failure("WIRE.BAD_VALUE", "Invalid write request JSON");
      }
      if (!validRequestKey(key)) throw failure("WIRE.BAD_REQUEST", "Invalid write key");
      const startedGeneration = generation;
      await ensurePrincipal();
      if (startedGeneration !== generation) throw new ScopeChanged("쓰기 상태를 읽는 동안 세션이 바뀜");
      const auth = { token, generation };
      const res = await postWithToken("/status", { request: snapshot, key }, auth.token);
      if (auth.generation !== generation) throw new ScopeChanged("쓰기 상태를 읽는 동안 세션이 바뀜");
      if (res?.ok === true) {
        const extensionWrite = Object.hasOwn(snapshot as object, "extension");
        if (!validWriteResponse(res, resultWire, extensionWrite, snapshot, identityKinds) ||
            (expectedFingerprint !== undefined && res.contractFingerprint !== undefined && res.contractFingerprint !== expectedFingerprint)) {
          throw failure("CLIENT.PROTOCOL_ERROR", "Invalid committed write receipt", res);
        }
        // A known generated write extension must satisfy the same output
        // contract when observed as when its write receipt was received.
        // This is inspection only: never settle the pending record here.
        if (extensionWrite && validateWrite) {
          try { validateWrite(snapshot, res, true); }
          catch (cause) {
            const id = headerRequestIdOf(res);
            if (id !== undefined && cause instanceof Error && (cause as Error & {code?: string}).code === "CLIENT.PROTOCOL_ERROR") {
              throw Object.assign(cause, {requestId:id});
            }
            throw cause;
          }
        }
      } else if (res?.ok !== false || !validWireErrorCode(res.code)) {
        throw failure("CLIENT.PROTOCOL_ERROR", "Invalid write status response", res);
      }
      return freezeOutcome(res);
    },
    /**
     * 미확정 쓰기를 버린다. 서버가 그 요청을 실행하지 않았다고 확신할 때만 쓴다(예: 같은 키에 `BAD_REQUEST`를 받았다).
     * 커밋됐을 수 있는 쓰기를 버리면 결과를 영영 알 수 없다. 알 수 없는 키 또는 아직 전송 중인 요청이면 false다.
     */
    discardPending(key: string) {
      const record = pending.get(key);
      if (!record) return false;
      // An active attempt may still commit, even in a previous session generation.
      // Never release its cache fence or replace its flight with another request.
      if ([...flights.values()].some(flight => flight.record === record)) return false;
      pending.delete(key);
      cache.resolveUnknown();
      return true;
    },
    async read(query: unknown, acceptRows?: (rows: readonly unknown[]) => boolean) {
      const snapshot = JSON.parse(encodeRequest(query));
      const startedGeneration = generation;
      await ensurePrincipal();
      if (startedGeneration !== generation) throw new ScopeChanged("읽는 동안 세션이 바뀜");
      const auth = { token, generation };
      return cache.read(snapshot, async () => {
        const r = await postWithToken("/read", { query: snapshot }, auth.token);
        // 구세대 응답은 새 세대의 계약 검사·캐시 무효화에도 참여하지 않는다.
        if (auth.generation !== generation) throw new ScopeChanged("읽는 동안 세션이 바뀜");
        if (r?.ok === false && typeof r.code === "string") {
          if (r.code === "WIRE.CONTRACT_MISMATCH") cache.invalidate();
          throw failure(r.code, r.code, r);
        }
        if (r?.ok !== true) throw failure("CLIENT.PROTOCOL_ERROR", "읽기 응답 계약 오류", r);
        if (expectedFingerprint !== undefined && r.contractFingerprint !== expectedFingerprint) {
          cache.invalidate();
          throw failure("WIRE.CONTRACT_MISMATCH", "생성 계약과 서버 계약이 다름", r);
        }
        if (!Array.isArray(r.rows) || !Array.isArray(r.deps) || !r.deps.every((d: unknown) => typeof d === "string") ||
          (r.maxAgeMs !== undefined && (typeof r.maxAgeMs !== "number" || !Number.isFinite(r.maxAgeMs) || r.maxAgeMs < 0))) {
          throw failure("CLIENT.PROTOCOL_ERROR", "읽기 응답 계약 오류", r);
        }
        try { validateRead?.(snapshot, r.rows); }
        catch (cause) {
          if (cause instanceof Error && Object.getOwnPropertyDescriptor(cause, "code")?.value === "CLIENT.PROTOCOL_ERROR") {
            throw failure("CLIENT.PROTOCOL_ERROR", "읽기 값이 생성 계약과 다름", r);
          }
          throw cause;
        }
        if (acceptRows && !acceptRows(r.rows)) throw failure("CLIENT.PROTOCOL_ERROR", "Invalid aggregate response", r);
        return { rows: r.rows, deps: r.deps, maxAgeMs: r.maxAgeMs };
      }, acceptRows);
    },
    /** One read subscription. Reopening starts with a new snapshot, never an event cursor. */
    subscribeRead(query: unknown, signal?: AbortSignal): AsyncGenerator<{ readonly type: "snapshot" | "changed"; readonly rows: readonly unknown[] }, void, unknown> {
      const snapshot = JSON.parse(encodeRequest(query));
      const scope = streamScope.signal;
      const subscriptionGeneration = generation;
      return (async function* () {
        if (!expectedFingerprint || !validateRead) throw failure("CLIENT.PROTOCOL_ERROR", "읽기 구독에는 생성 계약이 필요함");
        const controller = new AbortController();
        const cancelScope = () => controller.abort(scope.reason);
        const cancelCaller = () => controller.abort(signal?.reason);
        scope.addEventListener("abort", cancelScope, { once: true });
        signal?.addEventListener("abort", cancelCaller, { once: true });
        if (scope.aborted) cancelScope();
        if (signal?.aborted) cancelCaller();
        try {
          controller.signal.throwIfAborted();
          await waitForSignal(ensurePrincipal(), controller.signal);
          controller.signal.throwIfAborted();
          const headers: Record<string, string> = { "content-type": "application/json", accept: "text/event-stream", "x-aip-contract": expectedFingerprint };
          if (token) headers.authorization = `Bearer ${token}`;
          const response = await fetchWithSignal(fetchImpl, base + "/events/subscribe", {
            method: "POST", headers, body: encodeRequest({ query: snapshot, contractFingerprint: expectedFingerprint }),
            redirect: "error", credentials: "omit",
          }, controller.signal);
          if (controller.signal.aborted) {
            void response.body?.cancel().catch(() => {});
            controller.signal.throwIfAborted();
          }
          // A successful query subscription is a full HTTP 200 response.
          // A partial or other 2xx response is not an authorized snapshot,
          // even if its body looks like SSE or a JSON admission refusal.
          if (response.ok && response.status !== 200) {
            const context = {};
            rememberRequestId(context, response);
            void response.body?.cancel().catch(() => {});
            throw failure("CLIENT.PROTOCOL_ERROR", "읽기 구독 응답 오류", context);
          }
          // AIP admission errors are ordinary explicit false JSON
          // envelopes, including HTTP 200. JSON success cannot be a read
          // subscription and remains a protocol error. Other media still
          // pass through the existing strict SSE parser.
          const media = (response.headers.get("content-type") ?? "").split(";", 1)[0].trim().toLowerCase();
          if (!response.ok || media === "application/json" || media.endsWith("+json")) {
            const rejected = await readJsonBounded(response, maxResponseBytes, controller.signal);
            rememberRequestId(rejected, response);
            controller.signal.throwIfAborted();
            if (rejected?.ok === false && typeof rejected.code === "string") throw failure(rejected.code, rejected.code, rejected);
            throw failure("CLIENT.PROTOCOL_ERROR", "읽기 구독 응답 오류", rejected);
          }
          // Stream frames do not carry a request identity. Correlate semantic
          // failures to the safe HTTP response-header ID, never frame data.
          const streamContext = {};
          rememberRequestId(streamContext, response);
          let lastDigest: string | undefined;
          for await (const event of readSse(response, controller.signal)) {
            controller.signal.throwIfAborted();
            let value: any;
            try { value = parseWireJson(event.data); }
            catch { throw failure("CLIENT.PROTOCOL_ERROR", "읽기 구독 JSON 오류", streamContext); }
            if (event.event === "error" && typeof value?.code === "string") throw failure(value.code, value.code, streamContext);
            const expectedType = lastDigest === undefined ? "snapshot" : "changed";
            if (event.event !== "message" || typeof event.id !== "string" || /^[a-f0-9]{64}$/.exec(event.id)?.[0] !== event.id ||
                event.id === lastDigest || value?.type !== expectedType || !Array.isArray(value.rows)) {
              throw failure("CLIENT.PROTOCOL_ERROR", "읽기 구독 응답 계약 오류", streamContext);
            }
            try { validateRead(snapshot, value.rows); }
            catch (cause) {
              // Generated row-value contract errors have no response context.
              // Preserve unrelated custom-validator failures unchanged.
              if (cause instanceof Error && Object.getOwnPropertyDescriptor(cause, "code")?.value === "CLIENT.PROTOCOL_ERROR") {
                throw failure("CLIENT.PROTOCOL_ERROR", cause.message, streamContext);
              }
              throw cause;
            }
            lastDigest = event.id;
            // The subscription has observed a newer server snapshot, but it
            // carries no read dependency tags. Invalidate instead of seeding
            // cache entries or letting an older in-flight read store stale rows.
            cache.invalidate();
            yield freezeDataTree({ type: expectedType, rows: value.rows as unknown[] });
          }
          controller.signal.throwIfAborted();
          if (lastDigest === undefined) throw failure("CLIENT.PROTOCOL_ERROR", "읽기 구독 snapshot 누락", streamContext);
        } catch (cause) {
          // A previous session's canceled stream must not invalidate the new
          // session's cache. Other terminal stream errors are not fresh data.
          if (subscriptionGeneration === generation && !controller.signal.aborted) cache.invalidate();
          throw cause;
        } finally {
          scope.removeEventListener("abort", cancelScope);
          signal?.removeEventListener("abort", cancelCaller);
          controller.abort();
        }
      })();
    },
    /**
     * One `operation stream` call. Yields each chunk after it was validated (`validateChunk`), in order, and returns the validated
     * terminal output. A stream that ends without a terminal frame is `CLIENT.STREAM_TRUNCATED`; the caller must not treat the chunks it
     * received as a complete result. Leaving the loop early (or aborting `signal`) closes the connection, which cancels the server side.
     */
    streamOperation(
      name: string, input: unknown, validateChunk: (chunk: unknown) => void, validateOutput: (output: unknown) => void,
      limits: { readonly maxChunks: number }, signal?: AbortSignal,
    ): AsyncGenerator<unknown, { readonly output: unknown; readonly chunks: number }, unknown> {
      const snapshot = JSON.parse(encodeRequest(input));
      const scope = streamScope.signal;
      const streamGeneration = generation;
      return (async function* () {
        if (!expectedFingerprint) throw failure("CLIENT.PROTOCOL_ERROR", "operation stream에는 생성 계약이 필요함");
        const controller = new AbortController();
        const cancelScope = () => controller.abort(scope.reason);
        const cancelCaller = () => controller.abort(signal?.reason);
        scope.addEventListener("abort", cancelScope, { once: true });
        signal?.addEventListener("abort", cancelCaller, { once: true });
        if (scope.aborted) cancelScope();
        if (signal?.aborted) cancelCaller();
        try {
          controller.signal.throwIfAborted();
          await waitForSignal(ensurePrincipal(), controller.signal);
          controller.signal.throwIfAborted();
          if (streamGeneration !== generation) throw new ScopeChanged("operation stream 시작 중 세션이 바뀜");
          const headers: Record<string, string> = { "content-type": "application/json", accept: "text/event-stream", "x-aip-contract": expectedFingerprint };
          if (token) headers.authorization = `Bearer ${token}`;
          const response = await fetchWithSignal(fetchImpl, base + "/operation/stream", {
            method: "POST", headers, body: encodeRequest({ operation: name, input: snapshot }), redirect: "error", credentials: "omit",
          }, controller.signal);
          if (controller.signal.aborted) {
            void response.body?.cancel().catch(() => {});
            controller.signal.throwIfAborted();
          }
          if (response.ok && response.status !== 200) {
            const context = {};
            rememberRequestId(context, response);
            void response.body?.cancel().catch(() => {});
            throw failure("CLIENT.PROTOCOL_ERROR", "operation stream 응답 오류", context);
          }
          // Everything the server can refuse before the stream starts is an ordinary JSON failure.
          const media = (response.headers.get("content-type") ?? "").split(";", 1)[0].trim().toLowerCase();
          if (!response.ok || media === "application/json" || media.endsWith("+json")) {
            const rejected = await readJsonBounded(response, maxResponseBytes, controller.signal);
            rememberRequestId(rejected, response);
            controller.signal.throwIfAborted();
            if (rejected?.ok === false && typeof rejected.code === "string") {
              if (rejected.code === "WIRE.CONTRACT_MISMATCH") cache.invalidate();
              throw failure(rejected.code, rejected.code, rejected);
            }
            throw failure("CLIENT.PROTOCOL_ERROR", "operation stream 응답 오류", rejected);
          }
          const context = {};
          rememberRequestId(context, response);
          let chunks = 0;
          let terminal: { readonly output: unknown; readonly chunks: number } | undefined;
          for await (const event of readSse(response, controller.signal)) {
            controller.signal.throwIfAborted();
            if (terminal !== undefined) throw failure("CLIENT.PROTOCOL_ERROR", "operation stream 종료 뒤 프레임", context);
            let value: any;
            try { value = parseWireJson(event.data); }
            catch { throw failure("CLIENT.PROTOCOL_ERROR", "operation stream JSON 오류", context); }
            if (event.event === "chunk") {
              // The server chunk envelope has exactly seq and chunk, as in
              // the Python SDK. Validate it before handing data to the caller.
              if (value === null || typeof value !== "object" || Array.isArray(value) ||
                  Object.keys(value).length !== 2 || !Object.hasOwn(value, "seq") || !Object.hasOwn(value, "chunk") ||
                  value.seq !== chunks + 1 || chunks >= limits.maxChunks ||
                  value.chunk === null || typeof value.chunk !== "object" || Array.isArray(value.chunk)) {
                throw failure("CLIENT.PROTOCOL_ERROR", "operation stream chunk 계약 오류", context);
              }
              try { validateChunk(value.chunk); }
              catch (cause) {
                if (cause instanceof Error && Object.getOwnPropertyDescriptor(cause, "code")?.value === "CLIENT.PROTOCOL_ERROR") {
                  throw failure("CLIENT.PROTOCOL_ERROR", cause.message, context);
                }
                throw cause;
              }
              chunks = value.seq;
              yield freezeDataTree(value.chunk);
            } else if (event.event === "done") {
              if (value?.ok !== true || value.chunks !== chunks || value.contractFingerprint !== expectedFingerprint) {
                if (value?.contractFingerprint !== expectedFingerprint) cache.invalidate();
                throw failure("CLIENT.PROTOCOL_ERROR", "operation stream 종료 프레임 계약 오류", context);
              }
              try { validateOutput(value.output); }
              catch (cause) {
                if (cause instanceof Error && Object.getOwnPropertyDescriptor(cause, "code")?.value === "CLIENT.PROTOCOL_ERROR") {
                  throw failure("CLIENT.PROTOCOL_ERROR", cause.message, context);
                }
                throw cause;
              }
              terminal = { output: freezeDataTree(value.output), chunks };
            } else if (event.event === "error" && value?.ok === false && typeof value.code === "string") {
              // The terminal failure keeps the server's own code and supported diagnostics.
              // Frame values do not carry the HTTP request identity; retain the validated response-header context.
              const terminalFailure = { ok: false, code: value.code, msg: value.msg, retry: value.retry, appCode: value.appCode };
              rememberRequestId(terminalFailure, response);
              throw failure(value.code, value.code, terminalFailure);
            } else {
              throw failure("CLIENT.PROTOCOL_ERROR", "operation stream 프레임 종류 오류", context);
            }
          }
          controller.signal.throwIfAborted();
          if (terminal === undefined) throw failure("CLIENT.STREAM_TRUNCATED", "operation stream이 종료 프레임 없이 끝남", context);
          return terminal;
        } finally {
          scope.removeEventListener("abort", cancelScope);
          signal?.removeEventListener("abort", cancelCaller);
          controller.abort();
        }
      })();
    },
    /** One browser query WebSocket: generated rows, fresh snapshots, no event cursor. */
    subscribeReadWebSocket(query: unknown, options: ReadWebSocketOptions = {}): AsyncGenerator<{
      readonly type: "snapshot" | "changed"; readonly rows: readonly unknown[];
    }, void, unknown> {
      const snapshot = JSON.parse(encodeRequest(query));
      if (!snapshot || typeof snapshot !== "object" || Array.isArray(snapshot) ||
          typeof snapshot.read !== "string" || !Array.isArray(snapshot.select)) {
        throw failure("WIRE.BAD_VALUE", "Query WebSocket requires a read selection");
      }
      if (!options || typeof options !== "object") throw failure("WIRE.BAD_VALUE", "Invalid query WebSocket options");
      const signal = options.signal;
      const Constructor = options.WebSocket ?? globalThis.WebSocket;
      const authTimeoutMs = options.authTimeoutMs ?? 5_000;
      const scope = streamScope.signal;
      const subscriptionGeneration = generation;
      const credential = token;
      const url = querySocketUrl(base);
      return (async function* () {
        if (!expectedFingerprint || !validateRead) throw failure("CLIENT.PROTOCOL_ERROR", "Query WebSocket requires a generated contract");
        if (credential === null) throw failure("WIRE.UNAUTHENTICATED", "Query WebSocket requires an authenticated principal");
        if (credential.length > 4096 || /[\s\p{Cc}\uD800-\uDFFF]/u.test(credential)) {
          throw failure("WIRE.BAD_VALUE", "Invalid query WebSocket token");
        }
        if (new TextEncoder().encode(JSON.stringify({ type: "subscribe", query: snapshot, contractFingerprint: expectedFingerprint })).byteLength > 16 * 1024) {
          throw failure("WIRE.PAYLOAD_TOO_LARGE", "Query WebSocket subscription exceeds the wire limit");
        }
        if (typeof Constructor !== "function") throw failure("WIRE.NOT_AVAILABLE", "WebSocket unavailable");
        if (!Number.isSafeInteger(authTimeoutMs) || authTimeoutMs < 100 || authTimeoutMs > 30_000) {
          throw failure("WIRE.BAD_VALUE", "Invalid query WebSocket authentication timeout");
        }
        const controller = new AbortController();
        const cancelScope = () => controller.abort(scope.reason);
        const cancelCaller = () => controller.abort(signal?.reason);
        scope.addEventListener("abort", cancelScope, { once: true });
        signal?.addEventListener("abort", cancelCaller, { once: true });
        if (scope.aborted) cancelScope();
        if (signal?.aborted) cancelCaller();
        try {
          controller.signal.throwIfAborted();
          const actor = await waitForSignal(ensurePrincipal(), controller.signal);
          controller.signal.throwIfAborted();
          // An old principal cache is not a new token lifetime. Ask the
          // server for a fresh bound session and match the existing actor.
          const started = Date.now();
          const session = await postWithToken("/session", {}, credential, {}, controller.signal);
          controller.signal.throwIfAborted();
          if (session?.ok === false && typeof session.code === "string") throw failure(session.code, session.code, session);
          const info = sessionInfo(session, true);
          const expiry = started + (info?.remainingMs ?? 0);
          if (!info || !Number.isSafeInteger(expiry)) {
            throw failure("CLIENT.PROTOCOL_ERROR", "Invalid query WebSocket session", session);
          }
          if (info.actorId !== actor) throw failure("WIRE.UNAUTHENTICATED", "Query WebSocket principal changed", session);
          for await (const update of readQueryWebSocket(url, credential, expiry, expectedFingerprint, snapshot,
            controller.signal, Constructor, authTimeoutMs, rows => validateRead(snapshot, rows))) {
            controller.signal.throwIfAborted();
            cache.invalidate();
            yield freezeDataTree({ type: update.type, rows: update.rows });
          }
          controller.signal.throwIfAborted();
        } catch (cause) {
          if (subscriptionGeneration === generation && !controller.signal.aborted) cache.invalidate();
          throw cause;
        } finally {
          scope.removeEventListener("abort", cancelScope);
          signal?.removeEventListener("abort", cancelCaller);
          controller.abort();
        }
      })();
    },
    callExtension: (name: string, input: unknown, validateOutput?: (output: unknown) => void) => callPure("/extension", "extension", name, input, validateOutput),
    callOperation: (name: string, input: unknown, validateOutput?: (output: unknown) => void) => callPure("/operation", "operation", name, input, validateOutput),
    callManaged,
    eventScope: () => streamScope.signal,
    apply,
    replaceSession,
    /** 미확정 쓰기를 같은 키로 다시 확정한다(네트워크 복구 뒤). */
    retryPending,
  };
}
