// Explicit experimental read-only compatibility handshake. The default typed
// client is not altered and no pending write/session/key state is shared.
import type { ExtensionContractShape, OperationDescriptors } from "../../spikes/spike-v5-sdk/sdk/generic.ts";
import { assertToken, DEFAULT_MAX_RESPONSE_BYTES, readJsonBounded, validateRecord } from "../../spikes/spike-v6-transport/client/transport.ts";
import { freezeDataTree, snapshotJsonValue } from "../../spikes/spike-v6-transport/client/json-validation.ts";
import { failure, rememberRequestId } from "../../spikes/spike-v6-transport/client/request-id.ts";
import { SDK_IDENTITY } from "./version.ts";

const VERSION = "aip-operation-compatibility/1";
const fp = (value: unknown): value is string => typeof value === "string" && /^[a-f0-9]{64}$/.exec(value)?.[0] === value;
const object = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value);
const wireOk = (value: unknown): value is "decimal-string-v13" | "safe-number-v13" => value === "decimal-string-v13" || value === "safe-number-v13";
const operationName = (value: unknown): value is string => typeof value === "string" && value.length > 0 && value.length <= 128;
function canonical(value: unknown): string {
  return JSON.stringify(value, (_key, item) => object(item) ? Object.fromEntries(Object.keys(item).sort().map(key => [key, item[key]])) : item);
}
function snapshot(value: unknown): unknown {
  try { return snapshotJsonValue(value, DEFAULT_MAX_RESPONSE_BYTES); }
  catch { throw failure("WIRE.BAD_VALUE", "Invalid compatibility JSON"); }
}

export type CompatibilityReadSelection = {
  readonly serverFingerprint: string;
  readonly serverFactsDigest: string;
  readonly allowedOperations: readonly string[];
};

/** Separate, fixed-credential, read-only client. The peer pin and allowed
 * operations must come from the operator's explicitly approved manifest.
 * A matching descriptor is not authorization. The live service must enforce
 * its current authorization and deployment marker during every call. */
export function connectCompatibilityReads<O extends ExtensionContractShape<O>>(
  base: string, token: string,
  binding: { readonly fingerprint: string; readonly idWire: unknown; readonly __operations?: O; readonly operations: OperationDescriptors<O> },
  selection: CompatibilityReadSelection, fetchImpl: typeof fetch = fetch,
) {
  assertToken(token);
  if (typeof token !== "string") throw failure("CLIENT.INVALID_TOKEN", "Compatibility reads require an authenticated token");
  const selected = binding.fingerprint, wire = binding.idWire;
  const peer = selection.serverFingerprint, digest = selection.serverFactsDigest;
  if (!fp(selected) || !fp(peer) || !fp(digest) || selected === peer || !wireOk(wire)) throw failure("CLIENT.PROTOCOL_ERROR", "Invalid compatibility selection");
  const local = snapshot(binding.operations) as OperationDescriptors<O>;
  const names = snapshot(selection.allowedOperations);
  if (!object(local) || !Array.isArray(names) || names.length < 1 || names.length > 128 || !names.every(operationName) || new Set(names).size !== names.length) {
    throw failure("CLIENT.PROTOCOL_ERROR", "Invalid compatibility allowlist");
  }
  const allowed = new Set<string>(names);
  const localDescriptor = (name: string) => local[name as keyof O];
  for (const name of allowed) {
    const descriptor = localDescriptor(name);
    if (!Object.hasOwn(local, name) || !object(descriptor) || descriptor.lifetime !== "sync" || descriptor.effect !== "none" || !object(descriptor.input) || !object(descriptor.output)) {
      throw failure("WIRE.NOT_EXPOSED", "Not a locally declared synchronous read operation");
    }
  }
  const expected = { version: VERSION, serverFingerprint: peer, serverFactsDigest: digest };
  async function post(path: "/capabilities" | "/operation", body: unknown) {
    const response = await fetchImpl(base.replace(/\/+$/u, "") + path, { method: "POST", redirect: "error", credentials: "omit",
      headers: { "content-type": "application/json", authorization: `Bearer ${token}`, "x-aip-sdk": SDK_IDENTITY, "x-aip-contract": selected },
      body: JSON.stringify(snapshot(body)) });
    const parsed: unknown = await readJsonBounded(response, DEFAULT_MAX_RESPONSE_BYTES);
    rememberRequestId(parsed, response);
    if (object(parsed) && parsed.ok === false && typeof parsed.code === "string") throw failure(parsed.code, parsed.code, parsed);
    if (!response.ok || response.redirected || !object(parsed) || parsed.ok !== true) throw failure("CLIENT.PROTOCOL_ERROR", "Invalid compatibility response", parsed);
    if (parsed.contractFingerprint !== selected || parsed.idWire !== wire || !object(parsed.compatibility) || canonical(parsed.compatibility) !== canonical(expected)) {
      throw failure("WIRE.CONTRACT_MISMATCH", "Explicit compatibility identity was not matched", parsed);
    }
    return parsed;
  }
  async function discover() {
    const response = await post("/capabilities", { compatibility: VERSION });
    const operations = response.operations;
    if (!object(operations) || Object.keys(operations).length !== allowed.size || !Object.keys(operations).every(name => allowed.has(name) && canonical(operations[name]) === canonical(localDescriptor(name)))) {
      throw failure("WIRE.CONTRACT_MISMATCH", "Compatibility operation catalog differs from explicit local allowlist", response);
    }
    return freezeDataTree(response);
  }
  return Object.freeze({
    discover,
    async operation<const K extends keyof O & string>(name: K, input: O[K]["input"]): Promise<Readonly<O[K]["output"]>> {
      if (!allowed.has(name)) throw failure("WIRE.NOT_EXPOSED", "Operation is outside compatibility allowlist");
      const request = snapshot(input);
      const descriptor = localDescriptor(name);
      validateRecord(request, descriptor.input, wire, "WIRE.BAD_VALUE");
      await discover();
      const response = await post("/operation", { operation: name, input: request });
      validateRecord(response.output, descriptor.output, wire, "CLIENT.PROTOCOL_ERROR");
      return freezeDataTree(response.output) as Readonly<O[K]["output"]>;
    },
  });
}
