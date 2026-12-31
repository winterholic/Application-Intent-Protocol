import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmod, lstat, mkdir, mkdtemp, readFile, readdir, realpath, rm, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { configuredIdWire, loadAndValidateAppManifest, ManifestFailure, parseUniqueJsonInput } from "./app-manifest.mjs";
import { npmTarballName, releaseConfig, workspaceVersion } from "./version.mjs";
import { FORMAL_ARTIFACT_SOURCE_FILES, historicalCompatibilitySourceDirs } from "./embedded-inputs.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const releaseNames = releaseConfig();
const releaseVersion = workspaceVersion();
const sdkTarball = npmTarballName(releaseNames.npmPackage, releaseVersion);
const hash = bytes => createHash("sha256").update(bytes).digest("hex");
const fail = (code, message, stage = "app-package") => { throw new ManifestFailure(code, message, stage); };
const portable = path => path.split(sep).join("/");

function command(program, args, stage, cwd) {
  const result = spawnSync(program, args, {
    cwd, encoding: "utf8", timeout: stage === "engine-build" ? 1_200_000 : 90_000,
    maxBuffer: 8 * 1024 * 1024,
    env: Object.fromEntries(["PATH", "HOME", "TMPDIR", "LANG", "RUSTUP_HOME", "CARGO_HOME", "CARGO_NET_OFFLINE", "CARGO_BUILD_JOBS"].filter(key => process.env[key] !== undefined).map(key => [key, process.env[key]])),
  });
  if (result.error || result.signal || result.status !== 0) {
    // Do not echo subprocess output: compiler diagnostics can include app data.
    fail("COMMAND_FAILED", `${stage} 명령이 실패했습니다 (${result.error?.code ?? result.signal ?? result.status})`, stage);
  }
  return result.stdout;
}

