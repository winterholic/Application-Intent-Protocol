import type { ManagedSend } from "./infrastructure.ts";
import { failure } from "./request-id.ts";
import { freezeDataTree } from "./json-validation.ts";

// SEC-13 / SEC-14: identity verification, consent, data export and erase for the signed-in account. Every route acts only on that
// account. A delegation (`onBehalfOf`) is refused by the server on these routes.
export type EraseTarget = Readonly<{ target: string; state: "PENDING" | "DONE" | "FAILED"; attempts: number; code: string | null }>;
export type EraseStatus = Readonly<{ id: number; actorId: number; state: "PENDING" | "DONE" | "FAILED"; createdAt: string; completedAt: string | null; targets: readonly EraseTarget[] }>;
export type EraseResult = Readonly<{ complete: boolean; request: EraseStatus }>;
export type ConsentEntry = Readonly<{ purpose: string; version: string; given: boolean; at: string }>;
export type ExportReceipt = Readonly<{ id: string; expiresAt: string; bytes: number }>;

function fail(code: string, response?: unknown): never { throw failure(code, code, response); }
function record(value: unknown): value is Record<string, unknown> { return value !== null && typeof value === "object" && !Array.isArray(value); }
const NAME = /^[a-z][a-z0-9_]{0,31}$/u;
function name(value: unknown): asserts value is string { if (!privacyPurpose(value)) fail("WIRE.BAD_VALUE"); }
function bounded(value: unknown, max: number): asserts value is string {
  if (!privacyText(value, max)) fail("WIRE.BAD_VALUE");
}

function privacyPurpose(value: unknown): value is string {
  return typeof value === "string" && NAME.exec(value)?.[0] === value;
}
function privacyText(value: unknown, max: number): value is string {
  return typeof value === "string" && value.length > 0 && value.length <= max &&
    !/[\u0000-\u001f\uD800-\uDFFF]/u.test(value) && new TextEncoder().encode(value).length <= max;
}
function privacyReceipt(path: string, r: Record<string, unknown>): void {
  const invalid = () => fail("CLIENT.PROTOCOL_ERROR", r);
  const integer = (v: unknown, min: number, max: number) => typeof v === "number" && Number.isSafeInteger(v) && v >= min && v <= max;
  if (path === "/verify/start") {
    if (r.accepted !== true || !integer(r.expiresInSecs, 30, 86400)) invalid();
  } else if (path === "/verify/status") {
    if (typeof r.state !== "string" || !["PENDING", "ACTIVE", "SUSPENDED", "CLOSED"].includes(r.state) ||
        !Array.isArray(r.verified) || !r.verified.every(privacyPurpose) || new Set(r.verified).size !== r.verified.length) invalid();
  } else if (path === "/privacy/consents") {
    if (!Array.isArray(r.consents)) return invalid();
    const seen = new Set<string>();
    for (const item of r.consents) {
      if (!record(item) || !privacyPurpose(item.purpose) || !privacyText(item.version, 32) ||
          typeof item.given !== "boolean" || !privacyText(item.at, 128) || seen.has(item.purpose)) return invalid();
      seen.add(item.purpose);
    }
  } else if (path === "/privacy/export") {
    if (typeof r.id !== "string" || r.id.length !== 36 || !/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/u.test(r.id) ||
        !privacyText(r.expiresAt, 128) || !integer(r.bytes, 1, 5 * 1024 * 1024)) invalid();
  } else if (path === "/privacy/export/get") {
    if (!record(r.export) || !privacyText(r.expiresAt, 128)) invalid();
  }
}

function eraseReceipt(response: Record<string, unknown>, requireComplete: boolean): EraseStatus {
  const request = response.request;
  const invalid = () => fail("CLIENT.PROTOCOL_ERROR", response);
  if (!record(request) || !Number.isSafeInteger(request.id) || (request.id as number) <= 0 ||
      !Number.isSafeInteger(request.actorId) || !privacyText(request.createdAt, 128) ||
      (request.completedAt !== null && !privacyText(request.completedAt, 128)) || !Array.isArray(request.targets)) return invalid();
  const seen = new Set<string>();
  let failed = false, pending = false;
  for (const target of request.targets) {
    if (!record(target) || typeof target.target !== "string" || !target.target || seen.has(target.target) ||
        typeof target.state !== "string" || !["DONE", "PENDING", "FAILED"].includes(target.state) ||
        !Number.isSafeInteger(target.attempts) || (target.attempts as number) < 0 || (target.attempts as number) > 2147483647 ||
        (target.code !== null && typeof target.code !== "string")) return invalid();
    seen.add(target.target);
    failed ||= target.state === "FAILED";
    pending ||= target.state === "PENDING";
  }
  const state = failed ? "FAILED" : pending ? "PENDING" : "DONE";
  if (request.state !== state || (requireComplete && response.complete !== (state === "DONE"))) return invalid();
  // The public receipt is deeply readonly. Own the validated snapshot so
  // callers cannot mutate a shared transport fixture or later status result.
  return freezeDataTree(structuredClone(request)) as EraseStatus;
}

