import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { npmTarballName, releaseConfig, workspaceVersion } from "../tools/version.mjs";
import { FORMAL_ARTIFACT_SOURCE_FILES, HISTORICAL_COMPATIBILITY_SOURCE_DIRS } from "../tools/embedded-inputs.mjs";

const repo = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
// These exact workspace resolver inputs are independently pinned by the
// actual locked metadata proof; do not derive the regression solely from the registry.
const CARGO_RESOLUTION_SOURCE_INPUTS = Object.freeze([
  "crates/aip-test-support/Cargo.toml",
  "crates/aip-test-support/build.rs",
  "crates/aip-test-support/src/lib.rs"
]);
const sourceDirectories = [
  "crates/aip-execution", "crates/aip-cli", "crates/aip-service", "crates/aip-auth", "crates/aip-migrate", "crates/aip-contract", "crates/aip-crypto", "crates/aip-protocol",
  "crates/aip-syntax", "crates/aip-sema", "crates/aip-ir", "crates/aip-pg", "crates/aip-plan", "crates/aip-runtime",
  "engine/aip-definition", "engine/aip-read", "engine/aip-write", "engine/aip-worker", "engine/aip-codegen", "engine/aip-transport", "engine/aip-dev-checks",
  ...HISTORICAL_COMPATIBILITY_SOURCE_DIRS,
];

function fixture(t, mutation = "none", realBuilder = false) {
  const root = mkdtempSync(join(tmpdir(), "aip-package-boundary-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const copy = (name) => {
    mkdirSync(dirname(join(root, name)), { recursive: true });
    cpSync(join(repo, name), join(root, name), { recursive: true });
  };
  for (const directory of sourceDirectories) {
    for (const part of ["Cargo.toml", "src", "sdk", "client", "workers"]) {
      if (existsSync(join(repo, directory, part))) copy(join(directory, part));
    }
  }
  for (const name of ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "crates/aip-cli/build.rs", "prototype/src/schema_catalog.sql", "spikes/spike-v1-fixture/fixture/recruitment.aip", "prototype/example", "product/sdk", "product/tools", "product/release.config.json", "LICENSE"]) copy(name);
  for (const name of new Set([...FORMAL_ARTIFACT_SOURCE_FILES, ...CARGO_RESOLUTION_SOURCE_INPUTS])) copy(name);
  mkdirSync(join(root, "target/debug"), { recursive: true });
  writeFileSync(join(root, "target/debug/aip"), "fixture executable\n");
  chmodSync(join(root, "target/debug/aip"), 0o755);
  if (realBuilder) {
    mkdirSync(join(root, "product/sdk-toolchain"), { recursive: true });
    symlinkSync(join(repo, "product/sdk-toolchain/node_modules"), join(root, "product/sdk-toolchain/node_modules"), "dir");
  } else {
    // A controlled build subprocess makes concurrent edits deterministic without changing the shared checkout.
    writeFileSync(join(root, "product/tools/build-sdk.mjs"), `
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
const out = process.argv[3];
mkdirSync(out);
writeFileSync(join(out, "package.json"), JSON.stringify({ name: ${JSON.stringify(releaseConfig().npmPackage)}, version: ${JSON.stringify(workspaceVersion())}, files: ["index.js"] }));
writeFileSync(join(out, "index.js"), "export const source = " + JSON.stringify(readFileSync("product/sdk/index.ts", "utf8")) + ";\\n");
const mutation = ${JSON.stringify(mutation)};
if (mutation === "edit") writeFileSync("product/sdk/index.ts", "export const changed = true;\\n");
if (mutation === "add") writeFileSync("spikes/spike-v5-sdk/sdk/added.ts", "export const added = true;\\n");
if (mutation === "remove") rmSync("spikes/spike-v5-sdk/sdk/cache.ts");
if (mutation === "historical-partial") rmSync("spikes/spike-v5-sdk", { recursive: true });
if (mutation === "historical-all") rmSync("spikes", { recursive: true });
if (mutation === "historical-manifest") rmSync("spikes/spike-v5-sdk/Cargo.toml");
if (mutation === "example") writeFileSync("product/examples/default-starter/app.aip", "changed example\\n");
if (mutation === "example-node") writeFileSync("product/examples/default-starter/extensions/event.mjs", "changed node example\\n");
if (mutation === "example-python") writeFileSync("product/examples/default-starter/extensions/event.py", "changed python example\\n");
if (mutation === "binary") writeFileSync("target/debug/aip", "replacement executable\\n");
if (mutation === "crypto") writeFileSync("crates/aip-crypto/src/lib.rs", "changed product input\\n");
if (mutation === "crypto-add") writeFileSync("crates/aip-crypto/src/new_source.rs", "added product input\\n");
if (mutation === "protocol") writeFileSync("crates/aip-protocol/src/lib.rs", "changed protocol input\\n");
if (mutation === "cli-build") writeFileSync("crates/aip-cli/build.rs", "changed build input\\n");
if (mutation === "sdk-pin") writeFileSync("product/sdk-toolchain/package.json", "changed compiler pin\\n");
if (mutation === "sdk-lock") writeFileSync("product/sdk-toolchain/package-lock.json", "changed compiler lock\\n");
if (mutation === "sdk-compatibility") writeFileSync("product/sdk/compatibility.ts", "changed compatibility source\\n");
if (mutation === "sdk-add") writeFileSync("product/sdk/added.ts", "export const added = true;\\n");
if (mutation === "sdk-nested-add") { mkdirSync("product/sdk/nested"); writeFileSync("product/sdk/nested/added.ts", "export const added = true;\\n"); }
if (mutation === "sdk-compatibility-remove") rmSync("product/sdk/compatibility.ts");
if (mutation === "sdk-relocation") writeFileSync("product/tools/sdk-relocation.mjs", "changed relocation source\\n");
if (mutation === "formal-doc-example") writeFileSync("engine/aip-definition/examples/sensor-network.aip", "changed formal example\\n");
if (mutation === "native-catalog-owner") writeFileSync("engine/aip-read/src/catalog.rs", "changed catalog owner\\n");
if (mutation === "native-bootstrap") rmSync("engine/aip-worker/src/bootstrap.rs");
if (mutation === "native-registry") writeFileSync("product/tools/embedded-inputs.mjs", "changed registry source\\n");
if (mutation.startsWith("resolver-change:")) writeFileSync(mutation.slice("resolver-change:".length), "changed resolver input\\n");
if (mutation === "native-worker") writeFileSync("engine/aip-worker/workers/worker.py", "changed embedded worker\\n");
if (mutation === "native-catalog") writeFileSync("engine/aip-read/src/schema_catalog_v1.sql", "changed catalog source\\n");
if (mutation === "service-defaults") writeFileSync("crates/aip-service/src/effective_config/service-defaults-v1.json", "changed defaults\\n");
if (mutation === "service-defaults-remove") rmSync("crates/aip-service/src/effective_config/service-defaults-v1.json");
if (mutation === "crate-build-add") writeFileSync("crates/aip-service/build.rs", "fn main() {}\\n");
if (mutation === "cargo-config-add") { mkdirSync(".cargo", { recursive: true }); writeFileSync(".cargo/config.toml", "[build]\\n"); }
if (mutation === "nested-data-add") writeFileSync("engine/aip-definition/src/added.json", "{}\\n");
if (mutation === "native-engine") writeFileSync("engine/aip-definition/src/lib.rs", "changed native definition\\n");
if (mutation === "native-transport") writeFileSync("engine/aip-transport/src/lib.rs", "changed native transport\\n");
if (mutation === "sdk-engine") writeFileSync("product/sdk/engine/cache.ts", "changed product engine\\n");
if (mutation === "sdk-owned-data") writeFileSync("product/sdk/engine/owned-data.ts", "changed owned data\\n");
if (mutation === "sdk-transport") writeFileSync("product/sdk/transport/transport.ts", "changed product transport\\n");
if (mutation === "author-kit-input") writeFileSync("product/examples/author-kit/list.json", "changed author case\\n");
`);
  }
  return root;
}

