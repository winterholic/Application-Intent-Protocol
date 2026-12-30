// 의미 정합 시험(D2·D4)과 정의 반례 탐색(D1)이 함께 쓰는 서비스 픽스처.
// 정의 텍스트 하나로 check → gen → init → seed → serve(PG17)를 띄우고, 주체별 JWT와 HTTP 도우미를 돌려준다.
// 시험 전용 DB(AIP_TEST_DATABASE_URL, postgres-guard가 검증)만 쓰고 schema는 시험마다 새로 만들어 끝에서 지운다.
import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, sign, randomUUID } from "node:crypto";
import { spawn, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { requireTestDatabase } from "./postgres-guard.mjs";

export const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
export const binary = process.env.AIP_BIN ?? join(root, "target/debug/aip");
const database = requireTestDatabase().raw;
const temp = mkdtempSync(join(tmpdir(), "aip-semantic-"));
export const tsc = join(root, "product/sdk-toolchain/node_modules/.bin/tsc");

export function cleanupTemp() {
  rmSync(temp, { recursive: true, force: true });
}

export function run(program, args, options = {}) {
  const result = spawnSync(program, args, {
    cwd: options.cwd ?? root,
    encoding: "utf8",
    env: { ...process.env, AIP_TEST_DATABASE: database, ...options.env },
    timeout: options.timeout ?? 120_000,
    maxBuffer: 8 * 1024 * 1024,
  });
  assert.equal(result.error, undefined, `${program} could not start: ${result.error?.message}`);
  if (options.allowFail) return result;
  assert.equal(result.signal, null, `${program} terminated by ${result.signal}`);
  assert.equal(result.status, 0, `${program} ${args.join(" ")} failed:\n${result.stdout}\n${result.stderr}`);
  return result.stdout.trim();
}

export function psql(sql) {
  return run("psql", [database, "-X", "-v", "ON_ERROR_STOP=1", "-At", "-c", sql]);
}

function mintToken(dir, subjects) {
  const { privateKey, publicKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
  const jwk = publicKey.export({ format: "jwk" });
  Object.assign(jwk, { kid: "semantic-fixture", use: "sig", alg: "RS256", key_ops: ["verify"] });
  writeFileSync(join(dir, "jwks.json"), JSON.stringify({ keys: [jwk] }));
  const encode = (value) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const tokens = {};
  const now = Math.floor(Date.now() / 1000);
  for (const subject of Object.keys(subjects)) {
    const header = encode({ alg: "RS256", kid: jwk.kid, typ: "at+jwt" });
    const claims = encode({ iss: "https://issuer.example", aud: "aip-api", sub: subject, iat: now, nbf: now, exp: now + 600 });
    const input = `${header}.${claims}`;
    tokens[subject] = `${input}.${sign("RSA-SHA256", Buffer.from(input), privateKey).toString("base64url")}`;
  }
  // 정상 토큰이 아닌 변형(만료, 다른 issuer·audience, 다른 키의 서명)을 시험이 만들 수 있게 서명 도구를 열어 둔다. 열거되지 않는다.
  Object.defineProperty(tokens, "forge", {
    enumerable: false,
    value: (claims = {}, { key = privateKey, header = {} } = {}) => {
      const head = encode({ alg: "RS256", kid: jwk.kid, typ: "at+jwt", ...header });
      const body = encode({ iss: "https://issuer.example", aud: "aip-api", sub: "user", iat: now, nbf: now, exp: now + 600, ...claims });
      return `${head}.${body}.${sign("RSA-SHA256", Buffer.from(`${head}.${body}`), key).toString("base64url")}`;
    },
  });
  return tokens;
}

/**
 * 정의로 서비스를 띄운다.
 * @param {object} spec
 * @param {string} spec.definition   정의 텍스트(기본은 .aip)
 * @param {string} [spec.appFile]    정의 파일 이름. 확장자가 작성 형식을 정한다(app.e.ts, app.h.py 등), 기본 app.aip
 * @param {string} [spec.seed]       `${S}`를 schema 이름으로 치환하는 SQL
 * @param {Record<string, number>} [spec.actors]  JWT subject → actor id (기본 {user: 1})
 * @param {string[]} [spec.unboundSubjects]  토큰만 만들고 principal bind는 하지 않는 subject(미바인딩 사용자 시험용)
 * @param {Record<string, string>} [spec.extensions]  확장 파일 이름 → 소스. 있으면 worker와 쓰기 확장을 켠다
 * @param {"node" | "python"} [spec.workerLanguage]  worker 언어, 기본 node
 * @param {string} [spec.wire]       "decimal"(기본) | "safe"
 * @param {boolean} [spec.serve]     false면 check·gen·init까지만 한다
 * @param {object} [spec.workersConfig]  `workers`에 덧붙일 설정(integrations, outbound_webhooks 등). directory와 language는 이 픽스처가 정한다
 * @param {object} [spec.config]     service.json에 덧붙일 설정(rollout 등)
 * @param {(context: object) => void | Promise<void>} [spec.beforeServe]  principal 바인딩 뒤, 서버를 띄우기 전에 한 번 호출한다
 */
export async function startFixture(spec) {
  const dir = join(temp, randomUUID());
  mkdirSync(dir);
  const schema = `aip_sem_${randomUUID().replaceAll("-", "").slice(0, 24)}`;
  const actors = spec.actors ?? { user: 1 };
  const wire = spec.wire ?? "decimal";
  const owned = { dir, schema, child: null, stderr: "", extras: new Set(), ownsNamespaces: false };
  try {
    const appPath = join(dir, spec.appFile ?? "app.aip");
    const configPath = join(dir, "service.json");
    writeFileSync(appPath, spec.definition);
    const tokens = mintToken(dir, { ...actors, ...Object.fromEntries((spec.unboundSubjects ?? []).map((subject) => [subject, 0])) });
    const config = {
      schema, database_url_env: "AIP_TEST_DATABASE", listen: "127.0.0.1:0", wire,
      auth: { issuer: "https://issuer.example", audience: "aip-api", jwks: { kind: "file", path: join(dir, "jwks.json") } },
    };
    if (spec.extensions) {
      const extDir = join(dir, "extensions");
      mkdirSync(extDir);
      for (const [name, source] of Object.entries(spec.extensions)) writeFileSync(join(extDir, name), source);
      config.workers = { directory: extDir, language: spec.workerLanguage ?? "node", enable_writes: true, ...(spec.workersConfig ?? {}) };
    }
    Object.assign(config, spec.config ?? {});
    // Callers may override runtime options, not another deployment's namespace.
    assert.equal(config.schema, schema, "fixture schema is owned by the fixture");
    writeFileSync(configPath, JSON.stringify(config));
    const check = run(binary, ["service", "check", appPath, ...(spec.checkArgs ?? [])], { allowFail: spec.allowCheckFailure });
    if (spec.allowCheckFailure && check.status !== 0) {
      return { ...owned, checked: false, check, appPath, configPath, stop: () => closeFixture(owned) };
    }
    run(binary, ["service", "gen", appPath, "--wire", wire, "--out", join(dir, "binding.ts"), "--sdk-import", spec.sdkImport ?? "@aip/sdk"]);
    if (spec.python !== false) run(binary, ["service", "gen", appPath, "--lang", "python", "--wire", wire, "--out", join(dir, "binding.py")]);
    const generated = readFileSync(join(dir, "binding.ts"), "utf8");
    const fingerprint = generated.match(/export const contractFingerprint = "([a-f0-9]{64})";/u)?.[1];
    assert.ok(fingerprint, "generated binding carries the contract fingerprint");
    const infrastructure = fixtureInfrastructureSchema(schema);
    // Before any initialization, prove both exact names are unused. If an
    // unlikely collision occurs, closeFixture must not drop either namespace.
    assert.equal(psql(`SELECT to_regnamespace('${schema}') IS NULL AND to_regnamespace('${infrastructure}') IS NULL`), "t", "fixture namespaces must be new");
    owned.ownsNamespaces = true;
    run(binary, ["service", "init", appPath, "--config", configPath]);
    if (spec.seed) psql(spec.seed.replaceAll("${S}", schema));
    for (const [subject, actor] of Object.entries(actors)) {
      run(binary, ["service", "principal", "--config", configPath, "bind", "--subject", subject, "--actor", String(actor)]);
    }
    if (spec.beforeServe) {
      await spec.beforeServe({ dir, schema, appPath, configPath, tokens, fingerprint, binary, sql: (statement) => psql(statement.replaceAll("${S}", schema)) });
    }
    const listening = spec.serve === false ? undefined : await serve(owned, appPath, configPath);
    const base = listening ? `http://${listening.address}` : undefined;
    const fixture = {
      ...owned, checked: true, appPath, configPath, tokens, forge: tokens.forge, fingerprint, base, address: listening?.address,
      serviceFingerprint: listening?.fingerprint,
      /** 계약 헤더를 기본으로 붙이는 원시 HTTP 호출. `contract: false`면 헤더를 뺀다. */
      async post(path, body, { token = "user", contract = fingerprint, headers = {} } = {}) {
        const h = { "content-type": "application/json", ...headers };
        const bearer = tokens[token] ?? token;
        if (bearer) h.authorization = `Bearer ${bearer}`;
        if (contract) h["x-aip-contract"] = contract;
        const response = await fetch(fixture.base + path, { method: "POST", headers: h, body: JSON.stringify(body) });
        const text = await response.text();
        let json;
        try { json = JSON.parse(text); } catch { json = { notJson: text }; }
        return { status: response.status, headers: response.headers, body: json };
      },
      sql: (statement) => psql(statement.replaceAll("${S}", schema)),
      /** 서비스 프로세스만 SIGTERM(또는 SIGKILL)으로 끝내고 같은 정의·설정·schema로 다시 띄운다. 주소(`base`)는 새 포트로 바뀐다. */
      async restart({ signal = "SIGTERM" } = {}) {
        const child = owned.child;
        if (child && child.exitCode === null && child.signalCode === null) {
          await new Promise((done) => { child.once("exit", done); child.kill(signal); });
        }
        owned.child = null;
        owned.stderr = "";
        const again = await serve(owned, appPath, configPath);
        fixture.base = `http://${again.address}`;
        fixture.address = again.address;
        return again;
      },
      /** 같은 schema와 설정으로 서비스 프로세스를 하나 더 띄운다(다중 인스턴스). `stop()`은 그 프로세스만 끝낸다. */
      async addInstance() {
        const extra = { child: null, stderr: "" };
        owned.extras.add(extra);
        const stop = async () => {
          await stopProcess(extra);
          owned.extras.delete(extra);
        };
        try {
          const again = await serve(extra, appPath, configPath);
          return { base: `http://${again.address}`, address: again.address, stop };
        } catch (error) {
          await stop();
          throw error;
        }
      },
      stop: () => closeFixture(owned),
    };
    // 서버 stderr(요청당 JSON 로그 한 줄)를 계속 읽을 수 있게 한다. 위의 펼침은 시작 시점의 빈 값만 복사한다.
    Object.defineProperty(fixture, "stderr", { enumerable: true, get: () => owned.stderr });
    return fixture;
  } catch (error) {
    await closeFixture(owned);
    throw error;
  }
}

async function serve(owned, appPath, configPath) {
  const child = spawn(binary, ["service", "serve", appPath, "--config", configPath], {
    cwd: root, env: { ...process.env, AIP_TEST_DATABASE: database }, stdio: ["ignore", "pipe", "pipe"],
  });
  owned.child = child;
  let stdout = "";
  child.stdout.setEncoding("utf8");
  child.stderr.setEncoding("utf8");
  child.stderr.on("data", (chunk) => { owned.stderr += chunk; });
  return new Promise((resolveListening, reject) => {
    const timeout = setTimeout(() => reject(new Error(`service start timeout: ${owned.stderr}`)), 20_000);
    child.stdout.on("data", (chunk) => {
      stdout += chunk;
      const line = stdout.split(/\r?\n/u)[0];
      if (!line || !stdout.includes("\n")) return;
      clearTimeout(timeout);
      try {
        const message = JSON.parse(line);
        if (message.ok && message.event === "listening") resolveListening(message);
        else reject(new Error(`service startup rejected: ${line}\n${owned.stderr}`));
      } catch (error) { reject(error); }
    });
    child.once("exit", (code) => { clearTimeout(timeout); reject(new Error(`service exited ${code}: ${stdout}\n${owned.stderr}`)); });
  });
}

async function stopProcess(owned) {
  const child = owned.child;
  if (child && child.exitCode === null && child.signalCode === null) {
    await new Promise((done) => { child.once("exit", done); child.kill("SIGTERM"); });
  }
  owned.child = null;
}

function fixtureInfrastructureSchema(schema) {
  assert.match(schema, /^aip_sem_[0-9a-f]{24}$/u);
  return `aip_infra_${createHash("sha256").update(schema).digest("hex").slice(0, 52)}`;
}

async function closeFixture(owned) {
  // The dedicated test DB guard was checked at module entry. Stop all
  // fixture-owned instances before dropping just this random fixture's
  // namespace pair; never enumerate or sweep another fixture's schemas.
  for (const extra of owned.extras) await stopProcess(extra);
  owned.extras.clear();
  await stopProcess(owned);
  if (!owned.ownsNamespaces) return;
  const infrastructure = fixtureInfrastructureSchema(owned.schema);
  psql(`DROP SCHEMA IF EXISTS ${owned.schema} CASCADE; DROP SCHEMA IF EXISTS ${infrastructure} CASCADE`);
  owned.ownsNamespaces = false;
}

/** 서비스가 응답한 JSON 본문에서 비교에 쓸 최소 모양만 뽑는다. */
export function outcome(reply) {
  const b = reply.body;
  return b.ok === true ? { ok: true } : { ok: false, code: b.code };
}
