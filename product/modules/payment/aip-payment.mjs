// AIP payment module (HTTP-09): checkout, confirmation, refund and reconciliation over named HTTP integrations. Provider
// neutral; the adapter maps this module's neutral shapes to a provider's API.
//
// Authorization model. Money never comes from the caller. The job input names an order row; the module reads it with
// `ctx.data.read` under the job principal, so the app's row policy decides who may start a payment for it, and the amount
// and currency sent to the provider are the row's. A callback is only a hint naming a session: the module asks the provider
// for the session's state through an authenticated query integration and compares amount and currency with the row before
// the app's `paid` transition runs. The platform's signed-webhook route (Standard Webhooks, Stripe or HMAC) already
// rejected unsigned or replayed deliveries and deduplicated them on the signed id; nothing here weakens that.
//
// Refunds are two-phase so authorization precedes any provider traffic: the app's `refundRequested` transition (whose
// `allow` rule names who may refund) runs first, the provider is called second, the `refunded` transition third.
//
// Unknown outcome. A lost reply to checkout or refund is WIRE.EFFECT_UNKNOWN and is never resent; an operator settles it
// with `aip service jobs effects settle` and redrives with `jobs retry`. The provider key is stable per order.
//
// Apps must keep `startPayment`'s `allow` no stricter than the read policy used for checkout; otherwise a principal that
// can read the order but not start it would create a provider session before the transition refuses.
import { createHash } from "node:crypto";

export const MODULE_ABI = "aip-payment/1";

export class Refusal extends Error {
  constructor(code, message) {
    super(message);
    this.refusalCode = code;
  }
}

const safeAmount = (value) => Number.isSafeInteger(value) && value > 0;
const isCurrency = (value) => typeof value === "string" && /^[A-Z]{3}$/.test(value);
const isSession = (value) => typeof value === "string" && /^[A-Za-z0-9_.:-]{1,128}$/.test(value);
const sha = (text) => createHash("sha256").update(text).digest("hex");

/** Neutral provider shapes. A real provider needs its own adapter; none is claimed here. */
export const neutralAdapter = {
  createRequest: (order) => ({ reference: order.reference, amount: order.amount, currency: order.currency }),
  createResult(body) {
    if (!body || !isSession(body.id)) throw new Refusal("PAYMENT_PROVIDER_REJECTED", "provider answer has no session id");
    return { sessionId: body.id, url: typeof body.url === "string" ? body.url : null };
  },
  statusQuery: (sessionId) => ({ id: sessionId }),
  statusResult(body) {
    if (!body || !["open", "paid", "expired", "refunded"].includes(body.state)) throw new Refusal("PAYMENT_PROVIDER_REJECTED", "provider status is not understood");
    return { state: body.state, amount: body.amount, currency: body.currency };
  },
  refundRequest: (order) => ({ session: order.sessionId, amount: order.amount, currency: order.currency, reference: order.reference }),
  refundResult(body) {
    if (!body || !["refunded", "pending"].includes(body.state)) throw new Refusal("PAYMENT_PROVIDER_REJECTED", "provider refund answer is not understood");
    return body.state;
  },
  // The event is only a hint about which session to confirm.
  parseEvent(text) {
    let event;
    try {
      event = JSON.parse(text);
    } catch {
      throw new Refusal("PAYMENT_BAD_EVENT", "callback body is not JSON");
    }
    if (!event || !isSession(event.session) || typeof event.id !== "string" || event.id.length === 0 || event.id.length > 100) {
      throw new Refusal("PAYMENT_BAD_EVENT", "callback names no session");
    }
    return { eventId: event.id, sessionId: event.session };
  },
};

/** Decides what a provider status answer allows for an order. Pure, so every branch is testable without a provider. */
export function confirmationDecision(order, status) {
  if (status.state === "paid") {
    if (status.amount !== order.amount || status.currency !== order.currency) throw new Refusal("PAYMENT_MISMATCH", "provider amount or currency differs from the order");
    return "paid";
  }
  return status.state;
}

