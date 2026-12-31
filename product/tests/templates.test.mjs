// DX-08: the starter templates and the cookbook built from them.
//  - offline: manifests are valid, definitions compile, generated READMEs/cookbook/lock are current;
//  - live: every template starts on a disposable PostgreSQL and passes its own scripted steps with real HTTP, auth and policy;
//  - stale-example detection: a template changed without regeneration, a broken doc link, an unknown feature id and an example
//    whose definition no longer matches its steps are each caught, on a mutated copy.
//
//   cargo build -p aip-cli && AIP_BIN=<aip> node --test --test-concurrency=1 product/tests/templates.test.mjs
import assert from "node:assert/strict";
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import * as tools from "../tools/templates.mjs";
import "./template-contract.test.mjs";
import "./template-lock.test.mjs";
import "./template-run-admission.test.mjs";
import "./templates-variable.test.mjs"; // Local runner regressions are part of the existing template verification suite.

const original = { templates: tools.templatesDir, cookbook: join(tools.root, "product/COOKBOOK.md") };
const temp = mkdtempSync(join(tmpdir(), "aip-templates-test-"));
const fixtureModule = await import("../test-support/service-fixture.mjs");
after(() => { tools.relocate(original); rmSync(temp, { recursive: true, force: true }); fixtureModule.cleanupTemp(); });

function mutatedCopy(label, mutate) {
  const dir = join(temp, label);
  cpSync(original.templates, join(dir, "templates"), { recursive: true });
  cpSync(original.cookbook, join(dir, "COOKBOOK.md"));
  mutate(join(dir, "templates"));
  tools.relocate({ templates: join(dir, "templates"), cookbook: join(dir, "COOKBOOK.md") });
  return dir;
}

test("the committed templates are current, valid and cover the documented feature ids", () => {
  tools.relocate(original);
  assert.deepEqual(tools.check(), []);
  const names = tools.listTemplates();
  assert.deepEqual(names, ["order-compose", "order-extension", "private-notes", "ranked-trades", "stock-ledger", "visit-counter"]);
  const cookbook = readFileSync(original.cookbook, "utf8");
  for (const name of names) assert.match(cookbook, new RegExp(`templates/${name}/README.md`, "u"));
  const lock = JSON.parse(readFileSync(join(original.templates, "templates.lock.json"), "utf8"));
  assert.equal(lock.version, tools.LOCK_VERSION);
  assert.deepEqual(Object.keys(lock.templates).sort(), names);
  for (const entry of Object.values(lock.templates)) assert.match(entry.executionDigest, /^[0-9a-f]{64}$/u);
});

test("every template runs on a live service and passes all of its steps", { timeout: 600_000 }, async () => {
  tools.relocate(original);
  for (const name of tools.listTemplates()) {
    const results = await tools.runTemplate(name, fixtureModule);
    const failed = results.filter((r) => !r.ok);
    assert.deepEqual(failed, [], `${name}: ${JSON.stringify(failed)}`);
    assert.ok(results.length >= 3, `${name} has real steps`);
  }
});

test("stale examples are detected: an edit without regeneration, a broken link, an unknown feature id", () => {
  mutatedCopy("edit", (dir) => {
    const path = join(dir, "visit-counter/app.aip");
    writeFileSync(path, readFileSync(path, "utf8").replace("hits Int(0..1000000)", "hits Int(0..999)").replace("fields { id: Id; owner: Member; code: Text(1..20); hits: Int(0..1000000) }", "fields { id: Id; owner: Member; code: Text(1..20); hits: Int(0..999) }"));
  });
  const edit = tools.check().join("\n");
  assert.match(edit, /visit-counter: README\.md is stale/u);
  assert.match(edit, /visit-counter: executionDigest changed/u);
  assert.match(edit, /visit-counter: inputsSha256 changed/u);
  assert.match(edit, /product\/COOKBOOK\.md is stale|visit-counter/u);

  mutatedCopy("step", (dir) => {
    const path = join(dir, "stock-ledger/template.json");
    writeFileSync(path, readFileSync(path, "utf8").replace('"equals": "6"', '"equals": "7"'));
  });
  const step = tools.check().join("\n");
  assert.match(step, /stock-ledger: README\.md is stale/u);
  assert.match(step, /stock-ledger: inputsSha256 changed/u);

  mutatedCopy("link", (dir) => {
    const path = join(dir, "private-notes/template.json");
    writeFileSync(path, readFileSync(path, "utf8").replace('"product/SDK.md"', '"product/NO-SUCH-DOC.md"').replace('"expose.create"', '"expose.no-such-feature"'));
  });
  const link = tools.check().join("\n");
  assert.match(link, /doc link target product\/NO-SUCH-DOC\.md does not exist/u);
  assert.match(link, /unknown feature id expose\.no-such-feature/u);

  mutatedCopy("manifest", (dir) => writeFileSync(join(dir, "order-extension/aip.app.json"), JSON.stringify({ name: "order-extension", version: "1.0.0", definition: "missing.aip" })));
  assert.match(tools.check().join("\n"), /order-extension: manifest invalid/u);
  mutatedCopy("vars", (dir) => {
    const path = join(dir, "private-notes/template.json");
    const meta = JSON.parse(readFileSync(path, "utf8"));
    delete meta.vars.firstId;
    writeFileSync(path, JSON.stringify(meta));
  });
  assert.match(tools.check().join("\n"), /step uses \$firstId but template\.json has no vars\.firstId/u);
  tools.relocate(original);
});

test("an example whose definition drifted from its steps fails when it is run", { timeout: 300_000 }, async () => {
  // The definition still compiles, so only executing the documented steps can tell that the example is no longer true.
  mutatedCopy("drift", (dir) => {
    const path = join(dir, "stock-ledger/app.aip");
    writeFileSync(path, readFileSync(path, "utf8").replace("to stock = stock - input.qty }", "to stock = stock - 1 }"));
  });
  const results = await tools.runTemplate("stock-ledger", fixtureModule);
  const failed = results.filter((r) => !r.ok).map((r) => r.name);
  assert.ok(failed.includes("reserve lowers the stock"), JSON.stringify(results));
  tools.relocate(original);
});

test("invalid lock format and failed regeneration do not replace generated docs", () => {
  try {
    mutatedCopy("invalid-lock-version", dir => {
      const path = join(dir, "templates.lock.json");
      const lock = JSON.parse(readFileSync(path, "utf8"));
      lock.version = "wrong";
      writeFileSync(path, JSON.stringify(lock));
    });
    assert.match(tools.check().join("\n"), /invalid format or version/u);
    const dir = mutatedCopy("invalid-manifest-write", templates => {
      writeFileSync(join(templates, "order-extension/aip.app.json"), JSON.stringify({name:"order-extension",version:"1.0.0",definition:"missing.aip"}));
    });
    const paths = [join(dir,"COOKBOOK.md"),join(dir,"templates/templates.lock.json"),
      ...tools.listTemplates().map(name=>join(dir,"templates",name,"README.md"))];
    const before = paths.map(path=>readFileSync(path,"utf8"));
    assert.throws(()=>tools.write(),/manifest invalid/u);
    assert.deepEqual(paths.map(path=>readFileSync(path,"utf8")),before);
    mutatedCopy("ambiguous-lock", templates => {
      const path = join(templates,"templates.lock.json");
      const content = readFileSync(path,"utf8").replace('"version": "aip-templates-lock/1"', '"version": "bad", "version": "aip-templates-lock/1"');
      writeFileSync(path,content);
    });
    assert.match(tools.check().join("\n"),/invalid or ambiguous JSON/u);
  } finally { tools.relocate(original); }
});
