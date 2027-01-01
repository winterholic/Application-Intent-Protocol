#!/usr/bin/env node
// DX-08: runnable starter templates and the cookbook built from them.
//
//   node product/tools/templates.mjs list
//   node product/tools/templates.mjs check            offline: manifest, compiler check, lock, generated README and cookbook are current
//   node product/tools/templates.mjs write            regenerate README.md of every template, product/COOKBOOK.md and templates.lock.json
//   node product/tools/templates.mjs run [name...]    live: start the template on a disposable PostgreSQL and execute its steps
//
// A template is a directory under product/templates with `app.aip`, `aip.app.json`, `seed.sql`, optional worker modules and
// `template.json` (title, summary, feature ids, doc links, actors, steps). Everything a reader sees about a template (its
// README, the cookbook index) is generated from these files, so a doc cannot drift from the code it shows. The lock pins the
// definition's execution digest and the hashes of every input; `check` fails when they move without a deliberate `write`.
import { createHash } from "node:crypto";
import { existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { assertTemplateReply, interpolateTemplateBody, validateTemplateStep } from "./template-contract.mjs";
import { LOCK_VERSION, compareTemplateLock, compilerExecutionDigest } from "./template-lock.mjs";
import { parseUniqueJsonInput } from "./app-manifest.mjs";
import { decodeTemplateText, featureRegistry } from "./template-input.mjs";

export const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
// The locations are variables only so that the regression test can run the same checks on a mutated copy.
export let templatesDir = join(root, "product/templates");
let lockPath = join(templatesDir, "templates.lock.json");
let cookbookPath = join(root, "product/COOKBOOK.md");
export function relocate({ templates, cookbook }) {
  templatesDir = templates;
  lockPath = join(templates, "templates.lock.json");
  cookbookPath = cookbook;
}
const binary = process.env.AIP_BIN ?? join(root, "target/debug/aip");
const sha256 = (text) => createHash("sha256").update(text).digest("hex");
export { LOCK_VERSION };

export function listTemplates() {
  return readdirSync(templatesDir, { withFileTypes: true })
    .filter((entry) => entry.isDirectory() && existsSync(join(templatesDir, entry.name, "template.json")))
    .map((entry) => entry.name).sort();
}

const read = (name, file) => {
  const bytes = readFileSync(join(templatesDir, name, file));
  try { return decodeTemplateText(bytes); }
  catch { throw new Error(`${name}: ${file} is not valid UTF-8`); }
};
const object = value => value !== null && typeof value === "object" && !Array.isArray(value);
const nonempty = value => typeof value === "string" && value.trim().length > 0;

export function loadTemplate(name) {
  if (!listTemplates().includes(name)) throw new Error(`unknown template ${name}`);
  let meta, metadataText;
  try {
    const parsed = parseUniqueJsonInput(readFileSync(join(templatesDir, name, "template.json")));
    meta = parsed.value;
    metadataText = parsed.text;
  }
  catch { throw new Error(`${name}: template.json has invalid or ambiguous JSON`); }
  if (!object(meta)) throw new Error(`${name}: template.json must be an object`);
  if (meta.seed !== undefined && !nonempty(meta.seed)) throw new Error(`${name}: seed must name a file`);
  if (meta.extensions !== undefined && (!object(meta.extensions) || Object.entries(meta.extensions).some(([module, path]) => !nonempty(module) || !nonempty(path)))) {
    throw new Error(`${name}: extensions must map module names to files`);
  }
  const files = { "app.aip": read(name, "app.aip"), "aip.app.json": read(name, "aip.app.json"), "seed.sql": read(name, meta.seed ?? "seed.sql"), "template.json": metadataText };
  const extensions = {};
  for (const [module, path] of Object.entries(meta.extensions ?? {})) {
    extensions[module] = read(name, path);
    files[path] = extensions[module];
  }
  return { name, meta, files, extensions };
}

/** Inputs hash: every file the template is made of, in a fixed order, so renaming or editing any of them moves it. */
export function inputsHash(template) {
  return sha256(Object.keys(template.files).sort().map((key) => `${key}\0${sha256(template.files[key])}`).join("\n"));
}

function aip(args) {
  const result = spawnSync(binary, args, { cwd: root, timeout: 120_000, maxBuffer: 8 << 20 });
  if (result.error) throw new Error(`cannot start ${binary}: ${result.error.message}`);
  return result;
}

function compilerCheck(name) {
  const result = aip(["service", "check", join(templatesDir, name, "app.aip")]);
  if (result.status !== 0) throw new Error(`${name}: aip service check failed: ${result.stderr || result.stdout}`);
  return parseUniqueJsonInput(result.stdout).value;
}

function registryIds() {
  const name = listTemplates()[0];
  const result = aip(["service", "catalog", join(templatesDir, name, "app.aip"), "--public"]);
  if (result.status !== 0) throw new Error(`aip service catalog --public failed: ${result.stderr}`);
  return featureRegistry(parseUniqueJsonInput(result.stdout).value);
}

// ---- generated documents -----------------------------------------------------------------------------------------------------
function describeStep(step) {
  const e = step.expect;
  const want = e.ok ? `ok${e.replayed ? ", replayed" : ""}${e.rows ? `, rows ${JSON.stringify(e.rows)}` : ""}` : `refused${e.code ? ` (${e.code})` : ""}`;
  return `| ${step.name} | ${step.actor} | \`${step.post}\` | ${want}${step.sql ? `; SQL \`${step.sql.query.replaceAll("|", "\\|")}\` = \`${step.sql.equals}\`` : ""} |`;
}

export function renderReadme(template, registry) {
  const { name, meta, files } = template;
  const featureLines = meta.features.map((id) => `- \`${id}\`: ${registry.get(id)?.title ?? "unknown feature"} (adapters: ${(registry.get(id)?.adapters ?? []).join(", ")})`);
  return `# ${meta.title}

<!-- generated by \`node product/tools/templates.mjs write\`; edit template.json, app.aip or the steps instead -->

${meta.summary}

Features (ids of the [feature catalog](../../FEATURE-CATALOG.md)):

${featureLines.join("\n")}

## Run it

Prerequisites, from a checkout root:

- a built \`aip\` on your PATH, for example \`cargo build -p aip-cli && export PATH="$PWD/target/debug:$PATH"\` (any other build location works; \`command -v aip\` must print its absolute path);
- Node.js and \`psql\`;
- a disposable PostgreSQL 17 in \`AIP_TEST_DATABASE_URL\` (keyword form), for example \`export AIP_TEST_DATABASE_URL="host=127.0.0.1 port=55432 dbname=aip_test_dev user=postgres"\`. The guard requires an explicit dedicated high port (not 5432), a database name starting with \`aip_test_\`, and no \`PG*\` environment variables. The runner creates its own schema per template and drops it afterwards;

\`\`\`sh
node product/tools/app-manifest.mjs product/templates/${name}
mkdir -p /absolute/new-dir
aip service check product/templates/${name}/app.aip
aip service gen product/templates/${name}/app.aip --out /absolute/new-dir/binding.ts
AIP_BIN="$(command -v aip)" node product/tools/templates.mjs run ${name}
\`\`\`

Replace \`/absolute/new-dir\` with any directory you like; \`gen\` writes the TypeScript binding there. A successful \`run\` prints one \`ok\` line per step, then \`${name}: N/N steps passed\`, and exits 0; any failing step prints \`FAIL\` with the reason and exits 1.

\`run\` checks the definition, generates TypeScript and Python bindings, initializes a schema, binds the actors, starts \`aip service serve\`, executes the steps below against it and drops the schema. To package it, see [APP-MANIFEST](../../APP-MANIFEST.md) and [APP-DEPLOY](../../APP-DEPLOY.md).

## Definition (\`app.aip\`)

\`\`\`aip
${files["app.aip"].trimEnd()}
\`\`\`
${Object.keys(template.extensions).map((module) => `\n## Worker module (\`${meta.extensions[module]}\`)\n\n\`\`\`js\n${template.extensions[module].trimEnd()}\n\`\`\`\n`).join("")}
## What the steps prove

