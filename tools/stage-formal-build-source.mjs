// Explicit local build-source projection. Not a product distribution,
// release step, or replacement for the full checkout's integration tests.
import { createHash } from "node:crypto";
import { lstat, mkdir, readFile, realpath, rm, writeFile } from "node:fs/promises";
import { dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { pathToFileURL } from "node:url";
import { FORMAL_ARTIFACT_SOURCE_FILES, HISTORICAL_COMPATIBILITY_SOURCE_DIRS } from "../product/tools/embedded-inputs.mjs";

const CLI = "crates/aip-cli/Cargo.toml";
const sha256 = bytes => createHash("sha256").update(bytes).digest("hex");
const utf8 = bytes => new TextDecoder("utf-8", {fatal:true,ignoreBOM:true}).decode(bytes);
const dig = /^[a-f0-9]{64}$/u;
const rootFiles = ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "LICENSE", ".cargo/config", ".cargo/config.toml"];
const crates = [
  "aip-execution", "aip-cli", "aip-service", "aip-auth", "aip-migrate", "aip-contract", "aip-crypto", "aip-protocol",
  "aip-syntax", "aip-sema", "aip-ir", "aip-pg", "aip-plan", "aip-runtime",
];
const engines = ["aip-definition", "aip-read", "aip-write", "aip-worker", "aip-codegen", "aip-transport", "aip-dev-checks"];
const formalDirs = [...crates.map(n => "crates/" + n), ...engines.map(n => "engine/" + n)];
const toolInputs = [
  "product/tools/version.mjs", "product/tools/dev-jwt.mjs", "product/tools/build-sdk.mjs", "product/tools/sdk-relocation.mjs",
  "product/tools/package.mjs", "product/tools/app-manifest.mjs", "product/tools/app-package.mjs", "product/tools/smoke.mjs",
];
// The optional author-tools artifact has exactly this additional source
// group; app-manifest.mjs and version.mjs already belong to default inputs.
export const OPTIONAL_AUTHOR_BUILD_INPUTS = Object.freeze([
  "product/tools/author-kit.mjs", "product/examples/calibration-authoring/app.aip",
  ...["cases-decimal.json","cases-safe.json","count-decimal.json","count-safe.json","list.json","compose-decimal.json",
    "compose-safe.json","operation.json","extension-decimal.json","extension-safe.json"].map(name=>"product/examples/author-kit/"+name),
]);
const explicit = new Set([...rootFiles, ...FORMAL_ARTIFACT_SOURCE_FILES, ...toolInputs, ...OPTIONAL_AUTHOR_BUILD_INPUTS,
  "product/release.config.json", "product/sdk/README.md"]);
const extensions = /\.(?:rs|ts|tsx|js|mjs|py|sql|toml|lock|json|aip|yaml|yml)$/u;
export const REQUIRED_BUILD_INPUTS = Object.freeze([
  "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "LICENSE",
  ...formalDirs.map(dir => dir + "/Cargo.toml"),
  ...FORMAL_ARTIFACT_SOURCE_FILES,
  "crates/aip-cli/src/main.rs",
]);

function safeName(name) {
  return name.length <= 512 && !isAbsolute(name) && /^[A-Za-z0-9._/-]+$/u.test(name) &&
    name.split("/").every(part => part && ![".", "..", ".git", "target", "node_modules", "__pycache__"].includes(part));
}
function sourceUnder(dir, name) {
  if (!name.startsWith(dir + "/")) return false;
  const tail = name.slice(dir.length + 1);
  return ["Cargo.toml", "Cargo.lock", "build.rs"].includes(tail) ||
    /^(src|sdk|client|workers)\//u.test(tail) && extensions.test(tail);
}

// Do not silently trim arbitrary checksum rows. Only the existing formal
// source inventory and its explicit historical compatibility group can enter
// this developer projection. The explicit complete optional author-tool
// source group is also retained. Test sources, unrelated checkout material
// and credentials are not an input profile here.
export function classifyInput(name) {
  if (!safeName(name)) throw new Error("unsafe source path");
  if (explicit.has(name) || formalDirs.some(dir => sourceUnder(dir, name)) ||
      name.startsWith("product/sdk/") && extensions.test(name)) return "formal";
  if (HISTORICAL_COMPATIBILITY_SOURCE_DIRS.some(dir => sourceUnder(dir, name))) return "historical";
  throw new Error("unsupported source inventory path: " + name);
}

