import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import * as packager from "../tools/app-package.mjs";
import { FORMAL_ARTIFACT_SOURCE_FILES, HISTORICAL_COMPATIBILITY_SOURCE_DIRS } from "../tools/embedded-inputs.mjs";
import { npmTarballName, releaseConfig, workspaceVersion } from "../tools/version.mjs";

// These exact workspace resolver inputs are independently pinned by the
// actual locked metadata proof; do not derive the regression solely from the registry.
const CARGO_RESOLUTION_SOURCE_INPUTS = Object.freeze([
  "crates/aip-test-support/Cargo.toml",
  "crates/aip-test-support/build.rs",
  "crates/aip-test-support/src/lib.rs"
]);

function fixture(t, overrides = {}, options = {}) {
  const base = mkdtempSync(join(tmpdir(), "aip-app-package-test-"));
  t.after(() => rmSync(base, { recursive: true, force: true }));
  const root = join(base, "engine");
  const app = join(base, "input");
  const out = join(base, "bundle");
  const put = (path, text) => { mkdirSync(dirname(path), { recursive: true }); writeFileSync(path, text); };
  put(join(root, "Cargo.toml"), '[workspace]\n');
  put(join(root, "Cargo.lock"), 'version = 4\n');
  put(join(root, "crates/aip-cli/Cargo.toml"), '[features]\ndefault = []\nmysql = []\nexternal-brokers = []\npoc-runtime = []\n');
  put(join(root, "crates/aip-cli/src/main.rs"), 'fn main() {}\n');
  put(join(root, "product/tools/app-deploy.mjs"), readFileSync(new URL("../tools/app-deploy.mjs", import.meta.url), "utf8"));
  for (const name of ["Dockerfile", "dockerignore", "compose.yaml", "aip-app.service"]) put(join(root, "product/deploy", name), readFileSync(new URL(`../deploy/${name}`, import.meta.url), "utf8"));
  for (const name of new Set([...FORMAL_ARTIFACT_SOURCE_FILES, ...CARGO_RESOLUTION_SOURCE_INPUTS])) put(join(root, name), readFileSync(new URL("../../" + name, import.meta.url)));
  put(join(app, "defs/service.aip"), 'resource Member { fields { id: Id } }\nactor Member\n');
  put(join(app, "workers/main.mjs"), 'export { value } from "./helper.mjs";\n');
  put(join(app, "workers/helper.mjs"), 'export const value = 1;\n');
  put(join(app, "public/index.html"), '<h1>Application</h1>\n');
  put(join(app, "package.json"), '{"name":"app-worker","version":"1.0.0"}\n');
  put(join(app, "package-lock.json"), '{"name":"app-worker","lockfileVersion":3,"packages":{}}\n');
  const manifest = {
    name: "app-one", version: "1.2.3", definition: "defs/service.aip",
    extensions: { directory: "workers", language: "node", entrypoints: ["main.mjs"] },
    static_assets: [{ mount: "/", path: "public" }],
    dependencies: { node: { package_json: "package.json", lockfile: "package-lock.json" } },
    ...overrides,
  };
  put(join(app, "aip.app.json"), JSON.stringify(manifest));
  const commands = [];
  const run = (program, args, stage) => {
    commands.push({ program, args, stage });
    if (program === "rustc") return 'rustc 1.94.0\nhost: aarch64-apple-darwin\n';
    if (program === "git") return args[0] === "rev-parse" ? 'abcdef0123456789\n' : '';
    if (program === "cargo") {
      put(join(root, "target/release/aip"), '#!/bin/sh\nexit 0\n');
      chmodSync(join(root, "target/release/aip"), 0o755);
      return '';
    }
    if (stage === "sdk-build") {
      const sdk = args[args.indexOf("--out") + 1];
      put(join(sdk, "package.json"), JSON.stringify({ name: releaseConfig().npmPackage, version: workspaceVersion(), type: "module" }));
      put(join(sdk, "index.js"), 'export const AipClient = class {};\n');
      return '';
    }
    if (stage === "sdk-pack") {
      const result = spawnSync(program, args, { cwd: root, encoding: "utf8" });
      assert.equal(result.status, 0, result.stderr);
      return result.stdout;
    }
    if (stage === "bindings") { put(args[args.indexOf("--out") + 1], 'import { AipClient } from "@aip/sdk";\n'); return ''; }
    if (stage === "engine-version") return `aip ${workspaceVersion()}\n`;
    if (stage === "definition-check") return options.checkOutput ?? '{"ok":true,"workers":{"required":false,"extensions":[]}}\n';
    throw new Error(`unexpected command ${program} ${stage}`);
  };
  return { base, root, app, out, put, manifest, commands, run };
}

async function build(f, run = f.run) {
  assert.equal(typeof packager.packageApplication, "function", "the application packaging entrypoint must exist");
  return packager.packageApplication({ manifest: f.app, out: f.out, profile: "release" }, { root: f.root, run });
}

function verifySums(base, name) {
  const lines = readFileSync(join(base, name), "utf8").trim().split("\n");
  assert.ok(lines.length > 0);
  for (const line of lines) {
    const [digest, path] = line.split("  ");
    assert.equal(createHash("sha256").update(readFileSync(join(base, path))).digest("hex"), digest, path);
  }
}

