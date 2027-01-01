import assert from "node:assert/strict";
import { test } from "node:test";
import { decodeTemplateText, featureRegistry } from "../tools/template-input.mjs";

test("template text preserves exact valid UTF-8 bytes including BOM and CRLF", () => {
  for (const text of ["", "actor principal\n", "\ufeffactor principal\r\n", "-- 한국어\r\n", "-- 😀\n"]) {
    const bytes = Buffer.from(text);
    assert.deepEqual(Buffer.from(decodeTemplateText(bytes)), bytes);
  }
});

test("invalid template bytes cannot become a replacement-decoded input", () => {
  for (const bytes of [[0xff], [0xc0,0xaf], [0xe2,0x82], [0xed,0xa0,0x80]]) {
    assert.throws(() => decodeTemplateText(Uint8Array.from(bytes)), TypeError);
  }
});

test("catalog entries retain order and metadata without conflating IDs", () => {
  const a = {id:"expose.read",title:"Read",adapters:["postgres"]};
  const b = {id:"expose.apply",title:"Apply",adapters:[]};
  const result = featureRegistry({featureCatalog:{features:[a,b]}});
  assert.deepEqual([...result], [[a.id,a],[b.id,b]]);
});

test("missing, malformed and duplicate catalog entries are rejected", () => {
  const good = {id:"read",title:"Read",adapters:["postgres"]};
  for (const report of [null, {}, {featureCatalog:{features:[]}}, {featureCatalog:{features:{}}}]) assert.throws(() => featureRegistry(report));
  for (const entries of [[null], [{...good,id:""}], [{...good,title:0}], [{...good,adapters:null}], [{...good,adapters:[false]}], [good,{...good}]]) {
    assert.throws(() => featureRegistry({featureCatalog:{features:entries}}));
  }
});
