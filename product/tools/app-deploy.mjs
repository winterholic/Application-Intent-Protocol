import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { constants as fsConstants } from "node:fs";
import { chmod, copyFile, lstat, mkdir, open, opendir, readFile, readdir, realpath, rm, writeFile } from "node:fs/promises";
import { basename, dirname, isAbsolute, join, relative, resolve, posix } from "node:path";
import { fileURLToPath } from "node:url";

// This module is shipped verbatim in app packages. No source checkout or npm dependency is required.
class DeployFailure extends Error {
  constructor(code, message, details = {}) { super(message); this.code = code; Object.assign(this, details); }
}
const fail = (code, message, details) => { throw new DeployFailure(code, message, details); };

// 엔진이 stderr에 내는 실패 JSON의 `code`만 읽어 원인 분류로 바꾼다. 엔진의 message와 stdout은 전달하지 않는다
// (DB 주소·자격 증명이 섞일 수 있다). 분류에 없는 code는 모양만 맞으면 engineCode로 남기고 cause는 UNCLASSIFIED다.
const CAUSES = {
  DB_CONNECT: ["DB_UNREACHABLE", "DB 연결 실패: 주소, 포트, 자격 증명, TLS 설정을 확인하십시오"],
  DB_CONFIG: ["DB_UNREACHABLE", "DB 연결 설정이 올바르지 않습니다: database_url_env가 가리키는 환경 변수를 확인하십시오"],
  DB_CA_CONFIG: ["DB_UNREACHABLE", "DB 인증서(CA) 설정을 확인하십시오"],
  SCHEMA_EXISTS: ["SCHEMA_EXISTS", "schema가 이미 있습니다: init은 새 schema에만 씁니다. 다른 schema 이름을 쓰거나 migrate를 사용하십시오"],
  DB_PRIVILEGE: ["DB_PRIVILEGE", "DB 권한이 부족합니다: migration 역할의 CREATE 권한을 확인하십시오"],
  PLAN_CHANGED: ["PLAN_DIGEST_MISMATCH", "승인한 계획 digest와 현재 DB 또는 정의가 다릅니다: plan을 다시 실행해 새 digest를 검토하십시오"],
  SCHEMA_NOT_READY: ["SCHEMA_NOT_INITIALIZED", "migration metadata가 없는 schema입니다: init을 먼저 실행하거나 config의 schema 이름을 확인하십시오"],
  "WIRE.SCHEMA_MISMATCH": ["DEPLOYMENT_DIGEST_MISMATCH", "배포된 schema와 정의의 digest가 다릅니다: 패키지의 정의로 plan과 migrate를 먼저 실행하십시오"],
  BAD_CONFIG: ["CONFIG_INVALID", "서비스 설정이 올바르지 않습니다: config 파일을 확인하십시오"],
  BAD_MIGRATION: ["MIGRATION_INVALID", "migration 선언이 올바르지 않습니다"],
};
function classifyFailure(result) {
  if (result.error?.code === "ETIMEDOUT") return { cause: "ENGINE_TIMEOUT", reason: "제품 명령이 제한 시간 안에 끝나지 않았습니다" };
  if (result.error) return { cause: "ENGINE_NOT_RUNNABLE", reason: "엔진 실행 파일을 시작할 수 없습니다" };
  if (result.signal) return { cause: "ENGINE_SIGNALED", reason: `엔진이 ${result.signal} 신호로 종료됐습니다` };
  let engineCode;
  try { engineCode = JSON.parse(String(result.stderr ?? "").trim().split("\n").pop() ?? "").code; } catch { /* no structured failure */ }
  if (typeof engineCode !== "string" || !/^[A-Z][A-Z0-9_.]{1,63}$/u.test(engineCode)) return { cause: "UNCLASSIFIED", reason: "원인을 분류하지 못했습니다" };
  const known = CAUSES[engineCode];
  return known ? { cause: known[0], reason: known[1], engineCode } : { cause: "UNCLASSIFIED", reason: "분류에 없는 엔진 오류입니다", engineCode };
}
const digest = bytes => createHash("sha256").update(bytes).digest("hex");
const within = (root, path) => { const rel = relative(root, path); return rel === "" || (!rel.startsWith("../") && rel !== ".." && !isAbsolute(rel)); };
function safePath(root, name) {
  if (typeof name !== "string" || !name || /[\\\r\n\0]/u.test(name) || isAbsolute(name) || name.split("/").some(part => !part || part === "." || part === "..")) fail("PACKAGE_PATH", "패키지 상대 경로가 올바르지 않습니다");
  return join(root, name);
}
// Keep the same strict, object-local decoded-key check as app-manifest.mjs.
// This deployment helper is deliberately shipped as one standalone module, so
// it cannot import the author-side parser from a source checkout. Validate raw
// operator config before handing the same file to the engine, and do not let
// duplicate keys turn checksummed package metadata into an ambiguous contract.
function parseUniqueJsonInput(bytes) {
  const text = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes);
  const value = JSON.parse(text);
  const containers = [];
  for (const match of text.matchAll(/"(?:[^"\\]|\\.)*"|[{}\[\]]/gu)) {
    const token = match[0];
    if (token === "{") containers.push(new Set());
    else if (token === "[") containers.push(null);
    else if (token === "}" || token === "]") containers.pop();
    else {
      const keys = containers.at(-1);
      if (!keys) continue;
      let next = match.index + token.length;
      while (text[next] === " " || text[next] === "\t" || text[next] === "\r" || text[next] === "\n") next++;
      if (text[next] !== ":") continue;
      const key = JSON.parse(token);
      if (keys.has(key)) throw new Error("duplicate JSON object key");
      keys.add(key);
    }
  }
  return { text, value };
}
async function json(path) {
  try { return parseUniqueJsonInput(await readFile(path)).value; }
  catch { fail("BAD_JSON", "필수 JSON 파일을 읽을 수 없습니다"); }
}
async function inventory(root, prefix = "") {
  const result = [];
  for (const name of (await readdir(join(root, prefix))).sort()) {
    const rel = prefix ? `${prefix}/${name}` : name;
    const path = safePath(root, rel);
    const info = await lstat(path);
    if (info.isSymbolicLink() || (!info.isDirectory() && !info.isFile())) fail("PACKAGE_FILE_TYPE", "패키지에 symlink 또는 특수 파일이 있습니다");
    if (info.isDirectory()) result.push(...await inventory(root, rel));
    else result.push(rel);
  }
  return result;
}

// Cross-check the metadata emitted by packageApplication. Outer checksums
// alone do not detect a package assembled from inconsistent build/app artifacts.
function verifyDependencyInputs(app, tracked) {
  if (app.dependencies === undefined) return;
  const object = value => value !== null && typeof value === "object" && !Array.isArray(value);
  const invalid = () => fail("PACKAGE_METADATA", "앱 계약의 의존성 선언 또는 입력 파일이 일치하지 않습니다");
  const input = path => {
    if (typeof path !== "string" || !tracked.has(path)) invalid();
    safePath(".", path);
  };
  const deps = app.dependencies;
  if (!object(deps) || Object.keys(deps).some(key => !["node", "python"].includes(key))) invalid();
  if (deps.node !== undefined) {
    const node = deps.node;
    if (!object(node) || Object.keys(node).some(key => !["package_json", "lockfile"].includes(key))) invalid();
    input(node.package_json);
    input(node.lockfile);
    if (posix.basename(node.package_json) !== "package.json" || posix.basename(node.lockfile) !== "package-lock.json" ||
        posix.dirname(node.package_json) !== posix.dirname(node.lockfile)) invalid();
  }
  if (deps.python !== undefined) {
    const python = deps.python;
    if (!object(python) || Object.keys(python).some(key => !["requirements", "lockfile"].includes(key)) ||
        (python.requirements === undefined && python.lockfile === undefined)) invalid();
    for (const key of ["requirements", "lockfile"]) if (python[key] !== undefined) input(python[key]);
  }
}

