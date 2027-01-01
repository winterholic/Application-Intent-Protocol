import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, cpSync, existsSync, mkdtempSync, mkdirSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { after, before, test } from "node:test";
import { npmTarballName, protocolVersion, releaseConfig, sdkPackageManifest, workspaceVersion } from "../tools/version.mjs";

const testDir = dirname(fileURLToPath(import.meta.url));
const productDir = resolve(testDir, "..");
const repoDir = resolve(productDir, "..");
const buildScript = join(productDir, "tools", "build-sdk.mjs");
const tsc = join(repoDir, "product", "sdk-toolchain", "node_modules", ".bin", "tsc");
const suiteRoot = mkdtempSync(join(tmpdir(), `aip-product-sdk-${process.pid}-`));
const packageDir = join(suiteRoot, "dist", "sdk");
const packDir = join(suiteRoot, "pack");
let tarballPath;
let packedFiles;
const packageSpecifier = JSON.stringify(releaseConfig().npmPackage);

function run(program, args, options = {}) {
  return spawnSync(program, args, {
    cwd: options.cwd ?? repoDir,
    encoding: "utf8",
    timeout: options.timeout ?? 20_000,
    maxBuffer: 4 * 1024 * 1024,
    env: { ...process.env, npm_config_cache: join(suiteRoot, "npm-cache") },
    ...options,
  });
}

function assertCommandOk(result, label) {
  assert.equal(result.error, undefined, `${label} process error: ${result.error?.message}`);
  assert.equal(result.signal, null, `${label} was terminated by ${result.signal}`);
  assert.equal(result.status, 0, `${label} failed:\n${result.stdout}\n${result.stderr}`);
}

function walkFiles(directory, prefix = "") {
  return readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
    const relativePath = join(prefix, entry.name);
    const absolutePath = join(directory, entry.name);
    return entry.isDirectory() ? walkFiles(absolutePath, relativePath) : [relativePath];
  });
}

before(() => {
  mkdirSync(packDir, { recursive: true });
  const built = run(process.execPath, [buildScript, "--out", packageDir]);
  assertCommandOk(built, "SDK package build");

  const packed = run("npm", ["pack", "--offline", "--ignore-scripts", "--json", "--pack-destination", packDir, packageDir]);
  assertCommandOk(packed, "offline npm pack");
  const result = JSON.parse(packed.stdout);
  assert.equal(result.length, 1);
  tarballPath = join(packDir, result[0].filename);
  packedFiles = result[0].files.map((file) => file.path);
});

after(() => rmSync(suiteRoot, { recursive: true, force: true }));

test("build emits the installable SDK JS and declaration closure with publishable metadata", () => {
  const manifest = JSON.parse(readFileSync(join(packageDir, "package.json"), "utf8"));
  const config = releaseConfig();
  assert.equal(manifest.name, config.npmPackage);
  assert.equal(manifest.version, workspaceVersion());
  assert.equal(manifest.private, undefined, "a publishable package must not be private");
  assert.equal(manifest.license, "MIT");
  assert.equal(manifest.type, "module");
  assert.deepEqual(manifest.exports["."], {
    types: "./product/sdk/index.d.ts",
    import: "./product/sdk/index.js",
  });
  assert.deepEqual(manifest.files, ["product/sdk", "README.md", "LICENSE"]);
  assert.deepEqual(manifest.repository, { type: "git", url: `git+${config.repository}.git` });
  assert.deepEqual(manifest.aip, { protocol: protocolVersion() });
  assert.deepEqual(manifest.publishConfig, { access: "public" });
  assert.deepEqual(manifest, sdkPackageManifest());
  const readme = readFileSync(join(packageDir, "README.md"), "utf8");
  const expectedReadme = readFileSync(join(productDir, "sdk", "README.md"), "utf8").replaceAll("@aip/sdk", manifest.name)
    .replaceAll("<SDK-tarball>.tgz", npmTarballName(manifest.name, manifest.version));
  assert.equal(readme, expectedReadme);
  assert.ok(readme.includes("npm install " + manifest.name));
  assert.ok(readme.includes("npm install --offline ./" + basename(tarballPath)), "offline install names the actual packed file");
  assert.ok(readme.includes('from "' + manifest.name + '"'));
  if (manifest.name !== "@aip/sdk") {
    assert.ok(!readme.includes('from "@aip/sdk"') && !readme.split("\n").includes("npm install @aip/sdk"), "artifact instructions must name the installed module");
  }


  const files = walkFiles(packageDir);
  assert.ok(files.includes("product/sdk/index.js"));
  assert.ok(files.includes("product/sdk/index.d.ts"));
  assert.ok(files.includes("product/sdk/transport/typed.js"));
  assert.ok(files.includes("product/sdk/transport/transport.js"));
  assert.ok(files.includes("product/sdk/engine/cache.js"));
  assert.ok(files.includes("product/sdk/engine/generic.d.ts"));
  assert.ok(files.includes("product/sdk/engine/owned-data.js"));
  assert.ok(files.includes("product/sdk/engine/owned-data.d.ts"));
  assert.ok(files.includes("product/sdk/transport/json-validation.js"));
  assert.ok(files.includes("product/sdk/transport/json-validation.d.ts"));
  assert.ok(files.includes("LICENSE"));
  assert.ok(files.includes("README.md"));
  assert.ok(!files.some((name) => name.includes("spike")), "internal spike paths must not be built into the package");
  // X10: the declarations and modules must not re-export or import through a spike directory name either.
  for (const file of files.filter((name) => name.endsWith(".js") || name.endsWith(".d.ts") || name.endsWith(".json") || name.endsWith(".md"))) {
    assert.ok(!/spikes\/|spike-v\d/u.test(readFileSync(join(packageDir, file), "utf8")), `${file} mentions an internal spike path`);
  }

  for (const file of files.filter((name) => name.endsWith(".js") || name.endsWith(".d.ts"))) {
    const contents = readFileSync(join(packageDir, file), "utf8");
    assert.ok(!contents.includes(repoDir), `${file} must not embed an absolute checkout path`);
    const specifiers = [...contents.matchAll(/(?:\bfrom\s*|\bimport\s*)["']([^"']+)["']/gu)].map((match) => match[1]);
    for (const specifier of specifiers) {
      assert.ok(!isAbsolute(specifier), `${file} must not import an absolute path`);
      if (!specifier.startsWith(".")) continue;
      const resolved = resolve(dirname(join(packageDir, file)), specifier);
      const insidePackage = relative(packageDir, resolved);
      assert.ok(insidePackage === "" || (!insidePackage.startsWith(`..${sep}`) && insidePackage !== ".."), `${file} import escapes the package: ${specifier}`);
      let dependency = resolved;
      if (file.endsWith(".js")) assert.ok(specifier.endsWith(".js"), `${file} runtime import must use compiled JavaScript: ${specifier}`);
      else if (specifier.endsWith(".ts")) dependency = resolved.replace(/\.ts$/u, ".d.ts");
      else if (specifier.endsWith(".js") && !existsSync(resolved)) dependency = resolved.replace(/\.js$/u, ".d.ts");
      assert.ok(existsSync(dependency), `${file} relative dependency is packaged: ${specifier}`);
    }
  }

  assert.ok(packedFiles.includes("product/sdk/index.js"));
  assert.ok(packedFiles.includes("product/sdk/index.d.ts"));
  assert.ok(packedFiles.includes("product/sdk/engine/owned-data.js"));
  assert.ok(packedFiles.includes("product/sdk/engine/owned-data.d.ts"));
  assert.ok(packedFiles.includes("LICENSE") && packedFiles.includes("README.md") && packedFiles.includes("package.json"));
  assert.deepEqual(packedFiles.filter((name) => name.includes("spike")), [], "the tarball must not expose internal spike paths");
  assert.ok(readFileSync(tarballPath).byteLength > 0);
});

