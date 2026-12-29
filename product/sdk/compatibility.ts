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

const VERSION_2 = "aip-operation-compatibility/2";
const SELECTED_ACTIONS: ReadonlyArray<readonly [string, string]> = [["apply", ""], ["extension", ""], ["create", ".$create"], ["compose", ".$compose"], ["upsert", ".$upsert"]];

/** The action names an `/apply` or `/status` request carries (one per bundle step), spelled as the server reads them. */
function writeActions(request: unknown): string[] | undefined {
  const action = (step: unknown): string | undefined => {
    if (!object(step)) return undefined;
    for (const [key, suffix] of SELECTED_ACTIONS) if (typeof step[key] === "string") return `${step[key]}${suffix}`;
    return undefined;
  };
  if (!object(request)) return undefined;
  const steps = "atomic" in request ? request.atomic : [request];
  if (!Array.isArray(steps) || steps.length < 1 || steps.length > 256) return undefined;
  const names = steps.map(action);
  return names.every((name): name is string => name !== undefined) ? names : undefined;
}

export type CompatibilitySelection = {
  readonly serverFingerprint: string;
  readonly serverFactsDigest: string;
  /** Approved shared synchronous read operations. */
  readonly operations?: readonly string[];
  /** Approved `/read` targets: `Resource` or `Resource.aggregate`. */
  readonly resourceReads?: readonly string[];
  /** Approved write actions: `Resource.transition`, `Resource.$create`, `Resource.$upsert`, `Resource.$compose`, `Resource.extension`. */
  readonly writes?: readonly string[];
  /** Approved durable jobs. */
  readonly jobs?: readonly string[];
};

/** Explicit cross-version client for manifest version 2: the reads, writes and durable jobs an operator approved for the peer contract
 * this process was built for. Every call is checked against the operator's lists before it is sent, the server's catalog must equal
 * those lists, and every reply must echo the pin and name the approved peer. The caller supplies the idempotency key of a write or
 * an enqueue and decides about retries: nothing here retries, migrates keys or falls back to the default client. */
