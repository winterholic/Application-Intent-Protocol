// BIZ-02: `report: "all"` on a bulk apply and the typed reading of its failure list (mock transport; the real service is proven by
// product/tests/manual/ordinary-bulk-failure-report-native.test.mjs and the PostgreSQL test in spikes/spike-v6-transport).
import assert from "node:assert/strict";
import {test} from "node:test";
import {bulkFailures, type ApplyRequest, type ApplyResult} from "../sdk/index.ts";
import {json, sameBody, timeline, visible} from "./sdk-neutral-protocol-timeline.ts";

const request = {apply: "Gauge.certify", target: {ids: ["73", "74", "75"]}, report: "all"} as const;
const refused = {
  ok: false, code: "WIRE.RULE_REFUSED", appCode: "NOT_READY", msg: "Gauge is not ready",
  failures: [{target: "73", code: "WIRE.RULE_REFUSED", appCode: "NOT_READY"}, {target: "74", code: "WIRE.MISSING_TARGET"}, {target: "75", code: "WIRE.INVALID_STATE"}],
};

test("the option travels verbatim, the result is returned as data and the list reads as typed entries", async () => {
  const {client, traffic} = timeline(c => json(c.path === "/read" ? visible() : refused));
  const result = await client.apply(request, {key: "report-1", retries: 0});
  sameBody(traffic(), request, "report-1");
  assert.equal(result.ok, false);
  assert.deepEqual(bulkFailures(result), refused.failures);
  assert.equal(Object.isFrozen(bulkFailures(result)), true);
  // The ordinary first-refusal facts are untouched by the option.
  assert.equal((result as {code: string}).code, "WIRE.RULE_REFUSED");
  assert.equal((result as {appCode: string}).appCode, "NOT_READY");
});

test("a request type accepts only report: all, and the result type carries the list", () => {
  type Shape = {"Gauge.certify": {readonly targets: "id"; readonly idInput: string; readonly idOutput: string; readonly where: {}; readonly maxRows: 8}};
  const good: ApplyRequest<Shape> = {apply: "Gauge.certify", target: {ids: ["1"]}, report: "all"};
  // @ts-expect-error only "all" is a report mode
  const bad: ApplyRequest<Shape> = {apply: "Gauge.certify", target: {ids: ["1"]}, report: "first"};
  const result: ApplyResult<string> = {ok: false, code: "WIRE.INVALID_STATE", failures: [{target: "1", code: "WIRE.INVALID_STATE"}]};
  assert.ok(good && bad && result);
});

test("bulkFailures answers undefined for everything that is not a well-formed failure list", () => {
  const entry = {target: "1", code: "WIRE.INVALID_STATE"};
  const refusal = (failures: unknown) => ({ok: false, code: "WIRE.INVALID_STATE", failures});
  assert.equal(bulkFailures({ok: true, changed: [], unchanged: [], tags: [], failures: [entry]}), undefined, "a success has no list");
  assert.equal(bulkFailures({ok: false, code: "WIRE.INVALID_STATE"}), undefined, "a refusal without the option");
  assert.equal(bulkFailures({ok: false, code: "WIRE.BULK_LIMIT", msg: "too many"}), undefined, "a whole-request refusal");
  assert.equal(bulkFailures(null), undefined);
  assert.equal(bulkFailures("x"), undefined);
  assert.equal(bulkFailures(refusal([])), undefined);
  assert.equal(bulkFailures(refusal({0: entry})), undefined);
  assert.equal(bulkFailures(refusal([{target: true, code: "WIRE.INVALID_STATE"}])), undefined);
  assert.equal(bulkFailures(refusal([{target: 1.5e999, code: "WIRE.INVALID_STATE"}])), undefined);
  assert.equal(bulkFailures(refusal([{target: "1", code: "invalid_state"}])), undefined);
  assert.equal(bulkFailures(refusal([{target: "1", code: "WIRE.INVALID_STATE", appCode: "NOT_READY"}])), undefined, "an appCode belongs to a declared refusal only");
  assert.equal(bulkFailures(refusal([{target: "1", code: "WIRE.RULE_REFUSED", appCode: "not ready"}])), undefined);
  assert.equal(bulkFailures(refusal([entry, null])), undefined, "one malformed entry voids the list");
  assert.equal(bulkFailures(refusal(Array.from({length: 10_001}, () => entry))), undefined, "more than the largest bulk cap");
  assert.equal(bulkFailures(refusal(Array.from({length: 10_000}, () => entry)))?.length, 10_000);
  assert.deepEqual(bulkFailures(refusal([{target: 7, code: "WIRE.MISSING_TARGET"}])), [{target: 7, code: "WIRE.MISSING_TARGET"}], "a legacy numeric wire");
  // Inherited or accessor properties are not data.
  assert.equal(bulkFailures(Object.create({ok: false, failures: [entry]})), undefined);
  const accessor = {ok: false, get failures() { throw new Error("must not run"); }};
  assert.equal(bulkFailures(accessor), undefined);
});