test("an offline-installed consumer forwards the JWT and reuses the shared read cache", () => {
  const consumerDir = join(suiteRoot, "consumer");
  mkdirSync(consumerDir);
  writeFileSync(join(consumerDir, "package.json"), JSON.stringify({ type: "module" }));
  assertCommandOk(run("npm", ["install", "--offline", "--ignore-scripts", "--no-audit", "--no-fund", tarballPath], { cwd: consumerDir }), "offline consumer npm install");

  const runtimePath = join(consumerDir, "runtime.mjs");
  writeFileSync(runtimePath, `
import assert from "node:assert/strict";
import { connect, consumeEventWebSocket, WriteUnsettled, SDK_VERSION, SDK_IDENTITY, SDK_PROTOCOL, protocolWarning } from ${packageSpecifier};

assert.equal(typeof WriteUnsettled, "function");
assert.equal(typeof consumeEventWebSocket, "function");
assert.equal(SDK_VERSION, ${JSON.stringify(workspaceVersion())});
assert.equal(SDK_IDENTITY, "typescript/" + SDK_VERSION);
assert.equal(SDK_PROTOCOL, ${JSON.stringify(protocolVersion())});
// A different protocol major is a warning text, never a throw; same major, a newer minor and an absent value are fine.
assert.equal(protocolWarning(SDK_PROTOCOL), undefined);
assert.equal(protocolWarning("aip-protocol/" + SDK_PROTOCOL.split("/")[1].split(".")[0] + ".9"), undefined);
assert.equal(protocolWarning(undefined), undefined);
assert.equal(protocolWarning(null), undefined);
for (const other of ["aip-protocol/9.0", "aip-protocol/0.1", "nonsense", 7, {}]) assert.match(protocolWarning(other), /different major/u);
const fingerprint = "1234567890abcdef1234567890abcdef1234567890abcdef1234567890abcdef";
const binding = {
  fingerprint,
  idWire: "decimal-string-v13",
  readDescriptors: { Event: { root: true, maxRows: 10, fields: { id: { type: "Id", nullable: false }, title: { type: "Text", nullable: false } }, traverse: {} } },
};
const calls = [];
const fetchMock = async (url, init) => {
  const path = new URL(url).pathname;
  calls.push({ path, authorization: init.headers.authorization, sdk: init.headers["x-aip-sdk"] });
  if (path === "/session") return new Response(JSON.stringify({ ok: true, principal: { actorId: "17" }, remainingMs: 60_000 }), { status: 200 });
  assert.equal(path, "/read");
  assert.equal(init.headers["x-aip-contract"], fingerprint);
  assert.deepEqual(JSON.parse(init.body), { query: { read: "Event", select: ["id", "title"] } });
  return new Response(JSON.stringify({ ok: true, rows: [{ id: "1", title: "cached" }], deps: ["Event"], maxAgeMs: 5_000, contractFingerprint: fingerprint }), { status: 200 });
};
const client = connect("http://aip.test", "production-access-token", binding, fetchMock);
assert.equal(typeof client.subscribeReadWebSocket, "function");
assert.deepEqual(await client.session(), { actorId: "17" });
const query = { read: "Event", select: ["id", "title"] };
const first = await client.read(query);
assert.equal(first.cached, false);
assert.deepEqual(first.rows, [{ id: "1", title: "cached" }]);
const second = await client.read(query);
assert.equal(second.cached, true);
// Every request declares the SDK; the value is diagnostics for the server and the caller's own headers are kept.
assert.deepEqual(calls, [
  { path: "/session", authorization: "Bearer production-access-token", sdk: SDK_IDENTITY },
  { path: "/read", authorization: "Bearer production-access-token", sdk: SDK_IDENTITY },
]);
`);
  assertCommandOk(run(process.execPath, [runtimePath], { cwd: consumerDir }), "installed SDK runtime consumer");
});