test("two distinct applications remain self-contained after removing their inputs", async (t) => {
  for (const overrides of [{}, { name: "app-two", extensions: undefined, dependencies: undefined, features: ["mysql"] }]) {
    const f = fixture(t, overrides);
    const result = await build(f);
    assert.equal(result.ok, true);
    const metadata = JSON.parse(readFileSync(join(f.out, "BUILD.json")));
    assert.equal(metadata.app.name, f.manifest.name);
    assert.equal(metadata.target, "aarch64-apple-darwin");
    assert.equal(metadata.profile, "release");
    assert.deepEqual(metadata.features, overrides.features ?? []);
    assert.match(metadata.engine_version, new RegExp(workspaceVersion().replaceAll(".", "\\.")));
    assert.ok(f.commands.some(c => c.program === "cargo" && c.args.includes("--locked") && c.args.includes("--release")));
    assert.ok(f.commands.some(c => c.stage === "definition-check"));
    assert.ok(f.commands.some(c => c.stage === "bindings"));
    if (f.manifest.extensions) assert.equal(readFileSync(join(f.out, "app/workers/helper.mjs"), "utf8"), 'export const value = 1;\n');
    const contract = JSON.parse(readFileSync(join(f.out, "APP_CONTRACT.json")));
    assert.equal(existsSync(join(f.out, contract.packageLayout.definition)), true);
    assert.equal(existsSync(join(f.out, contract.packageLayout.manifest)), true);
    assert.equal(readFileSync(join(f.out, "tools/app-deploy.mjs"), "utf8"), readFileSync(new URL("../tools/app-deploy.mjs", import.meta.url), "utf8"));
    assert.equal(readFileSync(join(f.out, "deploy/Dockerfile"), "utf8"), readFileSync(new URL("../deploy/Dockerfile", import.meta.url), "utf8"));
    assert.equal(existsSync(join(f.out, ".dockerignore")), true);
    const serialized = readFileSync(join(f.out, "BUILD.json"), "utf8") + readFileSync(join(f.out, "APP_CONTRACT.json"), "utf8");
    assert.ok(!serialized.includes(f.base), "metadata must not depend on the input checkout");
    rmSync(f.app, { recursive: true });
    rmSync(f.root, { recursive: true });
    verifySums(f.out, "SHA256SUMS");
    verifySums(f.out, "APP_SHA256SUMS");
    assert.equal(readFileSync(join(f.out, "app/defs/service.aip"), "utf8"), 'resource Member { fields { id: Id } }\nactor Member\n');
  }
});

for (const [title, overrides, code] of [
  ["unsupported feature", { features: ["does-not-exist"] }, "UNSUPPORTED_FEATURE"],
  ["foreign target", { targets: ["x86_64-pc-windows-msvc"] }, "TARGET_MISMATCH"],
  ["node dependency without lock", { dependencies: { node: { package_json: "package.json" } } }, "DEPENDENCY_UNLOCKED"],
]) {
  test(`rejects ${title} before building or creating output`, async (t) => {
    const f = fixture(t, overrides);
    await assert.rejects(build(f), e => e.code === code);
    assert.equal(existsSync(f.out), false);
    assert.equal(f.commands.some(c => c.program === "cargo"), false);
  });
}

for (const kind of ["directory", "file", "symlink"]) {
  test(`preserves existing ${kind} output before building`, async (t) => {
    const f = fixture(t);
    f.put(join(f.base, "marker"), "keep");
    if (kind === "directory") f.put(join(f.out, "marker"), "keep");
    if (kind === "file") f.put(f.out, "keep");
    if (kind === "symlink") symlinkSync(join(f.base, "marker"), f.out);
    await assert.rejects(build(f), e => e.code === "OUTPUT_EXISTS");
    assert.equal(readFileSync(kind === "directory" ? join(f.out, "marker") : f.out, "utf8"), "keep");
    assert.equal(f.commands.some(c => c.program === "cargo"), false);
  });
}

test("rejects output nested inside the app without creating files", async (t) => {
  const f = fixture(t);
  f.out = join(f.app, "public/bundle");
  await assert.rejects(build(f), e => e.code === "OUTPUT_IN_APP");
  assert.equal(existsSync(f.out), false);
});

for (const mutation of ["app", "engine", "binary", "embedded-definition", "embedded-node", "embedded-python", "deploy-template", "release-config", "sdk-readme", "license"]) {
  test(`detects concurrent ${mutation} mutation and removes incomplete output`, async (t) => {
    const f = fixture(t);
    const newInputs = {"embedded-node":"product/examples/default-starter/extensions/event.mjs", "embedded-python":"product/examples/default-starter/extensions/event.py", "release-config":"product/release.config.json", "sdk-readme":"product/sdk/README.md", license:"LICENSE"};
    if (newInputs[mutation] && !mutation.startsWith("embedded-")) f.put(join(f.root, newInputs[mutation]), "original\n");
    const run = (program, args, stage) => {
      const result = f.run(program, args, stage);
      if (stage === "sdk-build") f.put(join(mutation === "app" ? f.app : f.root,
        mutation === "app" ? "workers/helper.mjs" : mutation === "engine" ? "crates/aip-cli/src/main.rs" : mutation === "embedded-definition" ? "product/examples/default-starter/app.aip" : mutation === "deploy-template" ? "product/deploy/Dockerfile" : newInputs[mutation] ?? "target/release/aip"), "changed\n");
      return result;
    };
    await assert.rejects(build(f, run), e => e.code === "SOURCE_CHANGED");
    assert.equal(existsSync(f.out), false);
  });
}

test("app provenance records every formal artifact and the sole registry byte for byte", async t => {
  const f = fixture(t);
  assert.equal((await build(f)).ok, true);
  const source = readFileSync(join(f.out, "SOURCE_SHA256SUMS"), "utf8");
  for (const name of new Set([...FORMAL_ARTIFACT_SOURCE_FILES, ...CARGO_RESOLUTION_SOURCE_INPUTS])) {
    const digest = createHash("sha256").update(readFileSync(join(f.root, name))).digest("hex");
    assert.ok(source.includes(digest + "  " + name + "\n"), name);
  }
});

