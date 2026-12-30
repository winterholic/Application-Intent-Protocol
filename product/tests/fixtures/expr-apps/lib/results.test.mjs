import assert from "node:assert/strict";
import { test } from "node:test";
import { scenarioResults } from "./results.mjs";
import { requiredScenarios } from "./required-scenarios.mjs";
import { readFileSync } from "node:fs";
import { checkout, cancelAndRestock } from "../storefront/extensions/storefront.mjs";

test("empty or skip-only scenario output cannot count as executed evidence", () => {
  for (const output of ["", "INFO x: diagnostic", "RESULT SKIP case"]) {
    assert.ok(scenarioResults("test", output, 0).some(row => row.status === "FAIL" && row.name === "scenario-evidence"));
  }
});

test("duplicate results and process failure are not hidden by an earlier pass", () => {
  assert.ok(scenarioResults("test", "RESULT PASS x\nRESULT PASS x", 0).some(row => row.name === "duplicate-scenario-result"));
  assert.ok(scenarioResults("test", "RESULT PASS x", 1).some(row => row.name === "scenario-process"));
  assert.ok(scenarioResults("test", "RESULT PASS x", null).some(row => row.name === "scenario-process"));
  assert.deepEqual(scenarioResults("test", "RESULT PASS x\nRESULT SKIP y", 0).map(row => row.status), ["PASS", "SKIP"]);
});

test("storefront checkout and restock sort distinct decimal IDs above JS safe integer", async () => {
  const low = "9007199254740992", high = "9007199254740993";
  const order = [];
  const rows = [{ id: high, price: 10, stock: 10 }, { id: low, price: 10, stock: 10 }];
  const ctx = {
    reject(code) { return new Error(code); },
    data: {
      async read(query) {
        return { rows: query.read === "Product" ? rows : [{ product: high, qty: 1 }, { product: low, qty: 1 }] };
      },
      async create() { return "1"; },
      async apply(resource, action, ids) {
        if (resource === "Product") order.push([action, ids[0]]);
      },
    },
  };
  await checkout({ owner: "1", product1: high, qty1: 1, product2: low, qty2: 1 }, ctx);
  await cancelAndRestock({ order: "1" }, ctx);
  assert.deepEqual(order, [["take", low], ["take", high], ["giveBack", low], ["giveBack", high]]);
});

test("every required scenario must be executed and unexpected results fail", () => {
  const required = ["first", "second"];
  const failures = output => scenarioResults("test", output, 0, required).filter(row => row.status === "FAIL");
  assert.deepEqual(failures("RESULT PASS first\nRESULT PASS second"), []);
  for (const output of ["RESULT PASS first", "RESULT PASS first\nRESULT SKIP second", "RESULT PASS first\nINFO second: no execution"]) {
    assert.ok(failures(output).some(row => row.name === "required-scenario-not-executed" && row.detail === "second"));
  }
  assert.ok(failures("RESULT PASS first\nRESULT PASS second\nRESULT PASS extra").some(row => row.name === "unexpected-scenario-result"));
  assert.ok(failures("RESULT PASS first\nRESULT PASS second\nRESULT PASS second").some(row => row.name === "duplicate-scenario-result"));
  assert.ok(failures("RESULT PASS first\nRESULT FAIL second").some(row => row.name === "second"));
  assert.throws(() => scenarioResults("test", "", 0, []), /invalid required scenario manifest/);
  assert.throws(() => scenarioResults("test", "", 0, ["first", "first"]), /invalid required scenario manifest/);
});

test("pinned scenario manifest matches all real fixture sources", () => {
  const fixtures = {
    "saas/ts": "saas/scenario.ts", "saas/py": "saas/scenario.py",
    "community/ts": "community/scenario.ts", "community/py": "community/scenario.py",
    "orders/ts": "orders/scenario.current.ts", "orders/target-a": "orders/scenario.target-a.ts",
    "teamdocs/ts": "teamdocs/scenario.ts", "storefront/ts": "storefront/scenario.ts",
    "orders/target-b": "orders/scenario.target-b.ts",
    "calibration/ts": "calibration/scenario.ts",
  };
  assert.deepEqual(Object.keys(requiredScenarios).sort(), Object.keys(fixtures).sort());
  for (const [unit, path] of Object.entries(fixtures)) {
    const source = readFileSync(new URL("../" + path, import.meta.url), "utf8");
    const names = [...source.matchAll(/\bscenario\(\s*["']([^"']+)["']/g)].map(match => match[1]);
    assert.deepEqual(names, requiredScenarios[unit], unit);
    assert.equal(new Set(names).size, names.length, unit);
  }
});

test("storefront checkout finalizes only after reserving and creating all lines, including free products", async () => {
  const calls = [];
  const ctx = {
    reject(code) { return new Error(code); },
    data: {
      async read() { return { rows: [{ id: "7", price: 0, stock: 2 }] }; },
      async apply(resource, action, ids, where, values, expect, input) {
        calls.push({ resource, action, ids, values, input });
      },
      async create(resource, values) {
        calls.push({ resource, values });
        return "10";
      },
    },
  };
  assert.deepEqual(await checkout({ owner: "1", product1: "7", qty1: 1 }, ctx), { id: "10", total: 0, lines: 1 });
  assert.deepEqual(calls, [
    { resource: "Product", action: "take", ids: ["7"], values: undefined, input: { qty: 1 } },
    { resource: "Order", values: { owner: "1", total: 0, paid: 0, state: "PLACED", reserved: false } },
    { resource: "OrderLine", values: { order: "10", product: "7", qty: 1, unitPrice: 0 } },
    { resource: "Order", action: "setTotal", ids: ["10"], values: { total: 0 }, input: undefined },
  ]);
});

test("storefront cancellation does not read or return stock after reservation refusal", async () => {
  const calls = [];
  const ctx = {
    data: {
      async apply(resource, action) {
        calls.push([resource, action]);
        throw new Error("not reserved");
      },
      async read() { assert.fail("rejected cancellation must not read lines"); },
    },
  };
  await assert.rejects(cancelAndRestock({ order: "1" }, ctx), /not reserved/);
  assert.deepEqual(calls, [["Order", "cancel"]]);
});

test("malformed result markers cannot hide failures behind a complete manifest", () => {
  for (const marker of ["RESULT FAILURE second", "RESULT FAIL", " RESULT FAIL second", "RESULT PASS first extra"]) {
    const rows = scenarioResults("test", "RESULT PASS first\n" + marker, 0, ["first"]);
    assert.ok(rows.some(row => row.status === "FAIL" && row.name === "malformed-scenario-result"));
    assert.ok(!rows.some(row => row.detail.includes(marker)));
  }
  for (const required of ["first", [""], ["has space"], [null], [1]]) {
    assert.throws(() => scenarioResults("test", "RESULT PASS first", 0, required), /invalid required scenario manifest/);
  }
});