test("the installed declarations preserve strict typed reads and reject hidden fields", () => {
  const consumerDir = join(suiteRoot, "type-consumer");
  mkdirSync(consumerDir);
  writeFileSync(join(consumerDir, "package.json"), JSON.stringify({ type: "module" }));
  assertCommandOk(run("npm", ["install", "--offline", "--ignore-scripts", "--no-audit", "--no-fund", tarballPath], { cwd: consumerDir }), "offline type consumer npm install");

  const source = `
import { connect, consumeEventWebSocket, type EventReconnectPolicy, type EventResumeError, type ContractBinding, type ApplyResult, type BundleResult, type ComposeResult, type WriteExtensionResult } from ${packageSpecifier};
const contract = {
  Event: { root: true, fields: { id: "" as string, title: "" as string }, traverse: {}, traverseMany: { comments: { target: "Comment", select: "body", maxLimit: 3 } }, filterFields: {}, filter: "", sort: "id" as "id" | "title", maxRows: 10, maxOffset: 20, cursor: true },
  Comment: { root: false, fields: { body: "" as string }, traverse: {}, filterFields: {}, filter: "", sort: "", maxRows: 0 },
  Audit: { root: true, fields: { id: "" as string }, traverse: {}, filterFields: {}, filter: "", sort: "id", maxRows: 5 },
} as const;
const binding = {
  fingerprint: "1234567890abcdef1234567890abcdef1234567890abcdef1234567890abcdef",
  readDescriptors: {
    Event: { root: true, maxRows: 10, fields: { id: { type: "Id", nullable: false }, title: { type: "Text", nullable: false } }, traverse: {}, traverseMany: { comments: { target: "Comment", select: ["body"], maxLimit: 3 } } },
    Comment: { root: false, maxRows: 0, fields: { body: { type: "Text", nullable: false } }, traverse: {} },
    Audit: { root: true, maxRows: 5, fields: { id: { type: "Id", nullable: false } }, traverse: {} },
  },
  idWire: "decimal-string-v13",
  __contract: undefined as unknown as typeof contract,
  __apply: {},
} as const satisfies ContractBinding<typeof contract> & { readonly idWire: "decimal-string-v13"; readonly __apply: {} };
const client = connect("https://aip.test", "jwt-access-token", binding);
function retryGuidance(result: ApplyResult<number> | BundleResult<{}> | ComposeResult<{}> | WriteExtensionResult<{}>) {
  if (!result.ok) {
    const retry: "never" | "later" | "check-first" | "reauthenticate" | undefined = result.retry;
    return retry;
  }
}
void retryGuidance;
// @ts-expect-error retry is the four-value server guidance, not an arbitrary string
const invalidRetry: ApplyResult<number> = { ok: false, code: "WIRE.BAD_VALUE", retry: "sometimes" };
void invalidRetry;
const reconnect: EventReconnectPolicy = { maxReconnects: 2, initialDelayMs: 100, maxDelayMs: 500 };
function eventResume(error: EventResumeError): string { return error.lastCursor; }
void eventResume;
const streamOptions = { url: "wss://aip.test/events/socket", token: "jwt-access-token", sessionExpiresAtMs: 123,
  subscription: { stream: "notifications", after: "0", contractFingerprint: binding.fingerprint }, onEvent: () => undefined };
function eventConsume() {
  const checkpoint: Promise<string> = consumeEventWebSocket({ ...streamOptions, reconnect });
  // @ts-expect-error reconnect is explicitly required, not a silent default
  consumeEventWebSocket(streamOptions);
  return checkpoint;
}
void eventConsume;
async function check() {
  const result = await client.read({ read: "Event", select: ["title"] as const });
  const title: string = result.rows[0].title;
  for await (const update of client.subscribeReadWebSocket({ read: "Event", select: ["title"] as const })) {
    const wsTitle: string = update.rows[0].title;
    void wsTitle;
    // @ts-expect-error query WS row shape excludes unselected fields
    void update.rows[0].id;
    // @ts-expect-error query WS result is deeply readonly
    update.rows[0].title = "mutate";
    break;
  }
  // @ts-expect-error query WS selection excludes hidden fields
  client.subscribeReadWebSocket({ read: "Event", select: ["hidden"] as const });
  const many = await client.read({ read: "Event", select: ["id", { comments: { select: ["body"], limit: 2 } }], offset: 20 });
  await client.read({ read: "Event", select: ["id"], after: { id: "1" } });
  await client.read({ read: "Event", select: ["id"], sort: [{ field: "id" }], after: { id: "1" } });
  await client.read({ read: "Event", select: ["id", "title"], sort: [{ field: "title" }], after: { title: "next", id: "1" } });
  // @ts-expect-error after values retain the generated field type
  await client.read({ read: "Event", select: ["id"], after: { title: 5, id: "1" } });
  // @ts-expect-error after keys are limited to id and allowed sort fields
  await client.read({ read: "Event", select: ["id"], after: { body: "hidden", id: "1" } });
  const commentBody: string = many.rows[0].comments[0].body;
  void commentBody;
  // @ts-expect-error child select is closed by the generated 1:N descriptor
  await client.read({ read: "Event", select: [{ comments: { select: ["secret"] } }] });
  // @ts-expect-error offset requires a generated opt-in
  await client.read({ read: "Audit", select: ["id"], offset: 1 });
  // @ts-expect-error cursor requires a generated opt-in
  await client.read({ read: "Audit", select: ["id"], after: { id: "1" } });
  // @ts-expect-error fields omitted from the projection are inaccessible
  const absent: string = result.rows[0].id;
  return [title, absent];
}
void check;
`;
  const consumerPath = join(consumerDir, "consumer.ts");
  writeFileSync(consumerPath, source);
  const compilerArgs = ["--noEmit", "--strict", "--module", "NodeNext", "--moduleResolution", "NodeNext", "--target", "ES2022", "--lib", "ES2022,DOM", consumerPath];
  assertCommandOk(run(tsc, compilerArgs, { cwd: consumerDir }), "strict NodeNext positive type consumer");

  const invalidSource = source.replace("  // @ts-expect-error fields omitted from the projection are inaccessible\n", "");
  assert.notEqual(invalidSource, source);
  const negativePath = join(consumerDir, "consumer-negative.ts");
  writeFileSync(negativePath, invalidSource);
  const negative = run(tsc, [...compilerArgs.slice(0, -1), negativePath], { cwd: consumerDir });
  assert.notEqual(negative.status, 0, "the hidden field access must fail without its negative-control marker");
  assert.match(`${negative.stdout}\n${negative.stderr}`, /Property 'id' does not exist/u);
});