function verifyContractMetadata(contract, build, sums) {
  const app = contract.app;
  if (typeof contract.contractDigest !== "string" || !/^[a-f0-9]{64}$/u.test(contract.contractDigest) || contract.contractDigest.length !== 64 ||
      typeof build.binary_sha256 !== "string" || !/^[a-f0-9]{64}$/u.test(build.binary_sha256) || build.binary_sha256.length !== 64 ||
      build.binary_sha256 !== sums.get("bin/aip") ||
      !Array.isArray(contract.files) || contract.files.length === 0) {
    fail("PACKAGE_METADATA", "빌드 또는 앱 입력 digest가 일치하지 않습니다");
  }
  const tracked = new Map();
  for (const file of contract.files) {
    if (!file || typeof file !== "object" || typeof file.path !== "string" ||
        typeof file.sha256 !== "string" || !/^[a-f0-9]{64}$/u.test(file.sha256) ||
        tracked.has(file.path) || sums.get(`app/${file.path}`) !== file.sha256) {
      fail("PACKAGE_METADATA", "앱 계약의 파일 digest가 일치하지 않습니다");
    }
    safePath(".", file.path);
    tracked.set(file.path, file);
  }
  verifyDependencyInputs(app, tracked);
  if (app.extensions) {
    for (const entrypoint of app.extensions.entrypoints) {
      // Preserve manifest-supported relative aliases, but require the resolved
      // entrypoint to remain inside its worker directory and be inventoried.
      const normalized = posix.normalize(entrypoint);
      if (posix.isAbsolute(entrypoint) || normalized === ".." || normalized.startsWith("../") ||
          !tracked.has(`${app.extensions.directory}/${normalized}`)) {
        fail("PACKAGE_METADATA", "worker 진입점이 앱 계약의 파일 목록에 없습니다");
      }
      safePath(".", `${app.extensions.directory}/${normalized}`);
    }
  }
  for (const key of ["definition", "manifest"]) {
    const name = contract.packageLayout[key].slice(4);
    if (tracked.get(name)?.role !== key) fail("PACKAGE_METADATA", "앱 계약의 필수 파일 역할이 일치하지 않습니다");
  }
  if ([...sums.keys()].some(name => name.startsWith("app/") && !tracked.has(name.slice(4)))) {
    fail("PACKAGE_METADATA", "앱 계약에 없는 앱 파일이 있습니다");
  }
  const payload = JSON.stringify({
    name: app.name, version: app.version, definition: app.definition,
    extensions: app.extensions, static_assets: app.static_assets,
    dependencies: app.dependencies, targets: app.targets, features: app.features,
    config_template: app.config_template, files: contract.files,
  });
  if (digest(payload) !== contract.contractDigest) fail("PACKAGE_METADATA", "앱 계약 digest가 일치하지 않습니다");
  const expected = contract.files.map(file => `${file.sha256}  app/${file.path}`).join("\n") + "\n";
  if (sums.get("APP_SHA256SUMS") !== digest(expected)) fail("PACKAGE_METADATA", "앱 체크섬 목록이 계약과 일치하지 않습니다");
  for (const key of ["config", "sdk", "bindings", "deploy"]) {
    const name = contract.packageLayout[key];
    safePath(".", name);
    if (!sums.has(name)) fail("PACKAGE_METADATA", "필수 산출물이 체크섬에 없습니다");
  }
  if (contract.packageLayout.deploy !== "tools/app-deploy.mjs" ||
      contract.packageLayout.bindings !== "bindings.ts" ||
      contract.packageLayout.config !== (app.config_template ? `app/${app.config_template}` : "config.example.json") ||
      !contract.packageLayout.sdk.startsWith("sdk/") ||
      !contract.packageLayout.sdk.endsWith(".tgz")) {
    fail("PACKAGE_METADATA", "패키지 layout이 올바르지 않습니다");
  }
}

// JSON syntax and outer checksums do not guarantee the format-1 object shape.
function validAppName(value) {
  return typeof value === "string" && /^[a-z0-9][a-z0-9_-]{0,62}$/u.exec(value)?.[0] === value;
}

function validAppVersion(value) {
  if (typeof value !== "string") return false;
  const match = /^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$/u.exec(value);
  if (!match || match[0] !== value) return false;
  return !match[4] || match[4].split(".").every(part => !/^0[0-9]+$/u.test(part));
}

function verifyBuildSelection(app, build) {
  const stringList = value => Array.isArray(value) && value.every(item => typeof item === "string" && item.trim().length > 0);
  if (app.targets !== undefined && (!stringList(app.targets) || (app.targets.length > 0 && !app.targets.includes(build.target)))) {
    fail("PACKAGE_METADATA", "앱 targets와 실제 빌드 대상이 일치하지 않습니다");
  }
  if (app.features !== undefined && !stringList(app.features)) fail("PACKAGE_METADATA", "앱 feature 선언이 올바르지 않습니다");
  const expected = [...new Set(app.features ?? [])].sort();
  if (!stringList(build.features) || build.features.length !== expected.length || build.features.some((item, index) => item !== expected[index])) {
    fail("PACKAGE_METADATA", "앱 feature와 실제 빌드 feature 기록이 일치하지 않습니다");
  }
}

function verifyMetadataShape(build, contract) {
  const object = value => value !== null && typeof value === "object" && !Array.isArray(value);
  const nonempty = value => typeof value === "string" && value.trim().length > 0;
  if (!object(build) || !object(build.app) || !object(contract) ||
      !object(contract.app) || !object(contract.packageLayout) ||
      !validAppName(contract.app.name) || !validAppVersion(contract.app.version) || !nonempty(contract.app.definition)) {
    fail("PACKAGE_METADATA", "빌드와 앱 계약의 메타데이터 형식이 올바르지 않습니다");
  }
  const { app, packageLayout } = contract;
  if (app.config_template !== undefined && !nonempty(app.config_template)) {
    fail("PACKAGE_METADATA", "앱 설정 경로가 올바르지 않습니다");
  }
  if (app.extensions !== undefined) {
    const ext = app.extensions;
    if (!object(ext) || !nonempty(ext.directory) || !["node", "python"].includes(ext.language) ||
        typeof ext.enable_writes !== "boolean" || !Array.isArray(ext.entrypoints) ||
        ext.entrypoints.length === 0 || !ext.entrypoints.every(nonempty) ||
        packageLayout.extensions !== `app/${ext.directory}`) {
      fail("PACKAGE_METADATA", "앱 계약의 worker 메타데이터가 올바르지 않습니다");
    }
    safePath(".", ext.directory);
  } else if (packageLayout.extensions !== undefined) {
    fail("PACKAGE_METADATA", "앱 계약에 없는 worker layout입니다");
  }
}

async function verifyStaticAssetRoots(root, contract, sums) {
  const assets = contract.app.static_assets;
  if (assets === undefined) return;
  if (!Array.isArray(assets) || contract.packageLayout.static !== "app/") fail("PACKAGE_METADATA", "정적 자산 layout이 올바르지 않습니다");
  for (const asset of assets) {
    if (!asset || typeof asset !== "object" || Array.isArray(asset) || typeof asset.mount !== "string" ||
        !asset.mount.startsWith("/") || typeof asset.path !== "string") fail("PACKAGE_METADATA", "정적 자산 선언이 올바르지 않습니다");
    // The author-side manifest normalizes an explicit app-root mount to "".
    const name = asset.path === "" ? "app" : `app/${asset.path}`;
    const path = safePath(root, name);
    const info = await lstat(path).catch(() => undefined);
    if (!info || (!info.isDirectory() && !info.isFile()) || (info.isFile() && !sums.has(name))) {
      fail("PACKAGE_METADATA", "선언된 정적 자산이 패키지에 없습니다");
    }
  }
}

