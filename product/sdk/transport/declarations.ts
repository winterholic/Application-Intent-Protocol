import { assertToken, readJsonBounded, DEFAULT_MAX_RESPONSE_BYTES } from "./transport.ts";
import { failure, rememberRequestId } from "./request-id.ts";
import { SDK_IDENTITY } from "../version.ts";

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
const EFFECTS = new Set(["none", "db", "managed"]);
const PRIORITIES = new Set(["low", "normal", "high"]);
const OPERATION_KEYS = new Set(["lifetime", "effect", "deadlineMs", "dependencies", "input", "output", "chunk", "maxChunks", "maxBytes", "priority", "accessKinds", "workflow", "errors"]);
const positiveInteger = (value: unknown): value is number => typeof value === "number" && Number.isSafeInteger(value) && value > 0;
const fingerprintOk = (value: unknown): value is string => typeof value === "string" && /^[a-f0-9]{64}$/u.exec(value)?.[0] === value;

// Operation-level constraints of spec/public-declarations.schema.json. This is not a full recursive schema validator.
function operationProblem(descriptor: unknown): string | undefined {
  if (!record(descriptor) || Object.keys(descriptor).some(key => !OPERATION_KEYS.has(key)) ||
      typeof descriptor.lifetime !== "string" || !LIFETIMES.has(descriptor.lifetime) ||
      typeof descriptor.effect !== "string" || !EFFECTS.has(descriptor.effect) ||
      !positiveInteger(descriptor.deadlineMs) || !record(descriptor.input) || !record(descriptor.output)) return "operation descriptor";
  const dependencies = descriptor.dependencies;
  if (!record(dependencies) || !Object.hasOwn(dependencies, "worker") || !Object.hasOwn(dependencies, "authorization") ||
      Object.hasOwn(dependencies, "nativePlan")) return "operation dependencies";
  if (descriptor.lifetime === "stream") {
    if (!record(descriptor.chunk) || !positiveInteger(descriptor.maxChunks) || descriptor.maxChunks > 100_000 ||
        !positiveInteger(descriptor.maxBytes)) return "stream descriptor";
  } else if (Object.hasOwn(descriptor, "chunk") || Object.hasOwn(descriptor, "maxChunks")) return "non-stream chunk descriptor";
  if (Object.hasOwn(descriptor, "maxBytes") && !positiveInteger(descriptor.maxBytes)) return "operation byte limit";
  if (Object.hasOwn(descriptor, "priority") && (descriptor.lifetime !== "durable" ||
      typeof descriptor.priority !== "string" || !PRIORITIES.has(descriptor.priority))) return "operation priority";
  if (Object.hasOwn(descriptor, "workflow") && (descriptor.lifetime !== "durable" || !record(descriptor.workflow))) return "operation workflow";
  if (Object.hasOwn(descriptor, "accessKinds")) {
    const kinds = descriptor.accessKinds;
    if (!Array.isArray(kinds) || !kinds.every(kind => typeof kind === "string" && /^[a-z]+$/u.exec(kind)?.[0] === kind) ||
        new Set(kinds).size !== kinds.length) return "operation access kinds";
  }
  return undefined;
}