test("invalid arguments and existing directories, files, or symlinks preserve caller data", () => {
  for (const args of [[], ["--out", ""], ["--out", join(suiteRoot, "unused"), "--unknown"]]) {
    const output = run(process.execPath, [buildScript, ...args]);
    assert.notEqual(output.status, 0);
    assert.equal(JSON.parse(output.stderr).code, "BAD_ARGS");
  }
  const directory = join(suiteRoot, "existing-output");
  mkdirSync(directory);
  const directoryMarker = join(directory, "marker.txt");
  writeFileSync(directoryMarker, "preserve directory\n");
  const marker = join(suiteRoot, "owned-marker");
  writeFileSync(marker, "preserve file\n");
  const link = join(suiteRoot, "linked-output");
  symlinkSync(marker, link);
  for (const out of [directory, marker, link]) {
    const output = run(process.execPath, [buildScript, "--out", out]);
    assert.notEqual(output.status, 0);
    assert.equal(JSON.parse(output.stderr).code, "OUTPUT_EXISTS");
    assert.equal(readFileSync(directoryMarker, "utf8"), "preserve directory\n");
    assert.equal(readFileSync(marker, "utf8"), "preserve file\n");
    assert.equal(readFileSync(link, "utf8"), "preserve file\n");
  }
  assert.deepEqual(readdirSync(directory), ["marker.txt"]);
});

test("a checkout without the SDK compiler reports the bootstrap command and creates no output", () => {
  const checkout = join(suiteRoot, "fresh-checkout");
  const isolatedBuilder = join(checkout, "product", "tools", "build-sdk.mjs");
  mkdirSync(dirname(isolatedBuilder), { recursive: true });
  writeFileSync(isolatedBuilder, readFileSync(buildScript));
  writeFileSync(join(dirname(isolatedBuilder), "version.mjs"), readFileSync(join(productDir, "tools", "version.mjs")));
  writeFileSync(join(dirname(isolatedBuilder), "sdk-relocation.mjs"), readFileSync(join(productDir, "tools", "sdk-relocation.mjs")));
  const outputDir = join(checkout, "output-parent", "sdk");

  const output = run(process.execPath, [isolatedBuilder, "--out", outputDir], { cwd: checkout });

  assert.notEqual(output.status, 0);
  const diagnostic = JSON.parse(output.stderr);
  assert.equal(diagnostic.code, "SDK_TOOLCHAIN_MISSING");
  assert.match(diagnostic.msg, /npm ci --prefix product\/sdk-toolchain/u);
  assert.equal(existsSync(dirname(outputDir)), false);
});

// Compile the actual installed documentation, using its exact module-name
// substitutions and executable NodeNext paths rather than a second recipe.
import { source as ordinaryWriteSource } from "./fixtures/ordinary-write-sidecar-source.mjs";
function verifyOrdinaryWriteReadme(consumer, name, wire) {
  const readme = readFileSync(join(consumer, "node_modules", name, "README.md"), "utf8");
  const section = readme.split("### 일반 create: Time/Url 및 DB 기본값 생략\n")[1]?.split("전체 설명은 저장소의")[0];
  assert.ok(section, "installed SDK documents the explicit write helper");
  const commands = section.match(/```sh\n([\s\S]*?)\n```/u)?.[1].split("\n");
  const example = section.match(/```ts\n([\s\S]*?)\n```/u)?.[1];
  assert.ok(example && commands?.length === 2);
  const dir = join(consumer, `write-docs-${wire}`); mkdirSync(dir);
  writeFileSync(join(dir,"app.aip"), ordinaryWriteSource);
  const binary = process.env.AIP_BIN || resolve(repoDir,process.env.CARGO_TARGET_DIR||"target","debug/aip");
  for (const line of commands) {
    const [program,...args] = line.split(" ");
    assert.equal(program,"aip");
    assert.equal(args[args.indexOf("--sdk-import")+1], name, "both documented generators need the installed SDK name");
    args[args.indexOf("--wire")+1] = wire;
    assertCommandOk(run(binary,args,{cwd:dir}), `installed README ordinary write generation (${name}, ${wire})`);
  }
  const source = `declare const accessToken: string;\n${wire === "safe" ? example.replace('const owner: Id<"Editor"> = "1";', 'const owner: Id<"Editor"> = 1;') : example}\n`;
  writeFileSync(join(dir,"example.ts"),source);
  assertCommandOk(run(tsc,["--strict","--module","NodeNext","--moduleResolution","NodeNext","--target","ES2022","--lib","ES2022,DOM","example.ts"],{cwd:dir}), `installed README compiled with exact package name (${name}, ${wire})`);
  // The compiled sidecar can resolve its relative binding and SDK import from
  // the installed ESM package. Do not execute the external example URL.
  assertCommandOk(run(process.execPath,["--input-type=module","-e",`import assert from 'node:assert/strict'; const module=await import('./writes.js'); assert.equal(module.writeSidecarVersion,'aip-ordinary-write-sidecar/1'); assert.ok(new URL(import.meta.resolve(${JSON.stringify(name)})).pathname.includes('/node_modules/'));`],{cwd:dir}),`installed README ESM write sidecar import (${name}, ${wire})`);
}

