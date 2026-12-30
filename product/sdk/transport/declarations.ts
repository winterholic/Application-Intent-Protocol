import { assertToken, readJsonBounded, DEFAULT_MAX_RESPONSE_BYTES } from "./transport.ts";
import { failure, rememberRequestId } from "./request-id.ts";

// DX-01 / DX-02: the caller-visible declaration catalog. `POST /capabilities {"projection":"aip-public-declarations/1"}` returns
// the same value `aip service catalog --public` prints for the definition. It lists what a caller may form a request from
// (names, types, ranges, budgets, lifetimes, workflow shape). It is a declaration, not a permission: every call is still
// authorized when it is made. The typed client does not call `/capabilities`, so this is a separate function.
export const DECLARATIONS_VERSION = "aip-public-declarations/1";
export const RUNTIME_FEATURES_VERSION = "aip-runtime-features/1";

export type OperationDeclaration = Readonly<{ lifetime: "sync" | "durable" | "stream"; effect: string; deadlineMs: number; input: Readonly<Record<string, unknown>>; output: Readonly<Record<string, unknown>> } & Record<string, unknown>>;
export type PublicDeclarations = Readonly<{
  version: typeof DECLARATIONS_VERSION;
  scope: "declared-public";
  authorization: "checked-on-call";
  idWire: string;
  resources: Readonly<Record<string, Readonly<Record<string, unknown>>>>;
  operations: Readonly<Record<string, OperationDeclaration>>;
  featuresInUse: Readonly<Record<string, readonly string[]>>;
  featureCatalog: string;
}>;
export type CapabilityDeclarations = Readonly<{
  contractFingerprint: string;
  idWire: string;
  protocol?: string;
  declarations: PublicDeclarations;
  runtime?: Readonly<{ version: typeof RUNTIME_FEATURES_VERSION; configured: Readonly<Record<string, boolean>> }>;
}>;

const ID_WIRES = new Set(["legacy", "safe-number-v13", "decimal-string-v13"]);
const LIFETIMES = new Set(["sync", "durable", "stream"]);
function record(value: unknown): value is Record<string, unknown> { return value !== null && typeof value === "object" && !Array.isArray(value); }
function bad(response: unknown, why: string): never { throw failure("CLIENT.PROTOCOL_ERROR", `Invalid capability declarations: ${why}`, response); }

function deepFreeze<T>(value: T): T {
  if (value !== null && typeof value === "object" && !Object.isFrozen(value)) {
    Object.freeze(value);
    for (const child of Object.values(value as object)) deepFreeze(child);
  }
  return value;
}

/** Validates the shape of a `/capabilities` projection reply. A reply that is not exactly this contract is refused whole. */
export function validateDeclarations(reply: unknown, pinned?: string): CapabilityDeclarations {
  if (!record(reply)) bad(reply, "not an object");
  if (reply.ok === false && typeof reply.code === "string") throw failure(reply.code, reply.code, reply);
  if (reply.ok !== true) bad(reply, "ok");
  const fingerprint = reply.contractFingerprint;
  if (typeof fingerprint !== "string" || !/^[a-f0-9]{64}$/u.test(fingerprint)) bad(reply, "contract fingerprint");
  if (pinned !== undefined && fingerprint !== pinned) throw failure("WIRE.CONTRACT_MISMATCH", "pinned contract differs from the server contract", reply);
  const idWire = reply.idWire ?? "legacy";
  if (typeof idWire !== "string" || !ID_WIRES.has(idWire)) bad(reply, "id wire");
  const declarations = reply.declarations;
  if (!record(declarations)) bad(reply, "declarations missing (server does not support the projection)");
  if (declarations.version !== DECLARATIONS_VERSION || declarations.scope !== "declared-public" || declarations.authorization !== "checked-on-call") bad(reply, "version");
  if (declarations.idWire !== idWire) bad(reply, "declarations id wire differs");
  if (!record(declarations.resources) || Object.values(declarations.resources).some((entry) => !record(entry))) bad(reply, "resources");
  if (!record(declarations.operations)) bad(reply, "operations");
  for (const descriptor of Object.values(declarations.operations)) {
    if (!record(descriptor) || typeof descriptor.lifetime !== "string" || !LIFETIMES.has(descriptor.lifetime) || !record(descriptor.input) || !record(descriptor.output)) bad(reply, "operation descriptor");
    if (descriptor.lifetime === "stream" && (!record(descriptor.chunk) || !Number.isSafeInteger(descriptor.maxChunks))) bad(reply, "stream descriptor");
  }
  if (!record(declarations.featuresInUse) || Object.values(declarations.featuresInUse).some((names) => !Array.isArray(names) || names.some((name) => typeof name !== "string"))) bad(reply, "featuresInUse");
  if (typeof declarations.featureCatalog !== "string") bad(reply, "featureCatalog");
  let runtime: CapabilityDeclarations["runtime"];
  if (reply.runtime !== undefined) {
    const value = reply.runtime;
    if (!record(value) || value.version !== RUNTIME_FEATURES_VERSION || !record(value.configured) || Object.values(value.configured).some((on) => typeof on !== "boolean")) bad(reply, "runtime");
    runtime = value as CapabilityDeclarations["runtime"];
  }
  const result: Record<string, unknown> = { contractFingerprint: fingerprint, idWire, declarations };
  if (typeof reply.protocol === "string") result.protocol = reply.protocol;
  if (runtime !== undefined) result.runtime = runtime;
  return deepFreeze(structuredClone(result)) as CapabilityDeclarations;
}

/**
 * Reads the public declaration catalog of the server at `base` with a verified session token. Pass `contractFingerprint` (from
 * the generated binding) to refuse a server whose contract differs. Nothing is cached and no write state is touched.
 */
export async function fetchDeclarations(
  base: string,
  token: string,
  options: { fetch?: typeof fetch; contractFingerprint?: string; maxResponseBytes?: number } = {},
): Promise<CapabilityDeclarations> {
  assertToken(token);
  const fetcher = options.fetch ?? fetch;
  const response = await fetcher(base + "/capabilities", {
    method: "POST",
    headers: { "content-type": "application/json", authorization: `Bearer ${token}` },
    body: JSON.stringify({ projection: DECLARATIONS_VERSION }),
    redirect: "error",
    credentials: "omit",
  });
  const reply = await readJsonBounded(response, options.maxResponseBytes ?? DEFAULT_MAX_RESPONSE_BYTES);
  rememberRequestId(reply, response);
  return validateDeclarations(reply, options.contractFingerprint);
}