// `aip service check` lists the extensions and operations the definition implements in a worker. A manifest without an
// `extensions` section (or without the module file) would otherwise package fine and fail only at the operator's preflight.
function verifyWorkerExtensions(checkOutput, contract) {
  // 종료 코드 0인 check의 출력은 항상 `workers` 객체를 가진 JSON이다. 읽지 못하면 확장 검증을 건너뛰지 않고 멈춘다(fail-closed).
  let report;
  try { report = parseUniqueJsonInput(Buffer.from(checkOutput, "utf8")).value; } catch { report = undefined; }
  const workers = report?.workers;
  if (report?.ok !== true || typeof workers !== "object" || workers === null || Array.isArray(workers) ||
      typeof workers.required !== "boolean" || !Array.isArray(workers.extensions) ||
      workers.required !== (workers.extensions.length > 0) ||
      !workers.extensions.every(item => item && typeof item.name === "string" && item.name.length > 0 &&
        ["read", "write", "job", "stream"].includes(item.kind) && typeof item.implementation === "string" &&
        item.implementation.split(".").length === 2 && item.implementation.split(".").every(part => part.length > 0)) ||
      new Set(workers.extensions.map(item => item.name)).size !== workers.extensions.length) {
    fail("CHECK_OUTPUT_INVALID", "aip service check의 성공 출력을 JSON으로 읽을 수 없거나 workers가 없습니다. 확장 검증을 건너뛸 수 없어 패키징을 멈춥니다", "definition-check");
  }
  if (!workers.required) return;
  const names = workers.extensions.map(item => item.name).join(", ");
  const extensions = contract.app.extensions;
  if (!extensions) fail("EXTENSIONS_MISSING", `정의가 worker 확장을 선언했지만 manifest에 extensions가 없습니다: ${names}`, "definition-check");
  const suffix = extensions.language === "python" ? "py" : "mjs";
  const packaged = new Set(contract.files.filter(file => file.role === "extension").map(file => file.path));
  for (const item of workers.extensions) {
    const module = String(item.implementation).split(".")[0];
    const expected = `${extensions.directory}/${module}.${suffix}`.replace(/^\.\//u, "");
    if (!packaged.has(expected)) fail("EXTENSION_FILE_MISSING", `확장 ${item.name}의 모듈 ${module}.${suffix}가 manifest의 ${extensions.directory}에 없습니다`, "definition-check");
  }
  if (workers.extensions.some(item => item.kind === "write") && extensions.enable_writes !== true) {
    fail("WORKER_WRITES_DISABLED", "정의가 WRITE 확장을 선언했지만 manifest의 enable_writes가 활성화되어 있지 않습니다", "definition-check");
  }
}

async function sourceSnapshot(root) {
  try { await historicalCompatibilitySourceDirs(root); }
  catch (error) { fail(error.code, error.message, "source-manifest"); }
  const files = new Map();
  const collect = async path => {
    const info = await lstat(path).catch(error => {
      if (error.code !== "ENOENT") fail("SOURCE_IO", "엔진 source 입력을 확인할 수 없습니다", "source-manifest");
      return undefined;
    });
    if (!info) return;
    if (info.isSymbolicLink()) fail("SOURCE_SYMLINK", "엔진 source 입력의 symlink는 지원하지 않습니다", "source-manifest");
    if (info.isDirectory()) {
      for (const name of (await readdir(path)).sort()) {
        if (!["target", "node_modules", "__pycache__", ".git", ".cache", "dist"].includes(name)) await collect(join(path, name));
      }
    } else if (info.isFile() && (/\.(?:rs|toml|lock|sql|ts|tsx|js|mjs|json|py|aip|yaml|yml|service)$/u.test(path) || ["Dockerfile", "dockerignore"].includes(basename(path)) || ["LICENSE", "product/sdk/README.md", ".cargo/config"].includes(portable(relative(root, path))))) {
      const name = portable(relative(root, path));
      if (/[\\\r\n\0]/u.test(name)) fail("UNSAFE_FILENAME", "엔진 source 파일 이름에 허용되지 않는 문자가 있습니다", "source-manifest");
      files.set(name, hash(await readFile(path)));
    } else if (!info.isFile()) {
      fail("SOURCE_FILE_TYPE", "엔진 source 입력에 특수 파일이 있습니다", "source-manifest");
    }
  };
  for (const path of ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo", "crates", "engine", "spikes", "prototype/src", "prototype/example", "product/examples/default-starter", "product/sdk", "product/sdk-toolchain", "product/tools", "product/deploy", "LICENSE", "product/release.config.json"]) await collect(join(root, path));
  if (!files.has("Cargo.toml") || !files.has("Cargo.lock")) fail("SOURCE_MISSING", "Cargo.toml과 Cargo.lock이 필요합니다", "source-manifest");
  return files;
}

async function canonicalFuturePath(path) {
  try { return await realpath(path); } catch (error) {
    if (error.code !== "ENOENT") throw error;
    return join(await canonicalFuturePath(dirname(path)), basename(path));
  }
}

function validateNodeDependencyMetadata(pkg, lock) {
  const object = value => value !== null && typeof value === "object" && !Array.isArray(value);
  if (!object(pkg) || !object(lock) || ![2, 3].includes(lock.lockfileVersion) || !object(lock.packages)) {
    fail("DEPENDENCY_FORMAT", "npm package.json과 lockfileVersion 2 또는 3의 packages 객체가 필요합니다", "dependencies");
  }
  const lockedRoot = Object.hasOwn(lock.packages, "") ? lock.packages[""] : {};
  if (!object(lockedRoot)) fail("DEPENDENCY_FORMAT", "npm lockfile의 root 패키지가 객체여야 합니다", "dependencies");
  for (const field of ["dependencies", "devDependencies", "optionalDependencies", "peerDependencies"]) {
    for (const source of [pkg, lockedRoot]) {
      if (Object.hasOwn(source, field) && (!object(source[field]) ||
          !Object.entries(source[field]).every(([name, spec]) => name.trim() && typeof spec === "string" && spec.trim()))) {
        fail("DEPENDENCY_FORMAT", "npm 의존성은 비어 있지 않은 이름과 문자열 명세의 객체여야 합니다", "dependencies");
      }
    }
    if (JSON.stringify(Object.entries(pkg[field] ?? {}).sort()) !== JSON.stringify(Object.entries(lockedRoot[field] ?? {}).sort())) {
      fail("DEPENDENCY_UNLOCKED", "package.json과 lockfile의 직접 의존성이 다릅니다", "dependencies");
    }
  }
}

// Preserve the existing local-path rejection, and inspect dependency-specific
// fields for bare relative specs and lock entries that represent local links.
function rejectLocalNodeDependencies(pkg, lock) {
  const reject = () => fail("DEPENDENCY_LOCAL_PATH", "로컬 경로 의존성은 재배치 패키지에 포함할 수 없습니다", "dependencies");
  if (/"(?:file:|link:|workspace:|\/|[A-Za-z]:\\)/u.test(JSON.stringify([pkg, lock]))) reject();
  const local = value => typeof value === "string" &&
    /^(?:\.\.?(?:[\\/]|$)|~[\\/]|file:|link:|workspace:|[\\/]|[A-Za-z]:)/iu.test(value.trim());
  for (const [path, item] of Object.entries(lock.packages)) {
    if (!item || typeof item !== "object" || Array.isArray(item)) {
      fail("DEPENDENCY_FORMAT", "npm lockfile의 패키지 항목이 객체여야 합니다", "dependencies");
    }
    if (item.link === true || (path !== "" && local(path)) || local(item.resolved) || local(item.version)) reject();
    for (const field of ["dependencies", "devDependencies", "optionalDependencies", "peerDependencies"]) {
      if (Object.hasOwn(item, field) && item[field] && typeof item[field] === "object" &&
          Object.values(item[field]).some(local)) reject();
    }
  }
  for (const field of ["dependencies", "devDependencies", "optionalDependencies", "peerDependencies"]) {
    if (Object.values(pkg[field] ?? {}).some(local)) reject();
  }
}

// Root declaration equality alone does not establish a lock: npm's packages map
// must contain the real installed location for each required direct dependency.
// Optional overrides may legitimately omit a lock entry, and peers/aliases/ranges
// have npm-specific resolution semantics. Do not pretend to implement npm's full
// semver or transitive resolver here.
function validateRequiredDirectNodeLocks(pkg, lock) {
  const dependencies = pkg.dependencies ?? {};
  const devDependencies = pkg.devDependencies ?? {};
  const optional = pkg.optionalDependencies ?? {};
  const required = new Set([...Object.keys(dependencies), ...Object.keys(devDependencies)]);
  const exactVersion = /^(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)$/u;
  const failUnlocked = () => fail("DEPENDENCY_UNLOCKED", "필수 직접 npm 의존성의 lockfile 패키지 항목 또는 고정 버전이 다릅니다", "dependencies");
  for (const name of required) {
    if (Object.hasOwn(optional, name)) continue;
    const location = `node_modules/${name}`;
    if (!Object.hasOwn(lock.packages, location)) failUnlocked();
    const version = lock.packages[location].version;
    if (typeof version !== "string" || !version.trim()) failUnlocked();
    const specs = new Set([dependencies, devDependencies].filter(source => Object.hasOwn(source, name)).map(source => source[name]));
    // An unambiguous literal X.Y.Z can be checked without a semver dependency.
    // Semver build metadata does not change the version's precedence/equality.
    if (specs.size === 1) {
      const [spec] = specs;
      if (exactVersion.test(spec)) {
        const locked = version.match(/^([0-9]+\.[0-9]+\.[0-9]+)(?:\+[0-9A-Za-z.-]+)?$/u)?.[1];
        if (locked !== spec) failUnlocked();
      }
    }
  }
}

// Validate the same manifest-pinned bytes that the copy step will ship.
// A lockfile that changes after manifest discovery cannot pass preflight
// using temporary clean contents and then be restored before packaging.
async function readVerifiedAppInput(appRoot, appReal, file) {
  let source, bytes;
  try { source = await realpath(join(appRoot, file.path)); }
  catch { fail("SOURCE_CHANGED", "앱 입력의 실제 경로를 확인할 수 없습니다", "source-manifest"); }
  const relativeSource = relative(appReal, source);
  if (relativeSource === ".." || relativeSource.startsWith(`..${sep}`) || isAbsolute(relativeSource)) fail("SOURCE_CHANGED", "앱 입력의 실제 경로가 변경됐습니다", "source-manifest");
  try { bytes = await readFile(source); }
  catch { fail("SOURCE_CHANGED", "앱 입력을 읽을 수 없습니다", "source-manifest"); }
  if (hash(bytes) !== file.sha256) fail("SOURCE_CHANGED", `앱 입력이 변경됐습니다: ${file.path}`, "source-manifest");
  return bytes;
}

// The binding must match the exact config template that the package ships,
// not a mutable path read after build or an unconditional decimal assumption.
async function verifiedBindingWire(contract, appRoot, appReal) {
  if (!contract.app.config_template) return configuredIdWire({});
  const file = contract.files.find(file => file.path === contract.app.config_template);
  if (!file) fail("SOURCE_CHANGED", "manifest에 config_template 입력이 없습니다", "source-manifest");
  const bytes = await readVerifiedAppInput(appRoot, appReal, file);
  let config;
  try { config = parseUniqueJsonInput(bytes).value; }
  catch { fail("SOURCE_CHANGED", "config_template 입력을 다시 읽을 수 없습니다", "source-manifest"); }
  if (!config || typeof config !== "object" || Array.isArray(config)) fail("SOURCE_CHANGED", "config_template 입력 형식이 변경됐습니다", "source-manifest");
  return configuredIdWire(config);
}

async function validateDependencies(contract, appRoot, appReal) {
  const readDependency = path => {
    const file = contract.files.find(file => file.path === path);
    if (!file) fail("SOURCE_CHANGED", "manifest에 의존성 입력이 없습니다", "source-manifest");
    return readVerifiedAppInput(appRoot, appReal, file);
  };
  const node = contract.app.dependencies?.node;
  if (node) {
    if (!node.package_json || !node.lockfile) fail("DEPENDENCY_UNLOCKED", "Node 의존성에는 package.json과 package-lock.json이 함께 필요합니다", "dependencies");
    if (basename(node.package_json) !== "package.json" || basename(node.lockfile) !== "package-lock.json" || dirname(node.package_json) !== dirname(node.lockfile)) {
      fail("DEPENDENCY_FORMAT", "동일 디렉터리의 npm package.json/package-lock.json만 지원합니다", "dependencies");
    }
    const pkgBytes = await readDependency(node.package_json);
    const lockBytes = await readDependency(node.lockfile);
    let pkg, lock;
    try {
      pkg = parseUniqueJsonInput(pkgBytes).value;
      lock = parseUniqueJsonInput(lockBytes).value;
    } catch { fail("DEPENDENCY_FORMAT", "npm 의존성 JSON을 읽을 수 없습니다", "dependencies"); }
    validateNodeDependencyMetadata(pkg, lock);
    rejectLocalNodeDependencies(pkg, lock);
    validateRequiredDirectNodeLocks(pkg, lock);
  }
  const python = contract.app.dependencies?.python;
  if (python) {
    for (const path of [python.requirements, python.lockfile].filter(Boolean)) {
      const bytes = await readDependency(path);
      let text;
      try { text = new TextDecoder("utf-8", { fatal: true }).decode(bytes); }
      catch { fail("DEPENDENCY_FORMAT", "Python 의존성 파일이 UTF-8이 아닙니다", "dependencies"); }
      const lines = text.split(/\r?\n/u).map(line => line.trim()).filter(line => line && !line.startsWith("#"));
      if (lines.some(line => !/^[A-Za-z0-9_.-]+(?:\[[A-Za-z0-9_,.-]+\])?==[A-Za-z0-9_.+!-]+(?:\s*;[^\r\n]+)?$/u.test(line))) {
        fail("DEPENDENCY_UNLOCKED", "Python은 로컬 경로 없는 name==version 형식의 고정 requirements만 지원합니다", "dependencies");
      }
    }
    if (!python.requirements && !python.lockfile) fail("DEPENDENCY_UNLOCKED", "고정 Python requirements가 필요합니다", "dependencies");
  }
}

function safeConfig(name, extensions) {
  const config = {
    schema: `aip_${name.replaceAll("-", "_").slice(0, 59)}`, database_url_env: "AIP_DATABASE_URL", listen: "127.0.0.1:8080", wire: configuredIdWire({}),
    allowed_origins: ["https://app.example.com"],
    auth: { issuer: "https://issuer.example", audience: "aip-api", jwks: { kind: "file", path: "./jwks.json" } },
  };
  // 앱 manifest에 확장이 있으면 운영자가 workers 블록을 처음부터 쓰지 않도록 예시를 싣는다.
  // directory는 설정 파일 위치 기준이다. 설정을 다른 곳으로 옮기면 패키지의 app/<확장 디렉터리> 절대 경로로 바꾼다.
  if (extensions) {
    config.workers = { directory: `./app/${extensions.directory.replace(/^\.\//u, "")}`, language: extensions.language, enable_writes: Boolean(extensions.enable_writes), isolation: "auto" };
  }
  return config;
}

async function validateBuildInputs(contract, appRoot, appReal, root) {
  const features = [...new Set(contract.app.features ?? [])].sort();
  const cargoManifest = await readFile(join(root, "crates/aip-cli/Cargo.toml"), "utf8");
  const featureSection = cargoManifest.match(/^\[features\]\s*\n([\s\S]*?)(?=^\[|(?![\s\S]))/mu)?.[1] ?? "";
  const allowedFeatures = [...featureSection.matchAll(/^([A-Za-z0-9_-]+)\s*=/gmu)].map(match => match[1]).filter(name => name !== "default");
  if (features.some(feature => !allowedFeatures.includes(feature))) fail("UNSUPPORTED_FEATURE", `허용 feature: ${allowedFeatures.join(", ")}`, "features");
  await validateDependencies(contract, appRoot, appReal);
  // Checksum file names must be unambiguous on both macOS and Linux.
  if (contract.files.some(file => /[\\\r\n\0]/u.test(file.path))) fail("UNSAFE_FILENAME", "이스케이프가 필요한 파일 이름은 패키징할 수 없습니다", "security");
  return features;
}

export async function packageApplication({ manifest, out, profile = "release" }, { root = repoRoot, run = command } = {}) {
  out = resolve(out);
  const input = resolve(manifest);
  const contract = await loadAndValidateAppManifest(input);
  const appRoot = (await stat(input)).isDirectory() ? input : dirname(input);
  if (await lstat(out).catch(error => { if (error.code !== "ENOENT") throw error; return undefined; })) fail("OUTPUT_EXISTS", "새 출력 디렉터리가 필요합니다", "output");
  const appReal = await realpath(appRoot);
  const outReal = await canonicalFuturePath(out);
  const fromApp = relative(appReal, outReal);
  if (fromApp === "" || (!fromApp.startsWith(`..${sep}`) && fromApp !== ".." && !isAbsolute(fromApp))) fail("OUTPUT_IN_APP", "출력은 앱 입력 디렉터리 밖에 지정하십시오", "output");
  if (!["debug", "release"].includes(profile)) fail("BAD_ARGS", "지원하지 않는 빌드 profile", "arguments");
  // Report static application input errors even when Rust is not installed.
  const features = await validateBuildInputs(contract, appRoot, appReal, root);
  const rustc = run("rustc", ["-vV"], "toolchain", root);
  const target = rustc.match(/^host: (\S+)$/mu)?.[1];
  if (!target) fail("TOOLCHAIN_TARGET", "Rust host target을 확인하지 못했습니다", "toolchain");
  if (contract.app.targets?.length && !contract.app.targets.includes(target)) fail("TARGET_MISMATCH", "현재 Rust host가 앱 targets에 없습니다. 교차 컴파일은 지원하지 않습니다", "target");
  const sources = await sourceSnapshot(root);
  for (const name of FORMAL_ARTIFACT_SOURCE_FILES) {
    if (!sources.has(name)) fail("SOURCE_MISSING", `formal artifact source 입력이 없습니다: ${name}`, "source-manifest");
  }
  // Toolchain/source discovery may take time. Keep the existing early
  // validation, then recheck the exact dependency and config bytes before an
  // expensive engine build. The later immutable copy still verifies all
  // app inputs, including changes occurring during the build.
  await validateDependencies(contract, appRoot, appReal);
  const bindingWire = await verifiedBindingWire(contract, appRoot, appReal);
  let scratch;
  let ownsOutput = false;
  try {
    await mkdir(dirname(out), { recursive: true });
    try { await mkdir(out); ownsOutput = true; }
    catch (error) { fail(error.code === "EEXIST" ? "OUTPUT_EXISTS" : "OUTPUT_IO", "출력 디렉터리를 만들 수 없습니다", "output"); }
    const cargoArgs = ["build", "--locked", "-p", "aip-cli", "--bin", "aip", "--target-dir", join(root, "target")];
    if (profile === "release") cargoArgs.push("--release");
    if (features.length) cargoArgs.push("--features", features.join(","));
    run("cargo", cargoArgs, "engine-build", root);
    const binary = join(root, "target", profile, "aip");
    const binaryDigest = hash(await readFile(binary));
    const packagedFiles = new Set();
    const write = async (name, bytes) => {
      await mkdir(dirname(join(out, name)), { recursive: true });
      await writeFile(join(out, name), bytes, { flag: "wx" });
      packagedFiles.add(name);
    };
    for (const file of contract.files) {
      // Internal aliases are supported, but never read an alias that moved
      // outside the validated app root while the engine was building.
      const bytes = await readVerifiedAppInput(appRoot, appReal, file);
      if (/-----BEGIN (?:[A-Z ]*PRIVATE KEY)-----/u.test(bytes.toString("utf8")) || /[a-zA-Z0-9+.-]+:\/\/[^\s/:]+:[^\s@]+@/u.test(bytes.toString("utf8"))) fail("CREDENTIAL_LEAK", `앱 입력에 자격 증명이 있습니다: ${file.path}`, "security");
      await write(`app/${file.path}`, bytes);
    }
    // Preserve empty directories used by static mounts and worker discovery.
    for (const asset of contract.app.static_assets ?? []) {
      if ((await stat(join(appRoot, asset.path))).isDirectory()) await mkdir(join(out, "app", asset.path), { recursive: true });
    }
    // Check the actual immutable copy that will be shipped, not mutable
    // source paths which can be replaced during a long build.
    await write("bin/aip", await readFile(binary));
    await chmod(join(out, "bin/aip"), 0o755);
    if (hash(await readFile(join(out, "bin/aip"))) !== binaryDigest) fail("SOURCE_CHANGED", "패키징 중 엔진 입력이 변경됐습니다", "source-manifest");
    const engineVersion = run(join(out, "bin/aip"), ["--version"], "engine-version", out).trim();
    const checked = run(join(out, "bin/aip"), ["service", "check", join(out, "app", contract.app.definition)], "definition-check", out);
    verifyWorkerExtensions(checked, contract);
    scratch = await mkdtemp(join(tmpdir(), "aip-app-package-"));
    const sdk = join(scratch, "sdk");
    const tarDir = join(scratch, "pack");
    await mkdir(tarDir);
    run(process.execPath, [join(root, "product/tools/build-sdk.mjs"), "--out", sdk], "sdk-build", root);
    const packOutput = run("npm", ["pack", "--offline", "--ignore-scripts", "--json", "--cache", join(scratch, "npm-cache"), "--pack-destination", tarDir, sdk], "sdk-pack", root);
    let packs;
    try { packs = JSON.parse(packOutput); } catch { fail("BAD_PACK_OUTPUT", "npm pack 결과 JSON을 읽지 못했습니다", "sdk-pack"); }
    if (!Array.isArray(packs) || packs.length !== 1 || packs[0]?.name !== releaseNames.npmPackage || packs[0]?.version !== releaseVersion || packs[0]?.filename !== sdkTarball) fail("PACKAGE_IDENTITY", "SDK tarball 식별자가 다릅니다", "sdk-pack");
    const tarball = join(tarDir, sdkTarball);
    if (!(await lstat(tarball).catch(() => undefined))?.isFile()) fail("PACKAGE_IDENTITY", "SDK tarball이 일반 파일이 아닙니다", "sdk-pack");
    await write(`sdk/${sdkTarball}`, await readFile(tarball));
    await write("tools/app-deploy.mjs", await readFile(join(root, "product/tools/app-deploy.mjs")));
    for (const name of ["Dockerfile", "compose.yaml", "aip-app.service"]) await write(`deploy/${name}`, await readFile(join(root, "product/deploy", name)));
    await write(".dockerignore", await readFile(join(root, "product/deploy/dockerignore")));
    run(join(out, "bin/aip"), ["service", "gen", join(out, "app", contract.app.definition), "--wire", bindingWire, "--out", join(out, "bindings.ts"), "--sdk-import", releaseNames.npmPackage], "bindings", out);
    if (!(await stat(join(out, "bindings.ts"))).isFile()) fail("BINDINGS_MISSING", "binding 산출물이 없습니다", "bindings");
    packagedFiles.add("bindings.ts");
    const finalContract = await loadAndValidateAppManifest(input);
    if (finalContract.contractDigest !== contract.contractDigest) fail("SOURCE_CHANGED", "패키징 중 앱 입력이 변경됐습니다", "source-manifest");
    let currentSources;
    try { currentSources = await sourceSnapshot(root); }
    catch (error) {
      if (error.code === "SOURCE_MISSING") fail("SOURCE_CHANGED", error.message, "source-manifest");
      throw error;
    }
    if (JSON.stringify([...currentSources]) !== JSON.stringify([...sources]) || hash(await readFile(binary)) !== binaryDigest || hash(await readFile(join(out, "bin/aip"))) !== binaryDigest) fail("SOURCE_CHANGED", "패키징 중 엔진 입력이 변경됐습니다", "source-manifest");
    const manifestFile = contract.files.find(file => file.role === "manifest");
    contract.packageLayout = {
      bin: "bin/aip", definition: `app/${contract.app.definition}`, manifest: `app/${manifestFile.path}`,
      config: contract.app.config_template ? `app/${contract.app.config_template}` : "config.example.json",
      extensions: contract.app.extensions ? `app/${contract.app.extensions.directory}` : undefined,
      static: contract.app.static_assets ? "app/" : undefined,
      sdk: `sdk/${sdkTarball}`, bindings: "bindings.ts", deploy: "tools/app-deploy.mjs", checksums: "SHA256SUMS", appChecksums: "APP_SHA256SUMS",
    };
    if (!contract.app.config_template) await write("config.example.json", JSON.stringify(safeConfig(contract.app.name, contract.app.extensions), null, 2) + "\n");
    const json = value => JSON.stringify(value, null, 2) + "\n";
    await write("APP_CONTRACT.json", json(contract));
    let revision = null, dirty = null;
    try { revision = run("git", ["rev-parse", "HEAD"], "source-revision", root).trim(); dirty = run("git", ["status", "--porcelain"], "source-status", root).trim().length > 0; } catch { /* Git metadata is optional; source hashes remain authoritative. */ }
    await write("BUILD.json", json({ format: 1, app: { name: contract.app.name, version: contract.app.version }, target, profile, features, engine_version: engineVersion, rustc: rustc.trim(), source_revision: revision, source_dirty: dirty, contract_digest: contract.contractDigest, binary_sha256: binaryDigest, sdk: `${releaseNames.npmPackage}@${releaseVersion}`, dependency_mode: "locked-manifests" }));
    await write("SOURCE_SHA256SUMS", [...sources].map(([name, digest]) => `${digest}  ${name}`).join("\n") + "\n");
    await write("APP_SHA256SUMS", contract.files.map(file => `${file.sha256}  app/${file.path}`).join("\n") + "\n");
    await write("README.md", `# ${contract.app.name} ${contract.app.version}\n\n대상: ${target}, ${profile}, ${engineVersion}.\n\n원본 checkout 없이 이 디렉터리 전체를 이동하십시오.\n\n\`shasum -a 256 -c SHA256SUMS\`\n\`./bin/aip service check ${contract.packageLayout.definition}\`\n\`npm install /absolute/path/to/bundle/sdk/${sdkTarball}\`\n\nSDK는 별도 client 프로젝트 디렉터리에서 설치하십시오. 이 패키지는 불변으로 유지하며 내부에 node_modules·운영 설정·로그를 추가하지 않습니다.\n\n설정 예제: ${contract.packageLayout.config}. 비밀·JWKS는 배포 환경에서 주입합니다.\n확장 의존성은 고정 명세만 포함합니다. Node는 해당 package.json 디렉터리에서 npm ci --ignore-scripts, Python은 고정 requirements를 별도 환경에 설치하십시오. Node/Python runtime과 OS 격리 도구는 대상 서버에 필요합니다. 정적 파일은 포함만 하며 HTTP 서빙 설정은 별도입니다.\n\nSOURCE_SHA256SUMS는 source 입력 해시이며 원본 checkout에서만 검사할 수 있습니다. BUILD.json의 commit은 참고이며 서명된 provenance나 바이트 단위 재현성 보증이 아닙니다. 설치·기동·변경배포 도구: node tools/app-deploy.mjs install --out <새경로>. check/preflight/init/plan/migrate/serve/health/ready를 제공합니다. 운영 설정은 패키지 밖에 두고 --config로 지정하십시오. serve는 foreground이며 SIGTERM으로 종료합니다. migrate는 검토한 --digest를 요구합니다. 사용법: https://github.com/winterholic/Application-Intent-Protocol/blob/main/product/APP-DEPLOY.md\n`);
    const sums = [];
    for (const name of [...packagedFiles].sort()) sums.push(`${hash(await readFile(join(out, name)))}  ${name}`);
    await writeFile(join(out, "SHA256SUMS"), sums.join("\n") + "\n", { flag: "wx" });
    return { ok: true, out, app: contract.app.name, files: packagedFiles.size + 1, target, profile, manifest: "SHA256SUMS" };
  } catch (error) {
    if (ownsOutput) await rm(out, { recursive: true, force: true });
    throw error;
  } finally {
    if (scratch) await rm(scratch, { recursive: true, force: true });
  }
}