function runPackage(root, args = [], env = process.env) {
  return spawnSync(process.execPath, [join(root, "product/tools/package.mjs"), "--out", join(root, "bundle"), ...args], {
    cwd: root, env, encoding: "utf8", timeout: 45_000, maxBuffer: 1024 * 1024,
  });
}

function assertManifest(root, file, base) {
  const lines = readFileSync(join(root, "bundle", file), "utf8").trim().split("\n");
  assert.ok(lines.length > 0);
  for (const line of lines) {
    const [digest, name] = line.split("  ");
    assert.match(digest, /^[a-f0-9]{64}$/u);
    assert.equal(createHash("sha256").update(readFileSync(join(base, name))).digest("hex"), digest, name);
  }
}

test("unchanged inputs produce a real SDK tarball and verifiable bundle manifests", (t) => {
  const root = fixture(t, "none", true);
  const result = runPackage(root);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(JSON.parse(result.stdout).files, 9);
  // X4: the dev token tool ships in the bundle, byte for byte, and is covered by SHA256SUMS, so a checkout is not needed.
  assert.equal(readFileSync(join(root, "bundle/tools/dev-jwt.mjs"), "utf8"), readFileSync(join(repo, "product/tools/dev-jwt.mjs"), "utf8"));
  assert.ok(readFileSync(join(root, "bundle/SHA256SUMS"), "utf8").includes("  tools/dev-jwt.mjs\n"));
  assertManifest(root, "SOURCE_SHA256SUMS", root);
  assert.ok(readFileSync(join(root, "bundle/SOURCE_SHA256SUMS"), "utf8").includes("  crates/aip-execution/src/jobs.rs\n"));
  assertManifest(root, "SHA256SUMS", join(root, "bundle"));
  const tar = spawnSync("tar", ["-tzf", join(root, "bundle/sdk", npmTarballName())], { encoding: "utf8" });
  assert.equal(tar.status, 0, tar.stderr);
  assert.ok(tar.stdout.includes("package/product/sdk/index.js"));
  assert.ok(tar.stdout.includes("package/product/sdk/index.d.ts"));
});

