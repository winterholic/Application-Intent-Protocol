// Refusal codes of the notify and payment modules, with a recording ctx. The end-to-end suite
// (crates/aip-service/tests/provider_modules.rs) proves the same flows against real workers; a durable job does not show the
// business code of a `ctx.reject` to its caller, so the exact code of each refusal is asserted here.
import assert from "node:assert/strict";
import { test } from "node:test";
import { createNotifier, render } from "../notify/aip-notify.mjs";
import { confirmationDecision, createPayments } from "../payment/aip-payment.mjs";

class Rejected extends Error {
  constructor(code, message) {
    super(message);
    this.appCode = code;
  }
}

function ctx({ rows = [], calls = [], reply = { status: 200, body: {} }, applied = [] } = {}) {
  return {
    job: { attempt: 1 },
    reject: (code, message) => new Rejected(code, message),
    retryLater: (message) => Object.assign(new Error(message), { retryLater: true }),
    data: {
      read: async () => ({ rows }),
      apply: async (...args) => {
        applied.push(args);
        return { changed: [args[2][0]] };
      },
    },
    http: {
      call: async (name, input, key) => {
        calls.push({ name, input, key });
        return typeof reply === "function" ? reply(name, input) : reply;
      },
    },
  };
}

const notifier = createNotifier({
  channels: { mail: { integration: "mail", adapter: "mailpit", from: "a@example.test" }, sms: { integration: "sms", from: "AIP" } },
  templates: {
    welcome: { channels: ["mail"], subject: "Hi {name}", text: "Code {code}", vars: { name: "s", code: "s" } },
    broken: { channels: ["mail"], text: "Hello {ghost}", vars: { name: "s" } },
  },
});
const contact = (over = {}) => ({ id: 1, channel: "mail", address: "x@example.test", verified: true, optIn: true, ...over });
const input = (over = {}) => ({ contact: 1, template: "welcome", vars: { name: "A", code: "1" }, key: "k", ...over });
const refusal = async (promise) => {
  try {
    await promise;
  } catch (error) {
    assert.ok(error instanceof Rejected, `not a rejection: ${error}`);
    return error.appCode;
  }
  assert.fail("expected a refusal");
};

test("notify refusals carry the exact code and never call a provider", async () => {
  const cases = [
    ["missing or hidden contact", { rows: [] }, input(), "NOTIFY_RECIPIENT_NOT_AUTHORIZED"],
    ["unverified", { rows: [contact({ verified: false })] }, input(), "NOTIFY_RECIPIENT_NOT_ELIGIBLE"],
    ["opted out", { rows: [contact({ optIn: false })] }, input(), "NOTIFY_RECIPIENT_NOT_ELIGIBLE"],
    ["channel the template does not allow", { rows: [contact({ channel: "sms" })] }, input(), "NOTIFY_RECIPIENT_NOT_ELIGIBLE"],
    ["unconfigured channel", { rows: [contact({ channel: "push" })] }, input(), "NOTIFY_RECIPIENT_NOT_ELIGIBLE"],
    ["address with a control character", { rows: [contact({ address: "a@b\r\nBcc: c@d" })] }, input(), "NOTIFY_RECIPIENT_NOT_ELIGIBLE"],
    ["unknown template", { rows: [contact()] }, input({ template: "toString" }), "NOTIFY_UNKNOWN_TEMPLATE"],
    ["undeclared variable", { rows: [contact()] }, input({ vars: { name: "A", code: "1", extra: "x" } }), "NOTIFY_BAD_INPUT"],
    ["missing variable", { rows: [contact()] }, input({ vars: { name: "A" } }), "NOTIFY_BAD_INPUT"],
    ["header injection through a subject variable", { rows: [contact()] }, input({ vars: { name: "A\nBcc: e@x", code: "1" } }), "NOTIFY_BAD_INPUT"],
    ["oversized variable", { rows: [contact()] }, input({ vars: { name: "A".repeat(2001), code: "1" } }), "NOTIFY_BAD_INPUT"],
    ["template naming an undeclared variable", { rows: [contact()] }, input({ template: "broken", vars: { name: "A" } }), "NOTIFY_BAD_TEMPLATE"],
    ["missing key", { rows: [contact()] }, input({ key: "" }), "NOTIFY_BAD_INPUT"],
    ["provider says 500", { rows: [contact()], reply: { status: 500, body: {} } }, input(), "NOTIFY_PROVIDER_REJECTED"],
  ];
  for (const [label, setup, request, code] of cases) {
    const calls = [];
    assert.equal(await refusal(notifier.run(request, ctx({ ...setup, calls }))), code, label);
    if (code !== "NOTIFY_PROVIDER_REJECTED") assert.equal(calls.length, 0, `${label}: nothing sent`);
  }
});

