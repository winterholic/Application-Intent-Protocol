import assert from "node:assert/strict";
import { test } from "node:test";
import { parseWireJson } from "../../sdk/transport/json-validation.ts";

const good = [
  ['{"ok":true,"rows":[{"id":"1"},{"id":"2"}]}', {ok:true,rows:[{id:"1"},{id:"2"}]}],
  ['{"a":{"id":1},"b":{"id":2},"c":[{"id":3},{"id":4}]}', {a:{id:1},b:{id:2},c:[{id:3},{id:4}]}],
  ['{"text":"\\\"x\\\":1, { } [ ]","escaped\\u006bey":1}', {text:'"x":1, { } [ ]',escapedkey:1}],
  ['{"__proto__":{"own":1},"constructor":2}', JSON.parse('{"__proto__":{"own":1},"constructor":2}')],
  ['{"unicode":"\\ud83d\\ude00","number":1e20}', {unicode:"😀",number:1e20}],
];
for (const [index, [raw, expected]] of good.entries()) {
  test("valid response " + index, () => assert.deepEqual(parseWireJson(raw), expected));
}
const bad = [
  '{"ok":false,"ok":true}',
  '{"ok":true,"rows":[{"id":1,"id":2}]}',
  '{"id":1,"\\u0069d":2}',
  '{"nested":{"a":1,"\\u0061":2}}',
  '{"type":"error","type":"authenticated"}',
  '{"seq":1,"seq":2,"chunk":{}}',
  '{"cursor":"1","cursor":"2","payload":{}}',
  '{"__proto__":1,"__proto__":2}',
  '{"x":1e999}',
  '{"x":"\\ud800"}',
  '{"\\ud800":1}',
  '{"a":1,}',
  '{} trailing',
];
for (const [index, raw] of bad.entries()) {
  test("invalid response " + index, () => assert.throws(() => parseWireJson(raw)));
}
test("long text with escaped delimiters is not interpreted as members", () => {
  const text = ('\\"a": [1] {2} ').repeat(20000);
  assert.deepEqual(parseWireJson(JSON.stringify({text, other:1})), {text, other:1});
});
