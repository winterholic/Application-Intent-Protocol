import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmod, copyFile, lstat, mkdir, mkdtemp, readFile, readdir, rm, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { loadAndValidateAppManifest, ManifestFailure } from "./app-manifest.mjs";
import { packageApplication } from "./app-package.mjs";
import { npmTarballName, releaseConfig, workspaceVersion } from "./version.mjs";
import { FORMAL_ARTIFACT_SOURCE_FILES, historicalCompatibilitySourceDirs } from "./embedded-inputs.mjs";

const productDir = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const repoDir = resolve(productDir, "..");
const releaseNames = releaseConfig();
const releaseVersion = workspaceVersion();
const sdkTarball = npmTarballName(releaseNames.npmPackage, releaseVersion);
const artifactNames = [
  "bin/aip", "config.example.json", "example.aip", "extensions/event.mjs", "extensions/event.py",
  "README.md", `sdk/${sdkTarball}`, "tools/dev-jwt.mjs", "SOURCE_SHA256SUMS",
];
// Optional checkout-free authoring material. Exact paths only; no source tree,
// package publication, credentials, runtime config, or app deployment material.
const authorToolFiles = [
  ["product/tools/author-kit.mjs", "tools/author-kit.mjs"],
  ["product/tools/app-manifest.mjs", "tools/app-manifest.mjs"],
  ["product/tools/version.mjs", "tools/version.mjs"],
  ["product/examples/calibration-authoring/app.aip", "examples/author-kit/app.aip"],
  ...["cases-decimal.json", "cases-safe.json", "list.json", "count-decimal.json",
    "count-safe.json", "compose-decimal.json", "compose-safe.json", "operation.json",
    "extension-decimal.json", "extension-safe.json"].map(name => [
      "product/examples/author-kit/" + name, "examples/author-kit/" + name,
    ]),
];
const manifestFiles = [
  "Cargo.toml", "Cargo.lock", "rust-toolchain.toml",
  "crates/aip-execution", "crates/aip-cli", "crates/aip-service", "crates/aip-auth", "crates/aip-migrate", "crates/aip-contract", "crates/aip-crypto", "crates/aip-protocol",
  "crates/aip-syntax", "crates/aip-sema", "crates/aip-ir", "crates/aip-pg", "crates/aip-plan", "crates/aip-runtime",
  "engine/aip-definition", "engine/aip-read", "engine/aip-write", "engine/aip-worker", "engine/aip-codegen", "engine/aip-transport", "engine/aip-dev-checks",
  // The CLI build script and SDK toolchain dependency pins are inputs as
  // well as crate source trees. This is an input inventory, not build provenance.
  "crates/aip-cli/build.rs", "crates/aip-protocol/src/lib.rs",
  ...FORMAL_ARTIFACT_SOURCE_FILES,
  "product/sdk/index.ts", "product/sdk/version.ts", "product/sdk/compatibility.ts", "product/sdk/README.md",
  "product/sdk/engine/cache.ts", "product/sdk/engine/generic.ts", "product/sdk/engine/owned-data.ts", "product/sdk/transport/accounts.ts", "product/sdk/transport/declarations.ts", "product/sdk/transport/infrastructure.ts", "product/sdk/transport/jobs.ts", "product/sdk/transport/json-validation.ts", "product/sdk/transport/privacy.ts", "product/sdk/transport/query-websocket.ts", "product/sdk/transport/rag.ts", "product/sdk/transport/request-id.ts", "product/sdk/transport/session.ts", "product/sdk/transport/transport.ts", "product/sdk/transport/typed.ts", "product/sdk/transport/websocket.ts", "product/release.config.json", "LICENSE", "product/tools/version.mjs", "product/tools/dev-jwt.mjs", "product/tools/build-sdk.mjs", "product/tools/sdk-relocation.mjs", "product/tools/package.mjs", "product/tools/app-manifest.mjs", "product/tools/app-package.mjs", "product/tools/smoke.mjs",
];

class PackageFailure extends Error {
  constructor(code, message, stage) {
    super(message);
    this.code = code;
    this.stage = stage;
  }
}