test("a configured package name agrees across the offline artifact, ESM import, and declarations", () => {
  // This is a local synthetic package-name override, not an approved registry name.
  const name = "@aip-package-probe/neutral-sdk";
  const overrideEnv = { ...process.env, AIP_NPM_PACKAGE: name, npm_config_cache: join(suiteRoot, "override-cache") };
  const overridePackage = join(suiteRoot, "override-package");
  const overridePack = join(suiteRoot, "override-pack");
  const consumer = join(suiteRoot, "override-consumer");
  mkdirSync(overridePack); mkdirSync(consumer);
  assertCommandOk(run(process.execPath, [buildScript, "--out", overridePackage], { env: overrideEnv }), "configured SDK build");
  const manifest = JSON.parse(readFileSync(join(overridePackage, "package.json"), "utf8"));
  assert.equal(manifest.name, name);
  const readme = readFileSync(join(overridePackage, "README.md"), "utf8");
  assert.ok(readme.includes("npm install " + name));
  assert.ok(readme.includes('from "' + name + '"'));
  assert.ok(!readme.includes("@aip/sdk"));
  const packed = run("npm", ["pack", "--offline", "--ignore-scripts", "--json", "--pack-destination", overridePack, overridePackage], { env: overrideEnv });
  assertCommandOk(packed, "configured offline npm pack");
  const archive = join(overridePack, JSON.parse(packed.stdout)[0].filename);
  assert.ok(readme.includes("npm install --offline ./" + basename(archive)));
  writeFileSync(join(consumer, "package.json"), JSON.stringify({ type: "module" }));
  assertCommandOk(run("npm", ["install", "--offline", "--ignore-scripts", "--no-audit", "--no-fund", archive], { cwd: consumer }), "configured offline npm install");
  const source = `import { connect, SDK_VERSION } from ${JSON.stringify(name)};\nexport const connectClient: typeof connect = connect;\nif (typeof SDK_VERSION !== "string") throw new Error("wrong SDK");\n`;
  const entry = join(consumer, "consumer.ts");
  writeFileSync(entry, source);
  assertCommandOk(run(tsc, ["--strict", "--module", "NodeNext", "--moduleResolution", "NodeNext", "--target", "ES2022", "--lib", "ES2022,DOM", entry], { cwd: consumer }), "configured-name installed type consumer");
  assertCommandOk(run(process.execPath, [join(consumer, "consumer.js")], { cwd: consumer }), "configured-name installed ESM consumer");
  for (const wire of ["decimal", "safe"]) verifyOrdinaryWriteReadme(consumer, name, wire);
});