test("--profile release packages the release binary, not the debug one, and a missing release build is reported", (t) => {
  const root = fixture(t, "none", true);
  const missing = spawnSync(process.execPath, [join(root, "product/tools/package.mjs"), "--out", join(root, "bundle"), "--profile", "release"], {
    cwd: root, encoding: "utf8", timeout: 45_000, maxBuffer: 1024 * 1024,
  });
  assert.equal(missing.status, 1, missing.stdout);
  const failure = JSON.parse(missing.stderr);
  assert.equal(failure.code, "BINARY_MISSING");
  assert.ok(failure.message.includes("target/release/aip"), failure.message);
  assert.equal(existsSync(join(root, "bundle")), false);

  mkdirSync(join(root, "target/release"), { recursive: true });
  writeFileSync(join(root, "target/release/aip"), "release executable\n");
  chmodSync(join(root, "target/release/aip"), 0o755);
  const packaged = spawnSync(process.execPath, [join(root, "product/tools/package.mjs"), "--out", join(root, "bundle"), "--profile", "release"], {
    cwd: root, encoding: "utf8", timeout: 45_000, maxBuffer: 1024 * 1024,
  });
  assert.equal(packaged.status, 0, packaged.stderr);
  assert.equal(readFileSync(join(root, "bundle/bin/aip"), "utf8"), "release executable\n");
  assertManifest(root, "SOURCE_SHA256SUMS", root);
  assert.ok(readFileSync(join(root, "bundle/SOURCE_SHA256SUMS"), "utf8").includes("  crates/aip-execution/src/jobs.rs\n"));
});

test("an unknown --profile is rejected before anything is created", (t) => {
  const root = fixture(t, "none");
  const result = spawnSync(process.execPath, [join(root, "product/tools/package.mjs"), "--out", join(root, "bundle"), "--profile", "nightly"], {
    cwd: root, encoding: "utf8", timeout: 45_000, maxBuffer: 1024 * 1024,
  });
  assert.equal(result.status, 1);
  assert.equal(JSON.parse(result.stderr).code, "BAD_ARGS");
  assert.equal(existsSync(join(root, "bundle")), false);
});

test("product source manifest includes every required formal owner, artifact and registry byte", t => {
  const root = fixture(t);
  const result = runPackage(root);
  assert.equal(result.status, 0, result.stderr);
  const source = readFileSync(join(root, "bundle/SOURCE_SHA256SUMS"), "utf8");
  for (const name of new Set([...FORMAL_ARTIFACT_SOURCE_FILES, ...CARGO_RESOLUTION_SOURCE_INPUTS])) {
    const digest = createHash("sha256").update(readFileSync(join(root, name))).digest("hex");
    assert.ok(source.includes(digest + "  " + name + "\n"), name);
  }
  assertManifest(root, "SOURCE_SHA256SUMS", root);
});

test("product package needs canonical doc examples, but not the historical recruitment fixture", t => {
  const root = fixture(t);
  const legacy = "spikes/spike-v1-fixture/fixture/recruitment.aip";
  rmSync(join(root, legacy));
  const result = runPackage(root);
  assert.equal(result.status, 0, result.stderr);
  const source = readFileSync(join(root, "bundle/SOURCE_SHA256SUMS"), "utf8");
  assert.ok(!source.includes("  " + legacy + "\n"));
  for (const path of ["engine/aip-definition/examples/sensor-network.aip", "engine/aip-definition/examples/equipment-maintenance.aip", "engine/aip-definition/src/syntax_card.rs", "product/examples/default-starter/app.aip"]) {
    const digest = createHash("sha256").update(readFileSync(join(root, path))).digest("hex");
    assert.ok(source.includes(digest + "  " + path + "\n"), path);
  }
  assert.deepEqual(readFileSync(join(root, "bundle/example.aip")), readFileSync(join(root, "product/examples/default-starter/app.aip")));
  const starter = [
    ["app.aip", "example.aip"],
    ["extensions/event.mjs", "extensions/event.mjs"],
    ["extensions/event.py", "extensions/event.py"],
  ];
  for (const [input, artifact] of starter) {
    assert.equal(existsSync(join(root, "prototype/example", input)), false);
    assert.deepEqual(readFileSync(join(root, "bundle", artifact)), readFileSync(join(root, "product/examples/default-starter", input)));
    assert.ok(!source.includes("  prototype/example/" + input + "\n"));
  }
  assertManifest(root, "SOURCE_SHA256SUMS", root);
});

test("formal worker owns the embedded runtime and typing artifacts without duplicate historical copies", t => {
  const names = {
    "worker.mjs": "40c5579b00cb9d4d914a69ea0ff980a5923c73156378651a33dd2d2e008cf05d",
    "worker.py": "239ec5f7558a41074c354641950fba82cc90fd140f9ec4ad8e5984762a4e008e",
    "ctx.d.ts": "45ff36d57830c539f22e4d1bf50849d6a4b0ea2876fdd69c48a5abe33529b087",
    "aip_ctx.py": "3d6d5ef5f6a23c4273729eaf6fb7520dd72a098ce2ffe6f28819090afc2a4e30",
  };
  const root = fixture(t);
  const result = runPackage(root);
  assert.equal(result.status, 0, result.stderr);
  const sourceManifest = readFileSync(join(root, "bundle/SOURCE_SHA256SUMS"), "utf8");
  for (const [name, digest] of Object.entries(names)) {
    const formal = "engine/aip-worker/workers/" + name;
    assert.equal(createHash("sha256").update(readFileSync(join(repo, formal))).digest("hex"), digest);
    assert.ok(!existsSync(join(repo, "spikes/spike-v4-worker/workers", name)));
    assert.ok(sourceManifest.includes(digest + "  " + formal + "\n"));
    assert.ok(!sourceManifest.includes("  spikes/spike-v4-worker/workers/" + name + "\n"));
  }
  assert.doesNotMatch(readFileSync(join(repo, "engine/aip-worker/src/lib.rs"), "utf8"), /spikes\/spike-v4-worker\/workers/u);
  assertManifest(root, "SOURCE_SHA256SUMS", root);
});

