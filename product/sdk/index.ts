import { connectTypedExtensions } from "./transport/typed.ts";
import { SDK_IDENTITY, SDK_PROTOCOL } from "./version.ts";

export { SDK_IDENTITY, SDK_PROTOCOL, SDK_VERSION } from "./version.ts";

// Every request carries `x-aip-sdk: typescript/<version>`. The server only logs it for diagnostics and never rejects on it,
// so an old or unknown SDK is served as before. Headers given as a plain object or as a Headers instance both work.
function declareSdk(fetchImpl: typeof fetch): typeof fetch {
  return (input, init) => {
    const headers = new Headers(init?.headers);
    headers.set("x-aip-sdk", SDK_IDENTITY);
    return fetchImpl(input, { ...init, headers: Object.fromEntries(headers.entries()) });
  };
}

const DELEGATED_PATHS = new Set(["/read", "/apply", "/extension", "/jobs/enqueue"]);

/**
 * Delegated administrator access (SEC-07). Returns a `fetch` that names `subject` in `x-aip-on-behalf-of` on the routes that honor it
 * (`/read`, `/apply`, `/extension`, `/jobs/enqueue`); pass it as the `fetchImpl` of `connect`. The header is only a request: the server
 * needs an operator-created, unexpired, unrevoked grant for exactly this administrator, subject and operation, and refuses everything
 * else with one `WIRE.FORBIDDEN`. The request still runs as the signed-in administrator under their own policies. Other routes are sent
 * without the header. The header is meant for backend or admin tools: the server does not allow it from a browser origin (CORS).
 */
export function onBehalfOf(subject: string, fetchImpl: typeof fetch = fetch): typeof fetch {
  if (typeof subject !== "string" || !/^[A-Za-z0-9-]{1,64}$/u.test(subject)) {
    throw Object.assign(new Error("위임 대상 형식 오류"), { code: "WIRE.BAD_VALUE" });
  }
  return (input, init) => {
    if (typeof input !== "string" && !(input instanceof URL)) {
      throw Object.assign(new Error("onBehalfOf는 문자열 또는 URL 요청만 지원"), { code: "WIRE.BAD_VALUE" });
    }
    // The base URL may carry a path prefix, so match the route at the end of the path (`/events/read` is another route).
    const path = new URL(String(input)).pathname;
    if (path.endsWith("/events/read") || ![...DELEGATED_PATHS].some((route) => path.endsWith(route))) {
      return fetchImpl(input, init);
    }
    const headers = new Headers(init?.headers);
    headers.set("x-aip-on-behalf-of", subject);
    return fetchImpl(input, { ...init, headers: Object.fromEntries(headers.entries()) });
  };
}

const TENANT_PATHS = ["/read", "/apply", "/status", "/extension", "/operation"];
// Managed routes whose last segment collides with a data route (`/jobs/status`, `/verify/status`, `/privacy/erase/status`): the
// server resolves a tenant only on the data routes, and the Python SDK never sends the header on these.
const MANAGED_ROUTE = /\/(?:jobs|verify|erase|events|privacy|messages|files|objects|rag|oauth)\/[^/]+$/u;

/**
 * Active tenant (SEC-02). Returns a `fetch` that names `tenant` in `x-aip-tenant` on the data routes (`/read`, `/apply`, `/status`,
 * `/extension`, `/operation`); pass it as the `fetchImpl` of `connect`. The header is only an intent: the server resolves it against
 * the caller's active membership and answers one `WIRE.TENANT_FORBIDDEN` when there is none. A client is bound to one tenant for its
 * whole life; make a second client to act in another tenant, so a cached read of one tenant is never served to the other.
 */
export function withTenant(tenant: string | number | bigint, fetchImpl: typeof fetch = fetch): typeof fetch {
  const value = String(tenant);
  if (!/^(?:[1-9][0-9]{0,18}|[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})$/u.test(value)) {
    throw Object.assign(new Error("tenant 형식 오류"), { code: "WIRE.BAD_VALUE" });
  }
  return (input, init) => {
    if (typeof input !== "string" && !(input instanceof URL)) {
      throw Object.assign(new Error("withTenant는 문자열 또는 URL 요청만 지원"), { code: "WIRE.BAD_VALUE" });
    }
    const path = new URL(String(input)).pathname;
    // `/events/read` ends in `/read` but is another route.
    if (MANAGED_ROUTE.test(path) || !TENANT_PATHS.some((route) => path.endsWith(route))) return fetchImpl(input, init);
    const headers = new Headers(init?.headers);
    headers.set("x-aip-tenant", value);
    return fetchImpl(input, { ...init, headers: Object.fromEntries(headers.entries()) });
  };
}