for (const config of [".cargo/config", ".cargo/config.toml"]) {
  test("app provenance includes " + config, async t => {
    const f = fixture(t);
    const value = "[build]\n";
    f.put(join(f.root, config), value);
    assert.equal((await build(f)).ok, true);
    const source = readFileSync(join(f.out, "SOURCE_SHA256SUMS"), "utf8");
    assert.ok(source.includes(createHash("sha256").update(value).digest("hex") + "  " + config + "\n"));
  });
  test("app packaging refuses a changed " + config, async t => {
    const f = fixture(t);
    f.put(join(f.root, config), "[build]\n");
    const run = (program, args, stage) => {
      const result = f.run(program, args, stage);
      if (stage === "sdk-build") f.put(join(f.root, config), "[build]\n# changed\n");
      return result;
    };
    await assert.rejects(build(f, run), e => e.code === "SOURCE_CHANGED" && e.stage === "source-manifest");
    assert.equal(existsSync(f.out), false);
  });
}

for (const name of new Set([...FORMAL_ARTIFACT_SOURCE_FILES, ...CARGO_RESOLUTION_SOURCE_INPUTS])) {
  test(`app package rejects missing formal artifact ${name} before engine build`, async t => {
    const f = fixture(t);
    rmSync(join(f.root, name));
    await assert.rejects(build(f), e => e.code === "SOURCE_MISSING" && e.stage === "source-manifest" && e.message.includes(name));
    assert.equal(f.commands.some(c => c.program === "cargo"), false);
    assert.equal(existsSync(f.out), false);
  });

  test(`app package rejects changed formal artifact ${name} during SDK build`, async t => {
    const f = fixture(t);
    const run = (program, args, stage) => {
      const result = f.run(program, args, stage);
      if (stage === "sdk-build") f.put(join(f.root, name), "changed\n");
      return result;
    };
    await assert.rejects(build(f, run), e => e.code === "SOURCE_CHANGED" && e.stage === "source-manifest");
    assert.equal(existsSync(f.out), false);
  });
}

for (const name of ["engine/aip-read/src/schema_catalog_v1.sql", "engine/aip-worker/src/bootstrap.rs", "product/tools/embedded-inputs.mjs", ...CARGO_RESOLUTION_SOURCE_INPUTS]) {
  test(`app package rejects removal of formal artifact ${name} during SDK build`, async t => {
    const f = fixture(t);
    const run = (program, args, stage) => {
      const result = f.run(program, args, stage);
      if (stage === "sdk-build") rmSync(join(f.root, name));
      return result;
    };
    await assert.rejects(build(f, run), e => e.code === "SOURCE_CHANGED" && e.stage === "source-manifest");
    assert.equal(existsSync(f.out), false);
  });
}

test("a failed build preserves the input and removes only its owned output", async (t) => {
  const f = fixture(t);
  await assert.rejects(build(f, (program, args, stage) => {
    if (program === "cargo") throw Object.assign(new Error("failed build"), { code: "COMMAND_FAILED", stage });
    return f.run(program, args, stage);
  }), e => e.code === "COMMAND_FAILED");
  assert.equal(existsSync(f.out), false);
  assert.equal(existsSync(join(f.app, "aip.app.json")), true);
});

test("extension helper secrets cannot enter the bundle", async (t) => {
  const f = fixture(t);
  f.put(join(f.app, "workers/.env"), "SECRET=do-not-package\n");
  await assert.rejects(build(f), e => e.code === "DISALLOWED_FILE");
  assert.equal(existsSync(f.out), false);
});

for (const [title, mutate, code] of [
  ["lockfile drift", f => f.put(join(f.app, "package.json"), '{"dependencies":{"missing":"1.0.0"}}'), "DEPENDENCY_UNLOCKED"],
  ["local dependencies", f => { f.put(join(f.app, "package.json"), '{"dependencies":{"local":"file:../local"}}'); f.put(join(f.app, "package-lock.json"), '{"lockfileVersion":3,"packages":{"":{"dependencies":{"local":"file:../local"}}}}'); }, "DEPENDENCY_LOCAL_PATH"],
  ["private key body", f => f.put(join(f.app, "workers/helper.mjs"), '-----BEGIN PRIVATE KEY-----\nfixture\n'), "CREDENTIAL_LEAK"],
  ["helper symlink escape", f => { rmSync(join(f.app, "workers/helper.mjs")); f.put(join(f.base, "outside.mjs"), 'private input'); symlinkSync(join(f.base, "outside.mjs"), join(f.app, "workers/helper.mjs")); }, "SYMLINK_ESCAPES_APP"],
]) {
  test(`rejects ${title} and cleans up`, async (t) => {
    const f = fixture(t);
    mutate(f);
    await assert.rejects(build(f), e => e.code === code);
    assert.equal(existsSync(f.out), false);
  });
}

test("unlocked Python requirements are rejected", async (t) => {
  const f = fixture(t, { dependencies: { python: { requirements: "requirements.txt" } } });
  f.put(join(f.app, "requirements.txt"), "requests>=2\n");
  await assert.rejects(build(f), e => e.code === "DEPENDENCY_UNLOCKED");
  assert.equal(f.commands.some(c => c.program === "cargo"), false);
});

test("a missing app manifest retains its structured validation error", async (t) => {
  const f = fixture(t);
  f.app = join(f.base, "missing-input");
  await assert.rejects(build(f), e => e.code === "MANIFEST_MISSING");
  assert.equal(existsSync(f.out), false);
});

const workersRequired = (module = "main.helper") => JSON.stringify({ ok: true, workers: { required: true, extensions: [{ name: "Order.place", kind: "write", implementation: module }] } });

test("a definition with worker extensions and a manifest without extensions fails at packaging", async (t) => {
  const f = fixture(t, { extensions: undefined, dependencies: undefined }, { checkOutput: workersRequired() });
  await assert.rejects(build(f), e => e.code === "EXTENSIONS_MISSING" && e.stage === "definition-check" && e.message.includes("Order.place"));
  assert.equal(existsSync(f.out), false, "an incomplete package must not be left behind");
});