function privacyMutationReceipt(path: string, body: Record<string, unknown>, reply: Record<string, unknown>): void {
  if (path === "/verify/confirm") {
    if (reply.verified !== true || reply.purpose !== body.purpose) fail("CLIENT.PROTOCOL_ERROR", reply);
  } else if (path === "/privacy/consent") {
    if (reply.purpose !== body.purpose || reply.version !== body.version ||
        reply.given !== (body.action === "give")) fail("CLIENT.PROTOCOL_ERROR", reply);
  }
}

export function createPrivacyClient(send: ManagedSend, fingerprint: string) {
  if (typeof send !== "function" || typeof fingerprint !== "string" || !/^[a-f0-9]{64}$/u.test(fingerprint) || fingerprint.length !== 64) fail("WIRE.BAD_VALUE");
  async function call(path: string, body: Record<string, unknown>): Promise<Record<string, unknown>> {
    const result = await send(path, body);
    if (!record(result)) fail("CLIENT.PROTOCOL_ERROR");
    if (result.ok === false && typeof result.code === "string") throw failure(result.code, result.code, result);
    if (result.ok !== true) fail("CLIENT.PROTOCOL_ERROR", result);
    if (result.contractFingerprint !== fingerprint) fail("WIRE.CONTRACT_MISMATCH", result);
    privacyReceipt(path, result);
    privacyMutationReceipt(path, body, result);
    return result;
  }
  const verify = Object.freeze({
    /** The answer is the same whether a code was sent, the resend floor held it back or the destination belongs to another account. */
    async start(purpose: string, target: string): Promise<Readonly<{ expiresInSecs: number }>> {
      name(purpose); bounded(target, 254);
      const r = await call("/verify/start", { purpose, target });
      return Object.freeze({ expiresInSecs: r.expiresInSecs as number });
    },
    /** A wrong, expired, locked or unknown code all reject with `WIRE.VERIFICATION_FAILED`. */
    async confirm(purpose: string, target: string, code: string): Promise<void> {
      name(purpose); bounded(target, 254); bounded(code, 16);
      await call("/verify/confirm", { purpose, target, code });
    },
    async status(): Promise<Readonly<{ state: string; verified: readonly string[] }>> {
      const r = await call("/verify/status", {});
      if (typeof r.state !== "string" || !Array.isArray(r.verified)) fail("CLIENT.PROTOCOL_ERROR", r);
      return Object.freeze({ state: r.state, verified: Object.freeze([...(r.verified as string[])]) });
    },
  });
  const consent = Object.freeze({
    async give(purpose: string, version: string): Promise<void> { name(purpose); bounded(version, 32); await call("/privacy/consent", { purpose, version, action: "give" }); },
    async withdraw(purpose: string, version: string): Promise<void> { name(purpose); bounded(version, 32); await call("/privacy/consent", { purpose, version, action: "withdraw" }); },
    async list(): Promise<readonly ConsentEntry[]> {
      const r = await call("/privacy/consents", {});
      if (!Array.isArray(r.consents)) fail("CLIENT.PROTOCOL_ERROR", r);
      return Object.freeze((r.consents as ConsentEntry[]).map((c) => Object.freeze({ ...c })));
    },
  });
  return Object.freeze({
    verify,
    consent,
    /** Builds an export of the account's own data. It expires; fetch it with `getExport`. */
    async exportData(): Promise<ExportReceipt> {
      const r = await call("/privacy/export", {});
      if (typeof r.id !== "string" || typeof r.expiresAt !== "string") fail("CLIENT.PROTOCOL_ERROR", r);
      return Object.freeze({ id: r.id, expiresAt: r.expiresAt, bytes: r.bytes as number });
    },
    async getExport(id: string): Promise<Readonly<{ export: unknown; expiresAt: string }>> {
      bounded(id, 36);
      const r = await call("/privacy/export/get", { id });
      return Object.freeze({ export: r.export, expiresAt: r.expiresAt as string });
    },
    /**
     * Erases the account's data target by target and returns the state of every target. `complete` is true only when all targets are
     * DONE; a FAILED target is named with a stable code and the operator can retry it. The account is closed either way.
     */
    async erase(): Promise<EraseResult> {
      const r = await call("/privacy/erase", { confirm: "erase-my-data" });
      return Object.freeze({ complete: r.complete as boolean, request: eraseReceipt(r, true) });
    },
    async eraseStatus(): Promise<EraseStatus> {
      const r = await call("/privacy/erase/status", {});
      return eraseReceipt(r, false);
    },
  });
}
