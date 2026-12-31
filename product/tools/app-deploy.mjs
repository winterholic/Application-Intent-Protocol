import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmod, copyFile, lstat, mkdir, readFile, readdir, realpath, rm } from "node:fs/promises";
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

export async function prepareCommand({ root: input, action, config: configInput, digest: acknowledged, migration }, environment = process.env) {
  if (!["check", "preflight", "init", "plan", "migrate", "serve", "health", "ready"].includes(action)) fail("BAD_ARGS", "지원하지 않는 배포 동작입니다");
  if (acknowledged !== undefined && action !== "migrate") fail("BAD_ARGS", "--digest는 migrate에만 사용할 수 있습니다");
  if (migration !== undefined && !["plan", "migrate"].includes(action)) fail("BAD_ARGS", "--migration은 plan/migrate에만 사용할 수 있습니다");
  if (action === "check" && configInput !== undefined) fail("BAD_ARGS", "check에는 --config를 지정하지 마십시오");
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
    if (["preflight", "serve"].includes(action)) {
      // Run the same relative executable/PATH resolution as the engine,
      // which runDeployment starts in the verified package root.
      executable(worker.runtime_executable ?? (extensions.language === "node" ? "node" : "python3"), ["--version"], pkg.root);
      // Availability only; the engine performs the actual isolation policy validation when serving.
      executable(process.platform === "linux" ? "bwrap" : "/bin/sh", process.platform === "linux" ? ["--version"] : ["-c", "test -x /usr/bin/sandbox-exec"], pkg.root);
    }
  } else if (config.workers) fail("WORKER_CONFIG", "앱 manifest에 없는 worker는 활성화할 수 없습니다");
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
  const keys = { "--package": "root", "--out": "out", "--config": "config", "--digest": "digest", "--migration": "migration" };
  while (args.length) { const key = keys[args.shift()]; if (!key || options[key] !== undefined || !args[0] || args[0].startsWith("--")) fail("BAD_ARGS", "잘못된 배포 인자입니다"); options[key] = args.shift(); }
  if (!options.root) options.root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
  if (action === "install" && !options.out) fail("BAD_ARGS", "install --package <bundle> --out <fresh-directory>");
  if (action === "install" && [options.config, options.digest, options.migration].some(value => value !== undefined)) fail("BAD_ARGS", "install에는 --package와 --out만 지정하십시오");
  if (!action || (action !== "install" && options.out)) fail("BAD_ARGS", "install|check|preflight|init|plan|migrate|serve|health|ready --package <bundle> [--config <external.json>] [--digest <plan-digest>]");
  return options;
}
if (process.argv[1] && await realpath(resolve(process.argv[1])).catch(() => "") === fileURLToPath(import.meta.url)) {
  try {
    const options = argumentsFor(process.argv.slice(2));
    console.log(JSON.stringify(options.action === "install" ? await installPackage(options.root, options.out) : await runDeployment(options)));
  } catch (error) { console.error(JSON.stringify({ ok: false, code: error instanceof DeployFailure ? error.code : "DEPLOY_IO", ...(error instanceof DeployFailure && error.cause ? { cause: error.cause, ...(error.engineCode ? { engineCode: error.engineCode } : {}) } : {}), message: error instanceof DeployFailure ? error.message : "배포 입출력 실패 (민감한 값은 출력하지 않음)" })); process.exitCode = 1; }
}
