import assert from "node:assert/strict";
import { test } from "node:test";
import { scenarioResults } from "./results.mjs";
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