test("a worker extension whose module file is not in the manifest extensions directory fails at packaging", async (t) => {
  const f = fixture(t, {}, { checkOutput: workersRequired("missing.run") });
  await assert.rejects(build(f), e => e.code === "EXTENSION_FILE_MISSING" && e.message.includes("missing.mjs"));
  assert.equal(existsSync(f.out), false);
});

test("worker extensions that match the manifest package, and config.example.json carries a workers block", async (t) => {
  const f = fixture(t, { extensions: { directory: "workers", language: "node", entrypoints: ["main.mjs"], enable_writes: true } }, { checkOutput: workersRequired("main.run") });
  assert.equal((await build(f)).ok, true);
  const config = JSON.parse(readFileSync(join(f.out, "config.example.json"), "utf8"));
  assert.deepEqual(config.workers, { directory: "./app/workers", language: "node", enable_writes: true, isolation: "auto" });
});

// plan-docs/hardening-1.0/diagnostics-contract.md 5.4절 소비자 규칙: `aip service check`의 성공 출력을 읽지 못하면 검증을 건너뛰지 않고 실패한다(fail-closed).
// 예전에는 JSON 파싱 실패가 조용히 return이라 확장 누락이 운영자의 preflight까지 넘어갔다.
for (const [label, checkOutput] of [
  ["empty output", ""],
  ["text before the JSON", `warning: something\n${workersRequired()}`],
  ["truncated JSON", workersRequired().slice(0, 40)],
  ["a JSON array", "[]"],
  ["JSON without a workers object", "{}"],
  ["workers without required", '{"ok":true,"workers":{"extensions":[]}}'],
  ["nonboolean required", '{"ok":true,"workers":{"required":"false","extensions":[]}}'],
  ["inconsistent workers list", '{"ok":true,"workers":{"required":false,"extensions":[{"name":"x","kind":"read","implementation":"main.run"}]}}'],
  ["malformed worker descriptor", '{"ok":true,"workers":{"required":true,"extensions":[null]}}'],
  ["unknown worker kind", '{"ok":true,"workers":{"required":true,"extensions":[{"name":"x","kind":"unknown","implementation":"main.run"}]}}'],
  ["empty module", workersRequired(".run")],
  ["empty export", workersRequired("main.")],
  ["extra export segment", workersRequired("main.run.extra")],
  ["duplicate decoded success key", workersRequired().replace('"ok":true','"ok":false,"o\\u006b":true')],
  ["duplicate required key", workersRequired().replace('"required":true','"required":false,"required":true')],
  ["duplicate implementation key", workersRequired().replace('"implementation":"main.helper"','"implementation":"missing.run","implement\\u0061tion":"main.helper"')],
  ["duplicate worker name", JSON.stringify({ok:true,workers:{required:true,extensions:[{name:"x",kind:"read",implementation:"main.run"},{name:"x",kind:"write",implementation:"main.run"}]}})],
  ["non-success check", '{"ok":false,"workers":{"required":false,"extensions":[]}}'],
]) {
  test(`an unreadable definition check result stops packaging instead of skipping the worker check (${label})`, async (t) => {
    const f = fixture(t, { extensions: undefined, dependencies: undefined }, { checkOutput });
    await assert.rejects(build(f), e => e.code === "CHECK_OUTPUT_INVALID" && e.stage === "definition-check");
    assert.equal(existsSync(f.out), false, "an unchecked package must not be left behind");
  });
}

test("read and job declarations may share a packaged worker module without granting write extensions", async t => {
  const checkOutput = JSON.stringify({ok:true,workers:{required:true,extensions:[
    {name:"inspect",kind:"read",implementation:"main.inspect"},
    {name:"collect",kind:"job",implementation:"main.collect"},
    {name:"Item.inspect",kind:"read",implementation:"helper.inspect"},
  ]}});
  const f = fixture(t, {}, {checkOutput});
  assert.equal((await build(f)).ok, true);
  assert.equal(JSON.parse(readFileSync(join(f.out,"config.example.json"),"utf8")).workers.enable_writes, false);
});


const streamWorker = (implementation = "measurements.emit") =>
  ({ name: "sampleSeries", kind: "stream", implementation });
const workerReport = (...extensions) =>
  JSON.stringify({ ok: true, workers: { required: extensions.length > 0, extensions } });

for (const language of ["node", "python"]) {
  test(`a declared ${language} stream packages its worker and helpers without a write grant`, async t => {
    const ext = language === "node" ? "mjs" : "py";
    const entry = `measurements.${ext}`;
    const helper = `format_value.${ext}`;
    const f = fixture(t, {
      name: `calibration-stream-${language}`, dependencies: undefined,
      extensions: { directory: "workers", language, entrypoints: [entry] },
    }, { checkOutput: workerReport(streamWorker()) });
    const definition = `actor principal
operation stream sampleSeries {
  input { value: Int(0..100) }
  chunk { sample: Int(0..100) }
  output { count: Int(0..1) }
  allow actor != null
  effect none
  deadline 2s
  maxChunks 1
  maxBytes 1024
  implementation "measurements.emit"
}
`;
    const implementation = language === "node"
      ? 'import { normalize } from "./format_value.mjs";\nexport async function emit(input, ctx) { await ctx.stream.emit({sample:normalize(input.value)}); return {count:1}; }\n'
      : 'from format_value import normalize\nasync def emit(input, ctx):\n    await ctx.stream.emit({"sample": normalize(input["value"])})\n    return {"count": 1}\n';
    const helperText = language === "node" ? 'export const normalize = value => value;\n' : 'def normalize(value):\n    return value\n';
    f.put(join(f.app, f.manifest.definition), definition);
    rmSync(join(f.app, "workers/main.mjs"));
    rmSync(join(f.app, "workers/helper.mjs"));
    f.put(join(f.app, "workers", entry), implementation);
    f.put(join(f.app, "workers", helper), helperText);

    const result = await build(f);
    assert.equal(result.ok, true);
    const config = JSON.parse(readFileSync(join(f.out, "config.example.json"), "utf8"));
    assert.deepEqual(config.workers, { directory: "./app/workers", language, enable_writes: false, isolation: "auto" });
    const contract = JSON.parse(readFileSync(join(f.out, "APP_CONTRACT.json"), "utf8"));
    for (const file of [entry, helper]) {
      const tracked = contract.files.find(item => item.role === "extension" && item.path === `workers/${file}`);
      assert.ok(tracked, file);
      assert.equal(tracked.sha256, createHash("sha256").update(readFileSync(join(f.out, "app/workers", file))).digest("hex"));
    }
    // The offline packager really copies bytes, computes checksums and creates
    // the tarball. The runner supplies the canonical compiler-report shape;
    // no native engine compile, actual stream execution or provider is claimed.
    rmSync(f.app, { recursive: true });
    rmSync(f.root, { recursive: true });
    assert.equal(readFileSync(join(f.out, "app", f.manifest.definition), "utf8"), definition);
    assert.equal(readFileSync(join(f.out, "app/workers", entry), "utf8"), implementation);
    assert.equal(readFileSync(join(f.out, "app/workers", helper), "utf8"), helperText);
    assert.ok(existsSync(join(f.out, contract.packageLayout.sdk)));
    verifySums(f.out, "SHA256SUMS");
    verifySums(f.out, "APP_SHA256SUMS");
  });
}