export function parseInventory(bytes) {
  const text = utf8(bytes);
  if (!text.endsWith("\n") || text.includes("\r")) throw new Error("invalid source checksum format");
  const rows = new Map();
  for (const line of text.slice(0,-1).split("\n")) {
    const match = /^([a-f0-9]{64})  (.+)$/u.exec(line);
    if (!match) throw new Error("invalid source checksum row");
    const [, digest, name] = match;
    const kind = classifyInput(name);
    if (rows.has(name)) throw new Error("duplicate source checksum path: " + name);
    rows.set(name, {digest, kind});
    if (rows.size > 10000) throw new Error("source inventory exceeds bounded input count");
  }
  for (const name of REQUIRED_BUILD_INPUTS) {
    if (rows.get(name)?.kind !== "formal") throw new Error("required formal input missing: " + name);
  }
  if (OPTIONAL_AUTHOR_BUILD_INPUTS.some(name=>rows.has(name))) {
    for(const name of OPTIONAL_AUTHOR_BUILD_INPUTS) {
      if(rows.get(name)?.kind!=="formal")throw new Error("partial optional author-tool source group: "+name);
    }
  }
  if ([...rows.values()].some(row => row.kind === "historical")) {
    for (const dir of HISTORICAL_COMPATIBILITY_SOURCE_DIRS) {
      if (rows.get(dir + "/Cargo.toml")?.kind !== "historical") throw new Error("partial historical compatibility group: " + dir);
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
    if (h.raw!=="[[test]]\n" || !fields || names.has(fields[1])) throw new Error("unsupported explicit CLI test registration");
    names.add(fields[1]);
    remove.push({start:h.start,end});
  }
  // A noncanonical test header must not evade the table scanner.
  const candidateHeaderCount=(text.match(/^[ \t]*\[\[[ \t]*test[ \t]*\]\]/gmu)??[]).length;
  if (names.size===0 || candidateHeaderCount!==names.size) throw new Error("CLI test registration shape changed");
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

export async function stageBuildSource({root, manifest, expectedSha256, out, formalOnly}) {
  if(formalOnly!==true || !dig.test(expectedSha256??""))throw new Error("explicit --formal-only and trusted --manifest-sha256 are required");
  const source=await realpath(resolve(root));
  if(!(await lstat(source)).isDirectory())throw new Error("source root must be a directory");
  const manifestInfo=await lstat(resolve(manifest));
  if(!manifestInfo.isFile()||manifestInfo.isSymbolicLink()||manifestInfo.size>8*1024*1024)throw new Error("source checksum input must be a normal bounded file");
  const manifestBytes=await readFile(resolve(manifest));
  if(sha256(manifestBytes)!==expectedSha256)throw new Error("source checksum manifest digest mismatch");
  const inventory=parseInventory(manifestBytes);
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
  await mkdir(destination); // fresh, never reuse or overwrite an existing dir
  try {
    const original=[], staged=[];
    let historicalCount=0;
    for(const [name,row] of [...inventory].sort(([a],[b])=>a<b?-1:a>b?1:0)){
      if(row.kind==="historical"){historicalCount++;continue;}
      // Recheck while copying as well, so a source mutation after preflight
      // cannot be staged under the already verified input hash.
      const verified=await normalInput(source,name,row.digest);
      const bytes=name===CLI?projection.bytes:verified;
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
    };
    await writeFile(join(destination,"ORIGINAL_FORMAL_SOURCE_SHA256SUMS"),originalManifest,{flag:"wx"});
    await writeFile(join(destination,"BUILD_SOURCE_SHA256SUMS"),stagedManifest,{flag:"wx"});
    await writeFile(join(destination,"SOURCE_PROJECTION.json"),JSON.stringify(receipt,null,2)+"\n",{flag:"wx"});
    return receipt;
  } catch(error) {
    await rm(destination,{recursive:true,force:true});
    throw error;
  }
}

function argumentsOf(args){
  const result={};
  const names={"--root":"root","--manifest":"manifest","--manifest-sha256":"expectedSha256","--out":"out","--formal-only":"formalOnly"};
  for(let i=0;i<args.length;i++){
    const key=names[args[i]];
    if(!key || Object.hasOwn(result,key))throw new Error("unknown/repeated build-source argument");
    if(key==="formalOnly"){result[key]=true;continue;}
    const value=args[++i];
    if(!value||value.startsWith("--"))throw new Error("missing build-source argument value");
    result[key]=value;
  }
  if(!["root","manifest","expectedSha256","out","formalOnly"].every(key=>Object.hasOwn(result,key)))
    throw new Error("usage: stage-formal-build-source.mjs --formal-only --root <source> --manifest <SOURCE_SHA256SUMS> --manifest-sha256 <trusted sha256> --out <fresh directory>");
  return result;
}
if(process.argv[1] && import.meta.url===pathToFileURL(resolve(process.argv[1])).href){
  try{const receipt=await stageBuildSource(argumentsOf(process.argv.slice(2)));console.log(JSON.stringify({ok:true,...receipt}));}
  catch(error){console.error(error.message);process.exitCode=1;}
}
