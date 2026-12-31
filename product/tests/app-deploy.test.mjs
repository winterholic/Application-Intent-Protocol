import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { chmod, mkdir, mkdtemp, readFile, realpath, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { createServer } from "node:http";
import { test } from "node:test";

import * as module from "../tools/app-deploy.mjs";
async function fixture(t, { withExtensions = true } = {}) {
  const base = await realpath(await mkdtemp(join(tmpdir(), "aip-app-deploy-test-")));
  t.after(() => rm(base, { recursive: true, force: true }));
  const root = join(base, "package");
  const put = async (name, value) => { const path = join(root, name); await mkdir(dirname(path), { recursive: true }); await writeFile(path, typeof value === "string" ? value : JSON.stringify(value)); };
  const extension = { directory: "workers", language: "node", entrypoints: ["event.mjs"], enable_writes: true };
  const app = { name: "fixture", version: "1.0.0", definition: "app.aip", ...(withExtensions ? { extensions: extension } : {}) };
  const contract = { app, contractDigest: "", files: [], packageLayout: { bin: "bin/aip", definition: "app/app.aip", ...(withExtensions ? { extensions: "app/workers" } : {}), manifest: "app/aip.app.json", config: "config.example.json", sdk: "sdk/aip-sdk-1.0.0.tgz", bindings: "bindings.ts", deploy: "tools/app-deploy.mjs" } };
  const targets = { "darwin-arm64": "aarch64-apple-darwin", "darwin-x64": "x86_64-apple-darwin", "linux-x64": "x86_64-unknown-linux-gnu", "linux-arm64": "aarch64-unknown-linux-gnu" };
  const build = { format: 1, features: [], target: targets[`${process.platform}-${process.arch}`], app: { name: app.name, version: app.version }, contract_digest: contract.contractDigest };
  const files = { "BUILD.json": build, "APP_CONTRACT.json": contract, "app/aip.app.json": app, "app/app.aip": "resource Item {}", "app/workers/event.mjs": "export {};", "bin/aip": '#!/bin/sh\nprintf \'{"ok":true}\\n\'\n', "config.example.json": "{}", "sdk/aip-sdk-1.0.0.tgz": "sdk", "bindings.ts": "export {};", "tools/app-deploy.mjs": "export {};", "APP_SHA256SUMS": "" };
  if (!withExtensions) delete files["app/workers/event.mjs"];
  const seal = async () => { const lines = []; for (const name of Object.keys(files)) lines.push(`${createHash("sha256").update(await readFile(join(root, name))).digest("hex")}  ${name}`); await put("SHA256SUMS", lines.join("\n") + "\n"); };
  for (const [name, value] of Object.entries(files)) await put(name, value);
  await chmod(join(root, "bin/aip"), 0o755);
  const hashFile = async name => createHash("sha256").update(await readFile(join(root, name))).digest("hex");
  contract.files = await Promise.all([["aip.app.json", "manifest"], ["app.aip", "definition"], ...(withExtensions ? [["workers/event.mjs", "extension"]] : [])].map(async ([path, role]) => ({ role, path, sha256: await hashFile(`app/${path}`) })));
  contract.contractDigest = createHash("sha256").update(JSON.stringify({ name: app.name, version: app.version, definition: app.definition, extensions: app.extensions, files: contract.files })).digest("hex");
  build.contract_digest = contract.contractDigest;
  build.binary_sha256 = await hashFile("bin/aip");
  await put("APP_CONTRACT.json", contract);
  await put("BUILD.json", build);
  await put("APP_SHA256SUMS", contract.files.map(file => `${file.sha256}  app/${file.path}`).join("\n") + "\n");
  // Fake engine failure tests intentionally replace the executable. Refresh
  // its build metadata only in those tests, not in integrity negative cases.
  const resealEngine = async () => {
    build.binary_sha256 = await hashFile("bin/aip");
    await put("BUILD.json", build);
    await seal();
  };
  await seal();
  const configPath = join(base, "operator.json");
  const config = { schema: "aip_fixture", database_url_env: "FIXTURE_RUNTIME_DSN", migrate_database_url_env: "FIXTURE_MIGRATE_DSN", listen: "127.0.0.1:23199", auth: { jwks: { kind: "file", path: "jwks.json" } }, workers: { directory: join(root, "app/workers"), language: "node", enable_writes: true, isolation: "auto" } };
  if (!withExtensions) delete config.workers;
  await writeFile(configPath, JSON.stringify(config));
  const environment = { ...process.env, FIXTURE_RUNTIME_DSN: "host=127.0.0.1 port=25432 dbname=aip_test_fixture", FIXTURE_MIGRATE_DSN: "host=127.0.0.1 port=25432 dbname=aip_test_fixture" };
  return { base, root, put, seal, resealEngine, files, config, configPath, build, contract, environment };
}

test("install verifies and copies a self-contained package to a fresh destination", async t => {
  assert.equal(typeof module.installPackage, "function", "install entrypoint is required");
  const f = await fixture(t); const out = join(f.base, "installed");
  await module.installPackage(f.root, out);
  await rm(f.root, { recursive: true });
  assert.equal((await module.verifyPackage(out)).contract.app.name, "fixture");
  await assert.rejects(module.installPackage(out, out), e => e.code === "OUTPUT_EXISTS");
});

test("installation rejects a destination aliased inside its source package", async t => {
  const f = await fixture(t);
  await symlink(f.root, join(f.base, "alias"));
  await assert.rejects(module.installPackage(f.root, join(f.base, "alias/nested")), e => e.code === "OUTPUT_IN_PACKAGE");
  assert.equal((await module.verifyPackage(f.root)).contract.app.name, "fixture");
});

for (const mutation of ["tamper", "extra", "symlink", "traversal", "missing-inventory"]) test(`package refuses ${mutation} before installation`, async t => {
  assert.equal(typeof module.installPackage, "function");
  const f = await fixture(t);
  if (mutation === "tamper") await f.put("bin/aip", "bad");
  if (mutation === "extra") await f.put(".env", "secret");
  if (mutation === "symlink") { await rm(join(f.root, "bin/aip")); await symlink(process.execPath, join(f.root, "bin/aip")); }
  if (mutation === "traversal") await f.put("SHA256SUMS", `${"a".repeat(64)}  ../operator.json\n`);
  if (mutation === "missing-inventory") await f.put("SHA256SUMS", "");
  await assert.rejects(module.installPackage(f.root, join(f.base, "out")), e => typeof e.code === "string");
  await assert.rejects(readFile(join(f.base, "out/BUILD.json")), { code: "ENOENT" });
});

test("SDK consumer installation stays outside the immutable application bundle", async t => {
  const f = await fixture(t);
  const source = join(f.base, "sdk-source");
  const consumer = join(f.base, "consumer");
  const cache = join(f.base, "npm-cache");
  await mkdir(source);
  await mkdir(consumer);
  await writeFile(join(source, "package.json"), JSON.stringify({ name: "aip-documentation-sdk-fixture", version: "1.0.0" }));
  await writeFile(join(consumer, "package.json"), JSON.stringify({ name: "fixture-consumer", private: true }));
  const npm = (args, cwd) => {
    const result = spawnSync("npm", args, {
      cwd, env: { ...process.env, npm_config_cache: cache },
      encoding: "utf8", timeout: 30_000,
    });
    assert.ifError(result.error);
    assert.equal(result.status, 0, result.stderr);
    return result.stdout;
  };
  const packed = JSON.parse(npm(["pack", "--offline", "--ignore-scripts", "--json", "--pack-destination", f.base], source))[0].filename;
  const sdk = join(f.root, "sdk/aip-sdk-1.0.0.tgz");
  // Populate the test-owned fixture with a real local npm archive before it is sealed.
  await writeFile(sdk, await readFile(join(f.base, packed)));
  await f.seal();
  const before = await module.verifyPackage(f.root);
  npm(["install", "--offline", "--ignore-scripts", "--no-audit", "--no-fund", sdk], consumer);
  assert.equal(JSON.parse(await readFile(join(consumer, "node_modules/aip-documentation-sdk-fixture/package.json"), "utf8")).version, "1.0.0");
  const after = await module.verifyPackage(f.root);
  assert.deepEqual(after.files, before.files);
  assert.deepEqual(after.sums, before.sums);
  // The old documentation installed in the moved bundle itself. Reproduce
  // only that ordinary installation to show why the immutable bundle fails.
  npm(["install", "--offline", "--ignore-scripts", "--no-audit", "--no-fund", "./sdk/aip-sdk-1.0.0.tgz"], f.root);
  assert.ok(await readFile(join(f.root, "package.json")));
  await assert.rejects(module.verifyPackage(f.root), e => e.code === "UNLISTED_FILE");
});

test("migration preserves digest gate and separates migrate and runtime environment", async t => {
  assert.equal(typeof module.prepareCommand, "function");
  const f = await fixture(t);
  const plan = await module.prepareCommand({ root: f.root, action: "plan", config: f.configPath }, f.environment);
  assert.deepEqual(plan.args, ["service", "migrate", join(f.root, "app/app.aip"), "--config", f.configPath]);
  await assert.rejects(module.prepareCommand({ root: f.root, action: "migrate", config: f.configPath }, f.environment), e => e.code === "DIGEST_REQUIRED");
  const apply = await module.prepareCommand({ root: f.root, action: "migrate", config: f.configPath, digest: "b".repeat(64) }, f.environment);
  assert.deepEqual(apply.args.slice(-2), ["--apply", "b".repeat(64)]);
  delete f.environment.FIXTURE_MIGRATE_DSN;
  await assert.rejects(module.prepareCommand({ root: f.root, action: "init", config: f.configPath }, f.environment), e => e.code === "ENV_MISSING");
});

test("a digest cannot be silently ignored by init or plan", async t => {
  const f = await fixture(t);
  for (const action of ["init", "plan"]) await assert.rejects(module.prepareCommand({ root: f.root, action, config: f.configPath, digest: "b".repeat(64) }, f.environment), e => e.code === "BAD_ARGS");
});

test("wrong platform is rejected before executing binary", async t => {
  assert.equal(typeof module.verifyPackage, "function");
  const f = await fixture(t); f.build.target = "x86_64-pc-windows-msvc";
  await f.put("BUILD.json", f.build); await f.seal();
  await assert.rejects(module.verifyPackage(f.root), e => e.code === "TARGET_MISMATCH");
});

for (const mutation of ["worker-path", "worker-language", "worker-runtime", "isolation", "secret", "schema", "listen"]) test(`configuration refuses ${mutation}`, async t => {
  assert.equal(typeof module.prepareCommand, "function");
  const f = await fixture(t);
  if (mutation === "worker-path") f.config.workers.directory = f.base;
  if (mutation === "worker-language") f.config.workers.language = "python";
  if (mutation === "worker-runtime") f.config.workers.runtime_executable = "/nonexistent-aip-worker-runtime";
  if (mutation === "isolation") f.config.workers.isolation = "none";
  if (mutation === "secret") f.config.password = "NEVER_PRINT_THIS";
  if (mutation === "schema") f.config.schema = "public";
  if (mutation === "listen") f.config.listen = "0.0.0.0:8080";
  await writeFile(f.configPath, JSON.stringify(f.config));
  await assert.rejects(module.prepareCommand({ root: f.root, action: "serve", config: f.configPath }, f.environment), e => e.code && !e.message.includes("NEVER_PRINT_THIS"));
});


test("preflight resolves a relative external worker runtime from the verified package cwd", async t => {
  // A real availability check is part of preflight; do not replace the host
  // isolation tool with a test executable. The actual launch remains a
  // separate engine probe and is deliberately not exercised here.
  const isolation = process.platform === "linux"
    ? spawnSync("bwrap", ["--version"], { stdio: "ignore", timeout: 10_000 })
    : spawnSync("/bin/sh", ["-c", "test -x /usr/bin/sandbox-exec"], { stdio: "ignore", timeout: 10_000 });
  if (isolation.error || isolation.status !== 0) {
    t.skip("host isolation availability check unavailable");
    return;
  }
  const f = await fixture(t);
  const runtime = join(f.base, "runtime");
  await mkdir(runtime);
  await symlink(process.execPath, join(runtime, "node"));
  // The immutable package and external runtime are siblings. The deploy tool
  // is invoked from the test runner's checkout, not the package directory.
  assert.notEqual(process.cwd(), f.root);
  const expectedBinary = join(f.root, "bin/aip");
  for (const executable of ["../runtime/node", join(runtime, "node")]) {
    f.config.workers.runtime_executable = executable;
    await writeFile(f.configPath, JSON.stringify(f.config));
    for (const action of ["preflight", "serve"]) {
      const prepared = await module.prepareCommand({ root: f.root, action, config: f.configPath }, f.environment);
      assert.equal(prepared.root, f.root);
      assert.equal(prepared.binary, expectedBinary);
      assert.deepEqual(prepared.args, action === "preflight"
        ? ["service", "check", join(f.root, "app/app.aip")]
        : ["service", "serve", join(f.root, "app/app.aip"), "--config", f.configPath]);
    }
  }
  // The matching package-relative executable must really be available.
  f.config.workers.runtime_executable = "../runtime/missing-node";
  await writeFile(f.configPath, JSON.stringify(f.config));
  await assert.rejects(module.prepareCommand({ root: f.root, action: "preflight", config: f.configPath }, f.environment), {code:"RUNTIME_MISSING"});
});

test("readiness requires successful status and refuses redirects", async t => {
  assert.equal(typeof module.probe, "function");
  let status = 503;
  const server = createServer((request, response) => { response.writeHead(status, { Location: "http://example.com" }); response.end('{"ok":true}'); });
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  t.after(() => new Promise(resolve => server.close(resolve)));
  const url = `http://127.0.0.1:${server.address().port}/ready`;
  await assert.rejects(module.probe(url), e => e.code === "NOT_READY");
  status = 302; await assert.rejects(module.probe(url), e => e.code === "NOT_READY");
  status = 200; assert.equal((await module.probe(url)).ok, true);
});

// The engine prints a structured failure on stderr. app-deploy keeps only its `code`, mapped to a cause, and never relays the
// engine's message or stdout: a message can contain a database address or credentials.
for (const [engineCode, cause] of [
  ["DB_CONNECT", "DB_UNREACHABLE"], ["DB_CONFIG", "DB_UNREACHABLE"], ["SCHEMA_EXISTS", "SCHEMA_EXISTS"], ["DB_PRIVILEGE", "DB_PRIVILEGE"],
  ["PLAN_CHANGED", "PLAN_DIGEST_MISMATCH"], ["SCHEMA_NOT_READY", "SCHEMA_NOT_INITIALIZED"], ["WIRE.SCHEMA_MISMATCH", "DEPLOYMENT_DIGEST_MISMATCH"],
  ["BAD_CONFIG", "CONFIG_INVALID"], ["SOMETHING_NEW", "UNCLASSIFIED"],
]) {
  test(`a failing engine command is reported as ${cause} (${engineCode}) without its message`, async t => {
    const f = await fixture(t);
    const secret = "postgres://operator:s3cr3t-pw@db.internal:5432/prod";
    const lines = JSON.stringify({ ok: false, code: engineCode, message: `connection to ${secret} failed` });
    await writeFile(join(f.root, "bin/aip"), `#!/bin/sh\necho 'leaked stdout ${secret}'\nprintf '%s\\n' '${lines}' >&2\nexit 1\n`);
    await f.resealEngine();
    const saved = { ...process.env };
    Object.assign(process.env, f.environment);
    try {
      const failure = await module.runDeployment({ root: f.root, action: "init", config: f.configPath }).then(() => assert.fail("must fail"), e => e);
      assert.equal(failure.code, "SERVICE_FAILED");
      assert.equal(failure.cause, cause);
      assert.equal(failure.engineCode, engineCode);
      assert.ok(failure.message.includes(`[${cause}]`), failure.message);
      assert.ok(!failure.message.includes("s3cr3t") && !failure.message.includes("db.internal") && !failure.message.includes("leaked"), failure.message);
    } finally {
      for (const key of Object.keys(process.env)) if (!(key in saved)) delete process.env[key];
      Object.assign(process.env, saved);
    }
  });
}

test("an engine failure without structured output is UNCLASSIFIED and carries no engine code", async t => {
  const f = await fixture(t);
  await writeFile(join(f.root, "bin/aip"), "#!/bin/sh\necho 'panic: password=hunter2' >&2\nexit 3\n");
  await f.resealEngine();
  const saved = { ...process.env };
  Object.assign(process.env, f.environment);
  try {
    const failure = await module.runDeployment({ root: f.root, action: "init", config: f.configPath }).then(() => assert.fail("must fail"), e => e);
    assert.equal(failure.code, "SERVICE_FAILED");
    assert.equal(failure.cause, "UNCLASSIFIED");
    assert.equal(failure.engineCode, undefined);
    assert.ok(!failure.message.includes("hunter2"));
  } finally {
    for (const key of Object.keys(process.env)) if (!(key in saved)) delete process.env[key];
    Object.assign(process.env, saved);
  }
});

for (const mutation of ["binary", "definition", "app-checksums", "contract", "untracked-app", "missing-binding"]) test(`package refuses inconsistent ${mutation} even after outer checksums are rebuilt`, async t => {
  const f = await fixture(t);
  if (mutation === "binary") await f.put("bin/aip", "other binary");
  if (mutation === "definition") await f.put("app/app.aip", "resource Other {}");
  if (mutation === "app-checksums") await f.put("APP_SHA256SUMS", "other");
  if (mutation === "contract") { f.contract.app.name = "other"; f.build.app.name = "other"; await f.put("APP_CONTRACT.json", f.contract); await f.put("BUILD.json", f.build); }
  if (mutation === "untracked-app") { f.files["app/extra.txt"] = "extra"; await f.put("app/extra.txt", "extra"); }
  if (mutation === "missing-binding") { delete f.files["bindings.ts"]; await rm(join(f.root, "bindings.ts")); }
  await f.seal();
  await assert.rejects(module.verifyPackage(f.root), { code: "PACKAGE_METADATA" });
});


for (const [label, mutate, code] of [
  ["string write flag", config => { config.workers.enable_writes = "false"; }, "WORKER_CONFIG"],
  ["missing worker directory", config => { delete config.workers.directory; }, "WORKER_CONFIG"],
  ["invalid worker executable", config => { config.workers.runtime_executable = {}; }, "WORKER_CONFIG"],
  ["newline schema", config => { config.schema += "\n"; }, "BAD_SCHEMA"],
  ["newline listen", config => { config.listen += "\n"; }, "BAD_LISTEN"],
]) test(`preflight refuses ${label} before starting a runtime`, async t => {
  const f = await fixture(t);
  mutate(f.config);
  await writeFile(f.configPath, JSON.stringify(f.config));
  await assert.rejects(module.prepareCommand({ root: f.root, action: "plan", config: f.configPath }, f.environment), { code });
});
test("operator config must be an object and digest must match exactly", async t => {
  const f = await fixture(t);
  await assert.rejects(module.prepareCommand({ root: f.root, action: "migrate", config: f.configPath, digest: "b".repeat(64) + "\n" }, f.environment), { code: "DIGEST_REQUIRED" });
  await writeFile(f.configPath, "null");
  await assert.rejects(module.prepareCommand({ root: f.root, action: "plan", config: f.configPath }, f.environment), { code: "BAD_CONFIG" });
});

for (const [file, label, mutate] of [
  ["BUILD.json", "null build", () => null],
  ["BUILD.json", "array build", () => []],
  ["BUILD.json", "invalid build app", f => ({ ...f.build, app: [] })],
  ["APP_CONTRACT.json", "null contract", () => null],
  ["APP_CONTRACT.json", "array contract", () => []],
  ["APP_CONTRACT.json", "array app", f => ({ ...f.contract, app: [] })],
  ["APP_CONTRACT.json", "array layout", f => ({ ...f.contract, packageLayout: [] })],
  ["APP_CONTRACT.json", "invalid definition type", f => ({ ...f.contract, app: { ...f.contract.app, definition: 123 } })],
  ["APP_CONTRACT.json", "null extensions", f => ({ ...f.contract, app: { ...f.contract.app, extensions: null } })],
  ["APP_CONTRACT.json", "invalid extension language", f => ({ ...f.contract, app: { ...f.contract.app, extensions: { ...f.contract.app.extensions, language: "other" } } })],
  ["APP_CONTRACT.json", "invalid worker write flag", f => ({ ...f.contract, app: { ...f.contract.app, extensions: { ...f.contract.app.extensions, enable_writes: "false" } } })],
  ["APP_CONTRACT.json", "empty entrypoints", f => ({ ...f.contract, app: { ...f.contract.app, extensions: { ...f.contract.app.extensions, entrypoints: [] } } })],
  ["APP_CONTRACT.json", "mismatched worker layout", f => ({ ...f.contract, packageLayout: { ...f.contract.packageLayout, extensions: "app/other" } })],
  ["APP_CONTRACT.json", "invalid config template", f => ({ ...f.contract, app: { ...f.contract.app, config_template: [] } })],
]) test(`resealed package rejects ${label} as structured metadata error`, async t => {
  const f = await fixture(t);
  const value = mutate(f);
  if (file === "APP_CONTRACT.json" && value && !Array.isArray(value) && value.app) {
    // Recompute the internal digest too: these cases must fail on object shape,
    // not merely on disagreement with a stale contract hash.
    const app = value.app;
    value.contractDigest = createHash("sha256").update(JSON.stringify({
      name: app.name, version: app.version, definition: app.definition,
      extensions: app.extensions, static_assets: app.static_assets,
      dependencies: app.dependencies, targets: app.targets, features: app.features,
      config_template: app.config_template, files: value.files,
    })).digest("hex");
    f.build.contract_digest = value.contractDigest;
    await f.put("BUILD.json", f.build);
  }
  await f.put(file, value);
  await f.seal();
  await assert.rejects(module.verifyPackage(f.root), { code: "PACKAGE_METADATA" });
});


test("checksum verification preserves a final filename with trailing spaces", async t => {
  const f = await fixture(t);
  f.files["extra.txt "] = "tracked";
  await f.put("extra.txt ", "tracked");
  await f.seal();
  assert.ok((await module.verifyPackage(f.root)).sums.has("extra.txt "));
});

test("probe rejects malformed endpoints and query or fragment before network", async () => {
  for (const endpoint of ["not a URL", "http://127.0.0.1:1/ready?private=1", "http://127.0.0.1:1/health#fragment"]) {
    await assert.rejects(module.probe(endpoint), { code: "BAD_ENDPOINT" });
  }
});

test("an inherited DB environment entry does not satisfy preflight", async t => {
  const f = await fixture(t);
  const env = Object.create(f.environment);
  await assert.rejects(module.prepareCommand({root:f.root, action:"plan", config:f.configPath}, env), {code:"ENV_MISSING"});
});

test("operator config rejects invalid UTF-8 and newline-bearing environment names", async t => {
  const f = await fixture(t);
  await writeFile(f.configPath, Buffer.concat([Buffer.from('{"label":"'), Buffer.from([0xff]), Buffer.from('"}')]));
  await assert.rejects(module.prepareCommand({root:f.root, action:"plan", config:f.configPath}, f.environment), {code:"BAD_JSON"});
  f.config.migrate_database_url_env += "\n";
  f.environment[f.config.migrate_database_url_env] = "fixture";
  await writeFile(f.configPath, JSON.stringify(f.config));
  await assert.rejects(module.prepareCommand({root:f.root, action:"plan", config:f.configPath}, f.environment), {code:"BAD_CONFIG"});
});

test("contract digest metadata must be a string, not a coercible array", async t => {
  const f = await fixture(t);
  f.contract.contractDigest = [f.contract.contractDigest];
  f.build.contract_digest = f.contract.contractDigest;
  await f.put("APP_CONTRACT.json", f.contract);
  await f.put("BUILD.json", f.build);
  await f.seal();
  await assert.rejects(module.verifyPackage(f.root), {code:"PACKAGE_METADATA"});
});

test("worker entrypoints must resolve inside the declared directory to inventoried files", async t => {
  const f = await fixture(t);
  const reseal = async entrypoint => {
    f.contract.app.extensions.entrypoints = [entrypoint];
    const app = f.contract.app;
    f.contract.contractDigest = createHash("sha256").update(JSON.stringify({
      name: app.name, version: app.version, definition: app.definition, extensions: app.extensions, files: f.contract.files,
    })).digest("hex");
    f.build.contract_digest = f.contract.contractDigest;
    await f.put("APP_CONTRACT.json", f.contract);
    await f.put("BUILD.json", f.build);
    await f.seal();
  };
  for (const entrypoint of ["missing.mjs", "../app.aip", "/event.mjs", "nested/../../app.aip"]) {
    await reseal(entrypoint);
    await assert.rejects(module.verifyPackage(f.root), {code:"PACKAGE_METADATA"});
  }
  await reseal("./event.mjs");
  assert.equal((await module.verifyPackage(f.root)).contract.app.extensions.entrypoints[0], "./event.mjs");
});

for (const [label, configSource] of [
  ["overwritten plaintext credential", f => '{"password":"PRIVATE_MARKER","passw\\u006frd":"",' + JSON.stringify(f.config).slice(1)],
  ["ambiguous schema", f => '{"schema":"public","sch\\u0065ma":"aip_fixture",' + JSON.stringify(Object.fromEntries(Object.entries(f.config).filter(([key]) => key !== "schema"))).slice(1)],
  ["ambiguous worker write grant", f => JSON.stringify(f.config).replace('"enable_writes":true', '"enable_writes":false,"enable_writ\\u0065s":true')],
]) test('operator config refuses duplicate decoded keys: ' + label, async t => {
  const f = await fixture(t);
  await writeFile(f.configPath, configSource(f));
  // Planning needs no runtime executable; a successful result would hand the
  // exact ambiguous raw file to the engine as its operational config.
  await assert.rejects(module.prepareCommand({ root: f.root, action: "plan", config: f.configPath }, f.environment),
    e => e.code === "BAD_JSON" && !e.message.includes("PRIVATE_MARKER"));
});

for (const [file, source] of [
  ["BUILD.json", f => '{"format":9,' + JSON.stringify(f.build).slice(1)],
  ["APP_CONTRACT.json", f => '{"contractDigest":"PRIVATE_MARKER",' + JSON.stringify(f.contract).slice(1)],
]) test('resealed package rejects duplicate decoded keys in ' + file, async t => {
  const f = await fixture(t);
  await f.put(file, source(f));
  await f.seal();
  await assert.rejects(module.verifyPackage(f.root), e => e.code === "BAD_JSON" && !e.message.includes("PRIVATE_MARKER"));
  const out = join(f.base, "duplicate-install");
  await assert.rejects(module.installPackage(f.root, out), { code: "BAD_JSON" });
  await assert.rejects(readFile(join(out, "BUILD.json")), { code: "ENOENT" });
});

test("operator and package JSON accept identical names in distinct objects and quoted punctuation", async t => {
  const f = await fixture(t);
  f.config.auth.example = [{ label: "한글🙂" }, { label: 'literal quote:"{}[]:' }];
  await writeFile(f.configPath, JSON.stringify(f.config));
  const prepared = await module.prepareCommand({ root: f.root, action: "plan", config: f.configPath }, f.environment);
  assert.deepEqual(prepared.args, ["service", "migrate", join(f.root, "app/app.aip"), "--config", f.configPath]);
  assert.equal((await module.verifyPackage(f.root)).contract.app.name, "fixture");
});

test("install verifies declared asset roots even when empty directories have no checksum entry", async t => {
  const f = await fixture(t);
  await mkdir(join(f.root,"app/empty"));
  f.contract.app.static_assets = [{mount:"/empty",path:"empty"},{mount:"/definition",path:"app.aip"},{mount:"/root",path:""}];
  f.contract.packageLayout.static = "app/";
  await f.put("app/aip.app.json",f.contract.app);
  f.contract.files.find(file=>file.role==="manifest").sha256 = createHash("sha256").update(await readFile(join(f.root,"app/aip.app.json"))).digest("hex");
  const app = f.contract.app;
  f.contract.contractDigest = createHash("sha256").update(JSON.stringify({
    name:app.name,version:app.version,definition:app.definition,extensions:app.extensions,
    static_assets:app.static_assets,dependencies:app.dependencies,targets:app.targets,features:app.features,
    config_template:app.config_template,files:f.contract.files
  })).digest("hex");
  f.build.contract_digest = f.contract.contractDigest;
  await f.put("APP_CONTRACT.json",f.contract);
  await f.put("BUILD.json",f.build);
  await f.put("APP_SHA256SUMS",f.contract.files.map(file=>file.sha256+"  app/"+file.path).join("\n")+"\n");
  await f.seal();
  const out = join(f.base,"installed-assets");
  await module.installPackage(f.root,out);
  const {stat}=await import("node:fs/promises");
  assert.equal((await stat(join(out,"app/empty"))).isDirectory(),true);
  assert.equal((await module.verifyPackage(out)).contract.app.static_assets.length,3);
  await rm(join(f.root,"app/empty"),{recursive:true});
  await assert.rejects(module.verifyPackage(f.root),e=>e.code==="PACKAGE_METADATA");
  const rejected = join(f.base,"rejected-assets");
  await assert.rejects(module.installPackage(f.root,rejected),e=>e.code==="PACKAGE_METADATA");
  await assert.rejects(stat(rejected),{code:"ENOENT"});
});

async function resealBuildSelection(f) {
  const app = f.contract.app;
  await f.put("app/aip.app.json", app);
  f.contract.files.find(file => file.role === "manifest").sha256 = createHash("sha256").update(await readFile(join(f.root, "app/aip.app.json"))).digest("hex");
  f.contract.contractDigest = createHash("sha256").update(JSON.stringify({
    name:app.name,version:app.version,definition:app.definition,extensions:app.extensions,
    static_assets:app.static_assets,dependencies:app.dependencies,targets:app.targets,features:app.features,
    config_template:app.config_template,files:f.contract.files
  })).digest("hex");
  f.build.app = {name:app.name,version:app.version};
  f.build.contract_digest = f.contract.contractDigest;
  await f.put("APP_CONTRACT.json",f.contract);
  await f.put("BUILD.json",f.build);
  await f.put("APP_SHA256SUMS",f.contract.files.map(file=>file.sha256+"  app/"+file.path).join("\n")+"\n");
  await f.seal();
}

test("build selection agrees with normalized feature declarations and target", async t => {
  const f = await fixture(t);
  f.contract.app.features = ["mysql","external-brokers","mysql"];
  f.contract.app.targets = [f.build.target];
  f.contract.app.version = "1.0.0-rc.1+build.001";
  f.build.features = ["external-brokers","mysql"];
  await resealBuildSelection(f);
  assert.deepEqual((await module.verifyPackage(f.root)).build.features,["external-brokers","mysql"]);
});

test("resealed packages refuse inconsistent build selection and invalid app identity", async t => {
  for (const patch of [
    f=>{f.contract.app.name="bad name";},
    f=>{f.contract.app.version="1.0.0-01";},
    f=>{f.contract.app.targets=["other"];},
    f=>{f.contract.app.targets="bad";},
    f=>{f.contract.app.features=["mysql"];f.build.features=[];},
    f=>{f.contract.app.features=["mysql"];f.build.features=["mysql","mysql"];},
    f=>{f.contract.app.features=["mysql","external-brokers"];f.build.features=["mysql","external-brokers"];},
    f=>{f.contract.app.features=["mysql"];f.build.features=["external-brokers"];},
    f=>{delete f.build.features;},
    f=>{f.contract.app.features=[1];},
  ]) {
    const f = await fixture(t);
    patch(f);
    await resealBuildSelection(f);
    await assert.rejects(module.verifyPackage(f.root),e=>e.code==="PACKAGE_METADATA");
  }
});

async function addTrackedDependency(f, path, content, role = "dependency") {
  await f.put("app/" + path, content);
  f.files["app/" + path] = content;
  f.contract.files.push({path, role, sha256:createHash("sha256").update(await readFile(join(f.root,"app",path))).digest("hex")});
}

test("declared dependency inputs survive relocation even when their tracked role overlaps extensions", async t => {
  const f = await fixture(t);
  await addTrackedDependency(f,"workers/package.json","{}","extension");
  await addTrackedDependency(f,"workers/package-lock.json","{}","extension");
  await addTrackedDependency(f,"requirements.txt","sample==1.0.0");
  f.contract.app.dependencies = {node:{package_json:"workers/package.json",lockfile:"workers/package-lock.json"},python:{requirements:"requirements.txt"}};
  await resealBuildSelection(f);
  const out = join(f.base,"with-dependencies");
  await module.installPackage(f.root,out);
  assert.equal(await readFile(join(out,"app/requirements.txt"),"utf8"),"sample==1.0.0");
  assert.deepEqual((await module.verifyPackage(out)).contract.app.dependencies,f.contract.app.dependencies);
});

test("resealed inconsistent dependency declarations are rejected before installation", async t => {
  for (const dependencies of [
    null, [], {ruby:{}}, {node:null}, {node:{}},
    {node:{package_json:"app.aip",lockfile:"app.aip"}},
    {node:{package_json:"package.json",lockfile:"package-lock.json"}},
    {node:{package_json:"workers/package.json",lockfile:"package-lock.json"}},
    {python:{}}, {python:{requirements:null}}, {python:{requirements:"missing.txt"}},
    {python:{lockfile:"missing.txt"}}, {python:{requirements:"app.aip",other:"app.aip"}},
  ]) {
    const f = await fixture(t);
    await addTrackedDependency(f,"workers/package.json","{}");
    await addTrackedDependency(f,"package-lock.json","{}");
    f.contract.app.dependencies = dependencies;
    await resealBuildSelection(f);
    await assert.rejects(module.verifyPackage(f.root),e=>e.code==="PACKAGE_METADATA");
    const out = join(f.base,"refused-dependencies");
    await assert.rejects(module.installPackage(f.root,out),e=>e.code==="PACKAGE_METADATA");
    await assert.rejects(readFile(join(out,"BUILD.json")),{code:"ENOENT"});
  }
});

test("invalid deployment arguments are diagnosed before reading a package", async t => {
  const f = await fixture(t);
  const root = join(f.base,"missing-package");
  for (const [options,code] of [
    [{action:"unknown"},"BAD_ARGS"],
    [{action:"check",config:"ignored.json"},"BAD_ARGS"],
    [{action:"check",digest:"a".repeat(64)},"BAD_ARGS"],
    [{action:"health",migration:"ignored.json"},"BAD_ARGS"],
    [{action:"plan"},"CONFIG_REQUIRED"],
    [{action:"plan",config:"config",migration:""},"BAD_ARGS"],
    [{action:"plan",config:"config",migration:null},"BAD_ARGS"],
    [{action:"migrate",config:"config"},"DIGEST_REQUIRED"],
    [{action:"migrate",config:"config",digest:"a".repeat(64)+"\n"},"DIGEST_REQUIRED"],
  ]) await assert.rejects(module.prepareCommand({root,...options}),e=>e.code===code);
  await assert.rejects(module.prepareCommand({root,action:"check"}),{code:"ENOENT"});
});

test("valid deployment actions preserve exact engine arguments after early admission", async t => {
  const f = await fixture(t);
  const migration = join(f.base,"migration.json");
  await writeFile(migration,"{}");
  const definition = join(f.root,"app/app.aip");
  assert.deepEqual((await module.prepareCommand({root:f.root,action:"check"},f.environment)).args,["service","check",definition]);
  assert.equal((await module.prepareCommand({root:f.root,action:"health",config:f.configPath},f.environment)).endpoint,"http://127.0.0.1:23199/health");
  assert.deepEqual((await module.prepareCommand({root:f.root,action:"plan",config:f.configPath,migration},f.environment)).args,["service","migrate",definition,"--config",f.configPath,"--migration",migration]);
  assert.deepEqual((await module.prepareCommand({root:f.root,action:"migrate",config:f.configPath,migration,digest:"b".repeat(64)},f.environment)).args,["service","migrate",definition,"--config",f.configPath,"--migration",migration,"--apply","b".repeat(64)]);
});

for (const wire of [null, false, 42, [], {}, "SAFE", "legacy", " safe "]) test(`external deployment rejects invalid existing ID wire ${JSON.stringify(wire)}`, async t => {
  const f = await fixture(t, { withExtensions: false });
  await writeFile(f.configPath, JSON.stringify({ ...f.config, wire }));
  for (const action of ["preflight","init","plan","migrate","serve"]) {
    const args = { root:f.root, action, config:f.configPath, ...(action==="migrate"?{digest:"b".repeat(64)}:{}) };
    await assert.rejects(module.prepareCommand(args,f.environment), {code:"BAD_CONFIG"});
  }
  // Health and readiness only probe their loopback endpoint, not service config admission.
  assert.equal((await module.prepareCommand({root:f.root,action:"health",config:f.configPath},f.environment)).endpoint,"http://127.0.0.1:23199/health");
});
for (const wire of [undefined,"decimal","safe"]) test(`external deployment retains valid existing ID wire ${String(wire)}`, async t => {
  const f = await fixture(t,{withExtensions:false});
  await writeFile(f.configPath,JSON.stringify({...f.config,...(wire===undefined?{}:{wire})}));
  const preflight=await module.prepareCommand({root:f.root,action:"preflight",config:f.configPath},f.environment);
  assert.deepEqual(preflight.args,["service","check",join(f.root,"app/app.aip")]);
  for(const action of ["init","plan","migrate","serve"]){
    const args={root:f.root,action,config:f.configPath,...(action==="migrate"?{digest:"b".repeat(64)}:{})};
    const prepared=await module.prepareCommand(args,f.environment);
    assert.equal(prepared.args[prepared.args.indexOf("--config")+1],f.configPath);
  }
});

test("external deployment CLI refuses invalid wire before invoking packaged engine",async t=>{
  const f=await fixture(t,{withExtensions:false});
  const marker=join(f.base,"engine-called");
  await f.put("bin/aip",`#!/bin/sh\nprintf called > "${marker}"\nprintf '{"ok":true}\\n'\n`);
  await chmod(join(f.root,"bin/aip"),0o755);
  await f.resealEngine();
  const script=new URL("../tools/app-deploy.mjs",import.meta.url);
  const invoke=()=>spawnSync(process.execPath,[script.pathname,"preflight","--package",f.root,"--config",f.configPath],{cwd:f.base,env:f.environment,encoding:"utf8",timeout:10000});
  await writeFile(f.configPath,JSON.stringify({...f.config,wire:"legacy"}));
  const bad=invoke();assert.equal(bad.status,1,bad.stdout+bad.stderr);assert.equal(JSON.parse(bad.stderr).code,"BAD_CONFIG");
  await assert.rejects(readFile(marker),{code:"ENOENT"});
  await writeFile(f.configPath,JSON.stringify({...f.config,wire:"safe"}));
  const good=invoke();assert.equal(good.status,0,good.stdout+good.stderr);assert.equal(JSON.parse(good.stdout).ok,true);assert.equal(await readFile(marker,"utf8"),"called");
});

// Match the already-defined explicit adapter setting grammar; actual adapter
// availability, environment selection and DB scheme remain engine decisions.
for (const adapter of ["", " ", "postgresql", "sqlite", "\uFEFFpostgres", 1, true, [], {}]) test(`external deployment rejects invalid explicit adapter ${JSON.stringify(adapter)}`,async t=>{
  const f=await fixture(t,{withExtensions:false});
  await writeFile(f.configPath,JSON.stringify({...f.config,database_adapter:adapter}));
  for(const action of ["preflight","init","plan","migrate","serve"]){
    const args={root:f.root,action,config:f.configPath,...(action==="migrate"?{digest:"b".repeat(64)}:{})};
    await assert.rejects(module.prepareCommand(args,f.environment),{code:"BAD_CONFIG"});
  }
  assert.equal((await module.prepareCommand({root:f.root,action:"health",config:f.configPath},f.environment)).endpoint,"http://127.0.0.1:23199/health");
});
for (const adapter of [undefined,null,"postgres","mysql","mariadb"," POSTGRES\u0085","\u00A0MySQL\t"]) test(`external deployment retains explicit adapter spelling ${JSON.stringify(adapter)}`,async t=>{
  const f=await fixture(t,{withExtensions:false});
  await writeFile(f.configPath,JSON.stringify({...f.config,...(adapter===undefined?{}:{database_adapter:adapter})}));
  const preflight=await module.prepareCommand({root:f.root,action:"preflight",config:f.configPath},f.environment);
  assert.deepEqual(preflight.args,["service","check",join(f.root,"app/app.aip")]);
  for(const action of ["init","plan","migrate","serve"]){
    const args={root:f.root,action,config:f.configPath,...(action==="migrate"?{digest:"b".repeat(64)}:{})};
    const prepared=await module.prepareCommand(args,f.environment);
    assert.equal(prepared.args[prepared.args.indexOf("--config")+1],f.configPath);
  }
});

test("external deployment CLI rejects invalid adapter before packaged engine",async t=>{
  const f=await fixture(t,{withExtensions:false});
  const marker=join(f.base,"engine-called");
  await f.put("bin/aip",`#!/bin/sh\nprintf called > "${marker}"\nprintf '{"ok":true}\\n'\n`);
  await chmod(join(f.root,"bin/aip"),0o755);
  await f.resealEngine();
  const script=new URL("../tools/app-deploy.mjs",import.meta.url);
  const invoke=()=>spawnSync(process.execPath,[script.pathname,"preflight","--package",f.root,"--config",f.configPath],{cwd:f.base,env:f.environment,encoding:"utf8",timeout:10000});
  await writeFile(f.configPath,JSON.stringify({...f.config,database_adapter:"sqlite"}));
  const bad=invoke();assert.equal(bad.status,1,bad.stdout+bad.stderr);assert.equal(JSON.parse(bad.stderr).code,"BAD_CONFIG");
  await assert.rejects(readFile(marker),{code:"ENOENT"});
  await writeFile(f.configPath,JSON.stringify({...f.config,database_adapter:" POSTGRES "}));
  const good=invoke();assert.equal(good.status,0,good.stdout+good.stderr);assert.equal(JSON.parse(good.stdout).ok,true);assert.equal(await readFile(marker,"utf8"),"called");
});
