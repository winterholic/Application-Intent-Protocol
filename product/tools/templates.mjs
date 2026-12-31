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
export const LOCK_VERSION = "aip-templates-lock/1";

export function listTemplates() {
  return readdirSync(templatesDir, { withFileTypes: true })
    .filter((entry) => entry.isDirectory() && existsSync(join(templatesDir, entry.name, "template.json")))
    .map((entry) => entry.name).sort();
}

const read = (name, file) => readFileSync(join(templatesDir, name, file), "utf8");

export function loadTemplate(name) {
  const meta = JSON.parse(read(name, "template.json"));
  const files = { "app.aip": read(name, "app.aip"), "aip.app.json": read(name, "aip.app.json"), "seed.sql": read(name, meta.seed ?? "seed.sql"), "template.json": read(name, "template.json") };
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
  const result = spawnSync(binary, args, { cwd: root, encoding: "utf8", timeout: 120_000, maxBuffer: 8 << 20 });
  if (result.error) throw new Error(`cannot start ${binary}: ${result.error.message}`);
  return result;
}

function compilerCheck(name) {
  const result = aip(["service", "check", join(templatesDir, name, "app.aip")]);
  if (result.status !== 0) throw new Error(`${name}: aip service check failed: ${result.stderr || result.stdout}`);
  return JSON.parse(result.stdout);
}

function registryIds() {
  const name = listTemplates()[0];
  const result = aip(["service", "catalog", join(templatesDir, name, "app.aip"), "--public"]);
  if (result.status !== 0) throw new Error(`aip service catalog --public failed: ${result.stderr}`);
  const features = JSON.parse(result.stdout).featureCatalog.features;
  return new Map(features.map((feature) => [feature.id, feature]));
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

${meta.docs.map((doc) => `- [${doc}](../../../${doc})`).join("\n")}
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
      executionDigest: checked.executionDigest,
      definitionSha256: sha256(template.files["app.aip"]),
      inputsSha256: inputsHash(template),
      stepCount: template.meta.steps.length,
    };
  }
  return { version: LOCK_VERSION, templates: entries };
}

function validateMeta(template, registry, problems) {
  const { name, meta } = template;
  const need = (ok, message) => { if (!ok) problems.push(`${name}: ${message}`); };
  need(typeof meta.title === "string" && meta.title && typeof meta.summary === "string" && meta.summary, "title and summary are required");
  need(Array.isArray(meta.features) && meta.features.length > 0, "features must list at least one feature id");
  for (const id of meta.features ?? []) need(registry.has(id), `unknown feature id ${id}`);
  for (const doc of meta.docs ?? []) need(existsSync(join(root, doc)), `doc link target ${doc} does not exist`);
  need(Array.isArray(meta.steps) && meta.steps.length > 0, "steps are required");
  for (const [index, step] of (meta.steps ?? []).entries()) {
    try { validateTemplateStep(template, step); }
    catch (error) { need(false, `step ${index + 1}: ${error.message}`); }
  }
}

export function check() {
  const names = listTemplates();
  const templates = names.map(loadTemplate);
  const registry = registryIds();
  const problems = [];
  for (const template of templates) {
    validateMeta(template, registry, problems);
    const manifest = spawnSync(process.execPath, [join(root, "product/tools/app-manifest.mjs"), join(templatesDir, template.name)], { encoding: "utf8" });
    if (manifest.status !== 0) problems.push(`${template.name}: manifest invalid: ${(manifest.stderr || manifest.stdout).slice(0, 300)}`);
    const readmePath = join(templatesDir, template.name, "README.md");
    if (!existsSync(readmePath) || readFileSync(readmePath, "utf8") !== renderReadme(template, registry)) problems.push(`${template.name}: README.md is stale (run: node product/tools/templates.mjs write)`);
  }
  if (!existsSync(cookbookPath) || readFileSync(cookbookPath, "utf8") !== renderCookbook(templates, registry)) problems.push("product/COOKBOOK.md is stale (run: node product/tools/templates.mjs write)");
  if (!existsSync(lockPath)) problems.push("templates.lock.json is missing");
  else {
    const lock = JSON.parse(readFileSync(lockPath, "utf8"));
    const now = buildLock(templates);
    for (const name of new Set([...Object.keys(lock.templates), ...Object.keys(now.templates)])) {
      const a = lock.templates[name];
      const b = now.templates[name];
      if (!a || !b) problems.push(`${name}: ${a ? "template directory is gone" : "missing from templates.lock.json"}`);
      else for (const key of Object.keys(b)) if (a[key] !== b[key]) problems.push(`${name}: ${key} changed (${String(a[key]).slice(0, 12)} -> ${String(b[key]).slice(0, 12)}); review the change and run: node product/tools/templates.mjs write`);
    }
  }
  return problems;
}

export function write() {
  const templates = listTemplates().map(loadTemplate);
  const registry = registryIds();
  const problems = [];
  for (const template of templates) validateMeta(template, registry, problems);
  if (problems.length) throw new Error(problems.join("\n"));
  for (const template of templates) writeFileSync(join(templatesDir, template.name, "README.md"), renderReadme(template, registry));
  writeFileSync(cookbookPath, renderCookbook(templates, registry));
  writeFileSync(lockPath, `${JSON.stringify(buildLock(templates), null, 2)}\n`);
}

// ---- live run ----------------------------------------------------------------------------------------------------------------
/** Runs the steps of one template on a disposable service. Returns [{name, ok, why}]. */
export async function runTemplate(name, fixtureModule) {
  const { startFixture } = fixtureModule;
  const template = loadTemplate(name);
  const sdkImport = join(root, "product/sdk/index.ts");
  const fixture = await startFixture({
    definition: template.files["app.aip"], seed: template.files["seed.sql"], actors: template.meta.actors,
    extensions: Object.keys(template.extensions).length ? template.extensions : undefined, python: true, sdkImport, wire: "decimal",
  });
  const results = [];
  try {
    for (const [index, step] of template.meta.steps.entries()) {
      try {
        validateTemplateStep(template, step);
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
    await fixture.stop();
  }
  return results;
}

async function main(argv) {
  const [command, ...rest] = argv;
  if (command === "list") console.log(listTemplates().join("\n"));
  else if (command === "check") {
    const problems = check();
    if (problems.length) { process.stderr.write(`${problems.map((p) => `- ${p}`).join("\n")}\n`); process.exitCode = 1; }
    else console.log(`templates are current (${listTemplates().length} templates)`);
  } else if (command === "write") { write(); console.log("templates regenerated"); }
  else if (command === "run") {
    const fixtureModule = await import("../test-support/service-fixture.mjs");
    let failed = 0;
    try {
      for (const name of rest.length ? rest : listTemplates()) {
        const results = await runTemplate(name, fixtureModule);
        for (const r of results) { console.log(`${r.ok ? "ok  " : "FAIL"} ${name}: ${r.name}${r.ok ? "" : `\n     ${r.why}`}`); failed += r.ok ? 0 : 1; }
        console.log(`${name}: ${results.filter((r) => r.ok).length}/${results.length} steps passed`);
      }
    } finally { fixtureModule.cleanupTemp(); }
    process.exitCode = failed ? 1 : 0;
  } else { process.stderr.write("usage: list | check | write | run [name...]\n"); process.exitCode = 2; }
}

if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) await main(process.argv.slice(2));
