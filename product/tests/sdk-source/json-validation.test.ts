import assert from "node:assert/strict";
import { test } from "node:test";
import { encodeRequestJson, freezeDataTree, snapshotJsonValue, unicodeScalarText, validJson } from "../../sdk/transport/json-validation.ts";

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

test("strict snapshot never executes getters or hidden toJSON hooks", () => {
  let calls = 0;
  const getter = { get value() { calls++; return 1; } };
  const hook = Object.defineProperty({ value: 1 }, "toJSON", {
    value: () => { calls++; return { changed: true }; },
  });
  const array = [1];
  Object.defineProperty(array, "0", { enumerable: true, get() { calls++; return 2; } });
  for (const value of [getter, hook, array, new (class extends Array {})()]) {
    assert.equal(validJson(value), false);
    assert.throws(() => snapshotJsonValue(value, 4096));
  }
  assert.equal(calls, 0);
  const literal = JSON.parse('{"__proto__":{"x":1},"toJSON":"data","constructor":2}');
  assert.deepEqual(snapshotJsonValue(literal, 4096), literal);
});

test("request JSON preserves optional omission without coercing arrays or invoking hooks", () => {
  assert.equal(encodeRequestJson({a:undefined, nested:{b:undefined, c:1}}), '{"nested":{"c":1}}');
  for (const input of [[undefined], [,1], new Date(), {value:Infinity}, {get value() { throw new Error("must not run"); }}]) {
    assert.throws(() => encodeRequestJson(input), /invalid JSON/);
  }
  let calls = 0;
  const custom = Object.defineProperty({a:1}, "toJSON", {value: () => { calls++; return {}; }});
  assert.throws(() => encodeRequestJson(custom), /invalid JSON/);
  assert.equal(calls, 0);
});

test("owned data freeze traverses shallow-frozen parents and preserves byte copies", () => {
  const leaf = { count: 1 };
  const bytes = new Uint8Array([1, 2]);
  const value = Object.freeze({ nested: Object.freeze([leaf]), shared: leaf, bytes });
  assert.equal(freezeDataTree(value), value);
  assert.ok(Object.isFrozen(leaf));
  assert.equal(value.shared, leaf);
  assert.throws(() => { leaf.count = 2; }, TypeError);
  bytes[0] = 9;
  assert.equal(value.bytes[0], 9);
});

test("owned data freeze does not recurse through the JavaScript call stack", () => {
  let root: { child?: object } = {};
  const leaf = root;
  for (let i = 0; i < 20_000; i++) root = { child: root };
  assert.equal(freezeDataTree(root), root);
  assert.ok(Object.isFrozen(root) && Object.isFrozen(leaf));
});