test("formal catalog owns exact frozen v1 bytes and no longer requires prototype SQL in product packaging", t => {
  const historical = readFileSync(join(repo, "prototype/src/schema_catalog.sql"));
  const formal = "engine/aip-read/src/schema_catalog_v1.sql";
  assert.equal(createHash("sha256").update(historical).digest("hex"), "f4192c98a08550506b50e2e5cd1ff3b4d3b7feba4d10c0da0a921e25ee7480a4");
  assert.deepEqual(readFileSync(join(repo, formal)), historical);
  for (const path of ["engine/aip-read/src/external.rs", "crates/aip-migrate/src/lib.rs", "crates/aip-migrate/src/adopt.rs"]) {
    const code = readFileSync(join(repo, path), "utf8");
    assert.doesNotMatch(code, /prototype\/src\/schema_catalog\.sql/u);
    assert.match(code, /catalog::relations_v1_text/u);
  }
  const root = fixture(t);
  rmSync(join(root, "prototype/src/schema_catalog.sql"));
  const result = runPackage(root);
  assert.equal(result.status, 0, result.stderr);
  const sourceManifest = readFileSync(join(root, "bundle/SOURCE_SHA256SUMS"), "utf8");
  assert.ok(sourceManifest.includes("  " + formal + "\n"));
  assert.ok(!sourceManifest.includes("  prototype/src/schema_catalog.sql\n"));
  assertManifest(root, "SOURCE_SHA256SUMS", root);
});

test("product source inventory includes production crypto, CLI build script and SDK dependency pins", t => {
  const root = fixture(t);
  const result = runPackage(root);
  assert.equal(result.status, 0, result.stderr);
  const sourceManifest = readFileSync(join(root, "bundle/SOURCE_SHA256SUMS"), "utf8");
  for (const path of ["crates/aip-crypto/Cargo.toml", "crates/aip-crypto/src/lib.rs", "crates/aip-cli/build.rs", "crates/aip-protocol/Cargo.toml", "crates/aip-protocol/src/lib.rs",
    "product/sdk-toolchain/package.json", "product/sdk-toolchain/package-lock.json", "product/sdk/compatibility.ts", "product/sdk/engine/owned-data.ts", "product/tools/sdk-relocation.mjs"]) {
    const actual = createHash("sha256").update(readFileSync(join(root, path))).digest("hex");
    assert.ok(sourceManifest.includes(`${actual}  ${path}\n`), path);
  }
  assertManifest(root, "SOURCE_SHA256SUMS", root);
  assertManifest(root, "SHA256SUMS", join(root, "bundle"));
});

for (const [mutation, culprit] of [
  ["edit", "product/sdk/index.ts"],
  ["add", "spikes/spike-v5-sdk/sdk/added.ts"],
  ["remove", "spikes/spike-v5-sdk/sdk/cache.ts"],
  ["historical-partial", "spikes/spike-v5-sdk"],
  ["historical-all", "spikes/"],
  ["historical-manifest", "spikes/spike-v5-sdk/Cargo.toml"],
  ["example", "product/examples/default-starter/app.aip"],
  ["example-node", "product/examples/default-starter/extensions/event.mjs"],
  ["example-python", "product/examples/default-starter/extensions/event.py"],
  ["binary", "target/debug/aip"],
  ["crypto", "crates/aip-crypto/src/lib.rs"],
  ["crypto-add", "crates/aip-crypto/src/new_source.rs"],
  ["protocol", "crates/aip-protocol/src/lib.rs"],
  ["cli-build", "crates/aip-cli/build.rs"],
  ["sdk-pin", "product/sdk-toolchain/package.json"],
  ["sdk-lock", "product/sdk-toolchain/package-lock.json"],
  ["sdk-compatibility", "product/sdk/compatibility.ts"],
  ["sdk-add", "product/sdk/added.ts"],
  ["sdk-nested-add", "product/sdk/nested/added.ts"],
  ["sdk-compatibility-remove", "product/sdk/compatibility.ts"],
  ["sdk-relocation", "product/tools/sdk-relocation.mjs"],
  ["sdk-engine", "product/sdk/engine/cache.ts"],
  ["sdk-owned-data", "product/sdk/engine/owned-data.ts"],
  ["formal-doc-example", "engine/aip-definition/examples/sensor-network.aip"],
  ["native-catalog-owner", "engine/aip-read/src/catalog.rs"],
  ["native-bootstrap", "engine/aip-worker/src/bootstrap.rs"],
  ["native-registry", "product/tools/embedded-inputs.mjs"],
  ...CARGO_RESOLUTION_SOURCE_INPUTS.map(name => ["resolver-change:" + name, name]),
  ["native-worker", "engine/aip-worker/workers/worker.py"],
  ["native-catalog", "engine/aip-read/src/schema_catalog_v1.sql"],
  ["service-defaults", "crates/aip-service/src/effective_config/service-defaults-v1.json"],
  ["service-defaults-remove", "crates/aip-service/src/effective_config/service-defaults-v1.json"],
  ["crate-build-add", "crates/aip-service/build.rs"],
  ["cargo-config-add", ".cargo/config.toml"],
  ["nested-data-add", "engine/aip-definition/src/added.json"],
  ["native-engine", "engine/aip-definition/src/lib.rs"],
  ["native-transport", "engine/aip-transport/src/lib.rs"],
  ["sdk-transport", "product/sdk/transport/transport.ts"],
]) {
  test(`packaging rejects ${mutation} during SDK build and removes its incomplete output`, (t) => {
    const root = fixture(t, mutation);
    const result = runPackage(root);
    assert.equal(result.error, undefined);
    assert.equal(result.signal, null);
    assert.equal(result.status, 1, result.stdout);
    const failure = JSON.parse(result.stderr);
    assert.equal(failure.code, "SOURCE_CHANGED");
    assert.equal(failure.stage, "source-manifest");
    assert.ok(failure.message.includes(culprit), failure.message);
    assert.equal(existsSync(join(root, "bundle")), false);
    assert.equal(existsSync(join(root, "Cargo.toml")), true);
  });
}