test("an offline-installed generated-shaped durable and stream consumer retains types and real native bytes", () => {
  const consumer = join(suiteRoot, "managed-consumer");
  mkdirSync(consumer);
  writeFileSync(join(consumer, "package.json"), JSON.stringify({ type: "module" }));
  assertCommandOk(run("npm", ["install", "--offline", "--ignore-scripts", "--no-audit", "--no-fund", tarballPath], { cwd: consumer }), "offline managed consumer install");
  // Neutral generated-shaped fixture: the binding carries the same explicit
  // OperationBinding phantom types and descriptors as a generated TS module.
  // It is not a claim that the current compiler binary generated this fixture.
  writeFileSync(join(consumer, "binding.ts"), `
import type { OperationBinding } from ${packageSpecifier};
type Operations = {
  summarize: { input: { text: string }; output: { length: number } };
  progress: { input: { text: string }; chunk: { text: string }; output: { count: number } };
};
const dependencies = { worker: [], authorization: ["database"] };
export const contract: OperationBinding<{}, {}, {}, {}, Operations> = {
  fingerprint: "1234567890abcdef1234567890abcdef1234567890abcdef1234567890abcdef",
  idWire: "safe-number-v13", readDescriptors: {}, extensions: {},
  operations: {
    summarize: { lifetime: "durable", effect: "none", deadlineMs: 1000, dependencies,
      input: { text: { type: "Text", nullable: false } }, output: { length: { type: "Int", nullable: false } } },
    progress: { lifetime: "stream", effect: "none", deadlineMs: 1000, dependencies, maxChunks: 3, maxBytes: 1000,
      input: { text: { type: "Text", nullable: false } }, chunk: { text: { type: "Text", nullable: false } },
      output: { count: { type: "Int", nullable: false } } },
  },
};
`);
  const source = `
import { connect } from ${packageSpecifier};
import { contract } from "./binding.js";
const client = connect("http://aip.test", "sample-token", contract);
async function use() {
  if (!client.jobs || !client.files || !client.events) throw new Error("durable binding required");
  const receipt = await client.jobs.enqueue("summarize", { text: "sample" }, { key: "sample-1" });
  const result = await client.jobs.result(receipt.id, "summarize");
  const length: number = result.length;
  // @ts-expect-error an unknown operation name is rejected
  await client.jobs.enqueue("notDeclared", { text: "sample" }, { key: "sample-1" });
  // @ts-expect-error typed input retains its declared string
  await client.jobs.enqueue("summarize", { text: 42 }, { key: "sample-1" });
  // @ts-expect-error job results are readonly
  result.length = 4;
  const file = await client.files.get("sample-file");
  const native: Uint8Array = file.bytes;
  native.set(native.slice());
  const count: number = [...file.bytes].length;
  // @ts-expect-error metadata is readonly
  file.name = "changed";
  const stream = client.stream("progress", { text: "sample" });
  for await (const chunk of stream) { const text: string = chunk.text; void text; }
  const progress: number = (await stream.result).count;
  // @ts-expect-error a durable operation has no stream chunk
  client.stream("summarize", { text: "sample" });
  return [length, count, progress];
}
void use;
`;
  const consumerPath = join(consumer, "consumer.ts");
  writeFileSync(consumerPath, source);
  const compilerArgs = ["--strict", "--module", "NodeNext", "--moduleResolution", "NodeNext", "--target", "ES2022", "--lib", "ES2022,DOM"];
  const compiled = join(consumer, "compiled");
  assertCommandOk(run(tsc, [...compilerArgs, "--outDir", compiled, consumerPath], { cwd: consumer }), "installed durable/stream consumer and binding");
  const negativePath = join(consumer, "negative.ts");
  writeFileSync(negativePath, source.replace("  // @ts-expect-error an unknown operation name is rejected\n", ""));
  const negative = run(tsc, [...compilerArgs, "--noEmit", negativePath], { cwd: consumer });
  assert.notEqual(negative.status, 0, "unknown operation must fail without the expected-error marker");
  assert.match(negative.stdout + negative.stderr, /notDeclared/u);
  const runtimePath = join(consumer, "runtime.mjs");
  writeFileSync(runtimePath, `
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { connect, SDK_IDENTITY } from ${packageSpecifier};
import { contract } from "./compiled/binding.js";
const id = "9d05f3a0-29ef-4efc-9000-4c5e3f3eb10d";
const requests = [];
const ok = fields => ({ ok: true, contractFingerprint: contract.fingerprint, ...fields });
const server = createServer(async (req, res) => {
  try {
    let raw = "";
    for await (const chunk of req) raw += chunk;
    const body = JSON.parse(raw);
    requests.push({ path: req.url, body, auth: req.headers.authorization, sdk: req.headers["x-aip-sdk"], contract: req.headers["x-aip-contract"] });
    let reply;
    switch (req.url) {
      case "/session": reply = { ok: true, principal: { actorId: "1" }, remainingMs: 60000 }; break;
      case "/jobs/enqueue": reply = ok({ run: { id, operation: "summarize", state: "QUEUED", attempt: 0 } }); break;
      case "/jobs/result": reply = ok({ id, operation: "summarize", output: { length: 6 } }); break;
      case "/files/get": reply = ok({ file: { id, bucket: "reports", name: "sample.bin", mediaType: "application/octet-stream", size: 3 }, base64: "AQID" }); break;
      case "/operation/stream":
        res.writeHead(200, { "content-type": "text/event-stream" });
        res.write("event: chunk\\ndata: " + JSON.stringify({ seq: 1, chunk: { text: "sample" } }) + "\\n\\n");
        res.end("event: done\\ndata: " + JSON.stringify(ok({ output: { count: 1 }, chunks: 1 })) + "\\n\\n");
        return;
      default: reply = { ok: false, code: "WIRE.NOT_EXPOSED" };
    }
    res.writeHead(200, { "content-type": "application/json" }); res.end(JSON.stringify(reply));
  } catch { res.destroy(); }
});
await new Promise((resolve, reject) => { server.once("error", reject); server.listen(0, "127.0.0.1", resolve); });
try {
  const client = connect("http://127.0.0.1:" + server.address().port, "sample-token", contract);
  const { jobs, files, events } = client;
  assert.ok(jobs && files && events);
  const job = await jobs.enqueue("summarize", { text: "sample" }, { key: "sample-1" });
  assert.deepEqual(job, { id, status: "QUEUED" });
  assert.deepEqual(await jobs.result(job.id, "summarize"), { length: 6 });
  const first = await files.get(id);
  assert.ok(first.bytes instanceof Uint8Array && Object.isFrozen(first));
  first.bytes.set([9], 0);
  const second = await files.get(id);
  assert.deepEqual([...first.bytes], [9, 2, 3]);
  assert.deepEqual([...second.bytes], [1, 2, 3]);
  assert.notEqual(first.bytes.buffer, second.bytes.buffer);
  const stream = client.stream("progress", { text: "sample" });
  const chunks = [];
  for await (const chunk of stream) chunks.push(chunk);
  assert.deepEqual(chunks, [{ text: "sample" }]);
  assert.deepEqual(await stream.result, { count: 1 });
  assert.deepEqual(requests.map(r => r.path), ["/session", "/jobs/enqueue", "/jobs/result", "/files/get", "/files/get", "/operation/stream"]);
  for (const request of requests) {
    assert.equal(request.auth, "Bearer sample-token");
    assert.equal(request.sdk, SDK_IDENTITY);
    if (request.path !== "/session") assert.equal(request.contract, contract.fingerprint);
  }
  assert.deepEqual(requests[1].body, { operation: "summarize", input: { text: "sample" }, key: "sample-1", delayMs: 0 });
} finally {
  const closed = new Promise((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
  server.closeAllConnections();
  await closed;
}
`);
  assertCommandOk(run(process.execPath, [runtimePath], { cwd: consumer }), "installed managed consumer real local HTTP runtime");
});