export function connectCompatibility<O extends ExtensionContractShape<O>>(
  base: string, token: string,
  binding: { readonly fingerprint: string; readonly idWire: unknown; readonly __operations?: O; readonly operations: OperationDescriptors<O> },
  selection: CompatibilitySelection, fetchImpl: typeof fetch = fetch,
) {
  assertToken(token);
  if (typeof token !== "string") throw failure("CLIENT.INVALID_TOKEN", "Compatibility requires an authenticated token");
  const selected = binding.fingerprint, wire = binding.idWire;
  const peer = selection.serverFingerprint, digest = selection.serverFactsDigest;
  if (!fp(selected) || !fp(peer) || !fp(digest) || selected === peer || !wireOk(wire)) throw failure("CLIENT.PROTOCOL_ERROR", "Invalid compatibility selection");
  const local = snapshot(binding.operations) as OperationDescriptors<O>;
  const lists = (["operations", "resourceReads", "writes", "jobs"] as const).map((key) => {
    const names = snapshot(selection[key] ?? []);
    if (!Array.isArray(names) || names.length > 128 || !names.every(operationName) || new Set(names).size !== names.length) {
      throw failure("CLIENT.PROTOCOL_ERROR", "Invalid compatibility allowlist");
    }
    return new Set<string>(names);
  });
  const [operations, resourceReads, writes, jobs] = lists;
  if (!object(local) || lists.every((list) => list.size === 0)) throw failure("CLIENT.PROTOCOL_ERROR", "Invalid compatibility allowlist");
  const localDescriptor = (name: string) => local[name as keyof O];
  for (const name of operations) {
    const descriptor = localDescriptor(name);
    if (!Object.hasOwn(local, name) || !object(descriptor) || descriptor.lifetime !== "sync" || descriptor.effect !== "none" || !object(descriptor.input) || !object(descriptor.output)) {
      throw failure("WIRE.NOT_EXPOSED", "Not a locally declared synchronous read operation");
    }
  }
  for (const name of jobs) {
    const descriptor = localDescriptor(name);
    if (!Object.hasOwn(local, name) || !object(descriptor) || descriptor.lifetime !== "durable" || !object(descriptor.input)) {
      throw failure("WIRE.NOT_EXPOSED", "Not a locally declared durable job");
    }
  }
  const expected = { version: VERSION_2, serverFingerprint: peer, serverFactsDigest: digest };
  // An exact catalog contains every approved name once, regardless of order.
  const sameSet = (value: unknown, set: Set<string>) => Array.isArray(value) && value.length === set.size &&
    value.every((name) => typeof name === "string" && set.has(name)) && new Set(value).size === set.size;
  async function post(path: string, body: unknown): Promise<Record<string, unknown>> {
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
    const response = await post("/capabilities", { compatibility: VERSION_2 });
    const catalog = response.operations;
    const named = new Set<string>([...operations, ...jobs]);
    if (!object(catalog) || Object.keys(catalog).length !== named.size || !Object.keys(catalog).every(name => named.has(name) && canonical(catalog[name]) === canonical(localDescriptor(name)))
      || !sameSet(response.resourceReads, resourceReads) || !sameSet(response.writes, writes) || !sameSet(response.jobs, jobs)) {
      throw failure("WIRE.CONTRACT_MISMATCH", "Compatibility catalog differs from explicit local allowlist", response);
    }
    return freezeDataTree(response);
  }
  const key = (value: unknown) => {
    if (typeof value !== "string" || value.length < 1) throw failure("WIRE.BAD_REQUEST", "A write needs the caller's idempotency key");
    return value;
  };
  async function write(path: "/apply" | "/status", idempotencyKey: string, request: unknown) {
    const body = snapshot(request);
    const names = writeActions(body);
    if (names === undefined || !names.every((name) => writes.has(name))) throw failure("WIRE.NOT_EXPOSED", "Write is outside compatibility allowlist");
    key(idempotencyKey);
    await discover();
    return freezeDataTree(await post(path, { key: idempotencyKey, request: body }));
  }
  async function job(path: "/jobs/status" | "/jobs/result" | "/jobs/cancel", id: unknown) {
    if (jobs.size === 0) throw failure("WIRE.NOT_EXPOSED", "No job is approved by the compatibility allowlist");
    await discover();
    return freezeDataTree(await post(path, { id }));
  }
  return Object.freeze({
    discover,
    async operation<const K extends keyof O & string>(name: K, input: O[K]["input"]): Promise<Readonly<O[K]["output"]>> {
      if (!operations.has(name)) throw failure("WIRE.NOT_EXPOSED", "Operation is outside compatibility allowlist");
      const request = snapshot(input);
      const descriptor = localDescriptor(name);
      validateRecord(request, descriptor.input, wire, "WIRE.BAD_VALUE");
      await discover();
      const response = await post("/operation", { operation: name, input: request });
      validateRecord(response.output, descriptor.output, wire, "CLIENT.PROTOCOL_ERROR");
      return freezeDataTree(response.output) as Readonly<O[K]["output"]>;
    },
    async read(query: Record<string, unknown>) {
      const body = snapshot(query);
      const name = object(body) ? (typeof body.aggregate === "string" ? body.aggregate : body.read) : undefined;
      if (typeof name !== "string" || !resourceReads.has(name)) throw failure("WIRE.NOT_EXPOSED", "Read is outside compatibility allowlist");
      await discover();
      return freezeDataTree(await post("/read", { query: body }));
    },
    apply: (idempotencyKey: string, request: Record<string, unknown>) => write("/apply", idempotencyKey, request),
    status: (idempotencyKey: string, request: Record<string, unknown>) => write("/status", idempotencyKey, request),
    async enqueue<const K extends keyof O & string>(name: K, input: O[K]["input"], idempotencyKey: string, delayMs = 0) {
      if (!jobs.has(name)) throw failure("WIRE.NOT_EXPOSED", "Job is outside compatibility allowlist");
      key(idempotencyKey);
      const request = snapshot(input);
      validateRecord(request, localDescriptor(name).input, wire, "WIRE.BAD_VALUE");
      await discover();
      return freezeDataTree(await post("/jobs/enqueue", { operation: name, input: request, key: idempotencyKey, delayMs }));
    },
    jobStatus: (id: unknown) => job("/jobs/status", id),
    jobResult: (id: unknown) => job("/jobs/result", id),
    jobCancel: (id: unknown) => job("/jobs/cancel", id),
  });
}