test("a stream still requires a declared worker directory and its implementation module", async t => {
  const missingManifest = fixture(t, { extensions: undefined, dependencies: undefined },
    { checkOutput: workerReport(streamWorker()) });
  await assert.rejects(build(missingManifest), e => e.code === "EXTENSIONS_MISSING" && e.stage === "definition-check");
  assert.equal(existsSync(missingManifest.out), false);
  const missingModule = fixture(t, {}, { checkOutput: workerReport(streamWorker()) });
  await assert.rejects(build(missingModule), e => e.code === "EXTENSION_FILE_MISSING" && e.stage === "definition-check");
  assert.equal(existsSync(missingModule.out), false);
});

test("a stream does not grant writes to a coexisting WRITE extension", async t => {
  const f = fixture(t, {}, { checkOutput: workerReport(
    streamWorker("main.emit"), { name: "Record.update", kind: "write", implementation: "main.update" }) });
  await assert.rejects(build(f), e => e.code === "WORKER_WRITES_DISABLED" && e.stage === "definition-check");
  assert.equal(existsSync(f.out), false);
});

test("an app without extensions gets no workers block", async (t) => {
  const f = fixture(t, { extensions: undefined, dependencies: undefined }, { checkOutput: JSON.stringify({ ok: true, workers: { required: false, extensions: [] } }) });
  assert.equal((await build(f)).ok, true);
  assert.equal(JSON.parse(readFileSync(join(f.out, "config.example.json"), "utf8")).workers, undefined);
});


test("WRITE extensions require an explicit manifest write grant", async t => {
  const f = fixture(t, {}, { checkOutput: workersRequired("main.run") });
  await assert.rejects(build(f), { code: "WORKER_WRITES_DISABLED" });
  assert.equal(existsSync(f.out), false);
});
test("definition check runs the packaged binary against the packaged definition", async t => {
  const f = fixture(t);
  await build(f);
  const check = f.commands.find(c => c.stage === "definition-check");
  assert.equal(check.program, join(f.out, "bin/aip"));
  assert.deepEqual(check.args, ["service", "check", join(f.out, "app", f.manifest.definition)]);
});

for (const [label, packageValue, lockValue, code] of [
  ["null package", null, {lockfileVersion:3,packages:{}}, "DEPENDENCY_FORMAT"],
  ["array package", [], {lockfileVersion:3,packages:{}}, "DEPENDENCY_FORMAT"],
  ["null lock", {}, null, "DEPENDENCY_FORMAT"],
  ["array root", {}, {lockfileVersion:3,packages:{"":[]}}, "DEPENDENCY_FORMAT"],
  ["null root", {}, {lockfileVersion:3,packages:{"":null}}, "DEPENDENCY_FORMAT"],
  ["array dependencies", {dependencies:[]}, {lockfileVersion:3,packages:{}}, "DEPENDENCY_FORMAT"],
  ["numeric spec", {dependencies:{x:1}}, {lockfileVersion:3,packages:{"":{dependencies:{x:1}}}}, "DEPENDENCY_FORMAT"],
  ["blank spec", {dependencies:{x:" "}}, {lockfileVersion:3,packages:{"":{dependencies:{x:" "}}}}, "DEPENDENCY_FORMAT"],
  ["peer dependency drift", {peerDependencies:{x:"^1.0.0"}}, {lockfileVersion:3,packages:{"":{peerDependencies:{x:"^2.0.0"}}}}, "DEPENDENCY_UNLOCKED"],
]) test("dependency preflight rejects " + label, async t => {
  const f = fixture(t);
  f.put(join(f.app,"package.json"), JSON.stringify(packageValue));
  f.put(join(f.app,"package-lock.json"), JSON.stringify(lockValue));
  await assert.rejects(build(f), {code});
  assert.equal(f.commands.some(c => c.stage === "engine-build"), false);
  assert.equal(existsSync(f.out), false);
});