export function createPayments(config = {}) {
  const orderConfig = config.order ?? {};
  const f = { id: "id", amount: "amountMinor", currency: "currency", state: "state", sessionId: "sessionId", ...orderConfig.fields };
  const resource = orderConfig.resource ?? "Order";
  const states = { open: "OPEN", pending: "PENDING", paid: "PAID", refundPending: "REFUND_PENDING", refunded: "REFUNDED", ...orderConfig.states };
  const tx = { start: "startPayment", paid: "markPaid", refundRequested: "requestRefund", refunded: "markRefunded", ...orderConfig.transitions };
  const provider = { create: "pay", status: "pay_status", refund: "pay_refund", ...config.provider };
  const adapter = { ...neutralAdapter, ...config.adapter };
  const select = [f.id, f.amount, f.currency, f.state, f.sessionId];

  function order(row) {
    if (!safeAmount(row[f.amount]) || !isCurrency(row[f.currency])) throw new Refusal("PAYMENT_BAD_ORDER", "order has no payable amount");
    return { id: row[f.id], reference: String(row[f.id]), amount: row[f.amount], currency: row[f.currency], state: row[f.state], sessionId: row[f.sessionId] ?? null };
  }

  async function load(ctx, field, value) {
    const page = await ctx.data.read({ read: resource, select, filter: [{ field, op: "eq", value }] });
    // Missing and not-visible are the same answer; the row policy is the ownership check.
    if (page.rows.length !== 1) throw new Refusal("PAYMENT_ORDER_NOT_AUTHORIZED", "order is not available to this principal");
    return order(page.rows[0]);
  }

  async function guarded(ctx, work) {
    try {
      return await work();
    } catch (error) {
      if (error instanceof Refusal) throw ctx.reject(error.refusalCode, error.message);
      throw error;
    }
  }

  const ok = (reply, what) => {
    if (!Number.isInteger(reply.status) || reply.status < 200 || reply.status > 299) throw new Refusal("PAYMENT_PROVIDER_REJECTED", `${what} answered status ${Number.isInteger(reply.status) ? reply.status : "invalid"}`);
    return reply.body;
  };

  async function confirm(ctx, row, eventKey) {
    if (row.state === states.paid) return { state: states.paid, confirmed: true, already: true, provider: null };
    if (row.state !== states.pending || !row.sessionId) throw new Refusal("PAYMENT_BAD_STATE", "order is not awaiting payment");
    // A fresh key per attempt: a recorded provider error must not be replayed when the job is retried.
    const reply = await ctx.http.call(provider.status, adapter.statusQuery(row.sessionId), `pay-status-${sha(`${row.id}:${eventKey}`).slice(0, 24)}-${ctx.job.attempt}`);
    if (!Number.isInteger(reply.status) || reply.status < 200 || reply.status > 299) throw ctx.retryLater("provider status unavailable", { afterMs: 5000 });
    const decision = confirmationDecision(row, adapter.statusResult(reply.body));
    if (decision !== "paid") return { state: row.state, confirmed: false, already: false, provider: decision };
    await ctx.data.apply(resource, tx.paid, [row.id], `pay-paid-${row.id}`);
    return { state: states.paid, confirmed: true, already: false, provider: null };
  }

  return {
    /** Job `{ order, key? }`: opens a provider checkout session for the order row's own amount. */
    checkout: (input, ctx) =>
      guarded(ctx, async () => {
        const row = await load(ctx, f.id, input.order);
        if (row.state === states.pending && row.sessionId) return { sessionId: row.sessionId, url: null, already: true };
        if (row.state !== states.open) throw new Refusal("PAYMENT_BAD_STATE", "order is not payable");
        // One session per order: the provider key does not depend on anything the caller chooses.
        const reply = await ctx.http.call(provider.create, adapter.createRequest(row), `pay-checkout-${row.id}`);
        const session = adapter.createResult(ok(reply, "provider"));
        await ctx.data.apply(resource, tx.start, [row.id], `pay-start-${row.id}`, { [f.sessionId]: session.sessionId });
        return { sessionId: session.sessionId, url: session.url, already: false };
      }),

    /** Job `{ body }` run by a signed webhook: the event names a session, the provider decides. */
    callback: (input, ctx) =>
      guarded(ctx, async () => {
        const event = adapter.parseEvent(input.body);
        const row = await load(ctx, f.sessionId, event.sessionId);
        return confirm(ctx, row, event.eventId);
      }),

    /** Job `{ order }`: settles an order whose callback was lost, by asking the provider. */
    reconcile: (input, ctx) =>
      guarded(ctx, async () => {
        const row = await load(ctx, f.id, input.order);
        return confirm(ctx, row, "reconcile");
      }),

    /** Job `{ order }`: full refund of a paid order. The app's `refundRequested` transition authorizes it first. */
    refund: (input, ctx) =>
      guarded(ctx, async () => {
        const row = await load(ctx, f.id, input.order);
        if (row.state === states.refunded) return { state: states.refunded, already: true, refund: "refunded" };
        if (row.state === states.paid) {
          await ctx.data.apply(resource, tx.refundRequested, [row.id], `pay-refund-req-${row.id}`);
        } else if (row.state !== states.refundPending) {
          throw new Refusal("PAYMENT_BAD_STATE", "order is not refundable");
        }
        if (!row.sessionId) throw new Refusal("PAYMENT_BAD_ORDER", "order has no payment session");
        const reply = await ctx.http.call(provider.refund, adapter.refundRequest(row), `pay-refund-${row.id}`);
        const outcome = adapter.refundResult(ok(reply, "provider"));
        if (outcome !== "refunded") return { state: states.refundPending, already: false, refund: outcome };
        await ctx.data.apply(resource, tx.refunded, [row.id], `pay-refunded-${row.id}`);
        return { state: states.refunded, already: false, refund: "refunded" };
      }),
  };
}