function parseArgs(args) {
  let out;
  let profile;
  let manifest;
  let validateOnly = false;
  let authorTools = false;
  const seen = new Set();
  const usage = () => new PackageFailure("BAD_ARGS", "usage: node product/tools/package.mjs [--out <fresh-directory>] [--profile debug|release] [--author-tools] [--manifest <aip.app.json>] [--validate-only]", "arguments");
  const validPath = value => Boolean(value?.trim()) && !value.startsWith("-");
  for (let index = 0; index < args.length; index++) {
    const option = args[index];
    const identity = option === "--check-only" ? "--validate-only" : option;
    // Repeated options must not silently change the selected app or destination.
    if (seen.has(identity)) throw usage();
    seen.add(identity);
    if (option === "--out" && validPath(args[index + 1])) out = resolve(args[++index]);
    else if (option === "--profile" && ["debug", "release"].includes(args[index + 1])) profile = args[++index];
    else if (option === "--manifest" && validPath(args[index + 1])) manifest = resolve(args[++index]);
    else if (identity === "--validate-only") validateOnly = true;
    else if (option === "--author-tools") authorTools = true;
    else throw usage();
  }
  if (authorTools && manifest) throw new PackageFailure("BAD_ARGS", "--author-tools는 제품 artifact 모드에만 사용할 수 있습니다", "arguments");
  if (validateOnly && !manifest) {
    throw new PackageFailure("BAD_ARGS", "--validate-only는 --manifest와 함께 지정해야 합니다", "arguments");
  }
  if (!out && !validateOnly) {
    const stamp = new Date().toISOString().replaceAll(":", "-").replaceAll(".", "-");
    out = resolve(productDir, "dist", stamp);
  }
  return { out, profile: profile ?? (manifest ? "release" : "debug"), manifest, validateOnly, authorTools };
}

function command(program, args, stage, cwd = repoDir, extraEnv = {}) {
  const result = spawnSync(program, args, {
    cwd,
    encoding: "utf8",
    timeout: 90_000,
    maxBuffer: 4 * 1024 * 1024,
    env: { PATH: process.env.PATH, HOME: process.env.HOME, TMPDIR: process.env.TMPDIR, LANG: process.env.LANG, ...extraEnv },
  });
  if (result.error) throw new PackageFailure("COMMAND_START", "로컬 빌드 명령을 실행할 수 없습니다", stage);
  if (result.signal) throw new PackageFailure("COMMAND_SIGNAL", `로컬 빌드 명령이 ${result.signal} 신호로 종료됐습니다`, stage);
  if (result.status !== 0) throw new PackageFailure("COMMAND_FAILED", "로컬 빌드 명령이 실패했습니다", stage);
  return result.stdout;
}