for (const [label, pkg, lock] of [
  ["bare relative dependency", {dependencies:{local:"../local"}}, {packages:{"":{dependencies:{local:"../local"}}}}],
  ["dot relative dependency", {dependencies:{local:"./local"}}, {packages:{"":{dependencies:{local:"./local"}}}}],
  ["local lock link", {}, {packages:{"node_modules/local":{resolved:"packages/local",link:true}}}],
  ["relative transitive resolution", {}, {packages:{"node_modules/local":{resolved:"../local.tgz",version:"1.0.0"}}}],
  ["relative transitive dependency", {}, {packages:{"node_modules/parent":{dependencies:{local:"../local"}}}}],
]) test("dependency preflight rejects " + label, async t => {
  const f = fixture(t);
  f.put(join(f.app,"package.json"), JSON.stringify(pkg));
  f.put(join(f.app,"package-lock.json"), JSON.stringify({lockfileVersion:3,...lock}));
  await assert.rejects(build(f), {code:"DEPENDENCY_LOCAL_PATH"});
  assert.equal(f.commands.some(c => c.stage === "engine-build"), false);
  assert.equal(existsSync(f.out), false);
});

test("dependency preflight checks the exact manifest-pinned bytes before engine build", async t => {
  const f = fixture(t);
  await assert.rejects(build(f, (program,args,stage) => {
    if (stage === "toolchain") f.put(join(f.app,"package-lock.json"), '{"lockfileVersion":3,"packages":{}}');
    return f.run(program,args,stage);
  }), {code:"SOURCE_CHANGED"});
  assert.equal(f.commands.some(c => c.stage === "engine-build"), false);
  assert.equal(existsSync(f.out), false);
});

test("Python requirements reject malformed UTF-8 even inside a comment", async t => {
  const f = fixture(t, { dependencies: { python: { requirements: "requirements.txt" } } });
  f.put(join(f.app,"requirements.txt"), Buffer.concat([Buffer.from("# "),Buffer.from([0xff]),Buffer.from("\nrequests==2.0\n")]));
  await assert.rejects(build(f), {code:"DEPENDENCY_FORMAT"});
  assert.equal(f.commands.some(c => c.stage === "engine-build"), false);
});

test("dependency preflight rejects malformed UTF-8 before engine build", async t => {
  const f = fixture(t);
  f.put(join(f.app,"package.json"), Buffer.concat([Buffer.from('{"name":"'), Buffer.from([0xff]), Buffer.from('"}')]));
  await assert.rejects(build(f), {code:"DEPENDENCY_FORMAT"});
  assert.equal(f.commands.some(c => c.stage === "engine-build"), false);
});

for (const [label, output, code] of [
  ["invalid JSON", "not JSON", "BAD_PACK_OUTPUT"],
  ["null", "null", "PACKAGE_IDENTITY"],
  ["non-array", "{}", "PACKAGE_IDENTITY"],
  ["null record", "[null]", "PACKAGE_IDENTITY"],
  ["unexpected filename", JSON.stringify([{name:releaseConfig().npmPackage,version:workspaceVersion(),filename:"other.tgz"}]), "PACKAGE_IDENTITY"],
  ["parent filename", JSON.stringify([{name:releaseConfig().npmPackage,version:workspaceVersion(),filename:"../other.tgz"}]), "PACKAGE_IDENTITY"],
  ["absent tarball", JSON.stringify([{name:releaseConfig().npmPackage,version:workspaceVersion(),filename:npmTarballName()}]), "PACKAGE_IDENTITY"],
]) test("packaging refuses " + label + " npm pack result and cleans owned output", async t => {
  const f = fixture(t);
  await assert.rejects(build(f, (program,args,stage) => stage === "sdk-pack" ? output : f.run(program,args,stage)), {code});
  assert.equal(existsSync(f.out), false);
  assert.equal(existsSync(join(f.app,"aip.app.json")), true);
});

test("a symlink cannot impersonate the expected SDK tarball", async t => {
  const f = fixture(t);
  await assert.rejects(build(f, (program,args,stage) => {
    if (stage !== "sdk-pack") return f.run(program,args,stage);
    const dest = args[args.indexOf("--pack-destination")+1];
    symlinkSync(join(f.app,"package.json"),join(dest,npmTarballName()));
    return JSON.stringify([{name:releaseConfig().npmPackage,version:workspaceVersion(),filename:npmTarballName()}]);
  }), {code:"PACKAGE_IDENTITY"});
  assert.equal(existsSync(f.out), false);
});

test("duplicate decoded package and lockfile keys fail before engine build", async t => {
  for (const [file, contents] of [
    ["package.json", '{"name":"PRIVATE_MARKER","n\\u0061me":"app-worker"}'],
    ["package-lock.json", '{"lockfileVersion":3,"packages":{"":{"dependencies":{}},"":{}}}'],
  ]) {
    await t.test(file, async child => {
      const f = fixture(child);
      f.put(join(f.app, file), contents);
      await assert.rejects(build(f), e => e.code === "DEPENDENCY_FORMAT" && e.stage === "dependencies");
      assert.equal(f.commands.some(command => command.program === "cargo"), false);
      assert.equal(existsSync(f.out), false);
    });
  }
});

test("overwritten plaintext config credentials never reach packaging", async t => {
  const f = fixture(t, { config_template: "config.example.json" });
  f.put(join(f.app, "config.example.json"), '{"password":"PRIVATE_MARKER","password":""}');
  await assert.rejects(build(f), e => e.code === "BAD_MANIFEST" && e.stage === "config" && !e.message.includes("PRIVATE_MARKER"));
  assert.equal(f.commands.length, 0, "ambiguous config is rejected before toolchain or build");
  assert.equal(existsSync(f.out), false);
});

const requiredRootCases = [
  ["missing required direct dependency", {dependencies:{missing:"1.0.0"}}, {}],
  ["missing required scoped dev dependency", {devDependencies:{"@fixture/test-tool":"2.0.0"}}, {}],
  ["present direct lock entry without resolved version", {dependencies:{missing:"1.0.0"}}, {"node_modules/missing":{}}],
  ["exact direct dependency version contradicts lock", {dependencies:{missing:"1.0.0"}}, {"node_modules/missing":{version:"2.0.0"}}],
];