test("notify sends to the row's address with a key derived from the request, not from the address", async () => {
  const calls = [];
  const out = await notifier.run(input(), ctx({ rows: [contact({ address: "row@example.test" })], calls }));
  assert.deepEqual(out, { accepted: true, channel: "mail", status: 200 });
  assert.equal(calls[0].input.To[0].Email, "row@example.test");
  assert.match(calls[0].key, /^notify-mail-[0-9a-f]{40}$/);
  const other = [];
  await notifier.run(input({ key: "k2" }), ctx({ rows: [contact()], calls: other }));
  assert.notEqual(calls[0].key, other[0].key);
  assert.deepEqual(render({ text: "{a}-{a}", vars: { a: "s" } }, { a: 5 }), { text: "5-5" });
});

test("notify lets a lost reply escape instead of treating it as a refusal", async () => {
  const lost = Object.assign(new Error("unknown"), { code: "WIRE.EFFECT_UNKNOWN" });
  const failing = ctx({ rows: [contact()] });
  failing.http.call = async () => {
    throw lost;
  };
  await assert.rejects(notifier.run(input(), failing), (error) => error === lost);
});

const payments = createPayments({});
const order = (over = {}) => ({ id: 7, amountMinor: 5000, currency: "USD", state: "PENDING", sessionId: "cs_1", ...over });
const paidStatus = (over = {}) => ({ status: 200, body: { state: "paid", amount: 5000, currency: "USD", ...over } });

test("payment refusals carry the exact code and change nothing", async () => {
  const cases = [
    ["checkout of an order nobody may see", () => payments.checkout({ order: 7 }, ctx({ rows: [] })), "PAYMENT_ORDER_NOT_AUTHORIZED"],
    ["checkout of a paid order", () => payments.checkout({ order: 7 }, ctx({ rows: [order({ state: "PAID" })] })), "PAYMENT_BAD_STATE"],
    ["checkout of an order without amount", () => payments.checkout({ order: 7 }, ctx({ rows: [order({ state: "OPEN", amountMinor: 0 })] })), "PAYMENT_BAD_ORDER"],
    ["checkout with a fractional amount", () => payments.checkout({ order: 7 }, ctx({ rows: [order({ state: "OPEN", amountMinor: 1.5 })] })), "PAYMENT_BAD_ORDER"],
    ["checkout with a bad currency", () => payments.checkout({ order: 7 }, ctx({ rows: [order({ state: "OPEN", currency: "usd" })] })), "PAYMENT_BAD_ORDER"],
    ["provider answer without a session", () => payments.checkout({ order: 7 }, ctx({ rows: [order({ state: "OPEN", sessionId: null })], reply: { status: 200, body: {} } })), "PAYMENT_PROVIDER_REJECTED"],
    ["callback that is not JSON", () => payments.callback({ body: "nope" }, ctx()), "PAYMENT_BAD_EVENT"],
    ["callback without a session", () => payments.callback({ body: "{\"id\":\"e\"}" }, ctx()), "PAYMENT_BAD_EVENT"],
    ["callback for a session nobody owns", () => payments.callback({ body: "{\"id\":\"e\",\"session\":\"cs_9\"}" }, ctx({ rows: [] })), "PAYMENT_ORDER_NOT_AUTHORIZED"],
    ["callback for an order that is not awaiting payment", () => payments.callback({ body: "{\"id\":\"e\",\"session\":\"cs_1\"}" }, ctx({ rows: [order({ state: "OPEN" })] })), "PAYMENT_BAD_STATE"],
    ["provider amount differs", () => payments.callback({ body: "{\"id\":\"e\",\"session\":\"cs_1\"}" }, ctx({ rows: [order()], reply: paidStatus({ amount: 4999 }) })), "PAYMENT_MISMATCH"],
    ["provider currency differs", () => payments.callback({ body: "{\"id\":\"e\",\"session\":\"cs_1\"}" }, ctx({ rows: [order()], reply: paidStatus({ currency: "EUR" }) })), "PAYMENT_MISMATCH"],
    ["provider status not understood", () => payments.reconcile({ order: 7 }, ctx({ rows: [order()], reply: { status: 200, body: { state: "weird" } } })), "PAYMENT_PROVIDER_REJECTED"],
    ["refund of an order that was never paid", () => payments.refund({ order: 7 }, ctx({ rows: [order({ state: "OPEN" })] })), "PAYMENT_BAD_STATE"],
  ];
  for (const [label, run, code] of cases) {
    assert.equal(await refusal(run()), code, label);
  }
});