| step | caller | route | expected |
| --- | --- | --- | --- |
${meta.steps.map(describeStep).join("\n")}

## Next

${(meta.docs ?? []).map((doc) => `- [${doc}](../../../${doc})`).join("\n")}
`;
}

export function renderCookbook(templates, registry) {
  const byFeature = new Map();
  for (const template of templates) for (const id of template.meta.features) byFeature.set(id, [...(byFeature.get(id) ?? []), template.name]);
  const covered = [...registry.keys()].filter((id) => byFeature.has(id));
  const uncovered = [...registry.keys()].filter((id) => !byFeature.has(id));
  return `# Cookbook: runnable starter templates

<!-- generated by \`node product/tools/templates.mjs write\`; \`check\` fails when it is stale -->

Each template under \`product/templates\` is a complete small application that compiles, starts and passes its own scripted steps on PostgreSQL (\`node product/tools/templates.mjs run\`). Their READMEs, this index and \`templates.lock.json\` are generated from the same files, so a template whose definition or steps change without regeneration fails \`check\` (and \`tools/verify.sh\`).

| template | what it shows | features |
| --- | --- | --- |
${templates.map((t) => `| [${t.name}](templates/${t.name}/README.md) | ${t.meta.summary} | ${t.meta.features.map((id) => `\`${id}\``).join(", ")} |`).join("\n")}

## Coverage of the feature catalog

${covered.length} of ${registry.size} feature ids have a runnable template. The rest are described in [FEATURE-CATALOG](FEATURE-CATALOG.md) and need infrastructure a disposable PostgreSQL does not give (providers, brokers, Mongo or Redis, a model endpoint) or have a dedicated integration test; they are listed so a gap is visible, not hidden.

Covered: ${covered.map((id) => `\`${id}\``).join(", ")}.