export async function verifyPackage(input) {
  const root = await realpath(resolve(input));
  const files = await inventory(root);
  const fileNames = new Set(files);
  const text = await readFile(join(root, "SHA256SUMS"), "utf8").catch(() => fail("CHECKSUM_MISSING", "SHA256SUMS가 필요합니다"));
  const sums = new Map();
  // Strip only the final line delimiter. File names may end in spaces;
  // trimEnd would silently change the last checksum entry's identity.
  const lines = text.endsWith("\n") ? text.slice(0, -1).split("\n") : text.split("\n");
  for (const line of lines) {
    const match = /^([a-f0-9]{64})  (.+)$/u.exec(line);
    if (!match || match[2] === "SHA256SUMS" || sums.has(match[2])) fail("CHECKSUM_FORMAT", "체크섬 목록이 올바르지 않습니다");
    const path = safePath(root, match[2]);
    if (!fileNames.has(match[2]) || digest(await readFile(path)) !== match[1]) fail("CHECKSUM_MISMATCH", "패키지 파일이 누락되거나 변경됐습니다");
    sums.set(match[2], match[1]);
  }
  if (files.some(name => name !== "SHA256SUMS" && !sums.has(name))) fail("UNLISTED_FILE", "체크섬에 없는 파일이 있습니다");
  for (const name of ["BUILD.json", "APP_CONTRACT.json"]) if (!sums.has(name)) fail("PACKAGE_METADATA", "패키지 메타데이터가 필요합니다");
  const build = await json(join(root, "BUILD.json"));
  const contract = await json(join(root, "APP_CONTRACT.json"));
  verifyMetadataShape(build, contract);
  const targets = { "darwin-arm64": "aarch64-apple-darwin", "darwin-x64": "x86_64-apple-darwin", "linux-x64": "x86_64-unknown-linux-gnu", "linux-arm64": "aarch64-unknown-linux-gnu" };
  if (!targets[`${process.platform}-${process.arch}`] || build.target !== targets[`${process.platform}-${process.arch}`]) fail("TARGET_MISMATCH", "패키지 OS/CPU가 현재 서버와 다릅니다");
  if (build.format !== 1 || !contract.app || build.app?.name !== contract.app.name || build.app?.version !== contract.app.version || build.contract_digest !== contract.contractDigest) fail("PACKAGE_METADATA", "빌드와 앱 계약이 일치하지 않습니다");
  for (const key of ["bin", "definition", "manifest"]) {
    const name = contract.packageLayout?.[key]; safePath(root, name);
    if (!sums.has(name)) fail("PACKAGE_METADATA", "필수 산출물이 체크섬에 없습니다");
  }
  if (contract.packageLayout.bin !== "bin/aip" || contract.packageLayout.definition !== `app/${contract.app.definition}` || !contract.packageLayout.manifest.startsWith("app/")) fail("PACKAGE_METADATA", "실행 파일 또는 정의 layout이 올바르지 않습니다");
  verifyContractMetadata(contract, build, sums);
  verifyBuildSelection(contract.app, build);
  await verifyStaticAssetRoots(root, contract, sums);
  return { root, contract, build, files, sums };
}

export async function installPackage(input, output) {
  const requested = resolve(output);
  if (await lstat(requested).catch(e => { if (e.code !== "ENOENT") throw e; return undefined; })) fail("OUTPUT_EXISTS", "새 설치 디렉터리가 필요합니다");
  const canonicalFuture = async path => {
    try { return await realpath(path); } catch (error) {
      if (error.code !== "ENOENT") throw error;
      return join(await canonicalFuture(dirname(path)), basename(path));
    }
  };
  const out = await canonicalFuture(requested);
  const source = await verifyPackage(input);
  // mkdir without recursive preserves ownership: never remove a pre-existing destination.
  if (within(source.root, out)) fail("OUTPUT_IN_PACKAGE", "설치는 원본 패키지 밖에 지정하십시오");
  await mkdir(dirname(out), { recursive: true });
  await mkdir(out);
  try {
    // Recreate empty asset directories as well as regular files; never follow links.
    const sourceFiles = new Set(source.files);
    const copy = async (prefix = "") => {
      for (const name of await readdir(join(source.root, prefix))) {
        const rel = prefix ? `${prefix}/${name}` : name;
        const src = safePath(source.root, rel); const dst = safePath(out, rel); const info = await lstat(src);
        if (info.isDirectory()) { await mkdir(dst); await copy(rel); }
        else if (info.isFile() && sourceFiles.has(rel)) { await copyFile(src, dst); await chmod(dst, rel === "bin/aip" ? 0o755 : 0o644); }
        else fail("PACKAGE_CHANGED", "복사 중 패키지 입력이 변경됐습니다");
      }
    };
    await copy();
    const installed = await verifyPackage(out);
    if (JSON.stringify([...installed.sums]) !== JSON.stringify([...source.sums])) fail("PACKAGE_CHANGED", "설치 중 패키지가 변경됐습니다");
    return { ok: true, out, app: installed.contract.app.name, version: installed.contract.app.version };
  } catch (error) { await rm(out, { recursive: true, force: true }); throw error; }
}


// Explicit operator-prepared Node dependency staging. This is a filesystem
// delivery contract, not a package manager, registry provenance or sandbox probe.
// Never executes package code, scripts, native binaries, or accesses a network.
const NODE_STAGE_SCHEMA = "aip-node-worker-stage/1";
const NODE_STAGE_RECEIPT = "WORKER_NODE_DEPENDENCIES.json";
const NODE_STAGE_LIMITS = Object.freeze({ packages: 512, files: 25000, directories: 25000, bytes: 512 * 1024 * 1024, fileBytes: 64 * 1024 * 1024, metadataBytes: 8 * 1024 * 1024, depth: 32 });
const nodeObject = value => value !== null && typeof value === "object" && !Array.isArray(value);
const nodeOwn = (object, key) => Object.hasOwn(object, key);
const nodeFields = ["dependencies", "optionalDependencies", "peerDependencies"];
const nodeAllFields = [...nodeFields, "devDependencies"];
const nodeStageFail = code => fail(code, "Node worker 의존성 staging 계약 또는 무결성 확인 실패 (경로·내용은 출력하지 않음)");
const nodeName = name => typeof name === "string" && /^(?:@[A-Za-z0-9][A-Za-z0-9._-]*\/)?[A-Za-z0-9][A-Za-z0-9._-]*$/u.exec(name)?.[0] === name && name.length <= 214;
const nodeLocalSpec = value => typeof value === "string" && /^(?:\.\.?(?:[\\/]|$)|~[\\/]|file:|link:|workspace:|npm:|[\\/]|[A-Za-z]:)/iu.test(value.trim());
const nodeMeta = (value, key) => {
  const field = nodeOwn(value,key)?value[key]:{};
  if (!nodeObject(field) || !Object.entries(field).every(([name, spec]) => nodeName(name) && typeof spec === "string" && spec.trim() && !nodeLocalSpec(spec))) nodeStageFail("NODE_STAGE_LOCK_UNSUPPORTED");
  return field;
};
const orderedMap = value => JSON.stringify(Object.entries(value).sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0));
const exactVersion = spec => validAppVersion(spec);
const sameVersion = (left, right) => left.split("+")[0] === right.split("+")[0];

// Parse only npm's actual nested package slots, including scopes. A lock
// entry may not denote an arbitrary path, workspace link or alias.
function nodePackageSlot(path) {
  if (typeof path !== "string" || Buffer.byteLength(path) > 512) nodeStageFail("NODE_STAGE_LOCK_UNSUPPORTED");
  const segments = path.split("/");
  let i = 0, name = "", parent = "";
  while (i < segments.length) {
    if (segments[i++] !== "node_modules" || i >= segments.length) nodeStageFail("NODE_STAGE_LOCK_UNSUPPORTED");
    name = segments[i++];
    if (name.startsWith("@")) { if (i >= segments.length) nodeStageFail("NODE_STAGE_LOCK_UNSUPPORTED"); name += "/" + segments[i++]; }
    if (!nodeName(name)) nodeStageFail("NODE_STAGE_LOCK_UNSUPPORTED");
    if (i < segments.length) parent = segments.slice(0, i).join("/");
  }
  if (!name) nodeStageFail("NODE_STAGE_LOCK_UNSUPPORTED");
  return { name, parent };
}