// BEGIN GENERATED PUBLIC DECLARATION SCHEMA
const PUBLIC_DECLARATION_SCHEMA = {"$schema":"https://json-schema.org/draft/2020-12/schema","$id":"urn:aip:schema:public-declarations:1","title":"aip-public-declarations/1","description":"The caller-visible declarations of a deployed definition. `aip service catalog --public` (declarations member), the opt-in `POST /capabilities {\"projection\":\"aip-public-declarations/1\"}` reply (declarations member) and the TypeScript and Python SDKs all carry exactly this value. It declares what a caller can form a request from; it is never a permission. Source of truth for the projector: engine/aip-codegen/src/public_catalog.rs.","type":"object","required":["version","scope","authorization","idWire","resources","operations","featuresInUse","featureCatalog"],"additionalProperties":false,"properties":{"version":{"const":"aip-public-declarations/1"},"scope":{"const":"declared-public"},"authorization":{"const":"checked-on-call"},"idWire":{"enum":["legacy","safe-number-v13","decimal-string-v13"]},"resources":{"type":"object","additionalProperties":{"$ref":"#/$defs/resource"}},"operations":{"type":"object","additionalProperties":{"$ref":"#/$defs/operation"}},"featuresInUse":{"description":"Feature ids (see feature-catalog.schema.json) the definition uses, each with the resource or operation names that use it.","type":"object","additionalProperties":{"type":"array","items":{"type":"string"},"uniqueItems":true}},"featureCatalog":{"const":"aip-feature-catalog/1"}},"$defs":{"scalar":{"type":"object","required":["type","nullable"],"properties":{"type":{"type":"string"},"nullable":{"type":"boolean"},"range":{"type":["array","null"],"items":{"type":"integer"},"minItems":2,"maxItems":2},"values":{"type":"array","items":{"type":"string"}},"optional":{"type":"boolean"},"fields":{"type":"object","additionalProperties":{"$ref":"#/$defs/scalar"}}}},"fields":{"type":"object","additionalProperties":{"$ref":"#/$defs/scalar"}},"budget":{"type":"object","properties":{"rows":{"type":"integer"},"depth":{"type":"integer"},"deadlineMs":{"type":"integer"},"cost":{"type":"integer"},"windowRows":{"type":"integer"},"offset":{"type":"integer"},"cursor":{"type":"boolean"}}},"read":{"type":"object","required":["root","fields","traverse","maxRows","filter","sort","budget"],"properties":{"root":{"type":"boolean"},"fields":{"$ref":"#/$defs/fields"},"traverse":{"type":"object"},"traverseMany":{"type":"object"},"traverseDepth":{"type":"integer"},"maxRows":{"type":"integer"},"filter":{"type":"array","items":{"type":"string"}},"sort":{"type":"array","items":{"type":"string"}},"budget":{"$ref":"#/$defs/budget"},"report":{"type":"object","required":["maxRows","fields"],"properties":{"maxRows":{"type":"integer"},"fields":{"$ref":"#/$defs/fields"},"filter":{"type":"array","minItems":1,"uniqueItems":true,"items":{"type":"string","pattern":"^[^\\u0000-\\u0020.\\u007f]+\\.(eq|in|contains|prefix|gte|lte|gt|lt|isNull)(?![\\s\\S])"}}},"not":{"required":["definition"]}},"window":{"type":"object","required":["maxRows","fields","windows"],"properties":{"maxRows":{"type":"integer"},"fields":{"$ref":"#/$defs/fields"},"windows":{"type":"object","additionalProperties":{"type":"object","required":["ranking","partition","type"]}}},"not":{"required":["definition"]}}}},"resource":{"type":"object","minProperties":1,"additionalProperties":false,"properties":{"read":{"$ref":"#/$defs/read"},"apply":{"type":"object","additionalProperties":{"type":"object"}},"create":{"type":"object","required":["fields","idOutput","optional"]},"compose":{"type":"object","required":["creates","idInput","idOutput","maxRows","transitions"],"properties":{"creates":{"type":"object","additionalProperties":{"not":{"anyOf":[{"required":["sources"]},{"required":["constants"]}]}}}}},"upsert":{"type":"object","required":["key","onConflict"],"properties":{"key":{"type":"array","items":{"type":"string"}}}},"aggregates":{"type":"object","additionalProperties":{"type":"object","required":["ty","output"]}},"readExtensions":{"type":"object","additionalProperties":{"$ref":"#/$defs/extension"}},"writeExtensions":{"type":"object","additionalProperties":{"$ref":"#/$defs/extension"}}}},"extension":{"type":"object","required":["input","output"],"properties":{"input":{"$ref":"#/$defs/fields"},"output":{"$ref":"#/$defs/fields"}},"not":{"required":["access"]}},"workflow":{"type":"object","required":["expireMs","failure","steps","signals","result"],"additionalProperties":false,"properties":{"expireMs":{"type":"integer"},"failure":{"enum":["failFast","collect"]},"result":{"type":"array","items":{"type":"string"}},"signals":{"type":"object","additionalProperties":{"type":"object","required":["step","payload"],"properties":{"step":{"type":"string"},"payload":{"$ref":"#/$defs/fields"}}}},"steps":{"type":"array","items":{"type":"object","required":["name","after","kind"],"properties":{"name":{"type":"string"},"after":{"type":"array","items":{"type":"string"}},"kind":{"enum":["operation","wait"]},"operation":{"type":"string"},"signal":{"type":"string"},"timeoutMs":{"type":"integer"},"fanOut":{"type":"object","required":["bound","max"],"properties":{"bound":{"type":"integer"},"max":{"type":"integer"}}}},"allOf":[{"if":{"properties":{"kind":{"const":"wait"}}},"then":{"required":["signal","timeoutMs"]},"else":{"required":["operation"]}}]}}}},"operation":{"type":"object","required":["lifetime","effect","deadlineMs","dependencies","input","output"],"additionalProperties":false,"properties":{"lifetime":{"enum":["sync","durable","stream"]},"effect":{"enum":["none","db","managed"]},"deadlineMs":{"type":"integer","minimum":1},"dependencies":{"type":"object","required":["worker","authorization"],"not":{"required":["nativePlan"]}},"input":{"$ref":"#/$defs/fields"},"output":{"$ref":"#/$defs/fields"},"chunk":{"$ref":"#/$defs/fields"},"maxChunks":{"type":"integer","minimum":1,"maximum":100000},"maxBytes":{"type":"integer","minimum":1},"priority":{"enum":["low","normal","high"]},"accessKinds":{"type":"array","items":{"type":"string","pattern":"^[a-z]+$"},"uniqueItems":true},"workflow":{"$ref":"#/$defs/workflow"},"errors":{"description":"Declared business errors this operation can refuse with (`WIRE.RULE_REFUSED`), name to text. Present only when it declares `require ... else NAME`.","type":"object","additionalProperties":{"type":"string"}}},"allOf":[{"if":{"properties":{"lifetime":{"const":"stream"}}},"then":{"required":["chunk","maxChunks","maxBytes"]},"else":{"not":{"anyOf":[{"required":["chunk"]},{"required":["maxChunks"]}]}}},{"if":{"required":["priority"]},"then":{"properties":{"lifetime":{"const":"durable"}}}},{"if":{"required":["workflow"]},"then":{"properties":{"lifetime":{"const":"durable"}}}}]}}};
// END GENERATED PUBLIC DECLARATION SCHEMA