Not covered by a template: ${uncovered.map((id) => `\`${id}\``).join(", ")}.

## Authoring with an AI agent

The same applications are the starting point for the author loop: \`node tools/author-loop/eval.mjs init <task> <workspace>\` gives an agent a failing definition and evaluates every edit against a live service ([DEVELOPER-WORKFLOW](DEVELOPER-WORKFLOW.md)). \`aip service catalog FILE --public\` and the runtime \`/capabilities\` projection ([SDK](SDK.md)) give an agent the machine-readable contract of what it has built.
`;
}

function buildLock(templates) {
  const entries = {};
  for (const template of templates) {
    const checked = compilerCheck(template.name);
    entries[template.name] = {
      executionDigest: compilerExecutionDigest(checked),
      definitionSha256: sha256(template.files["app.aip"]),
      inputsSha256: inputsHash(template),
      stepCount: template.meta.steps.length,
    };
  }
  return { version: LOCK_VERSION, templates: entries };
}

// Keep one step admission for offline author checks and runtime. A malformed
// individual step remains a failed step (with subsequent valid steps run);
// an absent/ambiguous step list has no meaningful denominator at all.
function inspectTemplateSteps(template) {
  const { meta } = template;
  if (!Array.isArray(meta.steps) || !meta.steps.length) throw new Error("steps are required");
  const seen = new Set();
  return meta.steps.map((step, index) => {
    if (nonempty(step?.name)) {
      const label = step.name.trim();
      if (seen.has(label)) throw new Error(`duplicate step name at step ${index + 1}: ${label}`);
      seen.add(label);
    }
    try { validateTemplateStep(template, step); }
    catch (error) { return { name: nonempty(step?.name) ? step.name : `step ${index + 1}`, ok: false, why: error.message }; }
    return null;
  });
}

