// FINAL-02: the wire error registry (spec/wire-errors.md, generated from spikes/spike-v6-transport/src/wire_codes.rs) says what a caller may
// do after each code. The clients and the job engine hard-code their own reading of it. This test pins that those readings agree with the
// registry and with each other, without a database:
//   - the TypeScript and Python SDKs classify a failed write the same way;
//   - a code the SDK treats as "not executed" is never one whose registry retry is `check-first` (unknown outcome);
//   - a code the SDK treats as an unsettled write names the idempotency key in the registry entry, so the documented recovery is the
//     one the client performs;
//   - the codes the job engine retries by itself are `later` in the registry;
//   - no code of the 1.0 registry disappears and none changes its class or retry (COMPATIBILITY.md: removing a code or changing its
//     meaning is a protocol major; adding a code is a minor). The 1.0 set is frozen in fixtures/wire-error-codes-1.0.json.
//
//   node --test product/tests/wire-error-retry-parity.test.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const read = (path) => readFileSync(join(root, path), "utf8");
const codesIn = (text) => new Set([...text.matchAll(/"([A-Z]+\.[A-Z0-9_]+)"/g)].map((m) => m[1]));

const registry = new Map();
const spec = read("spec/wire-errors.md");
for (const block of spec.split(/\n(?=### `)/).slice(1)) {
  const head = /^### `([A-Z]+\.[A-Z0-9_]+)`\n\n`class` (\w+), `retry` ([\w-]+)/.exec(block);
  assert.ok(head, `registry entry without class and retry: ${block.slice(0, 60)}`);
  registry.set(head[1], { class: head[2], retry: head[3], text: block });
}

function setLiteral(source, declaration, closer) {
  const start = source.indexOf(declaration);
  assert.ok(start >= 0, `${declaration} not found`);
  const end = source.indexOf(closer, start);
  return codesIn(source.slice(start, end));
}

const ts = read("spikes/spike-v6-transport/client/transport.ts");
const py = read("product/python/aip_sdk/__init__.py");
const tsUnsettled = setLiteral(ts, "const UNSETTLED = new Set(", "]);");
const tsNotExecuted = setLiteral(ts, "const NOT_EXECUTED = new Set(", "]);");
const pyUnsettled = setLiteral(py, "_UNSETTLED = {", "}");
const pyNotExecuted = setLiteral(py, "_NOT_EXECUTED = {", "}");

test("the registry parses and carries a class and a retry for every code", () => {
  assert.ok(registry.size >= 100, `registry unexpectedly small: ${registry.size}`);
  for (const [code, entry] of registry) {
    assert.ok(["never", "later", "check-first", "reauthenticate"].includes(entry.retry), `${code}: retry ${entry.retry}`);
  }
});

test("TypeScript and Python classify a failed write the same way", () => {
  assert.deepEqual([...tsUnsettled].sort(), [...pyUnsettled].sort(), "unsettled write codes differ between the SDKs");
  assert.deepEqual([...tsNotExecuted].sort(), [...pyNotExecuted].sort(), "not-executed codes differ between the SDKs");
  for (const code of tsUnsettled) assert.ok(!tsNotExecuted.has(code), `${code} is both unsettled and not executed`);
});

test("every code an SDK classifies is a registered code", () => {
  for (const code of [...tsUnsettled, ...tsNotExecuted]) assert.ok(registry.has(code), `${code} is not in spec/wire-errors.md`);
});

test("a not-executed code never has an unknown outcome in the registry", () => {
  for (const code of tsNotExecuted) {
    const entry = registry.get(code);
    assert.notEqual(entry.retry, "check-first", `${code} is treated as not executed but the registry says the outcome is unknown`);
    // `outcome` also covers a definite conflict (WIRE.CONFLICT rolls the whole transaction back), so only the retry column decides.
  }
});

test("an unsettled write code tells the caller to keep the idempotency key", () => {
  for (const code of tsUnsettled) {
    assert.match(registry.get(code).text, /key/i, `${code} is an unsettled write for the SDKs, so its entry must name the idempotency key`);
  }
});

test("an unknown-outcome code in a write path is unsettled in the SDKs", () => {
  // COMMIT_UNKNOWN is the only check-first code a write response carries; the others come from jobs and effects.
  assert.equal(registry.get("WIRE.COMMIT_UNKNOWN").retry, "check-first");
  assert.ok(tsUnsettled.has("WIRE.COMMIT_UNKNOWN"));
  for (const code of ["WIRE.EFFECT_UNKNOWN", "WIRE.CANCELLATION_UNCONFIRMED"]) assert.equal(registry.get(code).retry, "check-first", code);
});

test("the codes the job engine retries by itself are retry `later` in the registry", () => {
  const durable = read("spikes/spike-v6-transport/src/durable.rs");
  const start = durable.indexOf("fn retryable(rt: &Runtime");
  assert.ok(start >= 0, "durable.rs retryable() moved; update this test");
  const body = durable.slice(start, durable.indexOf("\n}\n", start));
  const automatic = codesIn(body);
  assert.ok(automatic.size >= 3, `retryable() lists ${automatic.size} codes`);
  for (const code of automatic) {
    // WIRE.EXTENSION_ERROR retries only when the operator opted the job in (`retry_uncaught`), so the registry keeps it `never`.
    if (code === "WIRE.EXTENSION_ERROR") continue;
    assert.equal(registry.get(code)?.retry, "later", `${code} is retried by the job engine but the registry does not say later`);
  }
  assert.equal(registry.get("WIRE.EXTENSION_ERROR").retry, "never");
});

test("the 1.0 registry only grows: no code is removed and none changes class or retry", () => {
  const frozen = JSON.parse(read("product/tests/fixtures/wire-error-codes-1.0.json"));
  assert.ok(Object.keys(frozen).length >= 100, "frozen 1.0 set unexpectedly small");
  for (const [code, was] of Object.entries(frozen)) {
    const now = registry.get(code);
    assert.ok(now, `${code} was removed from the registry; that is a protocol major (COMPATIBILITY.md)`);
    assert.deepEqual({ class: now.class, retry: now.retry }, was, `${code} changed class or retry; that is a change of meaning and a protocol major`);
  }
});