function packageReadme(authorTools = false) {
  return `# AIP product artifact

이 디렉터리는 로컬 제품 통합을 위한 실행 파일과 SDK 패키지입니다.

## 파일

- \`bin/aip\`: 패키징 시점의 저장소 \`target/<profile>/aip\`(기본 debug, \`--profile release\`는 release 빌드)에서 복사한 로컬 빌드 실행 파일
- \`sdk/${sdkTarball}\`: 로컬 TypeScript compiler로 만든 설치 가능한 \`${releaseNames.npmPackage}@${releaseVersion}\` tarball
- \`tools/dev-jwt.mjs\`: 개발용 토큰 도구. 저장소 checkout 없이 \`node tools/dev-jwt.mjs --dir ./dev-idp --subject user-42\`로 개발용 JWKS와 access token을 만든다. **운영에 쓰지 않는다.**
- \`example.aip\`: 제품 service에서 검증할 수 있는 호출자 정의 예시
- \`extensions/event.mjs\`, \`extensions/event.py\`: 정본 예제의 Node와 Python Event.confirm 구현
- \`config.example.json\`: issuer, schema, origin, JWKS 경로가 예시값인 비밀 없는 설정
- \`SHA256SUMS\`: 배포 파일과 source manifest의 SHA-256 해시
- \`SOURCE_SHA256SUMS\`: 현재 workspace의 CLI·SDK·예제 source 입력 해시

## 확인과 사용

\`shasum -a 256 -c SHA256SUMS\`로 파일을 확인하고, 앱 프로젝트에서 \`npm install <이 디렉터리>/sdk/${sdkTarball}\`로 SDK를 설치합니다.

\`./bin/aip service check example.aip\`로 정의를 확인하고, \`./bin/aip service gen example.aip --wire decimal --out bindings.ts --sdk-import ${releaseNames.npmPackage}\`로 TypeScript binding을 생성할 수 있습니다. 배포 전에는 예시 설정의 schema, DB 환경 변수, issuer, audience, JWKS와 허용 origin을 운영 값으로 채우십시오.

기본 설정은 worker를 사용하지 않습니다. \`Event.confirm\`을 활성화하려면 \`workers.directory\`를 \`./extensions\`로, \`workers.language\`를 \`node\` 또는 \`python\`으로, \`workers.enable_writes\`를 \`true\`로 설정합니다. Node에는 Node.js, Python에는 Python 3가 필요합니다. extension 기본 격리는 \`auto\`입니다. macOS는 \`sandbox-exec\` 기반 \`MacSandbox\`로 네트워크·파일 쓰기·사용자 디렉터리 읽기·프로세스 생성을 차단하며(네트워크만 차단하는 \`MacNetDeny\`도 선택 가능), Linux는 Bubblewrap으로 지정한 runtime/extension/dependency 경로를 읽기 전용으로 노출합니다. 필요한 격리 도구가 없으면 실행을 거부합니다. 신뢰한 extension source와 고정된 dependency를 사용하십시오.

## 산출 범위

이 번들은 현재 workspace의 로컬 빌드에서 가져온 실행 파일과 SDK tarball, 예시 입력을 포함합니다. 소스 전체, 공개 registry 배포, 빌드 서명 또는 외부 provenance는 포함하지 않습니다. 해시는 파일 무결성 확인용입니다.
\`SOURCE_SHA256SUMS\`의 경로는 생성 시점의 source workspace에 상대적입니다. 이 artifact는 Git commit provenance를 주장하지 않습니다.
원본 workspace가 있으면 workspace root에서 \`shasum -a 256 -c <artifact>/SOURCE_SHA256SUMS\`로 source 입력을 확인할 수 있습니다.
패키징 전후의 입력 해시와 복사한 예시·실행 파일을 비교합니다. 중간에 소스 추가·삭제·수정 또는 실행 파일 교체를 감지하면 \`SOURCE_CHANGED\`로 실패하고 불완전한 출력을 정리합니다. 이 비교는 workspace 잠금이 아니며, 두 검사 사이에서 변경됐다가 원복된 소스까지 보장하지 않습니다. 실행 파일이 현재 소스에서 빌드됐다는 보증도 제공하지 않습니다.
${authorTools ? `
## 체크아웃 없는 오프라인 author kit

이 옵션으로 만든 번들에는 기존 author-kit 진입점과 정확한 로컬 의존 파일,
중립 예제 정의/요청 입력이 포함됩니다. 앱 프로젝트의 임의 작업 디렉터리에서
번들의 절대 경로를 사용하세요 (Node.js와 실행 가능한 로컬 CLI가 필요합니다).

\`\`\`sh
node /path/to/artifact/tools/author-kit.mjs /path/to/artifact/examples/author-kit/app.aip --aip /path/to/artifact/bin/aip --out ./calibration-kit --wire decimal --helpers aggregate,write,compose --requests /path/to/artifact/examples/author-kit/cases-decimal.json --sdk-import ${releaseNames.npmPackage}
\`\`\`

safe wire는 --wire safe와 cases-safe.json을 함께 사용합니다. 내 앱 정의와
요청 manifest로 바꿔 실행할 수 있습니다. 생성한 TypeScript binding은 위 SDK
tarball을 설치한 앱에서 사용합니다. Python SDK wheel은 이 기존 제품 artifact에
포함하지 않으므로 별도 설치해야 합니다. 두 내부 모듈은 author-kit의 로컬
import 폐쇄를 위해서만 복사됩니다. 런타임 설치/배포 또는 registry 공개가 아닙니다.
` : ""}`;
}

function exampleConfig() {
  return {
    schema: "aip_example",
    database_url_env: "AIP_DATABASE_URL",
    listen: "127.0.0.1:8080",
    wire: "decimal",
    allowed_origins: ["https://app.example.com"],
    auth: {
      issuer: "https://issuer.example",
      audience: "aip-api",
      jwks: { kind: "file", path: "./jwks.json" },
    },
  };
}

async function packageArtifacts({ out, profile, authorTools }) {
  const extraFiles = authorTools ? authorToolFiles : [];
  const outputNames = [...artifactNames, ...extraFiles.map(([, artifact]) => artifact)];
  const binaryName = `target/${profile}/aip`;
  const binary = resolve(repoDir, "target", profile, "aip");
  const binaryInfo = await stat(binary).catch(() => undefined);
  if (!binaryInfo?.isFile() || (binaryInfo.mode & 0o111) === 0) {
    throw new PackageFailure("BINARY_MISSING", `root ${binaryName} 실행 파일이 필요합니다`, "binary");
  }
  const definition = join(repoDir, "product", "examples", "default-starter", "app.aip");
  const nodeExtension = join(repoDir, "product", "examples", "default-starter", "extensions", "event.mjs");
  const pythonExtension = join(repoDir, "product", "examples", "default-starter", "extensions", "event.py");
  const builder = join(productDir, "tools", "build-sdk.mjs");
  await readFile(definition).catch(() => { throw new PackageFailure("EXAMPLE_MISSING", "기존 caller 예시를 읽을 수 없습니다", "example"); });

  await mkdir(dirname(out), { recursive: true });
  try {
    await mkdir(out);
  } catch (error) {
    throw new PackageFailure(error.code === "EEXIST" ? "OUTPUT_EXISTS" : "OUTPUT_IO", "fresh 출력 디렉터리가 필요합니다", "output");
  }

  let scratch;
  try {
    const sourceFiles = await collectManifestSources(extraFiles);
    const inputs = new Map();
    for (const name of [...sourceFiles, binaryName]) {
      const digest = await fileDigest(join(repoDir, name)).catch((error) => {
        throw new PackageFailure(error.code === "ENOENT" ? "SOURCE_MISSING" : "SOURCE_IO", `source 입력을 읽을 수 없습니다: ${name}`, "source-manifest");
      });
      inputs.set(name, digest);
    }
    scratch = await mkdtemp(join(tmpdir(), "aip-product-package-"));
    const sdkDir = join(scratch, "sdk");
    const packDir = join(scratch, "pack");
    await mkdir(packDir);
    command(process.execPath, [builder, "--out", sdkDir], "sdk-build", repoDir,
      process.env.AIP_NPM_PACKAGE ? { AIP_NPM_PACKAGE: releaseNames.npmPackage } : {});
    const packedText = command("npm", ["pack", "--offline", "--ignore-scripts", "--json", "--cache", join(scratch, "npm-cache"), "--pack-destination", packDir, sdkDir], "sdk-pack");
    let packed;
    try {
      packed = JSON.parse(packedText);
    } catch {
      throw new PackageFailure("BAD_PACK_OUTPUT", "npm pack 결과 JSON을 읽지 못했습니다", "sdk-pack");
    }
    if (!Array.isArray(packed) || packed.length !== 1 || packed[0]?.name !== releaseNames.npmPackage || packed[0]?.version !== releaseVersion || packed[0]?.filename !== sdkTarball ||
        !(await lstat(join(packDir, sdkTarball)).catch(() => undefined))?.isFile()) {
      throw new PackageFailure("PACKAGE_IDENTITY", `SDK tarball이 ${releaseNames.npmPackage}@${releaseVersion}이 아닙니다`, "sdk-pack");
    }

    await mkdir(join(out, "bin"), { recursive: true });
    await mkdir(join(out, "sdk"), { recursive: true });
    await mkdir(join(out, "extensions"), { recursive: true });
    await copyFile(binary, join(out, "bin", "aip"));
    await chmod(join(out, "bin", "aip"), 0o755);
    await copyFile(join(packDir, sdkTarball), join(out, "sdk", sdkTarball));
    await mkdir(join(out, "tools"), { recursive: true });
    await copyFile(join(productDir, "tools", "dev-jwt.mjs"), join(out, "tools", "dev-jwt.mjs"));
    await copyFile(definition, join(out, "example.aip"));
    await copyFile(nodeExtension, join(out, "extensions", "event.mjs"));
    await copyFile(pythonExtension, join(out, "extensions", "event.py"));
    await writeFile(join(out, "config.example.json"), JSON.stringify(exampleConfig(), null, 2) + "\n", { flag: "wx" });
    for (const [source, artifact] of extraFiles) {
      const path = join(out, artifact);
      await mkdir(dirname(path), { recursive: true });
      await copyFile(join(repoDir, source), path);
    }
    await writeFile(join(out, "README.md"), packageReadme(authorTools), { flag: "wx" });

    await verifyInputs(inputs, out, binaryName, extraFiles);
    const sourceSums = sourceFiles.map((name) => `${inputs.get(name)}  ${name}`);
    await writeFile(join(out, "SOURCE_SHA256SUMS"), `${sourceSums.join("\n")}\n`, { flag: "wx" });

    const sums = [];
    for (const name of outputNames) {
      const bytes = await readFile(join(out, name));
      const digest = createHash("sha256").update(bytes).digest("hex");
      sums.push(`${digest}  ${name}`);
    }
    await writeFile(join(out, "SHA256SUMS"), `${sums.join("\n")}\n`, { flag: "wx" });
    return { ok: true, out, files: outputNames.length, manifest: "SHA256SUMS" };
  } catch (error) {
    await rm(out, { recursive: true, force: true });
    throw error;
  } finally {
    if (scratch) await rm(scratch, { recursive: true, force: true });
  }
}

async function fileDigest(path) {
  return createHash("sha256").update(await readFile(path)).digest("hex");
}

function changedInput(name) {
  return new PackageFailure("SOURCE_CHANGED", `패키징 중 입력이 변경됐습니다: ${name}`, "source-manifest");
}

async function verifyInputs(inputs, out, binaryName, extraFiles) {
  let sourceFiles;
  try {
    sourceFiles = await collectManifestSources(extraFiles);
  } catch (error) {
    if (error.code === "SOURCE_MISSING") throw changedInput(error.message);
    throw error;
  }
  const currentNames = new Set([...sourceFiles, binaryName]);
  for (const name of new Set([...inputs.keys(), ...currentNames])) {
    if (!inputs.has(name) || !currentNames.has(name)) throw changedInput(name);
    const digest = await fileDigest(join(repoDir, name)).catch(() => { throw changedInput(name); });
    if (digest !== inputs.get(name)) throw changedInput(name);
  }
  for (const [source, artifact] of [
    [binaryName, "bin/aip"],
    ["product/examples/default-starter/app.aip", "example.aip"],
    ["product/examples/default-starter/extensions/event.mjs", "extensions/event.mjs"],
    ["product/examples/default-starter/extensions/event.py", "extensions/event.py"],
    ["product/tools/dev-jwt.mjs", "tools/dev-jwt.mjs"],
    ...extraFiles,
  ]) {
    if (await fileDigest(join(out, artifact)) !== inputs.get(source)) throw changedInput(source);
  }
}

async function collectManifestSources(extraFiles = []) {
  const files = new Set(["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ...FORMAL_ARTIFACT_SOURCE_FILES]);
  const plainFile = (name) => /\.(?:toml|lock|sql|json|md)$/u.test(name) || name === "LICENSE";
  // Retain complete historical checksums when present, but do not require
  // compatibility test wrappers to build the formal product artifact.
  let historical;
  try { historical = await historicalCompatibilitySourceDirs(repoDir); }
  catch (error) { throw new PackageFailure(error.code, error.message, "source-manifest"); }
  const directories = [...manifestFiles, ...historical].filter((name) => !plainFile(name));
  for (const entry of directories) {
    const path = join(repoDir, entry);
    const info = await stat(path).catch(() => undefined);
    if (!info) throw new PackageFailure("SOURCE_MISSING", `source 입력이 없습니다: ${entry}`, "source-manifest");
    if (info.isFile()) {
      files.add(entry);
      continue;
    }
    for (const subdir of ["src", "sdk", "client", "workers"]) {
      await collectSourceTree(join(path, subdir), files);
    }
    const cargoFile = join(path, "Cargo.toml");
    const cargoName = relative(repoDir, cargoFile).split(sep).join("/");
    if (!await stat(cargoFile).then((value) => value.isFile()).catch(() => false)) {
      throw new PackageFailure("SOURCE_MISSING", `source 입력이 없습니다: ${cargoName}`, "source-manifest");
    }
    files.add(cargoName);
    // Cargo recognizes crate-local build.rs and standalone lockfiles outside
    // src/. Include them when present; explicit mandatory inputs stay listed.
    for (const extra of ["build.rs", "Cargo.lock"]) {
      const extraPath = join(path, extra);
      const extraInfo = await stat(extraPath).catch(error => {
        if (error.code === "ENOENT") return undefined;
        throw error;
      });
      if (extraInfo?.isFile()) files.add(relative(repoDir, extraPath).split(sep).join("/"));
    }
  }
  for (const entry of manifestFiles.filter((name) => plainFile(name) || name.endsWith(".aip") || name.endsWith(".mjs") || name.endsWith(".py") || name.endsWith(".ts"))) {
    files.add(entry);
  }
  // The public SDK entrypoint re-exports sibling modules. Track the whole
  // source subtree so future modules cannot evade the before/after snapshot.
  await collectSourceTree(join(repoDir, "product", "sdk"), files);
  // A checkout can select Cargo settings without touching a Rust file.
  // Optional when absent, but tracked for additions/removals during packaging.
  await collectSourceTree(join(repoDir, ".cargo"), files);
  // Cargo also accepts the extensionless historical configuration filename.
  const legacyCargoConfig = join(repoDir, ".cargo", "config");
  if (await stat(legacyCargoConfig).then(info => info.isFile()).catch(error => {
    if (error.code === "ENOENT") return false;
    throw error;
  })) files.add(".cargo/config");
  for (const [source] of extraFiles) files.add(source);
  return [...files].sort();
}

async function collectSourceTree(directory, files) {
  const entries = await readdir(directory, { withFileTypes: true }).catch((error) => {
    if (error.code === "ENOENT") return [];
    throw error;
  });
  for (const entry of entries) {
    const path = join(directory, entry.name);
    if (entry.isDirectory()) {
      if (entry.name === "target" || entry.name === "node_modules" || entry.name === "__pycache__") continue;
      await collectSourceTree(path, files);
    } else if (entry.isFile() && /\.(?:rs|ts|tsx|js|mjs|py|sql|toml|lock|json|aip|yaml|yml)$/u.test(entry.name)) {
      files.add(relative(repoDir, path).split(sep).join("/"));
    }
  }
}

try {
  const options = parseArgs(process.argv.slice(2));
  if (options.manifest && options.validateOnly) {
    const appContract = await loadAndValidateAppManifest(options.manifest);
    console.log(JSON.stringify(appContract, null, 2));
    process.exit(0);
  }
  console.log(JSON.stringify(await (options.manifest ? packageApplication(options) : packageArtifacts(options))));
} catch (error) {
  const failure =
    error instanceof PackageFailure
      ? error
      : error instanceof ManifestFailure
      ? error
      : new PackageFailure("OUTPUT_IO", "제품 artifact 생성 실패", "package");
  console.error(JSON.stringify({ ok: false, code: failure.code, stage: failure.stage, message: failure.message }));
  process.exitCode = 1;
}
