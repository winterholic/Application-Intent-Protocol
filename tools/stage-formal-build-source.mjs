// Explicit local build-source projection. Not a product distribution,
// release step, or replacement for the full checkout's integration tests.
import { createHash } from "node:crypto";
import { lstat, mkdir, readFile, realpath, rm, writeFile } from "node:fs/promises";
import { dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { pathToFileURL } from "node:url";
import { LEGACY_PROFILE_ID, loadSourceProfile, safeName } from "./formal-source-profiles.mjs";

const CLI = "crates/aip-cli/Cargo.toml";
const sha256 = bytes => createHash("sha256").update(bytes).digest("hex");
const utf8 = bytes => new TextDecoder("utf-8", {fatal:true,ignoreBOM:true}).decode(bytes);
const dig = /^[a-f0-9]{64}$/u;
// Preserve the legacy named exports and exact default profile identity. The
// governed inventory now owns path data separately from staging code.
const legacyProfile=loadSourceProfile(LEGACY_PROFILE_ID);
export const REQUIRED_BUILD_INPUTS=legacyProfile.categories.required;
export const OPTIONAL_AUTHOR_BUILD_INPUTS=legacyProfile.categories.optionalAuthor;
export const HISTORICAL_BUILD_INPUTS=legacyProfile.categories.historical;
const cliTests = new Map([
  ["mysql_adoption_flow", "mysql"],
  ["adapter_differential", "mysql"],
  ["mysql_managed_jobs", "mysql"],
  ["mysql_rollout_gates", "mysql"],
  ["mysql_ops09_resilience", "mysql"],
  ["mysql_graceful_shutdown", "mysql"],
  ["mysql_job_retention", "mysql"],
  ["mysql_compat_coexistence", "mysql"],
  ["mysql_job_ctx_capabilities", "mysql"],
  ["mysql_facereview_reads", "mysql"],
  ["mysql_facereview_recommend", "mysql"],
  ["mysql_facereview_watch", "mysql"],
  ["mysql_user_oauth_jobs", "mysql"],
  ["mysql_webhooks", "mysql"],
  ["mysql_external_effects", "mysql"],
  ["mysql_facereview_admin", "mysql"],
  ["mysql_facereview_admin_ui", "mysql"],
  ["field_policy_e2e", "poc-runtime"],
  ["ariari_e2e", "poc-runtime"],
  ["core_semantic_fixture", "poc-runtime"],
  ["cms_e2e", "poc-runtime"],
  ["evolve_e2e", "poc-runtime"],
  ["encrypt_e2e", "poc-runtime"],
  ["saas_e2e", "poc-runtime"],
  ["migration_e2e", "poc-runtime"],
  ["outbound_e2e", "poc-runtime"],
  ["search_e2e", "poc-runtime"],
  ["shop_e2e", "poc-runtime"],
  ["subscribe_e2e", "poc-runtime"],
  ["rule_order_e2e", "poc-runtime"],
  ["unavailable", "poc-runtime"],
  ["golden", "poc-runtime"],
]);
function classifyWithProfile(name,profile){
  if (!safeName(name)) throw new Error("unsafe source path");
  if (profile.categories.required.includes(name)||profile.categories.optionalAuthor.includes(name)) return "formal";
  if (profile.categories.historical.includes(name)) return "historical";
  throw new Error("unsupported source inventory path: " + name);
}
export function classifyInput(name,profileId=LEGACY_PROFILE_ID) {
  return classifyWithProfile(name,profileId===LEGACY_PROFILE_ID?legacyProfile:loadSourceProfile(profileId));
}
export function parseInventory(bytes,profileId=LEGACY_PROFILE_ID) {
  return parseInventoryFor(bytes,loadSourceProfile(profileId));
}
function parseInventoryFor(bytes,profile) {
  const text = utf8(bytes);
  if (!text.endsWith("\n") || text.includes("\r")) throw new Error("invalid source checksum format");
  const rows = new Map();
  for (const line of text.slice(0,-1).split("\n")) {
    const match = /^([a-f0-9]{64})  (.+)$/u.exec(line);
    if (!match) throw new Error("invalid source checksum row");
    const [, digest, name] = match;
    const kind = classifyWithProfile(name,profile);
    if (rows.has(name)) throw new Error("duplicate source checksum path: " + name);
    rows.set(name, {digest, kind});
    if (rows.size > 10000) throw new Error("source inventory exceeds bounded input count");
  }
  const {required,optionalAuthor,historical}=profile.categories;
  for (const name of required) {
    if (rows.get(name)?.kind !== "formal") throw new Error("required formal input missing: " + name);
  }
  if (optionalAuthor.some(name=>rows.has(name))) {
    for(const name of optionalAuthor) {
      if(rows.get(name)?.kind!=="formal")throw new Error("partial optional author-tool source group: "+name);
    }
  }
  if ([...rows.values()].some(row => row.kind === "historical")) {
    for (const name of historical) {
      if (rows.get(name)?.kind !== "historical") throw new Error("partial historical compatibility group: " + name);
    }
  }
  return rows;
}
// Not a general TOML writer. The canonical CLI manifest uses a deliberately
// strict, line-oriented test registration form. Refuse unfamiliar syntax
// instead of dropping any unknown declaration, comment or target attribute.
// Unlike a rewrite via JSON, every other byte (features, deps, paths, bins,
// lints, comments, test-independent tables) is retained verbatim.
export function projectCliManifest(bytes) {
  const text = utf8(bytes);
  if (!text.endsWith("\n") || /\r|"""|'''/u.test(text)) throw new Error("unsupported CLI manifest syntax");
  const headers = [];
  const pattern = /^[ \t]*(\[\[([^\[\]\n]+)\]\]|\[([^\[\]\n]+)\])[ \t]*(?:#[^\n]*)?\n/gmu;
  for (const match of text.matchAll(pattern)) {
    headers.push({start:match.index, end:match.index+match[0].length, label:(match[2]??match[3]).trim(),
      array:match[2]!==undefined, raw:match[0]});
  }
  const packages = headers.filter(h => !h.array && h.label === "package");
  if (packages.length !== 1 || packages[0].raw !== "[package]\n") throw new Error("unsupported CLI package table");
  const packageIndex = headers.indexOf(packages[0]);
  const packageBody = text.slice(packages[0].end, headers[packageIndex+1]?.start??text.length);
  if (/^[ \t]*(?:autotests|"autotests"|'autotests')[ \t]*=/mu.test(packageBody)) throw new Error("unexpected CLI autotests setting");
  // Unknown array tables (including quoted/noncanonical test headers)
  // require review rather than guessing how Cargo discovers their targets.
  if(headers.some(h=>h.array&&!["bin","test"].includes(h.label)))throw new Error("unsupported CLI array table");
  const remove = [];
  const names = new Set();
  for (let i=0;i<headers.length;i++) {
    const h=headers[i];
    if (!h.array || h.label !== "test") continue;
    if(h.start<packages[0].end)throw new Error("CLI test table precedes package table");
    const end=headers[i+1]?.start??text.length;
    const body=text.slice(h.end,end);
    const fields=/^name = "([A-Za-z0-9_-]+)"\nrequired-features = \["(mysql|poc-runtime)"\]\n\n*$/u.exec(body);
    if (h.raw!=="[[test]]\n" || !fields || cliTests.get(fields[1]) !== fields[2] || names.has(fields[1])) throw new Error("unsupported explicit CLI test registration");
    names.add(fields[1]);
    remove.push({start:h.start,end});
  }
  // A noncanonical test header must not evade the table scanner.
  const candidateHeaderCount=(text.match(/^[ \t]*\[\[[ \t]*test[ \t]*\]\]/gmu)??[]).length;
  if (names.size!==cliTests.size || candidateHeaderCount!==names.size) throw new Error("CLI test registration shape changed");
  let projected=text;
  for (const span of remove.reverse()) projected=projected.slice(0,span.start)+projected.slice(span.end);
  const point=packages[0].end;
  projected=projected.slice(0,point)+"autotests = false\n"+projected.slice(point);
  return {bytes:Buffer.from(projected,"utf8"), removedCount:names.size, names:[...names]};
}

function inside(parent, child) {
  const r=relative(parent,child);
  return r==="" || (!isAbsolute(r) && r!==".." && !r.startsWith(".."+sep));
}

async function normalInput(root,name,digest) {
  const parts=name.split("/");
  let path=root;
  for(let i=0;i<parts.length;i++){
    path=join(path,parts[i]);
    const info=await lstat(path);
    if(info.isSymbolicLink() || (i===parts.length-1 ? !info.isFile() : !info.isDirectory()))
      throw new Error("source must be a normal non-symlink file: "+name);
    if(i===parts.length-1 && info.size>64*1024*1024)throw new Error("source input exceeds bounded file size: "+name);
  }
  if(!inside(root,await realpath(path)))throw new Error("source escapes root: "+name);
  const bytes=await readFile(path);
  if(sha256(bytes)!==digest)throw new Error("source digest mismatch: "+name);
  return bytes;
}

// Capture identity immediately after creating a private, fresh directory.
export async function assertOwnedOutput(path, identity) {
  const info=await lstat(path,{bigint:true});
  if(!info.isDirectory() || info.isSymbolicLink() || info.dev!==identity.dev || info.ino!==identity.ino)
    throw new Error("staging output identity changed; refusing to write or remove it");
}
export async function cleanupOwnedOutput(path, identity) {
  // No claim of safety against an adversarial concurrent parent renaming
  // directories between the check and filesystem operations. Private parent
  // and controlled source are required.
  await assertOwnedOutput(path,identity);
  await rm(path,{recursive:true,force:false});
}

export async function stageBuildSource({root, manifest, expectedSha256, out, formalOnly, inventoryProfile}) {
  if(formalOnly!==true || !dig.test(expectedSha256??""))throw new Error("explicit --formal-only and trusted --manifest-sha256 are required");
  const source=await realpath(resolve(root));
  if(!(await lstat(source)).isDirectory())throw new Error("source root must be a directory");
  const manifestInfo=await lstat(resolve(manifest));
  if(!manifestInfo.isFile()||manifestInfo.isSymbolicLink()||manifestInfo.size>8*1024*1024)throw new Error("source checksum input must be a normal bounded file");
  const manifestBytes=await readFile(resolve(manifest));
  if(sha256(manifestBytes)!==expectedSha256)throw new Error("source checksum manifest digest mismatch");
  const profile=loadSourceProfile(inventoryProfile===undefined?LEGACY_PROFILE_ID:inventoryProfile);
  const inventory=parseInventoryFor(manifestBytes,profile);
  const destination=join(await realpath(dirname(resolve(out))), resolve(out).split(sep).at(-1));
  if(inside(source,destination))throw new Error("fresh output must be outside source root");

  // Every original row (including explicitly omitted historical group rows)
  // must verify before the staging directory is even created.
  let originalCli;
  for(const [name,row] of inventory){
    const bytes=await normalInput(source,name,row.digest);
    if(name===CLI)originalCli=bytes;
  }
  const projection=projectCliManifest(originalCli);
  await mkdir(destination,{mode:0o700}); // fresh; never reuse an existing dir
  const identity=await lstat(destination,{bigint:true});
  if(!identity.isDirectory()||identity.isSymbolicLink())throw new Error("staging output identity changed");
  try {
    const original=[], staged=[];
    let historicalCount=0;
    for(const [name,row] of [...inventory].sort(([a],[b])=>a<b?-1:a>b?1:0)){
      if(row.kind==="historical"){historicalCount++;continue;}
      // Recheck while copying as well, so a source mutation after preflight
      // cannot be staged under the already verified input hash.
      const verified=await normalInput(source,name,row.digest);
      const bytes=name===CLI?projection.bytes:verified;
      await assertOwnedOutput(destination,identity);
      const file=join(destination,name);
      await mkdir(dirname(file),{recursive:true});
      await writeFile(file,bytes,{flag:"wx"});
      original.push(row.digest+"  "+name);
      staged.push(sha256(bytes)+"  "+name);
    }
    const originalManifest=original.join("\n")+"\n";
    const stagedManifest=staged.join("\n")+"\n";
    const receipt={
      format:"aip-build-source-projection/1", scope:"formal-product-build-source-only",
      sourceChecksumManifestSha256:expectedSha256, originalFormalInputsSha256:sha256(originalManifest),
      stagedBuildInputsSha256:sha256(stagedManifest), inputRows:inventory.size,
      excludedHistoricalRows:historicalCount, stagedSourceFiles:staged.length,
      cliManifest:{originalSha256:inventory.get(CLI).digest,projectedSha256:sha256(projection.bytes),
        removedExplicitTestTargets:projection.removedCount,autotests:false},
      cargoLockSha256:inventory.get("Cargo.lock").digest,
      testDistribution:"full original checkout and its canonical Cargo test/CI selectors remain unchanged",
      // Keep legacy no-option receipts byte-identical. The explicit newer
      // profile adds an independently verified inventory identity only.
      ...(inventoryProfile===undefined?{}:{inventoryProfile:{id:profile.id,sha256:profile.sha256,...(profile.base?{base:profile.base}:{}),categorySeals:profile.seals}}),
    };
    await assertOwnedOutput(destination,identity);
    await writeFile(join(destination,"ORIGINAL_FORMAL_SOURCE_SHA256SUMS"),originalManifest,{flag:"wx"});
    await writeFile(join(destination,"BUILD_SOURCE_SHA256SUMS"),stagedManifest,{flag:"wx"});
    await writeFile(join(destination,"SOURCE_PROJECTION.json"),JSON.stringify(receipt,null,2)+"\n",{flag:"wx"});
    return receipt;
  } catch(error) {
    try { await cleanupOwnedOutput(destination,identity); }
    catch(cleanupError) { throw new Error(error.message+"; "+cleanupError.message,{cause:error}); }
    throw error;
  }
}

function argumentsOf(args){
  const result={};
  const names={"--root":"root","--manifest":"manifest","--manifest-sha256":"expectedSha256","--out":"out","--formal-only":"formalOnly","--inventory-profile":"inventoryProfile"};
  for(let i=0;i<args.length;i++){
    const key=names[args[i]];
    if(!key || Object.hasOwn(result,key))throw new Error("unknown/repeated build-source argument");
    if(key==="formalOnly"){result[key]=true;continue;}
    const value=args[++i];
    if(!value||value.startsWith("--"))throw new Error("missing build-source argument value");
    result[key]=value;
  }
  if(!["root","manifest","expectedSha256","out","formalOnly"].every(key=>Object.hasOwn(result,key)))
    throw new Error("usage: stage-formal-build-source.mjs --formal-only --root <source> --manifest <SOURCE_SHA256SUMS> --manifest-sha256 <trusted sha256> --out <fresh directory> [--inventory-profile <registered id>]");
  return result;
}
if(process.argv[1] && import.meta.url===pathToFileURL(resolve(process.argv[1])).href){
  try{const receipt=await stageBuildSource(argumentsOf(process.argv.slice(2)));console.log(JSON.stringify({ok:true,...receipt}));}
  catch(error){console.error(error.message);process.exitCode=1;}
}
