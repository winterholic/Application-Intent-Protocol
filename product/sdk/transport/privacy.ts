import type { ManagedSend } from "./infrastructure.ts";
import { failure } from "./request-id.ts";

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
function name(value: unknown): asserts value is string { if (typeof value !== "string" || !NAME.test(value)) fail("WIRE.BAD_VALUE"); }
function bounded(value: unknown, max: number): asserts value is string {
  if (typeof value !== "string" || value.length === 0 || value.length > max || /[\u0000-\u001f\uD800-\uDFFF]/u.test(value)) fail("WIRE.BAD_VALUE");
}

export function createPrivacyClient(send: ManagedSend, fingerprint: string) {
  if (typeof send !== "function" || !/^[a-f0-9]{64}$/u.test(fingerprint)) fail("WIRE.BAD_VALUE");
  async function call(path: string, body: Record<string, unknown>): Promise<Record<string, unknown>> {
    const result = await send(path, body);
    if (!record(result)) fail("CLIENT.PROTOCOL_ERROR");
    if (result.ok === false && typeof result.code === "string") throw failure(result.code, result.code, result);
    if (result.ok !== true) fail("CLIENT.PROTOCOL_ERROR", result);
    if (result.contractFingerprint !== fingerprint) fail("WIRE.CONTRACT_MISMATCH", result);
    return result;
  }
  const verify = Object.freeze({
    /** The answer is the same whether a code was sent, the resend floor held it back or the destination belongs to another account. */
    async start(purpose: string, target: string): Promise<Readonly<{ expiresInSecs: number }>> {
      name(purpose); bounded(target, 254);
      const r = await call("/verify/start", { purpose, target });
      return Object.freeze({ expiresInSecs: Number(r.expiresInSecs) });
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
      return Object.freeze({ id: r.id, expiresAt: r.expiresAt, bytes: Number(r.bytes) });
    },
    async getExport(id: string): Promise<Readonly<{ export: unknown; expiresAt: string }>> {
      bounded(id, 36);
      const r = await call("/privacy/export/get", { id });
      return Object.freeze({ export: r.export, expiresAt: String(r.expiresAt) });
    },
    /**
     * Erases the account's data target by target and returns the state of every target. `complete` is true only when all targets are
     * DONE; a FAILED target is named with a stable code and the operator can retry it. The account is closed either way.
     */
    async erase(): Promise<EraseResult> {
      const r = await call("/privacy/erase", { confirm: "erase-my-data" });
      if (typeof r.complete !== "boolean" || !record(r.request)) fail("CLIENT.PROTOCOL_ERROR", r);
      if (r.complete && (r.request.state !== "DONE" || !Array.isArray(r.request.targets)
          || r.request.targets.some((target: unknown) => !record(target) || target.state !== "DONE"))) {
        fail("CLIENT.PROTOCOL_ERROR", r);
      }
      return Object.freeze({ complete: r.complete, request: r.request as EraseStatus });
    },
    async eraseStatus(): Promise<EraseStatus> {
      const r = await call("/privacy/erase/status", {});
      if (!record(r.request)) fail("CLIENT.PROTOCOL_ERROR", r);
      return r.request as EraseStatus;
    },
  });
}