function nodePlatform(value){
  // This portable Node-only stage does not claim native platform
  // compatibility. Reject explicitly incompatible packages and libc-bound
  // packages rather than infer an ABI from the archived app.
  if(value.libc!==undefined)nodeStageFail("NODE_STAGE_LOCK_UNSUPPORTED");
  for(const [field,current] of [["os",process.platform],["cpu",process.arch]]){
    if(value[field]===undefined)continue;
    const values=value[field];
    if(!Array.isArray(values)||!values.length||!values.every(item=>typeof item==="string"&&/^!?[A-Za-z0-9_-]+$/u.exec(item)?.[0]===item))nodeStageFail("NODE_STAGE_LOCK_UNSUPPORTED");
    if(values.includes("!"+current)||values.some(item=>!item.startsWith("!"))&&!values.includes(current))nodeStageFail("NODE_STAGE_PLATFORM_UNSUPPORTED");
  }
}
function nodeLockClosure(pkg, lock) {
  if (!nodeObject(pkg) || !nodeObject(lock) || ![2, 3].includes(lock.lockfileVersion) || !nodeObject(lock.packages) || !nodeObject(lock.packages[""])) nodeStageFail("NODE_STAGE_LOCK_UNSUPPORTED");
  const root = lock.packages[""];
  if((root.name!==undefined&&root.name!==pkg.name)||(root.version!==undefined&&root.version!==pkg.version))nodeStageFail("NODE_STAGE_LOCK_MISMATCH");
  for (const key of nodeAllFields) if (orderedMap(nodeMeta(pkg, key)) !== orderedMap(nodeMeta(root, key))) nodeStageFail("NODE_STAGE_LOCK_MISMATCH");
  const entries = new Map();
  const caseFolded = new Set();
  for (const [path, item] of Object.entries(lock.packages)) {
    if (!path) continue;
    const slot = nodePackageSlot(path);
    const folded=path.toLowerCase();if(caseFolded.has(folded))nodeStageFail("NODE_STAGE_LOCK_UNSUPPORTED");caseFolded.add(folded);
    if (!nodeObject(item) || item.link === true || !validAppVersion(item.version) ||
        (item.name !== undefined && item.name !== slot.name) ||
        nodeLocalSpec(item.version) || nodeLocalSpec(item.resolved)) nodeStageFail("NODE_STAGE_LOCK_UNSUPPORTED");
    // Stage only registry-style or bundled package slots. No source URL is
    // fetched, and no digest in the lock is claimed verified against a tarball.
    if (item.resolved !== undefined) {
      if(typeof item.resolved!=="string")nodeStageFail("NODE_STAGE_LOCK_UNSUPPORTED");
      let url; try { url = new URL(item.resolved); } catch { nodeStageFail("NODE_STAGE_LOCK_UNSUPPORTED"); }
      if (url.protocol !== "https:" || url.username || url.password || url.search || url.hash) nodeStageFail("NODE_STAGE_LOCK_UNSUPPORTED");
    }
    for (const field of nodeAllFields) nodeMeta(item, field);
    entries.set(path, { path, ...slot, item });
    if (entries.size > NODE_STAGE_LIMITS.packages) nodeStageFail("NODE_STAGE_LIMIT");
  }
  for (const entry of entries.values()) if (entry.parent && !entries.has(entry.parent)) nodeStageFail("NODE_STAGE_LOCK_MISMATCH");

  // Resolve package slots in Node's ancestor lookup order. We verify the
  // actual complete runtime closure represented by the lock, not a new npm
  // resolver. Literal semver must match; range resolution remains lock-owned.
  const resolveDependency = (from, name, spec) => {
    let at = from;
    for (;;) {
      const slot = (at ? at + "/" : "") + "node_modules/" + name;
      const target = entries.get(slot);
      if (target) {
        if (exactVersion(spec) && !sameVersion(spec, target.item.version)) nodeStageFail("NODE_STAGE_LOCK_MISMATCH");
        return target;
      }
      if (!at) nodeStageFail("NODE_STAGE_LOCK_INCOMPLETE"); // including absent optional/peer: fail closed for this strict staging mode
      at = entries.get(at)?.parent ?? "";
    }
  };
  const visited = new Set();
  const queue = [];
  const enqueue = (from, item, fields) => {
    for (const field of fields) for (const [name, spec] of Object.entries(nodeMeta(item, field))) {
      const target = resolveDependency(from, name, spec);
      if (!visited.has(target.path)) { visited.add(target.path); queue.push(target); }
    }
  };
  enqueue("", root, nodeFields);
  for (let index = 0; index < queue.length; index++) enqueue(queue[index].path, queue[index].item, nodeFields);
  // A nested package requires its physical ancestor slot, and runtime
  // closure must not accidentally include a dev-only package.
  for (const slot of queue){if ((slot.parent && !visited.has(slot.parent)) || slot.item.dev === true)nodeStageFail("NODE_STAGE_LOCK_MISMATCH");nodePlatform(slot.item);}
  // Remaining entries may only be complete dev-only closure, never an
  // unexplained orphan runtime package. Stage prepared input must omit them.
  const devSeen = new Set(), devQueue = [];
  const enqueueDev = (from, item, fields) => {
    for (const field of fields) for (const [name, spec] of Object.entries(nodeMeta(item, field))) {
      const target = resolveDependency(from, name, spec);
      if (!devSeen.has(target.path)) { devSeen.add(target.path); devQueue.push(target); }
    }
  };
  enqueueDev("",root,["devDependencies"]);
  for (let i=0; i<devQueue.length;i++) enqueueDev(devQueue[i].path,devQueue[i].item,nodeFields);
  for (const entry of entries.values()) if (!visited.has(entry.path) && (entry.item.dev !== true || !devSeen.has(entry.path))) nodeStageFail("NODE_STAGE_LOCK_MISMATCH");
  if (!queue.length) nodeStageFail("NODE_STAGE_LOCK_INCOMPLETE");
  return new Map(queue.sort((a,b)=>a.path < b.path ? -1 : a.path > b.path ? 1 : 0).map(slot => [slot.path, slot]));
}