test("payment confirms only what the provider states, and never pays on a callback alone", async () => {
  const applied = [];
  const open = await payments.reconcile({ order: 7 }, ctx({ rows: [order()], reply: { status: 200, body: { state: "open" } }, applied }));
  assert.equal(open.confirmed, false);
  assert.equal(applied.length, 0, "an open session pays nothing");
  const paid = await payments.reconcile({ order: 7 }, ctx({ rows: [order()], reply: paidStatus(), applied }));
  assert.equal(paid.state, "PAID");
  assert.deepEqual(applied.map((a) => a[1]), ["markPaid"]);
  const unavailable = ctx({ rows: [order()], reply: { status: 503, body: {} } });
  await assert.rejects(payments.reconcile({ order: 7 }, unavailable), (error) => error.retryLater === true);
  assert.equal(confirmationDecision(order(), { state: "expired" }), "expired");
});

test("payment refund runs the app's authorization transition before the provider and keys are stable per order", async () => {
  const applied = [];
  const calls = [];
  const out = await payments.refund({ order: 7 }, ctx({ rows: [order({ state: "PAID" })], reply: { status: 200, body: { state: "refunded" } }, applied, calls }));
  assert.equal(out.state, "REFUNDED");
  assert.deepEqual(applied.map((a) => a[1]), ["requestRefund", "markRefunded"]);
  assert.equal(calls[0].key, "pay-refund-7");
  assert.deepEqual(calls[0].input, { session: "cs_1", amount: 5000, currency: "USD", reference: "7" });
});

test("refund provider refusals never mark the order refunded", async () => {
  for (const reply of [{ status: 422, body: {} }, { status: 503, body: {} }, { status: 200, body: { state: "failed" } }]) {
    // Recording helpers keep their arrays outside the returned context.
    const applied = [], calls = [];
    const recorded = ctx({ rows: [order({ state: "PAID" })], reply, applied, calls });
    assert.equal(await refusal(payments.refund({ order: 7 }, recorded)), "PAYMENT_PROVIDER_REJECTED");
    assert.deepEqual(applied.map(a => a[1]), ["requestRefund"]);
    assert.equal(calls.length, 1);
  }
});

test("refund lost provider reply is propagated without marking completion or sending again", async () => {
  const lost = new Error("synthetic refund transport result unavailable");
  const applied = [], calls = [];
  const recorded = ctx({ rows: [order({ state: "REFUND_PENDING" })], applied, calls, reply: () => { throw lost; } });
  await assert.rejects(payments.refund({ order: 7 }, recorded), error => error === lost);
  assert.deepEqual(applied, []);
  assert.equal(calls.length, 1);
});

test("refund pending is not completion; an already completed refund calls nothing", async () => {
  const applied = [], calls = [];
  const pending = ctx({ rows: [order({ state: "REFUND_PENDING" })], reply: { status: 200, body: { state: "pending" } }, applied, calls });
  assert.deepEqual(await payments.refund({ order: 7 }, pending), { state: "REFUND_PENDING", already: false, refund: "pending" });
  assert.deepEqual(applied, []);
  assert.equal(calls.length, 1);
  const completedCalls = [];
  const completed = ctx({ rows: [order({ state: "REFUNDED" })], applied, calls: completedCalls });
  assert.deepEqual(await payments.refund({ order: 7 }, completed), { state: "REFUNDED", already: true, refund: "refunded" });
  assert.deepEqual(applied, []);
  assert.deepEqual(completedCalls, []);
});