test("the compiler refuses a product SDK dependency outside its formal source root", () => {
  const checkout = join(suiteRoot, "outside-sdk-root");
  mkdirSync(checkout);
  const copy = name => {
    const to = join(checkout, name);
    mkdirSync(dirname(to), { recursive: true });
    cpSync(join(repoDir, name), to, { recursive: true });
  };
  for (const name of ["Cargo.toml", "crates/aip-protocol/src/lib.rs", "product/release.config.json",
    "product/sdk", "product/tools/version.mjs", "product/tools/build-sdk.mjs", "product/tools/sdk-relocation.mjs", "LICENSE"]) copy(name);
  const toolchain = join(checkout, "product/sdk-toolchain/node_modules");
  mkdirSync(dirname(toolchain), { recursive: true });
  symlinkSync(join(repoDir, "product/sdk-toolchain/node_modules"), toolchain, "dir");
  writeFileSync(join(checkout, "product/foreign.ts"), "export const outside = 1;\n");
  const entry = join(checkout, "product/sdk/index.ts");
  writeFileSync(entry, readFileSync(entry, "utf8") + '\nexport { outside } from "../foreign.ts";\n');
  const out = join(checkout, "bundle");
  const result = run(process.execPath, [join(checkout, "product/tools/build-sdk.mjs"), "--out", out], { cwd: checkout });
  assert.notEqual(result.status, 0);
  const diagnostic = JSON.parse(result.stderr);
  assert.equal(diagnostic.code, "BUILD_FAILED");
  assert.match(diagnostic.msg, /rootDir|TS6059/u);
  assert.equal(existsSync(out), false);
});

test("the formal compiler builds identical SDK bytes without a historical PoC checkout", () => {
  const checkout = join(suiteRoot, "formal-toolchain-only");
  mkdirSync(checkout);
  for (const name of ["Cargo.toml", "crates/aip-protocol/src/lib.rs", "product/release.config.json",
    "product/sdk", "product/sdk-toolchain/package.json", "product/sdk-toolchain/package-lock.json",
    "product/tools/version.mjs", "product/tools/build-sdk.mjs", "product/tools/sdk-relocation.mjs", "LICENSE"]) {
    const to = join(checkout, name);
    mkdirSync(dirname(to), { recursive: true });
    cpSync(join(repoDir, name), to, { recursive: true });
  }
  symlinkSync(join(repoDir, "product/sdk-toolchain/node_modules"), join(checkout, "product/sdk-toolchain/node_modules"), "dir");
  assert.equal(existsSync(join(checkout, "spikes")), false);
  const out = join(checkout, "bundle");
  assertCommandOk(run(process.execPath, [join(checkout, "product/tools/build-sdk.mjs"), "--out", out], { cwd: checkout }), "formal independent SDK compiler");
  const expected = walkFiles(packageDir).sort();
  assert.deepEqual(walkFiles(out).sort(), expected);
  for (const name of expected) assert.deepEqual(readFileSync(join(out, name)), readFileSync(join(packageDir, name)), name);
});

test("the actual formal builder rejects historical staging output rather than relocating it", () => {
  const checkout = join(suiteRoot, "historical-emitter");
  mkdirSync(checkout);
  for (const name of ["Cargo.toml", "crates/aip-protocol/src/lib.rs", "product/release.config.json",
    "product/sdk/README.md", "product/tools/version.mjs", "product/tools/build-sdk.mjs",
    "product/tools/sdk-relocation.mjs", "LICENSE"]) {
    const to = join(checkout, name);
    mkdirSync(dirname(to), { recursive: true });
    cpSync(join(repoDir, name), to, { recursive: true });
  }
  const compiler = join(checkout, "product/sdk-toolchain/node_modules/.bin/tsc");
  mkdirSync(dirname(compiler), { recursive: true });
  // A controlled compiler-output fixture, not the actual compiler. The
  // product builder itself runs normally and must own cleanup on refusal.
  writeFileSync(compiler, `#!/usr/bin/env node
const { mkdirSync, writeFileSync } = require("node:fs");
const { join, resolve } = require("node:path");
const out = process.argv[process.argv.indexOf("--outDir") + 1];
const historical = resolve(out, "../../spikes/spike-v5-sdk/sdk");
mkdirSync(out, { recursive: true });
mkdirSync(historical, { recursive: true });
writeFileSync(join(out, "index.js"), 'export { value } from "../../spikes/spike-v5-sdk/sdk/value.js";');
writeFileSync(join(historical, "value.js"), "export const value = 1;");
`);
  chmodSync(compiler, 0o755);
  const out = join(checkout, "bundle");
  const result = run(process.execPath, [join(checkout, "product/tools/build-sdk.mjs"), "--out", out], { cwd: checkout });
  assert.equal(result.error, undefined);
  assert.equal(result.status, 1, result.stdout);
  assert.equal(JSON.parse(result.stderr).code, "BUILD_FAILED");
  assert.equal(existsSync(out), false);
});

// The official tarball, the actual product compiler and the documented
// compiled ESM import path must work together, not just a source-level mock.
import { source as ordinaryAggregateSource } from "./fixtures/aggregate-authoring-source.mjs";

