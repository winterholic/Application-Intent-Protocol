// Review-only sidecar. Existing canonical report and WBS status remain untouched.
// Source data is SHA-pinned. A changed main requires deliberate refresh, not silent extrapolation.
import { createHash } from "node:crypto";
import { constants, closeSync, lstatSync, openSync, readFileSync, realpathSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const statuses = new Set(["BOUNDED_EXECUTED","DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION","CANDIDATE_OR_TOOL_ONLY","EXPLICITLY_EXCLUDED_GENERIC_SCOPE","UNVERIFIED"]);
const codes = {
  postgres17: new Set(["ACTUAL_PG17_BOUNDED_PATH","DOCUMENTED_PG_PATH","ENGINE_OR_PLANNER_ONLY","AUTHOR_LOCAL_NO_DB_CLAIM","EXCLUDED_SCOPE","NOT_ESTABLISHED"]),
  mysql84Feature: new Set(["MYSQL_8_4_FEATURE_BOUNDED_PATH_ACTUAL","MYSQL_FEATURE_DOCUMENTED_ONLY","EXCLUDED_PATH","NOT_ESTABLISHED"]),
  mariadb114: new Set(["MARIADB_11_4_STORE_OR_FENCE_ONLY","NO_MARIADB_SERVICE_CLAIM"]),
  sdk: new Set(["ACTUAL_BOUNDED_GENERATED_OR_INSTALLED_CLIENT","DOCUMENTED_APPLICABLE_SURFACE_NOT_ROW_E2E","ACTUAL_SDK_CACHE","NO_READ_CACHE","QUERY_SSE_DOCUMENTED","QUERY_SSE_BOUNDED_NATIVE_CALLER_VALIDATOR","QUERY_WS_BOUNDED_NATIVE_GENERATED_CLIENT","QUERY_WS_BOUNDED_NATIVE_INJECTED_ADAPTER","EVENT_RECONNECT_OPT_IN_PORTABLE","NO_QUERY_SSE_OR_WS_HELPER","NO_QUERY_WEBSOCKET_HELPER","NO_SSE_OR_WEBSOCKET_HELPER","SERVER_OR_OPERATOR_PATH_NO_DIRECT_CLIENT_API_CLAIM","NO_GENERIC_SURFACE","NOT_ESTABLISHED"]),
};
const inc = (map,key) => { map[key] = (map[key] ?? 0) + 1; };
const same = (a,b) => JSON.stringify([...a].sort()) === JSON.stringify([...b].sort());
const unique = values => Array.isArray(values) && values.length === new Set(values).size;
const validSha = s => typeof s === "string" && /^[0-9a-f]{40}$/.test(s);
const nonempty = s => typeof s === "string" && s.trim().length > 0;

function hashBlob(bytes) {
  return createHash("sha1").update("blob "+bytes.length+"\0").update(bytes).digest("hex");
}
// Every source key is bound to a reviewed canonical repository-relative path.
// Additions or changes need an explicit code/manifest refresh, not arbitrary path resolution.
const expectedSourcePaths = Object.freeze({
  "CHECK": "plan-docs/backend-capability/framework-completeness-checklist-2026-12-06.md",
  "MATRIX": "plan-docs/backend-capability/capability-matrix.csv",
  "CROSS": "plan-docs/backend-capability/capability-crosswalk-2026-12-08.md",
  "REPORT": "plan-docs/backend-capability/coverage-evidence-report.mjs",
  "README": "plan-docs/backend-capability/README.md",
  "SUP": "product/SUPPORT.md",
  "LIMIT": "product/LIMITS.md",
  "SDK": "product/SDK.md",
  "ME": "product/MANAGED-EXECUTION.md",
  "INFRA": "product/INFRASTRUCTURE.md",
  "EXEC": "product/EXECUTION.md",
  "MYSQL": "plan-docs/porting/MYSQL-ADAPTER-CONTRACT.md",
  "OPS": "product/OPERATIONS.md",
  "LEVEL": "plan-docs/backend-capability/execution-model-proposal.md",
  "SEC04": "plan-docs/backend-capability/sec04-native-transport-acceptance-2026-12-25.md",
  "SEC09": "plan-docs/backend-capability/sec09-reference-rekey-cas-2026-12-25.md",
  "OPS03": "plan-docs/backend-capability/ops03-strengthened-native-acceptance-2026-12-25.md",
  "DX08": "plan-docs/backend-capability/dx08-native-author-acceptance-2026-12-25.md",
  "DX06": "plan-docs/backend-capability/dx06-projection-reuse-evidence-2026-12-24.md",
  "PYWHEEL": "plan-docs/backend-capability/dx08-isolated-python-distribution-2026-12-25.md",
  "GCS": "plan-docs/backend-capability/gcs-adc-boundary-evidence-2026-12-24.md",
  "CRYPTO": "docs/design/13-field-encryption.md",
  "PYJSON": "plan-docs/backend-capability/python-sdk-native-admission-evidence-2026-12-24.md",
  "NATIVE": "plan-docs/backend-capability/native-security-migration-batch-2026-12-24.md",
  "SEC04REVIEW": "plan-docs/backend-capability/sec04-bounded-reference-acceptance-2026-12-25.md",
  "MATRIX_MD": "plan-docs/backend-capability/capability-matrix.md",
  "OPS05": "plan-docs/backend-capability/ops05-external-shared-uuid-native-2026-12-25.md",
  "SEC08": "plan-docs/backend-capability/sec08-real-keycloak-session-acceptance-2026-12-25.md",
  "DX07REVIEW": "plan-docs/backend-capability/g01-author-tooling-reconciliation-2026-12-25.md",
  "OPS03WINDOW": "plan-docs/backend-capability/ops03-live-compatibility-window-2026-12-25.md",
  "G01REVIEW": "plan-docs/backend-capability/g01-review-63f80f64/README.md",
  "DX04REVIEW": "plan-docs/backend-capability/dx04-operator-impact-advisory-2026-12-25.md",
  "G07REVIEW": "plan-docs/backend-capability/g07-scenario-measurement-2026-12-25.md",
  "PYREADSSE": "plan-docs/backend-capability/python-read-sse-native-2026-12-25.md",
  "OPS02REVIEW": "plan-docs/backend-capability/ops02-author-format-compatibility-2026-12-25.md",
  "TSQUERYWS": "plan-docs/backend-capability/typescript-query-websocket-native-2026-12-25.md",
  "PYQUERYWS": "plan-docs/backend-capability/python-query-websocket-adapter-native-2026-12-25.md",
  "OPS07TRACE": "plan-docs/backend-capability/ops07-trace-otlp-direct-native-2026-12-25.md",
  "RT02REVIEW": "plan-docs/backend-capability/rt02-event-reconnect-portable-2026-12-25.md",
  "PYEVREVIEW": "plan-docs/backend-capability/rt02-python-event-websocket-portable-2026-12-25.md"
});

function canonicalRelativePath(path) {
  return typeof path === "string" && path.length <= 512 &&
    /^[A-Za-z0-9][A-Za-z0-9._-]*(?:\/[A-Za-z0-9][A-Za-z0-9._-]*)*$/.test(path) &&
    !path.split("/").some(part=>part==="." || part==="..");
}

function validateSourceManifest(review) {
  const refs = review?.sources;
  if (!refs || Array.isArray(refs) || typeof refs !== "object" ||
      !same(Object.keys(refs),Object.keys(expectedSourcePaths))) throw new Error("Missing or unexpected review source keys");
  const paths = new Set();
  for (const [key,path] of Object.entries(expectedSourcePaths)) {
    const ref=refs[key];
    if (!ref || !canonicalRelativePath(ref.path) || ref.path !== path ||
        paths.has(path) || !validSha(ref.blob)) throw new Error("Noncanonical or invalid review source pin: "+key);
    paths.add(path);
  }
}

// The CLI uses the actual physical repo root derived from its own file URL.
// Do not follow a pinned source symlink at any path component or read a directory.
// This is ordinary static repo validation, not a sandbox for concurrently malicious filesystem mutation.
export function createRepoReader(repoRoot) {
  const root=realpathSync(repoRoot);
  if (!lstatSync(root).isDirectory()) throw new Error("Repository root is not a directory");
  return path=>{
    if (!canonicalRelativePath(path)) throw new Error("Noncanonical repository-relative source path");
    let current=root;
    const parts=path.split("/");
    for (let i=0;i<parts.length;i++) {
      current=join(current,parts[i]);
      const st=lstatSync(current);
      if (st.isSymbolicLink()) throw new Error("Symlinked review source path: "+path);
      if (i===parts.length-1 ? !st.isFile() : !st.isDirectory()) throw new Error("Nonregular review source path: "+path);
    }
    // Also refuse a symlink swap at the final component between lstat and open.
    const fd=openSync(current,constants.O_RDONLY | constants.O_NOFOLLOW);
    try { return readFileSync(fd); } finally { closeSync(fd); }
  };
}

export function readPinnedSources(read,review) {
  validateSourceManifest(review); // Validate the whole allowlist before reading any path.
  const pinned=new Map();
  for (const [key,ref] of Object.entries(review.sources)) {
    const raw=read(ref.path);
    if (!Buffer.isBuffer(raw)) throw new Error("Expected source bytes: "+ref.path);
    if (hashBlob(raw)!==ref.blob) throw new Error("Exact source pin mismatch: "+ref.path);
    pinned.set(key,raw);
  }
  return pinned;
}

export async function loadPinnedReport(read,review) {
  const pinned=readPinnedSources(read,review);
  // Load the approved original report code only after verifying all evidence/document source blobs.
  const {buildReport}=await import("./coverage-evidence-report.mjs");
  return buildReport({
    matrixCsv:pinned.get("MATRIX").toString("utf8"),
    matrixMarkdown:pinned.get("MATRIX_MD").toString("utf8"),
    backlog:pinned.get("CHECK").toString("utf8"),
    crosswalk:pinned.get("CROSS").toString("utf8"),
  });
}

export function joinReview(base, review) {
  if (!validSha(review.base) || !validSha(review.tree)) throw new Error("Exact review source required");
  validateSourceManifest(review);
  const expected = new Map(base.capabilities.map(row=>[row.id,row]));
  if (expected.size !== 107 || base.counts.historicalCapabilities !== 105 || base.counts.backlogTasks !== 126) throw new Error("Denominator mismatch");
  const seen = new Set(), byId = new Map(), byDisposition = {}, levelMembership = {}, exclusiveLevelShape = {}, byAdapter = {postgres17:{},mysql84Feature:{},mariadb114:{}}, bySdk={TypeScript:{},Python:{}};
  for (const row of review.rows) {
    const canonical = expected.get(row.id);
    if (!canonical || seen.has(row.id) || canonical.auditFeature !== row.feature) throw new Error("Unexpected, duplicate or relabeled audit ID: "+row.id);
    seen.add(row.id);
    if (!statuses.has(row.classification) || !nonempty(row.currentScope) || !nonempty(row.limitations)) throw new Error("Invalid classification or scope: "+row.id);
    if (!unique(row.levelOfBoundedPath) || row.levelOfBoundedPath.some(l=>!["L1","L2","L3","L4"].includes(l))) throw new Error("Invalid bounded path level: "+row.id);
    if (["UNVERIFIED","CANDIDATE_OR_TOOL_ONLY","EXPLICITLY_EXCLUDED_GENERIC_SCOPE"].includes(row.classification) && row.levelOfBoundedPath.length) throw new Error("Unsupported level inference: "+row.id);
    if (!unique(row.ledgerEvidenceIds) || !same(row.ledgerEvidenceIds, canonical.auditEvidenceIds)) throw new Error("Stale or fabricated ledger evidence link: "+row.id);
    if (row.classification==="BOUNDED_EXECUTED" && !row.ledgerEvidenceIds.length) throw new Error("Execution classification lacks linked raw evidence group: "+row.id);
    if (!unique(row.sourceRefs) || !row.sourceRefs.length || row.sourceRefs.some(key=>!review.sources[key])) throw new Error("Unknown review source: "+row.id);
    for (const adapter of Object.keys(byAdapter)) {
      const value=row.adapters?.[adapter];
      if (!codes[adapter].has(value)) throw new Error("Invalid adapter scope: "+row.id+"/"+adapter);
      inc(byAdapter[adapter],value);
    }
    for (const sdk of ["TypeScript","Python"]) {
      const value=row.sdk?.[sdk];
      if (!codes.sdk.has(value)) throw new Error("Invalid SDK scope: "+row.id+"/"+sdk);
      inc(bySdk[sdk],value);
    }
    // A tool, planner or unverified scope can have source/author evidence,
    // but cannot inflate the actual runtime/client counters. Excluded generic
    // scope may still have bounded lower-level paths (e.g. E09 ordering),
    // which is a distinct disposition rather than a full support claim.
    if (["UNVERIFIED","CANDIDATE_OR_TOOL_ONLY"].includes(row.classification)) {
      const actualAdapter = [
        "ACTUAL_PG17_BOUNDED_PATH","MYSQL_8_4_FEATURE_BOUNDED_PATH_ACTUAL","MARIADB_11_4_STORE_OR_FENCE_ONLY"
      ].some(value=>Object.values(row.adapters).includes(value));
      const actualSdk = ["ACTUAL_BOUNDED_GENERATED_OR_INSTALLED_CLIENT","ACTUAL_SDK_CACHE","QUERY_SSE_BOUNDED_NATIVE_CALLER_VALIDATOR","QUERY_WS_BOUNDED_NATIVE_GENERATED_CLIENT","QUERY_WS_BOUNDED_NATIVE_INJECTED_ADAPTER"]
        .some(value=>Object.values(row.sdk).includes(value));
      if (actualAdapter || actualSdk) throw new Error("Non-runtime disposition claims actual product execution: "+row.id);
    }
    inc(byDisposition,row.classification);
    inc(exclusiveLevelShape,row.levelOfBoundedPath.length===0 ? "NO_LEVEL" : row.levelOfBoundedPath.length===1 ? row.levelOfBoundedPath[0] : "MIXED");
    for(const level of row.levelOfBoundedPath) inc(levelMembership,level);
    byId.set(row.id,row);
  }
  if (seen.size !== expected.size) throw new Error("Missing one or more current audit IDs");
  return {
    reviewBase:review.base, reviewTree:review.tree, reviewScope:review.source, sources:review.sources,
    canonicalCounts:base.counts,
    // Formal support is a distinct historic audit, not recomputed by this review.
    officialSupportAudit:{source:review.sources.SUP.path, date:"2026-11-21",postgres17Only:true,total:19,supported:11,conditional:7,excluded:1,note:"Current official scope unchanged; this historic support audit is not the 107-row review."},
    currentReviewCounts:{total:seen.size,byDisposition,exclusiveLevelShape,levelMembership,byAdapter,bySdk},
    capabilities:base.capabilities.map(row=>({...row,currentScopeReview:byId.get(row.id)})),
    tasks:base.tasks,
    evidenceGroups:base.evidenceGroups,
    note:"Scope reviews are bounded, source/receipt-disclosed descriptions; Level membership overlaps and does not measure release support. The canonical productSupport field and WBS acceptance states are unchanged. No exact latest-SHA integration rerun inferred.",
  };
}
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const read=createRepoReader(fileURLToPath(new URL("../../",import.meta.url)));
    const review=JSON.parse(read("plan-docs/backend-capability/current-capability-scope.json").toString("utf8"));
    console.log(JSON.stringify(joinReview(await loadPinnedReport(read,review),review),null,2));
  } catch (e) {
    console.error(e.message);
    process.exitCode=1;
  }
}
