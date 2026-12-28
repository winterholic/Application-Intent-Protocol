import { test } from "node:test";
import assert from "node:assert/strict";
import { validScalar } from "./transport.ts";
import type { ScalarDescriptor } from "../../spike-v5-sdk/sdk/generic.ts";

test("ordinary bounded lists use the same descriptor rules in values and records", () => {
  for (const wire of ["safe-number-v13", "decimal-string-v13"] as const) {
    for (const [kind, item] of [["Text", "workshop"], ["Int", 17], ["Bool", true]] as const) {
      for (const capacity of [1, 8, 9, 64, 65]) {
        const descriptor = { type: `List<${kind},${capacity}>`, nullable: false } as const;
        const record: ScalarDescriptor = { type: "Record", nullable: false, fields: { items: { ...descriptor, optional: true } } };
        const nested: ScalarDescriptor = { type: "Record", nullable: false, fields: { section: record } };
        for (const length of [0, 1, capacity, capacity + 1]) {
          const values = Array.from({ length }, () => item);
          assert.equal(validScalar(values, descriptor, wire), capacity <= 64 && length <= capacity);
          assert.equal(validScalar({ items: values }, record, wire), capacity <= 8 && length <= capacity);
          assert.equal(validScalar({ section: { items: values } }, nested, wire), capacity <= 8 && length <= capacity);
        }
        assert.equal(validScalar({}, record, wire), capacity <= 8);
        assert.equal(validScalar({ section: {} }, nested, wire), capacity <= 8);
        assert.equal(validScalar(null, descriptor, wire), false);
        assert.equal(validScalar(null, { ...descriptor, nullable: true }, wire), capacity <= 64);
      }
    }
  }
});

test("ordinary collection spelling and value type check remain consistent", () => {
  for (const wire of ["safe-number-v13", "decimal-string-v13"] as const) {
    for (const type of ["List<Int,0>", "List<Int,01>", "List<Decimal,2>", "List<Int, 2>"]) {
      const descriptor: ScalarDescriptor = { type, nullable: true };
      assert.equal(validScalar(null, descriptor, wire), false);
      assert.equal(validScalar([], descriptor, wire), false);
      assert.equal(validScalar({}, { type: "Record", nullable: false, fields: { values: { ...descriptor, optional: true } } }, wire), false);
    }
    assert.equal(validScalar([1, 2], { type: "List<Int,2>", nullable: false }, wire), true);
    assert.equal(validScalar([1, "two"], { type: "List<Int,2>", nullable: false }, wire), false);
  }
});