function validateMetaStructure(template, problems) {
  const { name, meta } = template;
  const need = (ok, message) => { if (!ok) problems.push(`${name}: ${message}`); };
  need(nonempty(meta.title) && nonempty(meta.summary), "title and summary are required");
  need(Array.isArray(meta.features) && meta.features.length > 0 && meta.features.every(nonempty) &&
    new Set(meta.features).size === meta.features.length, "features must list distinct nonempty feature ids");
  need(meta.docs === undefined || (Array.isArray(meta.docs) && meta.docs.every(nonempty)), "docs must list doc link targets");
  try {
    for (const [index, failure] of inspectTemplateSteps(template).entries()) {
      if (failure) need(false, `step ${index + 1}: ${failure.why}`);
    }
  } catch (error) { need(false, error.message); }
}

function validateCatalogMetadata(template, registry, problems) {
  const { name, meta } = template;
  for (const id of meta.features) if (!registry.has(id)) problems.push(`${name}: unknown feature id ${id}`);
  for (const doc of meta.docs ?? []) if (!existsSync(join(root, doc))) problems.push(`${name}: doc link target ${doc} does not exist`);
}

function prepareTemplates() {
  const templates = [], problems = [];
  const names = listTemplates();
  if (!names.length) problems.push("no templates are registered");
  for (const name of names) {
    try {
      const template = loadTemplate(name);
      templates.push(template);
      validateMetaStructure(template, problems);
    } catch (error) { problems.push(error.message); }
  }
  return { templates, problems };
}

function validateManifest(template, problems) {
  const manifest = spawnSync(process.execPath, [join(root, "product/tools/app-manifest.mjs"), join(templatesDir, template.name)], { encoding: "utf8", timeout: 120_000, maxBuffer: 8 << 20 });
  if (manifest.error || manifest.signal || manifest.status !== 0) problems.push(`${template.name}: manifest invalid: ${(manifest.stderr || manifest.stdout || "manifest check failed").slice(0, 300)}`);
}

export function check() {
  const { templates, problems } = prepareTemplates();
  if (problems.length) return problems;
  const registry = registryIds();
  for (const template of templates) {
    validateCatalogMetadata(template, registry, problems);
    validateManifest(template, problems);
  }
  if (problems.length) return problems;
  for (const template of templates) {
    const readmePath = join(templatesDir, template.name, "README.md");
    if (!existsSync(readmePath) || readFileSync(readmePath, "utf8") !== renderReadme(template, registry)) problems.push(`${template.name}: README.md is stale (run: node product/tools/templates.mjs write)`);
  }
  if (!existsSync(cookbookPath) || readFileSync(cookbookPath, "utf8") !== renderCookbook(templates, registry)) problems.push("product/COOKBOOK.md is stale (run: node product/tools/templates.mjs write)");
  if (!existsSync(lockPath)) problems.push("templates.lock.json is missing");
  else {
    let lock;
    try { lock = parseUniqueJsonInput(readFileSync(lockPath)).value; }
    catch { problems.push("templates.lock.json has invalid or ambiguous JSON"); }
    if (lock !== undefined) problems.push(...compareTemplateLock(lock, buildLock(templates)));
  }
  return problems;
}

export function write() {
  const { templates, problems } = prepareTemplates();
  if (problems.length) throw new Error(problems.join("\n"));
  const registry = registryIds();
  for (const template of templates) {
    validateCatalogMetadata(template, registry, problems);
    validateManifest(template, problems);
  }
  if (problems.length) throw new Error(problems.join("\n"));
  // Compile and render every output before changing any generated file.
  // This avoids partial regeneration on admission/compiler/render failure.
  const lock = buildLock(templates);
  const outputs = templates.map(template => [join(templatesDir, template.name, "README.md"), renderReadme(template, registry)]);
  outputs.push([cookbookPath, renderCookbook(templates, registry)], [lockPath, `${JSON.stringify(lock, null, 2)}\n`]);
  for (const [path, contents] of outputs) writeFileSync(path, contents);
}