/**
 * Compares the `protocol` a server reports (the `protocol` field of `/capabilities` or of the contract document) with the
 * protocol this SDK speaks. Returns a warning text when the majors differ and `undefined` otherwise, including when the server
 * reports nothing (older engines omit it). It never throws: the contract fingerprint remains the compatibility check. The typed
 * client does not call `/capabilities` itself, so a caller that reads it passes the value here.
 */
export function protocolWarning(serverProtocol: unknown, sdkProtocol: string = SDK_PROTOCOL): string | undefined {
  if (serverProtocol === undefined || serverProtocol === null) return undefined;
  const major = (value: unknown) => (typeof value === "string" ? /^aip-protocol\/(\d+)\.\d+$/u.exec(value)?.[1] : undefined);
  if (major(serverProtocol) !== undefined && major(serverProtocol) === major(sdkProtocol)) return undefined;
  const shown = typeof serverProtocol === "string" ? serverProtocol.slice(0, 40) : typeof serverProtocol;
  return `server protocol ${JSON.stringify(shown)} has a different major than this SDK (${sdkProtocol}); use the SDK and binding of the server's release`;
}

export type { TypedReadOptions } from "./transport/typed.ts";
export const connect: typeof connectTypedExtensions = (base, token, binding, fetchImpl = fetch, options = {}) =>
  connectTypedExtensions(base, token, binding, declareSdk(fetchImpl), options);
export { createInfrastructureClient, readSse } from "./transport/infrastructure.ts";
export { connectEventWebSocket, consumeEventWebSocket } from "./transport/websocket.ts";
export type { ReadWebSocketOptions } from "./transport/query-websocket.ts";
export { createPrivacyClient } from "./transport/privacy.ts";
export type { ConsentEntry, EraseResult, EraseStatus, EraseTarget, ExportReceipt } from "./transport/privacy.ts";
export { createRagClient } from "./transport/rag.ts";
export type { RagCitation, RagHit, RagAnswer, RagSearchOptions } from "./transport/rag.ts";
export type { BrowserEventSocket, BrowserEventSocketOptions, EventSubscription, RealtimeEvent, EventReconnectPolicy, ResumingEventSocketOptions, EventResumeError } from "./transport/websocket.ts";
export type {
  DeadLetter, DeadLetterPage, InfrastructureClient, ManagedSend, Message, MessageLease, MultipartPart, MultipartUpload,
  ObjectMethod, SignedObject, SignedPart, SseEvent,
} from "./transport/infrastructure.ts";
export { WriteUnsettled, ScopeConflict } from "./transport/transport.ts";
export { ruleRefusal, bulkFailures } from "./transport/request-id.ts";
export type { RuleRefusal, BulkFailure } from "./transport/request-id.ts";
export { ScopeChanged } from "./engine/cache.ts";
export type {
  EnqueueOptions, EventPage, FileMetadata, JobCompensation, JobCompensationStep, JobCompensationStepState, JobReceipt, JobRejection, JobResult, JobStatus,
  RetrievedFile,
} from "./transport/jobs.ts";
export type {
  RetryGuidance, ExtensionBinding, ExtensionContractShape, ScalarDescriptor, ApplyBinding, ApplyRequest, ApplyResult, ContractBinding, PendingResult,
  PrototypeBinding, WriteExtensionDescriptors, WriteExtensionResult,
  OperationBinding, OperationDescriptors, ReportRoot, ReportRow, ReportOptions,
  WriteBinding, CreateContractShape, ComposeContractShape, BundleRequest, BundleResult, ComposeRequest, ComposeResult, CreatedRow, PendingWrite,
} from "./engine/generic.ts";
export { connectCompatibility, connectCompatibilityReads } from "./compatibility.ts";
export type { CompatibilityReadSelection, CompatibilitySelection } from "./compatibility.ts";
export { fetchDeclarations, validateDeclarations, DECLARATIONS_VERSION } from "./transport/declarations.ts";
export type { CapabilityDeclarations, PublicDeclarations, OperationDeclaration } from "./transport/declarations.ts";
export type { SessionInfo } from "./transport/session.ts";
export { createAccounts, memoryCookieStore, AccountError } from "./transport/accounts.ts";
export type { Accounts, AccountsOptions, AccountSession, AccountErrorKind, LogInInput, RefreshCookie, RefreshCookieStore, SignUpInput } from "./transport/accounts.ts";