// Only explicitly selected, canonical, single-link regular file bytes are
// read. O_NOFOLLOW on the opened descriptor, identity and post-read checks
// avoid following a substituted final symlink or claiming a changed file.
// An operator must not mutate the prepared tree concurrently.
const nodeSame = (a,b) => a.dev === b.dev && a.ino === b.ino && a.size === b.size && a.mtimeMs === b.mtimeMs && a.ctimeMs === b.ctimeMs;
async function nodeDirectory(path) {
  const info = await lstat(path).catch(() => nodeStageFail("NODE_STAGE_PATH"));
  if (info.isSymbolicLink() || !info.isDirectory() || await realpath(path).catch(() => null) !== path) nodeStageFail("NODE_STAGE_PATH");
  return info;
}
async function nodeRead(path, maxBytes) {
  const before = await lstat(path).catch(() => nodeStageFail("NODE_STAGE_FILE_TYPE"));
  if (!before.isFile() || before.isSymbolicLink() || before.nlink !== 1 || await realpath(path).catch(() => null) !== path) nodeStageFail("NODE_STAGE_FILE_TYPE");
  if (before.size > maxBytes) nodeStageFail("NODE_STAGE_LIMIT");
  const handle = await open(path, fsConstants.O_RDONLY | fsConstants.O_NOFOLLOW | fsConstants.O_NONBLOCK).catch(() => nodeStageFail("NODE_STAGE_FILE_TYPE"));
  try {
    const info = await handle.stat();
    if (!info.isFile() || info.nlink !== 1 || !nodeSame(before,info) || await realpath(path).catch(()=>null)!==path ||
        !nodeSame(info,await lstat(path).catch(()=>nodeStageFail("NODE_STAGE_CHANGED")))) nodeStageFail("NODE_STAGE_CHANGED");
    const buffer = Buffer.alloc(info.size + 1);
    let at=0;
    while (at < buffer.length) { const {bytesRead}=await handle.read(buffer,at,buffer.length-at,at); if (!bytesRead) break; at+=bytesRead; }
    if (at!==info.size || !nodeSame(info,await handle.stat()) || await realpath(path).catch(()=>null)!==path ||
        !nodeSame(info,await lstat(path).catch(()=>nodeStageFail("NODE_STAGE_CHANGED")))) nodeStageFail("NODE_STAGE_CHANGED");
    return buffer.subarray(0,at);
  } finally { await handle.close(); }
}
function nodeRelative(path) {
  if (Buffer.byteLength(path)>512 || path.split("/").length>NODE_STAGE_LIMITS.depth || /[\\\r\n\0]/u.test(path)) nodeStageFail("NODE_STAGE_LIMIT");
  safePath(".",path);
}
function nodeNoSecretOrNative(path) {
  const name=posix.basename(path);
  if (/^(?:\.env(?:\..*)?|\.npmrc|\.netrc|\.git|\.ssh|\.aws|id_rsa|id_ed25519)$/iu.test(name) ||
      /\.(?:pem|key|p12|pfx|node|so(?:\.\d+)*|dylib|dll|exe|a|lib)$/iu.test(name)) nodeStageFail("NODE_STAGE_UNSUPPORTED_FILE");
}
function nodeNoNativeBytes(buffer) {
  const peOffset=buffer.length>=64&&buffer[0]===0x4d&&buffer[1]===0x5a?buffer.readUInt32LE(60):-1;
  if (buffer.length>=4 && (buffer.subarray(0,4).equals(Buffer.from([0x7f,0x45,0x4c,0x46])) ||
      [0xfeedface,0xfeedfacf,0xcefaedfe,0xcffaedfe,0xcafebabe,0xbebafeca].includes(buffer.readUInt32BE(0))) ||
      peOffset>=0&&peOffset<=buffer.length-4&&buffer.subarray(peOffset,peOffset+4).equals(Buffer.from([0x50,0x45,0,0]))) nodeStageFail("NODE_STAGE_UNSUPPORTED_FILE");
}

async function nodeDependencyContract(pkg) {
  const ext=pkg.contract.app.extensions, dep=pkg.contract.app.dependencies?.node;
  if (ext?.language!=="node" || !dep || pkg.contract.app.dependencies?.python) nodeStageFail("NODE_STAGE_NOT_DECLARED");
  if(pkg.files.some(file=>file.split("/").includes("node_modules")))nodeStageFail("NODE_STAGE_PACKAGE_LOCATION");
  const extensionDir=safePath(pkg.root,"app/"+ext.directory);await nodeDirectory(extensionDir);
  // No bundled ancestor may shadow the staged dependency resolver.
  for(let dir=extensionDir;within(pkg.root,dir);dir=dirname(dir)){
    if(await lstat(join(dir,"node_modules")).catch(error=>{if(error.code!=="ENOENT")throw error;return null;}))nodeStageFail("NODE_STAGE_PACKAGE_LOCATION");
    if(dir===pkg.root)break;
  }
  const packagePath="app/"+dep.package_json, lockPath="app/"+dep.lockfile;
  const readPinned=async path=>{
    const bytes=await nodeRead(safePath(pkg.root,path),NODE_STAGE_LIMITS.metadataBytes);
    if (digest(bytes)!==pkg.sums.get(path)) nodeStageFail("NODE_STAGE_CHANGED");
    return bytes;
  };
  const packageBytes=await readPinned(packagePath), lockBytes=await readPinned(lockPath);
  let manifest,lock;
  try { manifest=parseUniqueJsonInput(packageBytes).value;lock=parseUniqueJsonInput(lockBytes).value; } catch {nodeStageFail("NODE_STAGE_LOCK_UNSUPPORTED");}
  const slots=nodeLockClosure(manifest,lock);
  const sumsBytes=await nodeRead(join(pkg.root,"SHA256SUMS"),NODE_STAGE_LIMITS.metadataBytes);
  const lines=sumsBytes.toString("utf8").replace(/\n$/u,"");
  if (lines!==[...pkg.sums].map(([name,sha])=>sha+"  "+name).join("\n")) nodeStageFail("NODE_STAGE_CHANGED");
  return {slots,identity:{contractDigest:pkg.contract.contractDigest,bundleChecksumSha256:digest(sumsBytes),packageJsonSha256:digest(packageBytes),lockSha256:digest(lockBytes),app:pkg.contract.app.name,version:pkg.contract.app.version}};
}