for (const [label, declarations, lockedEntries] of requiredRootCases) test("required root lock rejects " + label, async t => {
  const f = fixture(t);
  f.put(join(f.app,"package.json"), JSON.stringify({name:"app-worker",version:"1.0.0",...declarations}));
  f.put(join(f.app,"package-lock.json"), JSON.stringify({lockfileVersion:3,packages:{"":declarations,...lockedEntries}}));
  await assert.rejects(build(f), e => e.code === "DEPENDENCY_UNLOCKED" && e.stage === "dependencies");
  assert.equal(f.commands.some(c => c.stage === "engine-build"), false);
  assert.equal(existsSync(f.out), false);
});

for (const [label, declarations, lockedEntries] of [
  ["valid exact and scoped range entries", {dependencies:{core:"1.0.0","@fixture/child":"^2.0.0"}}, {"node_modules/core":{version:"1.0.0"},"node_modules/@fixture/child":{version:"2.3.0"}}],
  ["optional override may lack local lock entry", {dependencies:{optional:"1.0.0"},optionalDependencies:{optional:"1.0.0"}}, {}],
  ["optional peer and optional dependency may lack entries", {peerDependencies:{peer:"^1.0.0"},peerDependenciesMeta:{peer:{optional:true}},optionalDependencies:{optional:"1.0.0"}}, {}],
  ["required npm alias resolves a concrete version", {dependencies:{alias:"npm:actual@1.0.0"}}, {"node_modules/alias":{name:"actual",version:"1.0.0"}}],
]) test("required root lock accepts " + label, async t => {
  const f = fixture(t);
  f.put(join(f.app,"package.json"), JSON.stringify({name:"app-worker",version:"1.0.0",...declarations}));
  f.put(join(f.app,"package-lock.json"), JSON.stringify({lockfileVersion:3,packages:{"":declarations,...lockedEntries}}));
  assert.equal((await build(f)).ok, true);
  verifySums(f.out,"SHA256SUMS");
});

test("required root lock accepts lockfile v2 exact version with build metadata", async t => {
  const f = fixture(t);
  const declarations = {devDependencies:{"@fixture/test-tool":"2.0.0"}};
  f.put(join(f.app,"package.json"), JSON.stringify({name:"app-worker",version:"1.0.0",...declarations}));
  f.put(join(f.app,"package-lock.json"), JSON.stringify({
    lockfileVersion:2,
    packages:{"":declarations,"node_modules/@fixture/test-tool":{version:"2.0.0+fixture"}},
    dependencies:{"@fixture/test-tool":{version:"2.0.0+fixture"}},
  }));
  assert.equal((await build(f)).ok,true);
  verifySums(f.out,"SHA256SUMS");
});

function addHistoricalSources(f) {
  for (const name of HISTORICAL_COMPATIBILITY_SOURCE_DIRS) {
    const manifest = `${name}/Cargo.toml`;
    f.put(join(f.root, manifest), readFileSync(new URL("../../" + manifest, import.meta.url)));
  }
  const sample = "spikes/spike-v5-sdk/sdk/cache.ts";
  f.put(join(f.root, sample), readFileSync(new URL("../../" + sample, import.meta.url)));
  return sample;
}

