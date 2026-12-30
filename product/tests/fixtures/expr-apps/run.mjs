#!/usr/bin/env node
// 소비자 앱 표현력 검증 실행기. 한 명령으로 PG 17 컨테이너를 띄우고, 앱마다 새 schema를 init하고,
// `aip service serve`를 띄운 뒤 TypeScript·Python SDK 시나리오를 실행하고 PASS/FAIL 표를 낸다.
//
//   node product/tests/fixtures/expr-apps/run.mjs [--app saas|community|orders|teamdocs|storefront|calibration] [--lang ts|py] [--keep-pg] [--require-clean-build] [--json out.json]
//
// 환경 변수
//   AIP_BIN                  aip 바이너리(기본: $CARGO_TARGET_DIR/debug/aip 또는 <repo>/target/debug/aip, 없으면 cargo build)
//   AIP_TEST_DATABASE_URL    이미 있는 1회용 PG 17 DSN(keyword 형식). 없으면 docker로 전용 컨테이너를 띄운다
//   AIP_PG_IMAGE             기본 postgres:17
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash, generateKeyPairSync, randomUUID, sign } from "node:crypto";
import { createServer } from "node:net";
import { createReadStream, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync, copyFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { validateTestDsn } from "../../../test-support/postgres-guard.mjs";
import { scenarioResults } from "./lib/results.mjs";
import { requiredScenarios } from "./lib/required-scenarios.mjs";
import { parseRunnerArgs, buildEvidence, requireBuildEvidence, redactEvidence, requireContractReceipt, finalizeBuildEvidence } from "./lib/evidence.mjs";
import { startServiceProcess, stopService } from "./lib/service-process.mjs";
import { cleanupUnit, runUnitSequence } from "./lib/unit-lifecycle.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, "../../../..");
const tsc = join(root, "product/sdk-toolchain/node_modules/.bin/tsc");

// 로컬 셸의 PGHOST·PGPORT가 psql·테스트 DSN 검증을 오염시키지 않게 한다.
for (const key of Object.keys(process.env)) if (key.startsWith("PG")) delete process.env[key];

let options;
try {
  options = parseRunnerArgs(process.argv.slice(2));
} catch (error) {
  console.error(error.message);
  process.exit(2);
}
const flag = name => options[name] === true;
const option = name => options[name];

const subjects = {
  saas: [["alice", 1], ["bob", 2], ["vera", 3], ["carol", 4], ["dave", 5]],
  community: [["mia", 1], ["noah", 2], ["mod", 3]],
  orders: [["olga", 1], ["pavel", 2]],
  storefront: [["olga", 1], ["pavel", 2], ["sam", 3], ["gate", 4]],
  teamdocs: [["ann", 1], ["ben", 2], ["cat", 3], ["dan", 4], ["eve", 5], ["fay", 6]],
  calibration: [["lina", 1], ["omar", 2], ["rae", 3], ["sol", 4]],
};

// 한 단위 = (앱, 언어). 단위마다 새 schema·새 serve 프로세스를 쓴다.
const units = [
  { app: "saas", lang: "ts", definition: "workspace.aip", scenario: "scenario.ts" },
  { app: "saas", lang: "py", definition: "workspace.aip", scenario: "scenario.py" },
  { app: "community", lang: "ts", definition: "community.aip", scenario: "scenario.ts" },
  { app: "community", lang: "py", definition: "community.aip", scenario: "scenario.py" },
  { app: "orders", lang: "ts", definition: "orders.current.aip", scenario: "scenario.current.ts", workers: true },
  // P0-A·B·C 병합(2e94daa0) 뒤 목표 정의. 변형 A는 선언만(bundle refs + input 산술), 변형 B는 확장(ctx.data.create).
  { app: "orders", lang: "ts", label: "orders/target-a", definition: "orders.target.aip", scenario: "scenario.target-a.ts" },
  // 한 사용자가 여러 조직에 다른 역할로 속하고, 문서 공유·필드 제한·관계 조회·집계를 쓰는 다중 사용자 업무(C3).
  { app: "teamdocs", lang: "ts", definition: "teamdocs.aip", scenario: "scenario.ts" },
  // 주문→결제 대역→발송·취소 상태 머신, 재고 반환, 동시 주문·취소·결제 콜백. 서버 계산 합계와 취소 시 재고 반환은 확장(C3).
  { app: "storefront", lang: "ts", definition: "storefront.aip", scenario: "scenario.ts", workers: true },
  { app: "orders", lang: "ts", label: "orders/target-b", definition: "orders.target-b.aip", scenario: "scenario.target-b.ts", workers: true },
  { app: "calibration", lang: "ts", definition: "calibration.aip", scenario: "scenario.ts" },
];

function run(program, args, { cwd = root, env = {}, timeout = 180_000, allowFail = false } = {}) {
  const result = spawnSync(program, args, { cwd, encoding: "utf8", env: { ...process.env, ...env }, timeout, maxBuffer: 16 * 1024 * 1024 });
  if (result.error) throw new Error(`Subprocess failed to execute (${result.error.code ?? "unknown"})`);
  if (!allowFail && result.status !== 0) throw new Error(`Subprocess failed (exit ${result.status ?? "signal"})`);
  return allowFail ? result : result.stdout.trim();
}

function freePort() {
  return new Promise((ok, fail) => {
    const server = createServer();
    server.listen(0, "127.0.0.1", () => { const { port } = server.address(); server.close(() => ok(port)); });
    server.on("error", fail);
  });
}

async function startPostgres() {
  const configured = process.env.AIP_TEST_DATABASE_URL;
  if (configured) {
    validateTestDsn(configured);
    return { dsn: configured, container: null };
  }
  const port = await freePort();
  const name = `aip-expr-apps-${process.pid}`;
  run("docker", ["run", "-d", "--name", name, "-p", `127.0.0.1:${port}:5432`, "-e", "POSTGRES_HOST_AUTH_METHOD=trust",
    "-e", "POSTGRES_DB=aip_test_expr_apps", process.env.AIP_PG_IMAGE ?? "postgres:17"]);
  const dsn = `host=127.0.0.1 port=${port} user=postgres dbname=aip_test_expr_apps`;
  try {
    validateTestDsn(dsn);
    for (let i = 0; i < 60; i++) {
      // 이미지의 초기화 단계가 임시 서버를 먼저 띄우므로 같은 질의가 연속 두 번 성공해야 준비된 것으로 본다.
      const a = run("psql", [dsn, "-X", "-Atc", "select 1"], { allowFail: true });
      await new Promise((r) => setTimeout(r, 700));
      const b = run("psql", [dsn, "-X", "-Atc", "select 1"], { allowFail: true });
      if (a.status === 0 && b.status === 0) return { dsn, container: name };
    }
    throw new Error("PG 컨테이너가 준비되지 않음");
  } catch (error) {
    run("docker", ["rm", "-f", name], { allowFail: true });
    throw error;
  }
}

const psql = (dsn, sql) => run("psql", [dsn, "-X", "-v", "ON_ERROR_STOP=1", "-At", "-c", sql]);

function authMaterial(dir, names) {
  const { privateKey, publicKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
  const jwk = publicKey.export({ format: "jwk" });
  Object.assign(jwk, { kid: "expr-apps", use: "sig", alg: "RS256", key_ops: ["verify"] });
  writeFileSync(join(dir, "jwks.json"), JSON.stringify({ keys: [jwk] }));
  const now = Math.floor(Date.now() / 1000);
  const enc = (value) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const tokens = {};
  for (const name of names) {
    const head = enc({ alg: "RS256", kid: jwk.kid, typ: "at+jwt" });
    const body = enc({ iss: "https://issuer.example", aud: "aip-api", sub: name, iat: now, nbf: now, exp: now + 300 });
    tokens[name] = `${head}.${body}.${sign("RSA-SHA256", Buffer.from(`${head}.${body}`), privateKey).toString("base64url")}`;
  }
  return tokens;
}

let sdkPrepared;
function prepareSdk(temp) {
  if (sdkPrepared) return sdkPrepared;
  const packageDir = join(temp, "sdk");
  const packDir = join(temp, "pack");
  const consumer = join(temp, "consumer");
  const cache = join(temp, "npm-cache");
  mkdirSync(packDir);
  mkdirSync(consumer);
  run(process.execPath, [join(root, "product/tools/build-sdk.mjs"), "--out", packageDir]);
  const packed = JSON.parse(run("npm", ["pack", "--offline", "--ignore-scripts", "--json", "--pack-destination", packDir, packageDir], { env: { npm_config_cache: cache } }));
  writeFileSync(join(consumer, "package.json"), '{"private":true,"type":"module"}\n');
  run("npm", ["install", "--offline", "--ignore-scripts", "--no-audit", "--no-fund", "--prefix", consumer, join(packDir, packed[0].filename)], { env: { npm_config_cache: cache } });
  return (sdkPrepared = consumer);
}

function startService(binary, appPath, configPath, env) {
  return startServiceProcess(binary, ["service", "serve", appPath, "--config", configPath], { cwd: root, env: { ...process.env, ...env } });
}

async function runUnit(unit, ctx) {
  const label = unit.label ?? `${unit.app}/${unit.lang}`;
  const required = requiredScenarios[label];
  assert.ok(Array.isArray(required) && required.length > 0, `Missing required scenarios for ${label}`);
  const appDir = join(here, unit.app);
  const work = join(ctx.temp, `${unit.app}-${unit.lang}-${randomUUID().slice(0, 8)}`);
  mkdirSync(work);
  const schema = `aip_expr_${unit.app}_${unit.lang}_${randomUUID().replaceAll("-", "").slice(0, 12)}`;
  const names = subjects[unit.app].map(([n]) => n);
  const tokens = authMaterial(work, names);
  const secrets = [ctx.dsn, ...Object.values(tokens)];
  const redact = text => redactEvidence(text, secrets);
  const appPath = join(appDir, unit.definition);
  const configPath = join(work, "service.json");
  const config = {
    schema, database_url_env: "AIP_TEST_DATABASE", listen: "127.0.0.1:0", wire: "decimal",
    auth: { issuer: "https://issuer.example", audience: "aip-api", jwks: { kind: "file", path: join(work, "jwks.json") } },
  };
  if (unit.workers) config.workers = { directory: join(appDir, "extensions"), language: "node", enable_writes: true };
  writeFileSync(configPath, JSON.stringify(config));
  const env = { AIP_TEST_DATABASE: ctx.dsn };
  let service;
  const out = [];
  try {
    run(ctx.binary, ["service", "check", appPath]);
    const generated = requireContractReceipt(JSON.parse(run(ctx.binary, ["service", "gen", appPath, "--wire", "decimal", "--out", join(work, "binding.ts"), "--sdk-import", "@aip/sdk"])));
    if (unit.lang === "py") {
      const python = JSON.parse(run(ctx.binary, ["service", "gen", appPath, "--lang", "python", "--wire", "decimal", "--out", join(work, "binding.py")]));
      requireContractReceipt(python, generated);
    }
    run(ctx.binary, ["service", "init", appPath, "--config", configPath], { env });
    const seed = readFileSync(join(appDir, "seed.sql"), "utf8").replaceAll("${SCHEMA}", schema);
    writeFileSync(join(work, "seed.sql"), seed);
    run("psql", [ctx.dsn, "-X", "-v", "ON_ERROR_STOP=1", "-q", "-f", join(work, "seed.sql")]);
    for (const [subject, actor] of subjects[unit.app]) {
      run(ctx.binary, ["service", "principal", "--config", configPath, "bind", "--subject", subject, "--actor", String(actor)], { env });
    }
    service = await startService(ctx.binary, appPath, configPath, env);
    requireContractReceipt(service.message, generated);
    const scenarioEnv = {
      AIP_ADDR: service.message.address, AIP_TOKENS: JSON.stringify(tokens), AIP_DB: ctx.dsn, AIP_SCHEMA: schema,
      AIP_FINGERPRINT: service.message.fingerprint, AIP_REPO: root,
    };
    let result;
    if (unit.lang === "ts") {
      const sdk = prepareSdk(ctx.temp);
      const dir = join(sdk, unit.app);
      mkdirSync(dir, { recursive: true });
      copyFileSync(join(work, "binding.ts"), join(dir, "binding.ts"));
      copyFileSync(join(here, "lib/check.ts"), join(dir, "check.ts"));
      copyFileSync(join(appDir, unit.scenario), join(dir, unit.scenario));
      const compiled = run(tsc, ["--strict", "--target", "ES2022", "--module", "NodeNext", "--moduleResolution", "NodeNext",
        "--types", "node", "--typeRoots", join(root, "product/sdk-toolchain/node_modules/@types"), "--outDir", dir,
        join(dir, "binding.ts"), join(dir, "check.ts"), join(dir, unit.scenario)], { cwd: sdk, allowFail: true });
      if (compiled.status !== 0) {
        out.push({ unit: label, status: "FAIL", name: "typescript-typecheck", detail: `${compiled.stdout}${compiled.stderr}`.trim().split("\n").slice(0, 8).join(" | ") });
        return out;
      }
      out.push({ unit: label, status: "PASS", name: "typescript-typecheck", detail: "scenario가 생성 binding에 대해 --strict 컴파일 통과" });
      result = run(process.execPath, [join(dir, unit.scenario.replace(/\.ts$/u, ".js"))], { cwd: dir, env: scenarioEnv, timeout: 240_000, allowFail: true });
    } else {
      copyFileSync(join(here, "lib/check.py"), join(work, "check.py"));
      copyFileSync(join(appDir, unit.scenario), join(work, unit.scenario));
      result = run("python3", [join(work, unit.scenario)], { cwd: work, env: { ...scenarioEnv, PYTHONPATH: `${join(root, "product/python")}:${work}` }, timeout: 240_000, allowFail: true });
    }
    out.push(...scenarioResults(label, result.stdout, result.status, required));
    if (process.env.AIP_EXPR_VERBOSE) console.error(redact(result.stderr));
    return out;
  } catch (error) {
    out.push({ unit: label, status: "FAIL", name: "harness", detail: redact(error.message).split("\n").slice(0, 6).join(" | ") });
    if (error.code === "SERVICE_CLEANUP_FAILED") out.push({ unit: label, status: "FAIL", name: "service-cleanup", detail: "test service cleanup failed" });
    return out;
  } finally {
    await cleanupUnit(label, out, {
      redact,
      stop: async () => {
        if (service) {
          await stopService(service.child);
          if (process.env.AIP_EXPR_VERBOSE) console.error(redact(service.log()));
        }
      },
      drop: () => {
        const cleanup = run("psql", [ctx.dsn, "-X", "-v", "ON_ERROR_STOP=1", "-q", "-c", `DROP SCHEMA IF EXISTS ${schema} CASCADE`], { allowFail: true });
        if (cleanup.status !== 0) throw new Error("schema cleanup failed");
      },
    });
  }
}

const only = option("--app");
const onlyLang = option("--lang");
const selected = units.filter((u) => (!only || u.app === only) && (!onlyLang || u.lang === onlyLang));
if (selected.length === 0) {
  console.error("No matching app/language unit; check --app and --lang");
  process.exit(2);
}
const temp = mkdtempSync(join(tmpdir(), "aip-expr-apps-"));
let pg;
let exitCode = 0;
let report;
let reportBinary;
let cleanupStatus = "completed";
async function fileSha256(path) {
  const digest = createHash("sha256");
  for await (const chunk of createReadStream(path)) digest.update(chunk);
  return digest.digest("hex");
}
try {
  const targetDir = process.env.CARGO_TARGET_DIR ?? join(root, "target");
  const binary = process.env.AIP_BIN ?? join(targetDir, "debug/aip");
  if (!existsSync(binary)) run("cargo", ["build", "-p", "aip-cli", "--bin", "aip"], { timeout: 600_000 });
  assert.ok(existsSync(tsc), `${tsc} 없음: npm ci --prefix product/sdk-toolchain --ignore-scripts 필요`);
  const revision = run("git", ["rev-parse", "HEAD"]);
  const dirty = Boolean(run("git", ["status", "--porcelain=v1", "--untracked-files=all", "--ignore-submodules=none"]));
  const binarySha256 = await fileSha256(binary);
  const binaryVersion = run(binary, ["--version"]);
  const binaryBuild = run(binary, ["--version", "--verbose"]);
  const evidence = buildEvidence(revision, dirty, binaryBuild);
  requireBuildEvidence(evidence, flag("--require-clean-build"));
  if (!evidence.eligible) console.error("Diagnostic run only: checkout is dirty or reported build commit differs");
  pg = await startPostgres();
  const version = psql(pg.dsn, "select version()");
  const { results, cleanupFailed } = await runUnitSequence(selected, unit => runUnit(unit, { binary, dsn: pg.dsn, temp }), rows => {
    for (const row of rows) console.log(`${row.status.padEnd(4)} ${row.unit.padEnd(14)} ${row.name}${row.detail ? `  -- ${row.detail}` : ""}`);
  });
  if (cleanupFailed) cleanupStatus = "failed";
  const count = (s) => results.filter((r) => r.status === s).length;
  console.log("");
  console.log(`실제 PostgreSQL: ${version}`);
  console.log(`DSN 대상: ${pg.container ? "전용 테스트 컨테이너" : "AIP_TEST_DATABASE_URL"}`);
  console.log(`revision: ${revision}${dirty ? " (+dirty)" : ""}, ${binaryVersion}, binary sha256=${binarySha256}, HTTP=aip service serve, SDK=@aip/sdk(tarball 설치)+python aip_sdk`);
  console.log(`합계: PASS ${count("PASS")} / FAIL ${count("FAIL")} / SKIP ${count("SKIP")}`);
  reportBinary = binary;
  report = { revision, dirty, binarySha256, binaryVersion, binaryBuild, evidence, version, units: selected.map(u => u.label ?? `${u.app}/${u.lang}`), requiredScenarios: Object.fromEntries(selected.map(u => { const label = u.label ?? `${u.app}/${u.lang}`; return [label, requiredScenarios[label]]; })), results };
  if (count("FAIL") > 0 || count("PASS") === 0) exitCode = 1;
} catch (error) {
  console.error(redactEvidence(error.message ?? error, [pg?.dsn, process.env.AIP_TEST_DATABASE_URL]));
  exitCode = 2;
} finally {
  try {
    if (pg?.container && !flag("--keep-pg")) {
      const cleanup = run("docker", ["rm", "-f", pg.container], { allowFail: true });
      if (cleanup.status !== 0) throw new Error("Test container cleanup failed");
    } else if (pg?.container && cleanupStatus !== "failed") cleanupStatus = "retained";
  } catch (error) {
    console.error(redactEvidence(error.message ?? error, [pg?.dsn, process.env.AIP_TEST_DATABASE_URL]));
    cleanupStatus = "failed";
    exitCode = 2;
  } finally {
    try { rmSync(temp, { recursive: true, force: true }); }
    catch { cleanupStatus = "failed"; exitCode = 2; console.error("Test temporary directory cleanup failed"); }
  }
}
if (report) {
  let endRevision = null, endDirty = null, endBinarySha256 = null;
  try {
    endRevision = run("git", ["rev-parse", "HEAD"]);
    endDirty = Boolean(run("git", ["status", "--porcelain=v1", "--untracked-files=all", "--ignore-submodules=none"]));
    endBinarySha256 = await fileSha256(reportBinary);
  } catch {
    console.error("Could not verify final checkout/binary state");
    exitCode = 2;
  }
  report.evidence = finalizeBuildEvidence(report.evidence, report.revision, report.binarySha256,
    endRevision, endDirty, endBinarySha256, cleanupStatus);
  if (!report.evidence.eligible) {
    console.error("Diagnostic run only: final checkout/binary/cleanup evidence is not eligible");
    if (flag("--require-clean-build") && exitCode === 0) exitCode = 1;
  }
  // Persist after cleanup and end checks; a green scenario count alone is not
  // a successful runner receipt. Write after checking Git so the receipt
  // itself cannot make the checkout appear dirty during verification.
  report.exitCode = exitCode;
  report.success = exitCode === 0;
  if (option("--json")) {
    try { writeFileSync(option("--json"), JSON.stringify(report, null, 2)); }
    catch { console.error("Could not write test receipt"); exitCode = 2; }
  }
}
process.exit(exitCode);