async function nodeList(path,limit){
  const directory=await opendir(path);const names=[];
  for await(const entry of directory){
    if(names.length>=limit)nodeStageFail("NODE_STAGE_LIMIT");
    names.push(entry.name);
  }
  return names.sort();
}
async function nodeInventory(modulesRoot, slots, { omitNpmMetadata = false, destination = null } = {}) {
  await nodeDirectory(modulesRoot);
  const observed=new Set(), directories=[], files=[];
  const claimedPaths=new Set(),foldedPaths=new Set();
  let totalBytes=0;
  const relativeToRoot = path => {
    const rel=relative(modulesRoot,path).split("/").join("/");
    return rel ? "node_modules/"+rel : "node_modules";
  };
  const claim = path => {
    const rel=relativeToRoot(path);nodeRelative(rel);
    if (claimedPaths.has(rel)||foldedPaths.has(rel.toLowerCase())) nodeStageFail("NODE_STAGE_CHANGED");
    claimedPaths.add(rel);foldedPaths.add(rel.toLowerCase());return rel;
  };
  const ensureOwned = path => {if (!within(modulesRoot,path)) nodeStageFail("NODE_STAGE_PATH");};
  const enter = async path => {
    ensureOwned(path);nodeNoSecretOrNative(path);
    const before=await nodeDirectory(path), rel=claim(path);
    directories.push(rel);
    if(directories.length>NODE_STAGE_LIMITS.directories)nodeStageFail("NODE_STAGE_LIMIT");
    if(destination)await mkdir(safePath(destination,rel),{mode:0o700});
    return before;
  };
  const leave = async (path,before) => {
    const after=await nodeDirectory(path);
    if(!nodeSame(before,after))nodeStageFail("NODE_STAGE_CHANGED");
  };
  const list = path => nodeList(path,NODE_STAGE_LIMITS.files+NODE_STAGE_LIMITS.directories);
  const verifyPackageManifest = (bytes,slot) => {
    let value;try{value=parseUniqueJsonInput(bytes).value;}catch{nodeStageFail("NODE_STAGE_PACKAGE_INVALID");}
    if(!nodeObject(value)||value.name!==slot.name||value.version!==slot.item.version||value.gypfile===true)nodeStageFail("NODE_STAGE_PACKAGE_MISMATCH");
    nodePlatform(value);
    for(const field of nodeFields)if(orderedMap(nodeMeta(value,field))!==orderedMap(nodeMeta(slot.item,field)))nodeStageFail("NODE_STAGE_PACKAGE_MISMATCH");
  };
  const copyFileBytes = async (path,slot=null) => {
    ensureOwned(path);nodeNoSecretOrNative(path);
    const rel=claim(path), before=await lstat(path).catch(()=>nodeStageFail("NODE_STAGE_FILE_TYPE"));
    if(!before.isFile()||before.isSymbolicLink()||before.nlink!==1)nodeStageFail("NODE_STAGE_FILE_TYPE");
    if(files.length>=NODE_STAGE_LIMITS.files || totalBytes+before.size>NODE_STAGE_LIMITS.bytes)nodeStageFail("NODE_STAGE_LIMIT");
    const bytes=await nodeRead(path,slot?NODE_STAGE_LIMITS.metadataBytes:NODE_STAGE_LIMITS.fileBytes);
    if(totalBytes+bytes.length>NODE_STAGE_LIMITS.bytes || bytes.length>NODE_STAGE_LIMITS.fileBytes)nodeStageFail("NODE_STAGE_LIMIT");
    nodeNoNativeBytes(bytes);
    if(slot)verifyPackageManifest(bytes,slot);
    const row={path:rel,bytes:bytes.length,sha256:digest(bytes)};
    files.push(row);totalBytes+=bytes.length;
    if(destination)await writeFile(safePath(destination,rel),bytes,{flag:"wx",mode:0o444});
  };
  const walkPackageFiles = async (path,slot,top) => {
    const before=await enter(path);
    let manifestSeen=false;
    for(const name of await list(path)){
      const child=join(path,name), info=await lstat(child).catch(()=>nodeStageFail("NODE_STAGE_CHANGED"));
      nodeNoSecretOrNative(child);
      if(info.isSymbolicLink())nodeStageFail("NODE_STAGE_FILE_TYPE");
      if(name==="node_modules"){
        if(!top || !info.isDirectory())nodeStageFail("NODE_STAGE_TREE_MISMATCH");
        await walkModuleDirectory(child);continue;
      }
      if(info.isDirectory())await walkPackageFiles(child,slot,false);
      else if(info.isFile()){
        const manifest=top && name==="package.json";
        if(manifest)manifestSeen=true;
        await copyFileBytes(child,manifest?slot:null);
      } else nodeStageFail("NODE_STAGE_FILE_TYPE");
    }
    if(top&&!manifestSeen)nodeStageFail("NODE_STAGE_PACKAGE_MISMATCH");
    await leave(path,before);
  };
  const walkPackage = async path => {
    const rel=relativeToRoot(path), slot=slots.get(rel);
    if(!slot||observed.has(rel))nodeStageFail("NODE_STAGE_TREE_MISMATCH");
    observed.add(rel);await walkPackageFiles(path,slot,true);
  };
  const walkModuleDirectory = async path => {
    const before=await enter(path);
    for(const name of await list(path)){
      const child=join(path,name),info=await lstat(child).catch(()=>nodeStageFail("NODE_STAGE_CHANGED"));
      // Standard npm bookkeeping, never copied, traversed, opened or used.
      // .bin contains runtime-irrelevant symlinks on normal npm installs;
      // reject a symlink to the entire omitted directory itself.
      if(omitNpmMetadata&&name===".bin"&&info.isDirectory()&&!info.isSymbolicLink()){await nodeDirectory(child);continue;}
      if(omitNpmMetadata&&name===".package-lock.json"&&info.isFile()&&!info.isSymbolicLink())continue;
      if(info.isSymbolicLink()||!info.isDirectory())nodeStageFail("NODE_STAGE_TREE_MISMATCH");
      if(name.startsWith("@")){
        if(!nodeName(name+"/placeholder"))nodeStageFail("NODE_STAGE_TREE_MISMATCH");
        const scopePrefix=relativeToRoot(child)+"/";
        if(![...slots.keys()].some(slot=>slot.startsWith(scopePrefix)))nodeStageFail("NODE_STAGE_TREE_MISMATCH");
        const scopeBefore=await enter(child);
        for(const scoped of await list(child))await walkPackage(join(child,scoped));
        await leave(child,scopeBefore);
      }else await walkPackage(child);
    }
    await leave(path,before);
  };
  await walkModuleDirectory(modulesRoot);
  if(observed.size!==slots.size || [...slots.keys()].some(path=>!observed.has(path)))nodeStageFail("NODE_STAGE_TREE_MISMATCH");
  directories.sort();files.sort((a,b)=>a.path<b.path?-1:a.path>b.path?1:0);
  return {packages:[...slots.values()].map(slot=>({path:slot.path,name:slot.name,version:slot.item.version})),directories,files,totalBytes};
}

function nodeStageResult(out, pkg, record) {
  return {ok:true,format:NODE_STAGE_SCHEMA,out,bundle:pkg.root,receipt:join(out,NODE_STAGE_RECEIPT),
    app:record.identity.app,version:record.identity.version,packageCount:record.inventory.packages.length,fileCount:record.inventory.files.length,totalBytes:record.inventory.totalBytes,
    receiptSha256:digest(JSON.stringify(record)+"\n"),registryIntegrity:"not-verified-from-prepared-tree",sandboxExecution:"not-run",
    workers:{directory:safePath(pkg.root,"app/"+pkg.contract.app.extensions.directory),language:"node",enable_writes:pkg.contract.app.extensions.enable_writes??false,isolation:"auto",read_only_paths:[join(out,"node_modules")]}};
}
function nodeStageRecord(identity,inventory){
  return {format:NODE_STAGE_SCHEMA,identity,inventory,registryIntegrity:"not-verified-from-prepared-tree",sandboxExecution:"not-run"};
}
async function verifyNodeStageForPackage(pkg,outInput) {
  const out=resolve(outInput);await nodeDirectory(out);
  if(pkg.root!==join(out,"bundle"))nodeStageFail("NODE_STAGE_PACKAGE_LOCATION");
  const roots=await nodeList(out,64);
  if(JSON.stringify(roots)!==JSON.stringify([NODE_STAGE_RECEIPT,"bundle","node_modules"].sort()))nodeStageFail("NODE_STAGE_LAYOUT");
  await nodeDirectory(join(out,"bundle"));
  const contract=await nodeDependencyContract(pkg);
  const actual=await nodeInventory(join(out,"node_modules"),contract.slots);
  const record=nodeStageRecord(contract.identity,actual);
  const bytes=await nodeRead(join(out,NODE_STAGE_RECEIPT),NODE_STAGE_LIMITS.metadataBytes);
  // Exact canonical generated bytes, not a self-supplied manifest schema.
  // Any added key, altered inventory or duplicate key is a mismatch.
  if(!bytes.equals(Buffer.from(JSON.stringify(record)+"\n")))nodeStageFail("NODE_STAGE_RECEIPT_MISMATCH");
  return nodeStageResult(out,pkg,record);
}
export async function verifyNodeWorkerStage(input,out){
  const packagePath=resolve(input);await nodeDirectory(packagePath);
  return verifyNodeStageForPackage(await verifyPackage(packagePath),out);
}
export async function stageNodeWorker(input, dependencies, output){
  const requestedPackage=resolve(input), source=resolve(dependencies), out=resolve(output);
  await nodeDirectory(requestedPackage);await nodeDirectory(source);
  if(basename(source)!=="node_modules")nodeStageFail("NODE_STAGE_PATH");
  await nodeDirectory(dirname(out)); // Existing canonical parent; never create a speculative chain.
  if(await lstat(out).catch(error=>{if(error.code!=="ENOENT")throw error;return null;}))fail("OUTPUT_EXISTS","새 worker staging 디렉터리가 필요합니다");
  if(within(requestedPackage,source)||within(source,requestedPackage)||within(source,out)||within(out,source)||
     within(requestedPackage,out)||within(out,requestedPackage))nodeStageFail("NODE_STAGE_PATH");
  const pkg=await verifyPackage(requestedPackage);
  const contract=await nodeDependencyContract(pkg);
  // Validate and hash the prepared runtime closure BEFORE creating output.
  const sourceInventory=await nodeInventory(source,contract.slots,{omitNpmMetadata:true});
  await mkdir(out,{mode:0o700});
  const ownership=await nodeDirectory(out);
  try {
    await installPackage(pkg.root,join(out,"bundle"));
    const copied=await nodeInventory(source,contract.slots,{omitNpmMetadata:true,destination:out});
    if(JSON.stringify(copied)!==JSON.stringify(sourceInventory))nodeStageFail("NODE_STAGE_CHANGED");
    const record=nodeStageRecord(contract.identity,copied);
    const bytes=Buffer.from(JSON.stringify(record)+"\n");
    if(bytes.length>NODE_STAGE_LIMITS.metadataBytes)nodeStageFail("NODE_STAGE_LIMIT");
    await writeFile(join(out,NODE_STAGE_RECEIPT),bytes,{flag:"wx",mode:0o444});
    // Actual new immutable bundle and staged bytes independently re-read.
    return await verifyNodeWorkerStage(join(out,"bundle"),out);
  }catch(error){
    const current=await lstat(out).catch(()=>null);
    if(current?.isDirectory()&&!current.isSymbolicLink()&&current.dev===ownership.dev&&current.ino===ownership.ino&&await realpath(out).catch(()=>null)===out){
      await rm(out,{recursive:true,force:true});
    }
    throw error;
  }
}