// ---- live run ----------------------------------------------------------------------------------------------------------------
/** Runs the steps of one template on a disposable service. Returns [{name, ok, why}]. */
export async function runTemplate(name, fixtureModule) {
  const template = loadTemplate(name);
  const admission = inspectTemplateSteps(template);
  // A structurally invalid list rejects outright. When every registered
  // step fails its metadata check, report those failures without starting
  // a disposable service that cannot exercise any accepted step.
  if (admission.every(Boolean)) return admission;
  const { startFixture } = typeof fixtureModule === "function" ? await fixtureModule() : fixtureModule;
  const sdkImport = join(root, "product/sdk/index.ts");
  const fixture = await startFixture({
    definition: template.files["app.aip"], seed: template.files["seed.sql"], actors: template.meta.actors,
    extensions: Object.keys(template.extensions).length ? template.extensions : undefined, python: true, sdkImport, wire: "decimal",
  });
  const results = [];
  try {
    for (const [index, step] of template.meta.steps.entries()) {
      if (admission[index]) { results.push(admission[index]); continue; }
      try {
        const body = interpolateTemplateBody(template, step.body, fixture);
        const reply = await fixture.post(step.post, body, { token: step.actor });
        assertTemplateReply(reply.body, step.expect);
        if (step.sql) {
          const got = fixture.sql(step.sql.query);
          if (got !== step.sql.equals) throw new Error(`SQL ${step.sql.query} returned ${JSON.stringify(got)}, expected ${JSON.stringify(step.sql.equals)}`);
        }
        results.push({ name: step.name, ok: true });
      } catch (error) {
        results.push({ name: step?.name ?? `step ${index + 1}`, ok: false, why: String(error.message ?? error) });
      }
    }
  } finally {
    try { await fixture.stop(); }
    catch { results.push({ name: "fixture cleanup", kind: "cleanup", ok: false, why: "fixture cleanup failed; inspect the isolated service and schema before continuing" }); }
  }
  return results;
}

function selectCommand(argv) {
  const [command, ...rest] = argv;
  if (!["list", "check", "write", "run"].includes(command) || (command !== "run" && rest.length)) {
    throw new Error("usage: list | check | write | run [name...]");
  }
  if (command !== "run") return { command };
  const available = listTemplates();
  const names = rest.length ? rest : available;
  if (!names.length) throw new Error("no templates are registered");
  for (const name of names) if (!available.includes(name)) throw new Error(`unknown template ${name}`);
  if (new Set(names).size !== names.length) throw new Error("duplicate template in run selection");
  return { command, names };
}

async function main(argv) {
  let selection;
  try { selection = selectCommand(argv); }
  catch (error) { process.stderr.write(`${error.message}\n`); process.exitCode = 2; return; }
  const { command, names } = selection;
  if (command === "list") console.log(listTemplates().join("\n"));
  else if (command === "check") {
    const problems = check();
    if (problems.length) { process.stderr.write(`${problems.map((p) => `- ${p}`).join("\n")}\n`); process.exitCode = 1; }
    else console.log(`templates are current (${listTemplates().length} templates)`);
  } else if (command === "write") { write(); console.log("templates regenerated"); }
  else if (command === "run") {
    let fixtureModule;
    const loadFixture = async () => fixtureModule ??= await import("../test-support/service-fixture.mjs");
    let failed = 0;
    try {
      for (const name of names) {
        let results;
        try { results = await runTemplate(name, loadFixture); }
        catch (error) {
          console.log(`FAIL ${name}: template setup failed; no complete step result\n     ${String(error.message ?? error).slice(0, 300)}`);
          failed++;
          continue;
        }
        for (const r of results) { console.log(`${r.ok ? "ok  " : "FAIL"} ${name}: ${r.name}${r.ok ? "" : `\n     ${r.why}`}`); failed += r.ok ? 0 : 1; }
        const steps = results.filter(r => r.kind !== "cleanup");
        console.log(`${name}: ${steps.filter((r) => r.ok).length}/${steps.length} steps passed${results.some(r => r.kind === "cleanup") ? "; cleanup failed" : ""}`);
      }
    } finally { fixtureModule?.cleanupTemp(); }
    process.exitCode = failed ? 1 : 0;
  }
}

if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) await main(process.argv.slice(2));
