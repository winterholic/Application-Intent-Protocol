"""AIP payment module (HTTP-09): checkout, confirmation, refund and reconciliation over named HTTP integrations.

Same contract as aip-payment.mjs. Money comes from the order row read under the job principal (the app's row policy is the
ownership check); a callback only names a session and the provider's authenticated status query decides; refunds run the
app's `refundRequested` transition (the authorization) before any provider call; a lost reply is WIRE.EFFECT_UNKNOWN and is
settled by an operator, never resent. Load it with importlib from a sibling file (the worker runs with -P).
"""

import hashlib
import json
import re

MODULE_ABI = "aip-payment/1"
_CURRENCY = re.compile(r"^[A-Z]{3}$")
_SESSION = re.compile(r"^[A-Za-z0-9_.:-]{1,128}$")


class Refusal(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.refusal_code = code


def _safe_amount(value):
    return isinstance(value, int) and not isinstance(value, bool) and 0 < value <= 2**53 - 1


def _sha(text):
    return hashlib.sha256(text.encode()).hexdigest()


class NeutralAdapter:
    @staticmethod
    def create_request(order):
        return {"reference": order["reference"], "amount": order["amount"], "currency": order["currency"]}

    @staticmethod
    def create_result(body):
        if not isinstance(body, dict) or not isinstance(body.get("id"), str) or not _SESSION.match(body["id"]):
            raise Refusal("PAYMENT_PROVIDER_REJECTED", "provider answer has no session id")
        return {"sessionId": body["id"], "url": body["url"] if isinstance(body.get("url"), str) else None}

    @staticmethod
    def status_query(session_id):
        return {"id": session_id}

    @staticmethod
    def status_result(body):
        if not isinstance(body, dict) or body.get("state") not in ("open", "paid", "expired", "refunded"):
            raise Refusal("PAYMENT_PROVIDER_REJECTED", "provider status is not understood")
        return {"state": body["state"], "amount": body.get("amount"), "currency": body.get("currency")}

    @staticmethod
    def refund_request(order):
        return {"session": order["sessionId"], "amount": order["amount"], "currency": order["currency"], "reference": order["reference"]}

    @staticmethod
    def refund_result(body):
        if not isinstance(body, dict) or body.get("state") not in ("refunded", "pending"):
            raise Refusal("PAYMENT_PROVIDER_REJECTED", "provider refund answer is not understood")
        return body["state"]

    @staticmethod
    def parse_event(text):
        try:
            event = json.loads(text)
        except ValueError:
            raise Refusal("PAYMENT_BAD_EVENT", "callback body is not JSON")
        if not isinstance(event, dict) or not isinstance(event.get("session"), str) or not _SESSION.match(event["session"]) \
                or not isinstance(event.get("id"), str) or not 0 < len(event["id"]) <= 100:
            raise Refusal("PAYMENT_BAD_EVENT", "callback names no session")
        return {"eventId": event["id"], "sessionId": event["session"]}


def confirmation_decision(order, status):
    """What a provider status answer allows for an order. Pure."""
    if status["state"] == "paid":
        if status["amount"] != order["amount"] or status["currency"] != order["currency"]:
            raise Refusal("PAYMENT_MISMATCH", "provider amount or currency differs from the order")
        return "paid"
    return status["state"]


class Payments:
    def __init__(self, config):
        order = config.get("order", {})
        self.f = {"id": "id", "amount": "amountMinor", "currency": "currency", "state": "state", "sessionId": "sessionId", **order.get("fields", {})}
        self.resource = order.get("resource", "Order")
        self.states = {"open": "OPEN", "pending": "PENDING", "paid": "PAID", "refundPending": "REFUND_PENDING", "refunded": "REFUNDED", **order.get("states", {})}
        self.tx = {"start": "startPayment", "paid": "markPaid", "refundRequested": "requestRefund", "refunded": "markRefunded", **order.get("transitions", {})}
        self.provider = {"create": "pay", "status": "pay_status", "refund": "pay_refund", **config.get("provider", {})}
        self.adapter = config.get("adapter") or NeutralAdapter
        self.select = [self.f[k] for k in ("id", "amount", "currency", "state", "sessionId")]

    def _order(self, row):
        f = self.f
        if not _safe_amount(row.get(f["amount"])) or not isinstance(row.get(f["currency"]), str) or not _CURRENCY.match(row[f["currency"]]):
            raise Refusal("PAYMENT_BAD_ORDER", "order has no payable amount")
        return {"id": row[f["id"]], "reference": str(row[f["id"]]), "amount": row[f["amount"]], "currency": row[f["currency"]],
                "state": row.get(f["state"]), "sessionId": row.get(f["sessionId"])}

    async def _load(self, ctx, field, value):
        page = await ctx.data.read({"read": self.resource, "select": self.select, "filter": [{"field": field, "op": "eq", "value": value}]})
        if len(page["rows"]) != 1:
            raise Refusal("PAYMENT_ORDER_NOT_AUTHORIZED", "order is not available to this principal")
        return self._order(page["rows"][0])

    @staticmethod
    def _ok(reply, what):
        status = reply["status"]
        if not isinstance(status, int) or isinstance(status, bool) or not 200 <= status <= 299:
            raise Refusal("PAYMENT_PROVIDER_REJECTED", "%s answered status %s" % (what, status if isinstance(status, int) else "invalid"))
        return reply["body"]

    async def _guard(self, ctx, work):
        try:
            return await work()
        except Refusal as refusal:
            raise ctx.reject(refusal.refusal_code, str(refusal))

    async def _confirm(self, ctx, row, event_key):
        s, p = self.states, self.provider
        if row["state"] == s["paid"]:
            return {"state": s["paid"], "confirmed": True, "already": True, "provider": None}
        if row["state"] != s["pending"] or not row["sessionId"]:
            raise Refusal("PAYMENT_BAD_STATE", "order is not awaiting payment")
        key = "pay-status-%s-%d" % (_sha("%s:%s" % (row["id"], event_key))[:24], ctx.job["attempt"])
        reply = await ctx.http.call(p["status"], self.adapter.status_query(row["sessionId"]), key)
        if not isinstance(reply["status"], int) or not 200 <= reply["status"] <= 299:
            raise ctx.retry_later("provider status unavailable", after_ms=5000)
        decision = confirmation_decision(row, self.adapter.status_result(reply["body"]))
        if decision != "paid":
            return {"state": row["state"], "confirmed": False, "already": False, "provider": decision}
        await ctx.data.apply(self.resource, self.tx["paid"], [row["id"]], "pay-paid-%s" % row["id"])
        return {"state": s["paid"], "confirmed": True, "already": False, "provider": None}

    def checkout(self):
        async def run(input, ctx):
            async def work():
                row = await self._load(ctx, self.f["id"], input.get("order"))
                if row["state"] == self.states["pending"] and row["sessionId"]:
                    return {"sessionId": row["sessionId"], "url": None, "already": True}
                if row["state"] != self.states["open"]:
                    raise Refusal("PAYMENT_BAD_STATE", "order is not payable")
                reply = await ctx.http.call(self.provider["create"], self.adapter.create_request(row), "pay-checkout-%s" % row["id"])
                session = self.adapter.create_result(self._ok(reply, "provider"))
                await ctx.data.apply(self.resource, self.tx["start"], [row["id"]], "pay-start-%s" % row["id"], {self.f["sessionId"]: session["sessionId"]})
                return {"sessionId": session["sessionId"], "url": session["url"], "already": False}
            return await self._guard(ctx, work)
        return run

    def callback(self):
        async def run(input, ctx):
            async def work():
                event = self.adapter.parse_event(input["body"])
                row = await self._load(ctx, self.f["sessionId"], event["sessionId"])
                return await self._confirm(ctx, row, event["eventId"])
            return await self._guard(ctx, work)
        return run

    def reconcile(self):
        async def run(input, ctx):
            async def work():
                row = await self._load(ctx, self.f["id"], input.get("order"))
                return await self._confirm(ctx, row, "reconcile")
            return await self._guard(ctx, work)
        return run

    def refund(self):
        async def run(input, ctx):
            async def work():
                s = self.states
                row = await self._load(ctx, self.f["id"], input.get("order"))
                if row["state"] == s["refunded"]:
                    return {"state": s["refunded"], "already": True, "refund": "refunded"}
                if row["state"] == s["paid"]:
                    await ctx.data.apply(self.resource, self.tx["refundRequested"], [row["id"]], "pay-refund-req-%s" % row["id"])
                elif row["state"] != s["refundPending"]:
                    raise Refusal("PAYMENT_BAD_STATE", "order is not refundable")
                if not row["sessionId"]:
                    raise Refusal("PAYMENT_BAD_ORDER", "order has no payment session")
                reply = await ctx.http.call(self.provider["refund"], self.adapter.refund_request(row), "pay-refund-%s" % row["id"])
                outcome = self.adapter.refund_result(self._ok(reply, "provider"))
                if outcome != "refunded":
                    return {"state": s["refundPending"], "already": False, "refund": outcome}
                await ctx.data.apply(self.resource, self.tx["refunded"], [row["id"]], "pay-refunded-%s" % row["id"])
                return {"state": s["refunded"], "already": False, "refund": "refunded"}
            return await self._guard(ctx, work)
        return run


def create_payments(config):
    return Payments(config)