function noSecrets(value) {
  if (typeof value === "string" && (/-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----/u.test(value) || /[a-zA-Z0-9+.-]+:\/\/[^\s/:]+:[^\s@]+@/u.test(value))) fail("CONFIG_SECRET", "설정의 비밀은 환경 변수로 주입하십시오");
  if (value && typeof value === "object") for (const [key, item] of Object.entries(value)) {
    if (/^(password|secret|token|credential|api_key)$/iu.test(key) && item) fail("CONFIG_SECRET", "설정의 비밀은 환경 변수로 주입하십시오");
    noSecrets(item);
  }
}
function listenAddress(listen) {
  const match = typeof listen === "string" ? /^(127\.0\.0\.1|\[::1\]):([0-9]+)$/u.exec(listen) : null;
  if (!match || match[0] !== listen || Number(match[2]) < 1 || Number(match[2]) > 65535) fail("BAD_LISTEN", "명시적인 loopback 주소와 1~65535 port가 필요합니다");
  return `http://${listen}`;
}
function requireEnv(config, migration, environment) {
  const name = migration ? config.migrate_database_url_env ?? config.database_url_env : config.database_url_env;
  if (typeof name !== "string" || /^[A-Za-z_][A-Za-z0-9_]*$/u.exec(name)?.[0] !== name) fail("BAD_CONFIG", "DB 환경 변수 이름을 명시하십시오");
  if (!Object.hasOwn(environment, name) || typeof environment[name] !== "string" || !environment[name].trim()) fail("ENV_MISSING", "필수 DB 환경 변수가 없습니다 (값은 출력하지 않음)");
}
function executable(program, args, cwd) {
  const result = spawnSync(program, args, { cwd, stdio: "ignore", timeout: 10_000 });
  if (result.error || result.signal || result.status !== 0) fail("RUNTIME_MISSING", "필수 runtime 또는 격리 도구의 사전 검사 실패");
}

export async function prepareCommand({ root: input, action, config: configInput, digest: acknowledged, migration, workerStage }, environment = process.env) {
  if (!["check", "preflight", "init", "plan", "migrate", "serve", "health", "ready"].includes(action)) fail("BAD_ARGS", "지원하지 않는 배포 동작입니다");
  if (acknowledged !== undefined && action !== "migrate") fail("BAD_ARGS", "--digest는 migrate에만 사용할 수 있습니다");
  if (migration !== undefined && !["plan", "migrate"].includes(action)) fail("BAD_ARGS", "--migration은 plan/migrate에만 사용할 수 있습니다");
  if (action === "check" && configInput !== undefined) fail("BAD_ARGS", "check에는 --config를 지정하지 마십시오");
  if(workerStage!==undefined&&(!["preflight","serve"].includes(action)||typeof workerStage!=="string"||!workerStage.trim()))fail("BAD_ARGS","--worker-stage는 preflight/serve에서만 지정할 수 있습니다");
  if (action !== "check" && (typeof configInput !== "string" || !configInput.trim())) fail("CONFIG_REQUIRED", "외부 운영 설정 파일을 명시하십시오");
  if (migration !== undefined && (typeof migration !== "string" || !migration.trim())) fail("BAD_ARGS", "--migration에는 파일 경로가 필요합니다");
  if (action === "migrate" && (typeof acknowledged !== "string" || !/^[a-f0-9]{64}$/u.test(acknowledged) || acknowledged.length !== 64)) fail("DIGEST_REQUIRED", "plan에서 확인한 64자리 digest를 --digest로 명시하십시오");
  const pkg = await verifyPackage(input);
  const binary = safePath(pkg.root, pkg.contract.packageLayout.bin);
  const definition = safePath(pkg.root, pkg.contract.packageLayout.definition);
  if (action === "check") return { ...pkg, binary, args: ["service", "check", definition] };
  const configPath = await realpath(resolve(configInput));
  if (within(pkg.root, configPath)) fail("CONFIG_IN_PACKAGE", "운영 설정은 불변 패키지 밖에 두십시오");
  const config = await json(configPath);
  if (!config || typeof config !== "object" || Array.isArray(config)) fail("BAD_CONFIG", "운영 설정은 JSON 객체여야 합니다");
  noSecrets(config);
  if (typeof config.schema !== "string" || /^aip_[a-z0-9_]{1,59}$/u.exec(config.schema)?.[0] !== config.schema) fail("BAD_SCHEMA", "명시적인 aip_ schema가 필요합니다");
  const endpoint = listenAddress(config.listen);
  if (["health", "ready"].includes(action)) return { ...pkg, endpoint: `${endpoint}/${action}` };
  // This tool is shipped standalone. Match the existing service wire enum:
  // omission uses decimal, and an explicit valid operator override is allowed.
  // The preflight command otherwise runs definition-only check, so invalid
  // external config must be rejected here before a service process starts.
  if (Object.hasOwn(config, "wire") && config.wire !== "decimal" && config.wire !== "safe") fail("BAD_CONFIG", "운영 설정의 wire는 decimal 또는 safe여야 합니다");
  // Match Adapter::parse_setting for the optional explicit adapter literal.
  // Rust trim uses Unicode White_Space (not ECMAScript trim's BOM handling).
  // The engine still resolves environment/DSN precedence and feature support.
  const adapter = config.database_adapter;
  if (adapter != null && (typeof adapter !== "string" ||
      !["postgres", "mysql", "mariadb"].includes(adapter.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, "").replace(/[A-Z]/gu, c => c.toLowerCase())))) {
    fail("BAD_CONFIG", "운영 설정의 database_adapter는 postgres, mysql 또는 mariadb여야 합니다");
  }
  requireEnv(config, ["init", "plan", "migrate"].includes(action), environment);
  const extensions = pkg.contract.app.extensions;
  if (extensions) {
    const worker = config.workers;
    if (!worker || typeof worker !== "object" || Array.isArray(worker) ||
        worker.language !== extensions.language ||
        (worker.enable_writes !== undefined && typeof worker.enable_writes !== "boolean") ||
        (worker.enable_writes ?? false) !== (extensions.enable_writes ?? false) ||
        typeof worker.directory !== "string" || !worker.directory.trim() ||
        (worker.runtime_executable !== undefined && (typeof worker.runtime_executable !== "string" || !worker.runtime_executable.trim()))) {
      fail("WORKER_CONFIG", "worker 언어와 쓰기 권한 및 경로는 앱 manifest와 일치해야 합니다");
    }
    const expected = safePath(pkg.root, `app/${extensions.directory}`);
    const workerPath = await realpath(resolve(dirname(configPath), worker.directory)).catch(() => null);
    const expectedPath = await realpath(expected).catch(() => null);
    if (!workerPath || !expectedPath || workerPath !== expectedPath || !(await lstat(workerPath)).isDirectory()) fail("WORKER_CONFIG", "worker 디렉터리가 이 패키지의 확장 경로와 다릅니다");
    const isolation = worker.isolation ?? "auto";
    if (!(process.platform === "linux" ? ["auto", "linux_bubblewrap"] : ["auto", "mac_sandbox"]).includes(isolation)) fail("WORKER_ISOLATION", "이 배포 도구는 완전한 OS worker 격리를 요구합니다");
    if(workerStage!==undefined){
      const stage=await verifyNodeStageForPackage(pkg,workerStage);
      const paths=worker.read_only_paths;
      if(!Array.isArray(paths)||paths.length!==1||paths[0]!==stage.workers.read_only_paths[0]||
         worker.environment!==undefined&&(!nodeObject(worker.environment)||nodeOwn(worker.environment,"NODE_PATH")||nodeOwn(worker.environment,"NODE_OPTIONS")))nodeStageFail("NODE_STAGE_WORKER_CONFIG");
    }
    if (["preflight", "serve"].includes(action)) {
      // Run the same relative executable/PATH resolution as the engine,
      // which runDeployment starts in the verified package root.
      executable(worker.runtime_executable ?? (extensions.language === "node" ? "node" : "python3"), ["--version"], pkg.root);
      // Availability only; the engine performs the actual isolation policy validation when serving.
      executable(process.platform === "linux" ? "bwrap" : "/bin/sh", process.platform === "linux" ? ["--version"] : ["-c", "test -x /usr/bin/sandbox-exec"], pkg.root);
    }
  } else if (config.workers) fail("WORKER_CONFIG", "앱 manifest에 없는 worker는 활성화할 수 없습니다");
  else if(workerStage!==undefined)nodeStageFail("NODE_STAGE_NOT_DECLARED");
  const args = ["service", ["plan", "migrate"].includes(action) ? "migrate" : action === "preflight" ? "check" : action, definition];
  if (action !== "preflight") args.push("--config", configPath);
  if (migration) {
    args.push("--migration", await realpath(resolve(migration)));
  }
  if (action === "migrate") args.push("--apply", acknowledged);
  return { ...pkg, binary, args, endpoint };
}