test("missing canonical starter definition preserves the existing example failure", t => {
  const root = fixture(t);
  rmSync(join(root, "product/examples/default-starter/app.aip"));
  const result = runPackage(root);
  assert.notEqual(result.status, 0);
  assert.equal(JSON.parse(result.stderr).code, "EXAMPLE_MISSING");
  assert.equal(existsSync(join(root, "bundle")), false);
});

for (const missing of ["Cargo.lock", "rust-toolchain.toml", ...FORMAL_ARTIFACT_SOURCE_FILES.filter(name => name.startsWith("engine/") || name.startsWith("product/examples/default-starter/extensions/")), ...CARGO_RESOLUTION_SOURCE_INPUTS, "crates/aip-cli/Cargo.toml",
  "crates/aip-crypto/Cargo.toml", "crates/aip-protocol/Cargo.toml", "crates/aip-protocol/src/lib.rs", "crates/aip-cli/build.rs", "product/sdk-toolchain/package.json", "product/sdk-toolchain/package-lock.json", "product/sdk/compatibility.ts", "product/sdk/engine/owned-data.ts", "product/tools/sdk-relocation.mjs"]) {
  test(`missing source input ${missing} fails before starting the SDK build`, (t) => {
    const root = fixture(t, "edit");
    const original = readFileSync(join(root, "product/sdk/index.ts"), "utf8");
    rmSync(join(root, missing));
    const result = runPackage(root);
    assert.equal(result.status, 1, result.stdout);
    const failure = JSON.parse(result.stderr);
    assert.equal(failure.code, "SOURCE_MISSING");
    assert.equal(failure.stage, "source-manifest");
    assert.ok(failure.message.includes(missing), failure.message);
    assert.equal(readFileSync(join(root, "product/sdk/index.ts"), "utf8"), original);
    assert.equal(existsSync(join(root, "bundle")), false);
  });
}

// Include already-present sibling and nested modules, not just changes during a build.
test("product inventory records embedded default contract and build-time data inputs", t => {
  const root = fixture(t);
  const added = [
    [".cargo/config", "[build]\n"],
    [".cargo/config.toml", "[build]\n"],
    ["crates/aip-service/build.rs", "fn main() {}\n"],
    ["engine/aip-definition/src/extra.json", "{}\n"],
    ["engine/aip-definition/src/extra.aip", "fixture\n"],
  ];
  for (const [name, content] of added) {
    mkdirSync(dirname(join(root, name)), { recursive: true });
    writeFileSync(join(root, name), content);
  }
  const result = runPackage(root);
  assert.equal(result.status, 0, result.stderr);
  const source = readFileSync(join(root, "bundle/SOURCE_SHA256SUMS"), "utf8");
  for (const name of ["crates/aip-service/src/effective_config/service-defaults-v1.json", ...added.map(([name]) => name)]) {
    const digest = createHash("sha256").update(readFileSync(join(root, name))).digest("hex");
    assert.ok(source.includes(digest + "  " + name + "\n"), name);
  }
  assertManifest(root, "SOURCE_SHA256SUMS", root);
});

test("missing embedded service defaults fail before SDK build", t => {
  const root = fixture(t, "edit");
  const path = "crates/aip-service/src/effective_config/service-defaults-v1.json";
  const original = readFileSync(join(root, "product/sdk/index.ts"), "utf8");
  rmSync(join(root, path));
  const result = runPackage(root);
  assert.equal(result.status, 1, result.stdout);
  const failure = JSON.parse(result.stderr);
  assert.equal(failure.code, "SOURCE_MISSING");
  assert.equal(failure.stage, "source-manifest");
  assert.ok(failure.message.includes(path), failure.message);
  assert.equal(readFileSync(join(root, "product/sdk/index.ts"), "utf8"), original);
  assert.equal(existsSync(join(root, "bundle")), false);
});

