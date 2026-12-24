// Complete ```aip examples must stay executable through the product CLI.
// Explicit language fragments are distinguished from malformed examples, and
// markdown extraction is tested independently of the built Rust binary.
import assert from "node:assert/strict";
import { test } from "node:test";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const root = resolve(import.meta.dirname, "../..");
const binary = resolve(root, process.env.CARGO_TARGET_DIR || "target", "debug/aip");
const PRELUDE = "actor Member\nresource Member { fields { id: Id } rows read when id = actor }\n";
const TOP_LEVEL = /^(resource|operation|enum|actor|predicate|access|limit)\b/;
const FRAGMENT = /^(extension|transition)\b/;

function blocks(text) {
  const out = [];
  let opened;
  for (const [index, line] of text.split(/\r?\n/).entries()) {
    if (opened) {
      const close = /^ {0,3}(`{3,}|~{3,})[ \t]*$/.exec(line);
      if (close && close[1][0] === opened.marker[0] && close[1].length >= opened.marker.length) {
        if (opened.aip) out.push({line: opened.line, source: opened.lines.join("\n") + "\n"});
        opened = undefined;
      } else if (opened.aip) opened.lines.push(line);
      continue;
    }
    const open = /^ {0,3}(`{3,}|~{3,})([^\r\n]*)$/.exec(line);
    if (!open) continue;
    const [, marker, info] = open;
    if (marker[0] === "`" && info.includes("`")) continue;
    opened = {marker, line: index + 1, aip: info.trim() === "aip", lines: []};
  }
  if (opened?.aip) throw new Error(`Unclosed aip code fence at line ${opened.line}`);
  return out;
}

function classify(source) {
  const first = source.split(/\r?\n/).map(line => line.trim()).find(line => line && !line.startsWith("//")) ?? "";
  if (FRAGMENT.test(first)) return {kind: "fragment", token: first.match(/^\w+/)[0]};
  if (!TOP_LEVEL.test(first)) return {kind: "invalid"};
  const hasActor = /^\s*actor\s+\w+/m.test(source);
  const hasMember = /^\s*resource Member\b/m.test(source);
  // Preserve historical standalone Member examples and avoid duplicate actor prelude.
  return {kind: "complete", source: hasActor || hasMember ? source : PRELUDE + source};
}

function corpus() {
  const docs = [
    "spec/definition-syntax.md",
    "README.md",
    ...readdirSync(join(root, "product"), {withFileTypes: true})
      .filter(entry => entry.isFile() && entry.name.endsWith(".md"))
      .map(entry => `product/${entry.name}`).sort(),
  ];
  const results = [];
  for (const doc of docs) {
    let examples;
    try {
      examples = blocks(readFileSync(join(root, doc), "utf8"));
    } catch (error) {
      throw new Error(`${doc}: ${error.message}`);
    }
    for (const {line, source} of examples) results.push({doc, line, ...classify(source)});
  }
  return results;
}

function diagnostics(result) {
  if (result.error) return `CLI invocation failed (${result.error.code ?? "UNKNOWN"})`;
  if (result.signal) return `CLI terminated by ${result.signal}`;
  if (result.status === 0) return null;
  try {
    const body = JSON.parse(result.stderr || result.stdout);
    if (!body || !Array.isArray(body.diagnostics) || !body.diagnostics.length) return "CLI returned no structured diagnostics";
    const codes = body.diagnostics.map(item =>
      typeof item?.code === "string" && /^[A-Z0-9_.-]{1,80}$/.test(item.code) ? item.code : "INVALID_DIAGNOSTIC_CODE");
    return codes.join(", ");
  } catch {
    // Never dump arbitrary worker output or example input on failure.
    return "CLI returned unstructured failure output";
  }
}

test("doc parser handles CRLF, indentation, long fences, and non-aip code", () => {
  const markdown = [
    "```text", "```aip", "resource ignored", "```", "",
    "  ````aip", "    resource Note { fields { id: Id } }", "  ```", "  ````",
    "~~~aip", "actor Member", "~~~",
  ].join("\r\n");
  assert.deepEqual(blocks(markdown), [
    {line: 6, source: "    resource Note { fields { id: Id } }\n  ```\n"},
    {line: 10, source: "actor Member\n"},
  ]);
  assert.throws(() => blocks("```aip\nactor Member"), /Unclosed aip code fence/);
  assert.deepEqual(blocks("```json\n```aip\nnot aip\n```"), []);
});

test("doc parser recognizes explicit fragments and rejects unknown typoed declarations", () => {
  assert.equal(classify(" // a comment\n    extension write place {").kind, "fragment");
  assert.equal(classify("transition sample {").kind, "fragment");
  assert.equal(classify("ressource Note {").kind, "invalid");
  assert.equal(classify("// comments only").kind, "invalid");
  const source = "    actor Member\nresource Note { }";
  assert.deepEqual(classify(source), {kind: "complete", source});
  assert.equal(classify("resource Note { }").source, PRELUDE + "resource Note { }");
  assert.equal(classify("  resource Member { }").source, "  resource Member { }");
});

test("doc parser diagnostics fail closed and do not expose arbitrary failure payloads", () => {
  assert.equal(diagnostics({error: {code: "ENOENT"}}), "CLI invocation failed (ENOENT)");
  assert.equal(diagnostics({error: {code: "ETIMEDOUT"}}), "CLI invocation failed (ETIMEDOUT)");
  assert.equal(diagnostics({signal: "SIGTERM"}), "CLI terminated by SIGTERM");
  assert.equal(diagnostics({status: 0}), null);
  assert.equal(diagnostics({status: 1, stderr: "private-marker"}), "CLI returned unstructured failure output");
  assert.equal(diagnostics({status: 1, stderr: '{"diagnostics":[{"code":"DEF.ERROR","message":"private-marker"}]}'}), "DEF.ERROR");
  assert.equal(diagnostics({status: 1, stdout: '{"diagnostics":[]}'}), "CLI returned no structured diagnostics");
});

test("documentation corpus accounts for complete examples and explicit fragments", () => {
  const examples = corpus();
  const invalid = examples.filter(example => example.kind === "invalid");
  assert.deepEqual(invalid.map(({doc, line}) => `${doc}:${line}`), []);
  const complete = examples.filter(example => example.kind === "complete");
  const fragments = examples.filter(example => example.kind === "fragment");
  assert.ok(complete.length >= 10, `Only ${complete.length} complete examples`);
  assert.equal(complete.length + fragments.length, examples.length);
  console.log(`AIP examples: ${complete.length} complete, ${fragments.length} explicit fragments (not executed)`);
});

test("all complete aip documentation examples pass actual aip service check", () => {
  const examples = corpus();
  const complete = examples.filter(example => example.kind === "complete");
  assert.equal(examples.filter(example => example.kind === "invalid").length, 0);
  assert.ok(complete.length >= 10);
  const dir = mkdtempSync(join(tmpdir(), "aip-doc-examples-"));
  const failures = [];
  // Static example checking is not a deployment or DB validation. Do not
  // inherit configured service credentials or database URLs.
  const env = Object.fromEntries(["PATH", "HOME", "TMPDIR", "LANG"].filter(key => process.env[key] !== undefined).map(key => [key, process.env[key]]));
  try {
    for (const [index, example] of complete.entries()) {
      const file = join(dir, `${index}.aip`);
      writeFileSync(file, example.source);
      const run = spawnSync(binary, ["service", "check", file], {
        cwd: root, env, encoding: "utf8", timeout: 30_000, killSignal: "SIGKILL", maxBuffer: 4 * 1024 * 1024, stdio: ["ignore", "pipe", "pipe"]
      });
      const error = diagnostics(run);
      if (error) failures.push(`${example.doc}:${example.line} ${error}`);
      if (run.error || run.signal) break;
    }
    assert.deepEqual(failures, []);
  } finally {
    rmSync(dir, {recursive: true, force: true});
  }
});