export async function probe(endpoint) {
  let url;
  try { url = new URL(endpoint); } catch { fail("BAD_ENDPOINT", "probe는 loopback health/ready만 허용합니다"); }
  if (url.protocol !== "http:" || !["127.0.0.1", "[::1]"].includes(url.hostname) || !["/health", "/ready"].includes(url.pathname) || url.username || url.password || url.search || url.hash) fail("BAD_ENDPOINT", "probe는 loopback health/ready만 허용합니다");
  try {
    const response = await fetch(url, { redirect: "manual", signal: AbortSignal.timeout(3000) });
    await response.body?.cancel();
    if (response.status !== 200) fail("NOT_READY", "서비스 준비상태 검사가 실패했습니다");
    return { ok: true, check: url.pathname.slice(1) };
  } catch { fail("NOT_READY", "서비스 준비상태 검사가 실패했습니다"); }
}

export async function runDeployment(options) {
  const prepared = await prepareCommand(options);
  if (["health", "ready"].includes(options.action)) return probe(prepared.endpoint);
  if (options.action !== "serve") {
    const result = spawnSync(prepared.binary, prepared.args, { cwd: prepared.root, encoding: "utf8", timeout: 120_000, maxBuffer: 8 * 1024 * 1024 });
    if (result.error || result.signal || result.status !== 0) {
      const { cause, reason, engineCode } = classifyFailure(result);
      fail("SERVICE_FAILED", `제품 명령 실패 [${cause}]: ${reason} (원문 오류는 비밀 보호를 위해 생략)`, { cause, ...(engineCode ? { engineCode } : {}) });
    }
    // Successful plan output includes the engine's own digest; never synthesize or auto-acknowledge it.
    return { ok: true, action: options.action, output: result.stdout };
  }
  // Foreground supervision: service managers own stop/restart. Forward signals and wait for engine shutdown.
  return new Promise((resolveRun, rejectRun) => {
    const child = spawn(prepared.binary, prepared.args, { cwd: prepared.root, stdio: "inherit" });
    const forwardTerm = () => child.kill("SIGTERM"); const forwardInt = () => child.kill("SIGINT");
    process.on("SIGTERM", forwardTerm); process.on("SIGINT", forwardInt);
    const clean = () => { process.off("SIGTERM", forwardTerm); process.off("SIGINT", forwardInt); };
    child.once("error", () => { clean(); rejectRun(new DeployFailure("SERVICE_START", "제품 프로세스를 시작할 수 없습니다")); });
    child.once("exit", (code, signal) => { clean(); if (code === 0 || signal === "SIGTERM" || signal === "SIGINT") resolveRun({ ok: true, action: "serve", stopped: true }); else rejectRun(new DeployFailure("SERVICE_EXIT", "제품 프로세스가 실패했습니다")); });
  });
}

function argumentsFor(args) {
  const action = args.shift(); const options = { action };
  const keys = { "--package": "root", "--out": "out", "--config": "config", "--digest": "digest", "--migration": "migration", "--dependencies":"dependencies", "--worker-stage":"workerStage" };
  while (args.length) { const key = keys[args.shift()]; if (!key || options[key] !== undefined || !args[0] || args[0].startsWith("--")) fail("BAD_ARGS", "잘못된 배포 인자입니다"); options[key] = args.shift(); }
  if (!options.root) options.root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
  if(action==="stage-node-worker"){
    if(!options.out||!options.dependencies||[options.config,options.digest,options.migration,options.workerStage].some(value=>value!==undefined))fail("BAD_ARGS","stage-node-worker --package <bundle> --dependencies <prepared/node_modules> --out <fresh-stage>");
    return options;
  }
  if(action==="verify-node-worker"){
    if(!options.workerStage||[options.out,options.dependencies,options.config,options.digest,options.migration].some(value=>value!==undefined))fail("BAD_ARGS","verify-node-worker --package <stage/bundle> --worker-stage <stage>");
    return options;
  }
  if(options.dependencies!==undefined||options.workerStage!==undefined&&!["preflight","serve"].includes(action))fail("BAD_ARGS","worker dependency stage 인자가 맞지 않습니다");
  if (action === "install" && !options.out) fail("BAD_ARGS", "install --package <bundle> --out <fresh-directory>");
  if (action === "install" && [options.config, options.digest, options.migration].some(value => value !== undefined)) fail("BAD_ARGS", "install에는 --package와 --out만 지정하십시오");
  if (!action || (action !== "install" && options.out)) fail("BAD_ARGS", "install|check|preflight|init|plan|migrate|serve|health|ready|stage-node-worker|verify-node-worker --package <bundle> [--config <external.json>] [--worker-stage <stage>] [--digest <plan-digest>]");
  return options;
}
if (process.argv[1] && await realpath(resolve(process.argv[1])).catch(() => "") === fileURLToPath(import.meta.url)) {
  try {
    const options = argumentsFor(process.argv.slice(2));
    console.log(JSON.stringify(options.action==="stage-node-worker"?await stageNodeWorker(options.root,options.dependencies,options.out):
      options.action==="verify-node-worker"?await verifyNodeWorkerStage(options.root,options.workerStage):
      options.action === "install" ? await installPackage(options.root, options.out) : await runDeployment(options)));
  } catch (error) { console.error(JSON.stringify({ ok: false, code: error instanceof DeployFailure ? error.code : "DEPLOY_IO", ...(error instanceof DeployFailure && error.cause ? { cause: error.cause, ...(error.engineCode ? { engineCode: error.engineCode } : {}) } : {}), message: error instanceof DeployFailure ? error.message : "배포 입출력 실패 (민감한 값은 출력하지 않음)" })); process.exitCode = 1; }
}