test("product SDK source inventory includes additional nested TypeScript source", t => {
  const root = fixture(t);
  const path = "product/sdk/nested/extra.ts";
  mkdirSync(dirname(join(root, path)), { recursive: true });
  writeFileSync(join(root, path), "export const extra = true;\n");
  const result = runPackage(root);
  assert.equal(result.status, 0, result.stderr);
  const digest = createHash("sha256").update(readFileSync(join(root, path))).digest("hex");
  assert.ok(readFileSync(join(root, "bundle/SOURCE_SHA256SUMS"), "utf8").includes(`${digest}  ${path}\n`));
  assertManifest(root, "SOURCE_SHA256SUMS", root);
});

test("formal-only packaging with no historical trees preserves every shipped artifact except provenance checksums", t => {
  const root = fixture(t, "none", true);
  const full = runPackage(root);
  assert.equal(full.status, 0, full.stderr);
  const bundle = join(root, "bundle");
  const artifactFiles = readFileSync(join(bundle, "SHA256SUMS"), "utf8").trim().split("\n")
    .map(line => line.split("  ")[1]).filter(name => name !== "SOURCE_SHA256SUMS");
  const fullBytes = new Map(artifactFiles.map(name => [name, readFileSync(join(bundle, name))]));
  const completeSource = readFileSync(join(bundle, "SOURCE_SHA256SUMS"), "utf8");
  for (const name of HISTORICAL_COMPATIBILITY_SOURCE_DIRS) {
    assert.ok(completeSource.includes(`  ${name}/Cargo.toml\n`), name);
  }
  assertManifest(root, "SOURCE_SHA256SUMS", root);
  rmSync(bundle, { recursive: true });
  rmSync(join(root, "spikes"), { recursive: true });
  rmSync(join(root, "prototype"), { recursive: true });
  assert.equal(existsSync(join(root, "spikes")), false);
  assert.equal(existsSync(join(root, "prototype")), false);

  const formal = runPackage(root);
  assert.equal(formal.status, 0, formal.stderr);
  for (const [name, expected] of fullBytes) assert.deepEqual(readFileSync(join(bundle, name)), expected, name);
  const formalSource = readFileSync(join(bundle, "SOURCE_SHA256SUMS"), "utf8");
  assert.equal(formalSource, completeSource.split("\n").filter(line => !line.includes("  spikes/")).join("\n"));
  assertManifest(root, "SOURCE_SHA256SUMS", root);
  assertManifest(root, "SHA256SUMS", bundle);
});

for (const name of HISTORICAL_COMPATIBILITY_SOURCE_DIRS) {
  test(`product package rejects incomplete historical source group without building SDK: ${name}`, t => {
    const root = fixture(t);
    rmSync(join(root, name), { recursive: true });
    const result = runPackage(root);
    assert.equal(result.status, 1, result.stdout);
    const diagnostic = JSON.parse(result.stderr);
    assert.equal(diagnostic.code, "SOURCE_MISSING");
    assert.equal(diagnostic.stage, "source-manifest");
    assert.match(diagnostic.message, new RegExp(name));
    assert.equal(existsSync(join(root, "bundle")), false);
  });
}

test("product package rejects a missing manifest in a present historical wrapper", t => {
  const root = fixture(t);
  const name = "spikes/spike-v5-sdk/Cargo.toml";
  rmSync(join(root, name));
  const result = runPackage(root);
  assert.equal(result.status, 1, result.stdout);
  const diagnostic = JSON.parse(result.stderr);
  assert.equal(diagnostic.code, "SOURCE_MISSING");
  assert.equal(diagnostic.stage, "source-manifest");
  assert.ok(diagnostic.message.includes(name));
  assert.equal(existsSync(join(root, "bundle")), false);
});