function schemaMatches(value: any, rule: any, root: any, depth=0): boolean {
  if (depth>128) return false;
  const obj=value!==null && typeof value==="object" && !Array.isArray(value);
  const owns=(key: string)=>obj&&Object.hasOwn(value,key);
  if (rule.$ref!==undefined) {
    const name=rule.$ref.slice("#/$defs/".length);
    if (!Object.hasOwn(root.$defs,name) || !schemaMatches(value,root.$defs[name],root,depth+1)) return false;
  }
  if (rule.type!==undefined) {
    const types=Array.isArray(rule.type)?rule.type:[rule.type];
    const kind=value===null?"null":Array.isArray(value)?"array":typeof value;
    if (!types.includes(kind) && !(types.includes("integer")&&typeof value==="number"&&Number.isInteger(value))) return false;
  }
  if (Object.hasOwn(rule,"const")&&value!==rule.const) return false;
  if (rule.enum!==undefined&&!rule.enum.includes(value)) return false;
  if (typeof value==="number" && ((rule.minimum!==undefined&&value<rule.minimum)||(rule.maximum!==undefined&&value>rule.maximum))) return false;
  if (typeof value==="string"&&rule.pattern!==undefined&&!new RegExp(rule.pattern,"u").test(value)) return false;
  if (obj) {
    const keys=Object.keys(value);
    if (rule.minProperties!==undefined&&keys.length<rule.minProperties) return false;
    for (const key of rule.required??[]) if (!owns(key)) return false;
    for (const key of keys) {
      if (rule.properties&&Object.hasOwn(rule.properties,key)) {
        if (!schemaMatches(value[key],rule.properties[key],root,depth+1)) return false;
      } else if (rule.additionalProperties===false) return false;
      else if (rule.additionalProperties&&typeof rule.additionalProperties==="object"&&!schemaMatches(value[key],rule.additionalProperties,root,depth+1)) return false;
    }
  }
  if (Array.isArray(value)) {
    if ((rule.minItems!==undefined&&value.length<rule.minItems)||(rule.maxItems!==undefined&&value.length>rule.maxItems)) return false;
    if (rule.uniqueItems===true&&new Set(value).size!==value.length) return false;
    if (rule.items!==undefined) for (const item of value) if (!schemaMatches(item,rule.items,root,depth+1)) return false;
  }
  if (rule.not!==undefined&&schemaMatches(value,rule.not,root,depth+1)) return false;
  if (rule.allOf!==undefined) for (const sub of rule.allOf) if (!schemaMatches(value,sub,root,depth+1)) return false;
  if (rule.anyOf!==undefined) {
    let matched=false;
    for (const sub of rule.anyOf) if (schemaMatches(value,sub,root,depth+1)) { matched=true; break; }
    if (!matched) return false;
  }
  if (rule.if!==undefined) {
    const next=schemaMatches(value,rule.if,root,depth+1)?rule.then:rule.else;
    if (next!==undefined&&!schemaMatches(value,next,root,depth+1)) return false;
  }
  return true;
}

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
  if (!fingerprintOk(fingerprint)) bad(reply, "contract fingerprint");
  if (pinned !== undefined && fingerprint !== pinned) throw failure("WIRE.CONTRACT_MISMATCH", "pinned contract differs from the server contract", reply);
  const idWire = Object.hasOwn(reply, "idWire") ? reply.idWire : "legacy";
  if (typeof idWire !== "string" || !ID_WIRES.has(idWire)) bad(reply, "id wire");
  const declarations = reply.declarations;
  if (!record(declarations)) bad(reply, "declarations missing (server does not support the projection)");
  if (declarations.version !== DECLARATIONS_VERSION || declarations.scope !== "declared-public" || declarations.authorization !== "checked-on-call") bad(reply, "version");
  if (declarations.idWire !== idWire) bad(reply, "declarations id wire differs");
  if (!record(declarations.resources) || Object.values(declarations.resources).some((entry) => !record(entry))) bad(reply, "resources");
  if (!record(declarations.operations)) bad(reply, "operations");
  for (const descriptor of Object.values(declarations.operations)) {
    const problem = operationProblem(descriptor);
    if (problem !== undefined) bad(reply, problem);
  }
  if (!record(declarations.featuresInUse) || Object.values(declarations.featuresInUse).some((names) => !Array.isArray(names) || names.some((name) => typeof name !== "string"))) bad(reply, "featuresInUse");
  if (!schemaMatches(declarations, PUBLIC_DECLARATION_SCHEMA, PUBLIC_DECLARATION_SCHEMA)) bad(reply, "public declaration schema");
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
  if (typeof token !== "string") throw failure("CLIENT.INVALID_TOKEN", "Declarations require an authenticated token");
  // Admit and use the same call-local options, even when the caller reuses
  // its options object while the request or response body is pending.
  const requestedLimit = options.maxResponseBytes;
  const limit = requestedLimit === undefined ? DEFAULT_MAX_RESPONSE_BYTES : requestedLimit;
  if (!positiveInteger(limit)) throw failure("CLIENT.PROTOCOL_ERROR", "Invalid declaration response limit");
  const pinned = options.contractFingerprint;
  if (pinned !== undefined && !fingerprintOk(pinned)) {
    throw failure("CLIENT.PROTOCOL_ERROR", "Invalid pinned contract fingerprint");
  }
  const fetcher = options.fetch ?? fetch;
  const response = await fetcher(base.replace(/\/+$/u, "") + "/capabilities", {
    method: "POST",
    headers: { "content-type": "application/json", authorization: `Bearer ${token}`, "x-aip-sdk": SDK_IDENTITY },
    body: JSON.stringify({ projection: DECLARATIONS_VERSION }),
    redirect: "error",
    credentials: "omit",
  });
  if (response.redirected || (response.status >= 300 && response.status < 400)) {
    const context = {};
    rememberRequestId(context, response);
    void response.body?.cancel().catch(() => {});
    throw failure("CLIENT.PROTOCOL_ERROR", "Service redirect refused", context);
  }
  const reply = await readJsonBounded(response, limit);
  rememberRequestId(reply, response);
  return validateDeclarations(reply, pinned);
}
