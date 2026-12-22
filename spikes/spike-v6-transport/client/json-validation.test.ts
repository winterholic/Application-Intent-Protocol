import assert from "node:assert/strict";
import { test } from "node:test";
import { snapshotJsonValue, unicodeScalarText, validJson } from "./json-validation.ts";

test("strict JSON rejects coercions, cycles, sparse arrays and isolated surrogates", () => {
  const cycle: unknown[] = [];
  cycle.push(cycle);
  for (const value of [undefined, NaN, Infinity, {a:undefined}, new Date(), [,1], cycle, "\ud800", {["\ud800"]:1}]) {
    assert.equal(validJson(value), false);
    assert.throws(() => snapshotJsonValue(value, 4096));
  }
  assert.equal(unicodeScalarText("😀"), true);
});

test("strict snapshot preserves JSON values and shared subtrees without aliases", () => {
  const shared = { text: "한글 😀", nullValue: null };
  const input = { left: shared, right: shared, list: [true, 1, ""] };
  const copy = snapshotJsonValue(input, 4096);
  assert.deepEqual(copy, input);
  shared.text = "changed";
  assert.notDeepEqual(copy, input);
  assert.throws(() => snapshotJsonValue("한", 4));
  assert.equal(snapshotJsonValue("한", 5), "한");
});