const AUTHOR_EXAMPLE_INPUTS = [
  ["product/examples/calibration-authoring/app.aip", "examples/author-kit/app.aip"],
  ...["cases-decimal.json", "cases-safe.json", "list.json", "count-decimal.json",
    "count-safe.json", "compose-decimal.json", "compose-safe.json", "operation.json",
    "extension-decimal.json", "extension-safe.json"].map(name => [
      "product/examples/author-kit/" + name, "examples/author-kit/" + name,
    ]),
];
const AUTHOR_CLOSURE = [
  ["product/tools/author-kit.mjs", "tools/author-kit.mjs"],
  ["product/tools/app-manifest.mjs", "tools/app-manifest.mjs"],
  ["product/tools/version.mjs", "tools/version.mjs"],
  ...AUTHOR_EXAMPLE_INPUTS,
];
function authorInputs(root) {
  for (const [source] of AUTHOR_EXAMPLE_INPUTS) {
    const path = join(root, source);
    mkdirSync(dirname(path), {recursive:true});
    cpSync(join(repo, source), path);
  }
}
function assertAuthorInputs(root, artifact) {
  for (const [source, destination] of AUTHOR_CLOSURE) {
    assert.deepEqual(readFileSync(join(artifact,destination)),readFileSync(join(root,source)),destination);
    assert.ok(readFileSync(join(artifact,"SOURCE_SHA256SUMS"),"utf8").includes("  "+source+"\n"),source);
    assert.ok(readFileSync(join(artifact,"SHA256SUMS"),"utf8").includes("  "+destination+"\n"),destination);
  }
}
test("author tools are explicit product-only opt-in and conserve the default layout", t => {
  const root = fixture(t);
  authorInputs(root);
  const defaultRun = runPackage(root);
  assert.equal(defaultRun.status,0,defaultRun.stderr);
  const standard = join(root,"bundle");
  assert.equal(JSON.parse(defaultRun.stdout).files,9);
  assert.equal(existsSync(join(standard,"tools/author-kit.mjs")),false);
  const defaultNames = readFileSync(join(standard,"SHA256SUMS"),"utf8").trim().split("\n").map(line=>line.split("  ")[1]);
  const oldBytes = new Map(defaultNames.filter(name=>!["README.md","SOURCE_SHA256SUMS"].includes(name)).map(name=>[name,readFileSync(join(standard,name))]));
  rmSync(standard,{recursive:true});
  const explicit = runPackage(root,["--author-tools"]);
  assert.equal(explicit.status,0,explicit.stderr);
  assert.equal(JSON.parse(explicit.stdout).files,9+AUTHOR_CLOSURE.length);
  for (const [name,bytes] of oldBytes) assert.deepEqual(readFileSync(join(standard,name)),bytes,name);
  assertAuthorInputs(root,standard);
  assertManifest(root,"SOURCE_SHA256SUMS",root);
  assertManifest(root,"SHA256SUMS",standard);
  rmSync(standard,{recursive:true});
  const bad = runPackage(root,["--author-tools","--manifest","app.json","--validate-only"]);
  assert.equal(bad.status,1,bad.stdout);
  assert.equal(JSON.parse(bad.stderr).code,"BAD_ARGS");
  assert.equal(existsSync(standard),false);
});
test("author tool input mutation cannot produce a partial opted artifact", t => {
  const root=fixture(t,"author-kit-input");
  authorInputs(root);
  const result=runPackage(root,["--author-tools"]);
  assert.equal(result.status,1,result.stdout);
  assert.equal(JSON.parse(result.stderr).code,"SOURCE_CHANGED");
  assert.equal(existsSync(join(root,"bundle")),false);
});
test("configured file package name stays supported with author tools", t => {
  const root=fixture(t,"none",true);
  authorInputs(root);
  const cfg=join(root,"product/release.config.json");
  const selected="@aip/author-file-consumer";
  writeFileSync(cfg,JSON.stringify({...JSON.parse(readFileSync(cfg,"utf8")),npmPackage:selected}));
  const environment={...process.env};
  delete environment.AIP_NPM_PACKAGE;
  const result=runPackage(root,["--author-tools"],environment);
  assert.equal(result.status,0,result.stderr);
  const artifact=join(root,"bundle");
  assert.ok(existsSync(join(artifact,"sdk",npmTarballName(selected,workspaceVersion()))));
  assert.ok(readFileSync(join(artifact,"README.md"),"utf8").includes("--sdk-import "+selected));
  assertAuthorInputs(root,artifact);
  assertManifest(root,"SHA256SUMS",artifact);
});
test("relocated opt-in author artifact generates and imports against its actual offline installed SDK on both wires", {timeout:180000}, t => {
  const root=fixture(t,"none",true);
  authorInputs(root);
  const binary=resolve(process.env.AIP_BIN || resolve(repo,process.env.CARGO_TARGET_DIR || "target","debug/aip"));
  cpSync(binary,join(root,"target/debug/aip"));
  chmodSync(join(root,"target/debug/aip"),0o755);
  const selected="@aip/author-offline-consumer";
  const result=runPackage(root,["--author-tools"],{...process.env,AIP_NPM_PACKAGE:selected});
  assert.equal(result.status,0,result.stderr);
  assert.equal(JSON.parse(result.stdout).files,9+AUTHOR_CLOSURE.length);
  assertAuthorInputs(root,join(root,"bundle"));
  assertManifest(root,"SOURCE_SHA256SUMS",root);
  assertManifest(root,"SHA256SUMS",join(root,"bundle"));
  const installation=mkdtempSync(join(tmpdir(),"aip-author-installed-"));
  t.after(()=>rmSync(installation,{recursive:true,force:true}));
  const artifact=join(installation,"artifact"), consumer=join(installation,"consumer");
  cpSync(join(root,"bundle"),artifact,{recursive:true});
  // Remove this test's disposable source fixture before executing the
  // relocated product artifact. No checkout lookup or internal SDK imports.
  rmSync(root,{recursive:true,force:true});
  mkdirSync(consumer);
  assert.equal(existsSync(join(installation,"Cargo.toml")),false);
  assert.equal(existsSync(join(artifact,"product")),false);
  assert.equal(existsSync(join(artifact,".git")),false);
  writeFileSync(join(consumer,"package.json"),JSON.stringify({private:true,type:"module"}));
  const env=Object.fromEntries(["PATH","HOME","TMPDIR","LANG"].filter(k=>process.env[k]!==undefined).map(k=>[k,process.env[k]]));
  const run=(program,args,input)=>spawnSync(program,args,{cwd:consumer,env,input,timeout:45000,maxBuffer:16*1024*1024});
  const good=(output)=>{
    assert.ifError(output.error);assert.equal(output.signal,null);
    assert.equal(output.status,0,(output.stdout.toString("utf8")+"\n"+output.stderr.toString("utf8")).slice(0,4000));
    return output.stdout;
  };
  good(run("npm",["install","--offline","--ignore-scripts","--no-audit","--no-fund","--cache",join(installation,"npm-cache"),join(artifact,"sdk",npmTarballName(selected,workspaceVersion()))]));
  const compiler=join(artifact,"bin/aip"),tool=join(artifact,"tools/author-kit.mjs"),example=join(artifact,"examples/author-kit");
  const app=join(example,"app.aip");
  for(const wire of ["decimal","safe"]){
    const out=join(consumer,"kit-"+wire),manifest=join(example,"cases-"+wire+".json");
    const index=JSON.parse(good(run(process.execPath,[tool,app,"--aip",compiler,"--out",out,"--wire",wire,"--helpers","aggregate,write,compose","--requests",manifest,"--sdk-import",selected])));
    assert.equal(index.ok,true);
    assert.equal(index.requests.length,5);
    assert.ok(index.requests.every(r=>r.outcome==="PASS"));
    for(const key of ["executed","authorizationChecked","deploymentChecked","adapterChecked","costMeasured"])assert.equal(index[key],false,key);
    for(const item of index.artifacts){
      const bytes=readFileSync(join(out,item.path));
      assert.equal(createHash("sha256").update(bytes).digest("hex"),item.sha256,item.path);
      assert.equal(bytes.length,item.bytes,item.path);
    }
    const cli=(args,input)=>good(run(compiler,["service",...args],input));
    for(const [name,extra] of [["catalog",[]],["public",["--public"]],["canonical",["--canonical"]],["aggregate-requests",["--aggregate-requests"]],["write-requests",["--write-requests"]]]) {
      assert.deepEqual(readFileSync(join(out,"reports",name+".json")),cli(["catalog",app,"--wire",wire,...extra]),name);
    }
    for(const language of ["ts","python"]){
      for(const [stem,flag] of [["binding",null],["aggregate_requests","--aggregate-requests"],["write_requests","--write-requests"],["compose_requests","--compose-requests"]]){
        const ext=language==="ts"?".ts":".py",direct=join(consumer,"direct-"+wire+"-"+language+"-"+stem+ext);
        const options=[...(flag?[flag,"--binding-import",language==="ts"?"./binding.ts":"binding"]:[]),...(language==="ts"?["--sdk-import",selected]:[])];
        cli(["gen",app,"--wire",wire,"--lang",language,"--out",direct,...options]);
        assert.deepEqual(readFileSync(join(out,language,stem+ext)),readFileSync(direct),stem);
      }
    }
    for(const entry of JSON.parse(readFileSync(manifest,"utf8")).cases){
      const member=["operation","extension"].includes(entry.kind);
      const args=["explain-"+entry.kind,app,"--wire",wire,...(member?["--name",entry.member,"--input-stdin"]:["--request-stdin"]),...(entry.kind==="read"?["--now",entry.now]:[])];
      assert.deepEqual(readFileSync(join(out,"requests",entry.name+".json")),cli(args,readFileSync(join(example,entry.file))),entry.name);
    }
    const imported=join(out,"ts","binding.ts");
    // Use actual generated modules with the installed package, without
    // calling a service. The sidecars import the matching full binding.
    const tsc=join(repo,"product/sdk-toolchain/node_modules/.bin/tsc");
    good(run(tsc,["--noEmit","--strict","--module","NodeNext","--moduleResolution","NodeNext","--target","ES2022","--lib","ES2022,DOM","--allowImportingTsExtensions",imported,join(out,"ts/aggregate_requests.ts"),join(out,"ts/write_requests.ts"),join(out,"ts/compose_requests.ts")]));
    good(run(process.execPath,["--input-type=module","-e","import assert from 'node:assert/strict'; import {pathToFileURL} from 'node:url'; const stem=process.argv[1]; for(const name of ['binding','aggregate_requests','write_requests','compose_requests'])assert.ok(await import(pathToFileURL(stem+'/'+name+'.ts').href)); assert.ok(new URL(import.meta.resolve(process.argv[2])).pathname.includes('/node_modules/'));",join(out,"ts"),selected]));
  }
  // Invalid package specifier is refused before creating a workspace.
  for(const specifier of ["https://example.invalid/sdk","@aip/sdk\n","../sdk"]){
    const invalid=run(process.execPath,[tool,app,"--aip",compiler,"--out",join(consumer,"bad-kit"),"--sdk-import",specifier]);
    assert.equal(invalid.status,1,invalid.stdout.toString());
    assert.equal(JSON.parse(invalid.stderr.toString()).code,"BAD_ARGS");
    assert.equal(existsSync(join(consumer,"bad-kit")),false);
  }
});