test("offline-installed SDK accepts actual generated aggregate sidecar in compiled ESM", {timeout:120000}, () => {
  const consumer = join(suiteRoot, "generated-aggregate-consumer");
  mkdirSync(consumer);
  writeFileSync(join(consumer,"package.json"), JSON.stringify({type:"module"}));
  assertCommandOk(run("npm",["install","--offline","--ignore-scripts","--no-audit","--no-fund",tarballPath],{cwd:consumer}),"offline actual aggregate consumer install");
  const installedReadme=readFileSync(join(consumer,"node_modules",releaseConfig().npmPackage,"README.md"),"utf8");
  assert.ok(installedReadme.includes("--aggregate-requests --binding-import ./binding.js"));
  assert.ok(installedReadme.includes("--sdk-import "+releaseConfig().npmPackage));
  const binary=process.env.AIP_BIN || resolve(repoDir,process.env.CARGO_TARGET_DIR||"target","debug/aip");
  for(const wire of ["decimal","safe"]){
    const dir=join(consumer,wire);mkdirSync(dir);
    const app=join(dir,"app.aip");writeFileSync(app,ordinaryAggregateSource);
    for(const [output,extra] of [["binding.ts",["--sdk-import",releaseConfig().npmPackage]],["aggregates.ts",["--aggregate-requests","--binding-import","./binding.js"]]]){
      const gen=run(binary,["service","gen",app,"--wire",wire,"--lang","ts","--out",join(dir,output),...extra],{cwd:dir});assertCommandOk(gen,`actual ${output} generation (${wire})`);
    }
    const gauge=wire==="decimal"?'"2"':"2";
    writeFileSync(join(dir,"consumer.ts"),`
import {connect} from ${packageSpecifier};
import {contract, type Id} from './binding.js';
import {aggregateInteger,aggregateDecimal} from './aggregates.js';
const client=connect('http://aip.test','installed-aggregate-test',contract);
const site: Id<'Site'>='00000000-0000-4000-8000-000000000001';
const gauge: Id<'Gauge'>=${gauge};
const input={siteId:site,gaugeId:gauge,minimum:2,note:null};
export function example(){
  const count: Promise<number|null>=aggregateInteger(client,{aggregate:'Report.countByInput',input});
  const amount: Promise<string>=aggregateDecimal(client,{aggregate:'Report.totalAmount',input:{siteId:site},filter:[{field:'amount',op:'lte',value:'2.50'}]});
  // @ts-expect-error required nullable input cannot be omitted
  aggregateInteger(client,{aggregate:'Report.countByInput',input:{siteId:site,gaugeId:gauge,minimum:2}});
  // @ts-expect-error forbidden filter member cannot be supplied
  aggregateInteger(client,{aggregate:'Report.fixedCount',filter:[]});
  // @ts-expect-error Decimal filter requires an exact string
  aggregateDecimal(client,{aggregate:'Report.totalAmount',input:{siteId:site},filter:[{field:'amount',op:'lte',value:2.5}]});
  // @ts-expect-error wrong declared aggregate kind
  aggregateInteger(client,{aggregate:'Report.totalAmount',input:{siteId:site}});
  return [count,amount];
}
`);
    const compile=["--strict","--module","NodeNext","--moduleResolution","NodeNext","--target","ES2022","--lib","ES2022,DOM","--outDir",join(dir,"compiled")];
    assertCommandOk(run(tsc,[...compile,"consumer.ts"],{cwd:dir}),`installed actual sidecar strict compiled ESM (${wire})`);
    writeFileSync(join(dir,"runtime.mjs"),`
import assert from 'node:assert/strict';
import {connect,SDK_IDENTITY} from ${packageSpecifier};
import {contract,contractFingerprint} from './compiled/binding.js';
import {aggregateInteger,aggregateDecimal,aggregateSidecarVersion} from './compiled/aggregates.js';
assert.equal(aggregateSidecarVersion,'aip-aggregate-sidecar/1');
assert.ok(new URL(import.meta.resolve(${packageSpecifier})).pathname.includes("/node_modules/"), "actual installed SDK import, not workspace source");
const site='00000000-0000-4000-8000-000000000001';
const count={aggregate:'Report.countByInput',input:{siteId:site,gaugeId:${gauge},minimum:2,note:null}};
const amount={aggregate:'Report.totalAmount',input:{siteId:site},filter:[{field:'amount',op:'lte',value:'2.50'}]};
const calls=[];
const ok=fields=>new Response(JSON.stringify({ok:true,...fields}),{status:200});
const fetchMock=async (url,init)=>{
 const path=new URL(url).pathname;assert.equal(init.headers.authorization,'Bearer installed-aggregate-test');assert.equal(init.headers['x-aip-sdk'],SDK_IDENTITY);
 if(path==='/session')return ok({principal:{actorId:"1"},remainingMs:60000});
 assert.equal(path,'/read');assert.equal(init.headers['x-aip-contract'],contractFingerprint);
 const query=JSON.parse(init.body).query;calls.push(query);
 return ok({contractFingerprint,rows:[query.aggregate==='Report.totalAmount'?'3.75':2],deps:[],maxAgeMs:0});
};
const client=connect('http://aip.test','installed-aggregate-test',contract,fetchMock);
assert.equal(await aggregateInteger(client,count),2);
assert.equal(await aggregateDecimal(client,amount),'3.75');
assert.deepEqual(calls,[count,amount]);
`);
    assertCommandOk(run(process.execPath,[join(dir,"runtime.mjs")],{cwd:dir}),`installed actual sidecar ESM runtime and request bytes (${wire})`);
  }
});