test("application package accepts a formal-only checkout and keeps the full compatibility inventory when present", async t => {
  const formal = fixture(t);
  assert.equal(existsSync(join(formal.root, "spikes")), false);
  assert.equal((await build(formal)).ok, true);
  const formalSource = readFileSync(join(formal.out, "SOURCE_SHA256SUMS"), "utf8");
  assert.doesNotMatch(formalSource, /  spikes\//u);
  verifySums(formal.out, "SHA256SUMS");

  const complete = fixture(t);
  const sample = addHistoricalSources(complete);
  assert.equal((await build(complete)).ok, true);
  const fullSource = readFileSync(join(complete.out, "SOURCE_SHA256SUMS"), "utf8");
  for (const name of [...HISTORICAL_COMPATIBILITY_SOURCE_DIRS.map(path => `${path}/Cargo.toml`), sample]) {
    const digest = createHash("sha256").update(readFileSync(join(complete.root, name))).digest("hex");
    assert.ok(fullSource.includes(`${digest}  ${name}\n`), name);
  }
  assert.equal(formalSource, fullSource.split("\n").filter(line => !line.includes("  spikes/")).join("\n"));
  verifySums(complete.out, "SHA256SUMS");
});

for (const name of HISTORICAL_COMPATIBILITY_SOURCE_DIRS) {
  test(`app package rejects partial historical source group before engine build: ${name}`, async t => {
    const f = fixture(t);
    addHistoricalSources(f);
    rmSync(join(f.root, name), { recursive: true });
    await assert.rejects(build(f), e => e.code === "SOURCE_MISSING" && e.stage === "source-manifest" && e.message.includes(name));
    assert.equal(f.commands.some(c => c.program === "cargo"), false);
    assert.equal(existsSync(f.out), false);
  });
}

test("app package rejects a missing manifest in a present historical wrapper", async t => {
  const f = fixture(t);
  addHistoricalSources(f);
  const name = "spikes/spike-v5-sdk/Cargo.toml";
  rmSync(join(f.root, name));
  await assert.rejects(build(f), e => e.code === "SOURCE_MISSING" && e.stage === "source-manifest" && e.message.includes(name));
  assert.equal(f.commands.some(c => c.program === "cargo"), false);
  assert.equal(existsSync(f.out), false);
});

for (const mutation of ["partial", "all", "manifest", "file"]) {
  test(`app package rejects historical ${mutation} mutation during SDK build`, async t => {
    const f = fixture(t);
    const sample = addHistoricalSources(f);
    const run = (program, args, stage) => {
      const result = f.run(program, args, stage);
      if (stage === "sdk-build") {
        if (mutation === "partial") rmSync(join(f.root, "spikes/spike-v5-sdk"), { recursive: true });
        if (mutation === "all") rmSync(join(f.root, "spikes"), { recursive: true });
        if (mutation === "manifest") rmSync(join(f.root, "spikes/spike-v5-sdk/Cargo.toml"));
        if (mutation === "file") f.put(join(f.root, sample), "changed historical compatibility input\n");
      }
      return result;
    };
    await assert.rejects(build(f, run), e => e.code === "SOURCE_CHANGED" && e.stage === "source-manifest");
    assert.equal(existsSync(f.out), false);
  });
}

test("static build admission reports feature and dependency errors without a toolchain", async t => {
  for (const [overrides, code] of [
    [{features:["not-supported"]},"UNSUPPORTED_FEATURE"],
    [{features:["default"]},"UNSUPPORTED_FEATURE"],
    [{dependencies:{node:{package_json:"package.json"}}},"DEPENDENCY_UNLOCKED"],
    [{dependencies:{python:{}}},"DEPENDENCY_UNLOCKED"],
  ]) {
    const f = fixture(t, overrides);
    await assert.rejects(build(f, () => { throw Error("external command must not run"); }), e => e.code === code);
    assert.equal(existsSync(f.out), false);
  }
  const f = fixture(t,{features:["external-brokers","mysql","mysql"]});
  await assert.rejects(build(f, (program,args,stage) => {
    assert.equal(program,"rustc");
    assert.deepEqual(args,["-vV"]);
    assert.equal(stage,"toolchain");
    throw Object.assign(new Error("unavailable toolchain"),{code:"TEST_TOOLCHAIN"});
  }), e => e.code === "TEST_TOOLCHAIN");
  assert.equal(existsSync(f.out), false);
});

// A manifest-owned config template and its shipped binding have to use the
// same existing service ID wire. No new app manifest or layout field.
for(const [label,template,expected] of [
  ["generated default template",undefined,"decimal"],
  ["template without wire",{},"decimal"],
  ["explicit decimal wire",{wire:"decimal"},"decimal"],
  ["explicit safe wire",{wire:"safe"},"safe"],
]) test(`packaged binding follows ${label}`,async t=>{
  const f=fixture(t,template===undefined?{}:{config_template:"config.example.json"});
  if(template!==undefined)f.put(join(f.app,"config.example.json"),JSON.stringify(template));
  assert.equal((await build(f)).ok,true);
  const binding=f.commands.find(c=>c.stage==="bindings");assert.ok(binding);
  assert.equal(binding.args[binding.args.indexOf("--wire")+1],expected);
  const contract=JSON.parse(readFileSync(join(f.out,"APP_CONTRACT.json")));
  const config=JSON.parse(readFileSync(join(f.out,contract.packageLayout.config),"utf8"));
  assert.equal(Object.hasOwn(config,"wire")?config.wire:"decimal",expected);
  assert.equal(contract.packageLayout.bindings,"bindings.ts");
  verifySums(f.out,"SHA256SUMS");
  verifySums(f.out,"APP_SHA256SUMS");
});

for(const value of [null,false,42,[],{},"SAFE","legacy"," safe "]) test(`packaging rejects invalid configured wire ${JSON.stringify(value)}`,async t=>{
  const f=fixture(t,{config_template:"config.example.json"});
  f.put(join(f.app,"config.example.json"),JSON.stringify({wire:value}));
  await assert.rejects(build(f),e=>e.code==="BAD_MANIFEST"&&e.stage==="config");
  assert.deepEqual(f.commands,[],"invalid existing wire value fails before toolchain/build");
  assert.equal(existsSync(f.out),false);
});

test("packaging rechecks pinned configured wire after toolchain discovery before engine build",async t=>{
  const f=fixture(t,{config_template:"config.example.json"});
  const config=join(f.app,"config.example.json");f.put(config,'{"wire":"safe"}');
  await assert.rejects(build(f,(program,args,stage)=>{
    if(stage==="toolchain")f.put(config,'{"wire":"decimal"}');
    return f.run(program,args,stage);
  }),e=>e.code==="SOURCE_CHANGED");
  assert.equal(f.commands.some(c=>c.stage==="engine-build"),false);
  assert.equal(existsSync(f.out),false);
});

test("packaging refuses changed wire config after preflight instead of shipping inconsistent binding",async t=>{
  const f=fixture(t,{config_template:"config.example.json"});
  const config=join(f.app,"config.example.json");f.put(config,'{"wire":"safe"}');
  await assert.rejects(build(f,(program,args,stage)=>{
    if(stage==="engine-build")f.put(config,'{"wire":"decimal"}');
    return f.run(program,args,stage);
  }),e=>e.code==="SOURCE_CHANGED");
  assert.equal(f.commands.some(c=>c.stage==="bindings"),false);
  assert.equal(existsSync(f.out),false);
});

test("validate-only uses the same existing wire enum without adding contract fields",async t=>{
  const f=fixture(t,{config_template:"config.example.json"});
  const config=join(f.app,"config.example.json");
  const script=fileURLToPath(new URL("../tools/package.mjs",import.meta.url));
  const invoke=()=>spawnSync(process.execPath,[script,"--manifest",f.app,"--validate-only"],{encoding:"utf8"});
  for(const value of [undefined,"safe","decimal"]){
    f.put(config,JSON.stringify(value===undefined?{}:{wire:value}));
    const r=invoke();assert.equal(r.status,0,r.stdout+r.stderr);
    const report=JSON.parse(r.stdout);assert.equal(report.ok,true);
    assert.ok(report.app && typeof report.app === "object");
    assert.equal(Object.hasOwn(report.app,"wire"),false);
    assert.equal(Object.hasOwn(report,"wire"),false);
  }
  f.put(config,'{"wire":"legacy"}');const wrong=invoke();assert.equal(wrong.status,1);assert.equal(JSON.parse(wrong.stderr).code,"BAD_MANIFEST");
});
