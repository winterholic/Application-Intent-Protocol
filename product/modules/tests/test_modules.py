"""Refusal codes of the Python notify and payment modules, with a recording ctx. See modules.test.mjs for why."""

import asyncio
import importlib.util
import os
import unittest

_here = os.path.dirname(os.path.abspath(__file__))


def _load(name, relative):
    spec = importlib.util.spec_from_file_location(name, os.path.join(_here, relative))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


notify = _load("aip_notify", "../notify/aip_notify.py")
payment = _load("aip_payment", "../payment/aip_payment.py")


class Rejected(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.app_code = code


class Retry(Exception):
    pass


class Ctx:
    def __init__(self, rows=None, reply=None):
        self.rows = rows or []
        self.reply = reply or {"status": 200, "body": {}}
        self.calls = []
        self.applied = []
        self.job = {"attempt": 1}
        outer = self

        class Data:
            async def read(self, query):
                return {"rows": outer.rows}

            async def apply(self, *args):
                outer.applied.append(args)
                return {"changed": [args[2][0]]}

        class Http:
            async def call(self, name, input, key):
                outer.calls.append({"name": name, "input": input, "key": key})
                return outer.reply

        self.data, self.http = Data(), Http()

    def reject(self, code, message):
        return Rejected(code, message)

    def retry_later(self, message, after_ms=None):
        return Retry(message)


def run(coro):
    return asyncio.run(coro)


def refusal(coro):
    try:
        run(coro)
    except Rejected as error:
        return error.app_code
    raise AssertionError("expected a refusal")


NOTIFIER = notify.create_notifier({
    "channels": {"mail": {"integration": "mail", "adapter": "mailpit", "from": "a@example.test"}, "sms": {"integration": "sms", "from": "AIP"}},
    "templates": {
        "welcome": {"channels": ["mail"], "subject": "Hi {name}", "text": "Code {code}", "vars": {"name": "s", "code": "s"}},
        "broken": {"channels": ["mail"], "text": "Hello {ghost}", "vars": {"name": "s"}},
    },
})


def contact(**over):
    return {"id": 1, "channel": "mail", "address": "x@example.test", "verified": True, "optIn": True, **over}


def request(**over):
    return {"contact": 1, "template": "welcome", "vars": {"name": "A", "code": "1"}, "key": "k", **over}


class NotifyTests(unittest.TestCase):
    def test_refusals_carry_the_exact_code_and_never_call_a_provider(self):
        cases = [
            ("missing or hidden contact", dict(rows=[]), request(), "NOTIFY_RECIPIENT_NOT_AUTHORIZED"),
            ("unverified", dict(rows=[contact(verified=False)]), request(), "NOTIFY_RECIPIENT_NOT_ELIGIBLE"),
            ("opted out", dict(rows=[contact(optIn=False)]), request(), "NOTIFY_RECIPIENT_NOT_ELIGIBLE"),
            ("channel the template does not allow", dict(rows=[contact(channel="sms")]), request(), "NOTIFY_RECIPIENT_NOT_ELIGIBLE"),
            ("unconfigured channel", dict(rows=[contact(channel="push")]), request(), "NOTIFY_RECIPIENT_NOT_ELIGIBLE"),
            ("address with a control character", dict(rows=[contact(address="a@b\r\nBcc: c@d")]), request(), "NOTIFY_RECIPIENT_NOT_ELIGIBLE"),
            ("unknown template", dict(rows=[contact()]), request(template="__class__"), "NOTIFY_UNKNOWN_TEMPLATE"),
            ("undeclared variable", dict(rows=[contact()]), request(vars={"name": "A", "code": "1", "extra": "x"}), "NOTIFY_BAD_INPUT"),
            ("missing variable", dict(rows=[contact()]), request(vars={"name": "A"}), "NOTIFY_BAD_INPUT"),
            ("header injection", dict(rows=[contact()]), request(vars={"name": "A\nBcc: e@x", "code": "1"}), "NOTIFY_BAD_INPUT"),
            ("oversized variable", dict(rows=[contact()]), request(vars={"name": "A" * 2001, "code": "1"}), "NOTIFY_BAD_INPUT"),
            ("template naming an undeclared variable", dict(rows=[contact()]), request(template="broken", vars={"name": "A"}), "NOTIFY_BAD_TEMPLATE"),
            ("missing key", dict(rows=[contact()]), request(key=""), "NOTIFY_BAD_INPUT"),
            ("provider says 500", dict(rows=[contact()], reply={"status": 500, "body": {}}), request(), "NOTIFY_PROVIDER_REJECTED"),
        ]
        for label, setup, body, code in cases:
            ctx = Ctx(**setup)
            self.assertEqual(refusal(NOTIFIER.run(body, ctx)), code, label)
            if code != "NOTIFY_PROVIDER_REJECTED":
                self.assertEqual(ctx.calls, [], label)

    def test_sends_to_the_rows_address_with_a_request_derived_key(self):
        ctx = Ctx(rows=[contact(address="row@example.test")])
        self.assertEqual(run(NOTIFIER.run(request(), ctx)), {"accepted": True, "channel": "mail", "status": 200})
        self.assertEqual(ctx.calls[0]["input"]["To"][0]["Email"], "row@example.test")
        self.assertRegex(ctx.calls[0]["key"], r"^notify-mail-[0-9a-f]{40}$")
        other = Ctx(rows=[contact()])
        run(NOTIFIER.run(request(key="k2"), other))
        self.assertNotEqual(ctx.calls[0]["key"], other.calls[0]["key"])

    def test_a_lost_reply_escapes_instead_of_becoming_a_refusal(self):
        class Lost(Exception):
            pass

        ctx = Ctx(rows=[contact()])

        async def lost(*args):
            raise Lost()

        ctx.http.call = lost
        with self.assertRaises(Lost):
            run(NOTIFIER.run(request(), ctx))


PAYMENTS = payment.create_payments({})


def order(**over):
    return {"id": 7, "amountMinor": 5000, "currency": "USD", "state": "PENDING", "sessionId": "cs_1", **over}


def paid(**over):
    return {"status": 200, "body": {"state": "paid", "amount": 5000, "currency": "USD", **over}}


EVENT = '{"id":"e","session":"cs_1"}'


class PaymentTests(unittest.TestCase):
    def test_refusals_carry_the_exact_code(self):
        cases = [
            ("checkout of an order nobody may see", PAYMENTS.checkout(), {"order": 7}, Ctx(rows=[]), "PAYMENT_ORDER_NOT_AUTHORIZED"),
            ("checkout of a paid order", PAYMENTS.checkout(), {"order": 7}, Ctx(rows=[order(state="PAID")]), "PAYMENT_BAD_STATE"),
            ("order without amount", PAYMENTS.checkout(), {"order": 7}, Ctx(rows=[order(state="OPEN", amountMinor=0)]), "PAYMENT_BAD_ORDER"),
            ("fractional amount", PAYMENTS.checkout(), {"order": 7}, Ctx(rows=[order(state="OPEN", amountMinor=1.5)]), "PAYMENT_BAD_ORDER"),
            ("bad currency", PAYMENTS.checkout(), {"order": 7}, Ctx(rows=[order(state="OPEN", currency="usd")]), "PAYMENT_BAD_ORDER"),
            ("answer without a session", PAYMENTS.checkout(), {"order": 7}, Ctx(rows=[order(state="OPEN", sessionId=None)], reply={"status": 200, "body": {}}), "PAYMENT_PROVIDER_REJECTED"),
            ("callback not JSON", PAYMENTS.callback(), {"body": "nope"}, Ctx(), "PAYMENT_BAD_EVENT"),
            ("callback without a session", PAYMENTS.callback(), {"body": '{"id":"e"}'}, Ctx(), "PAYMENT_BAD_EVENT"),
            ("callback for a session nobody owns", PAYMENTS.callback(), {"body": EVENT}, Ctx(rows=[]), "PAYMENT_ORDER_NOT_AUTHORIZED"),
            ("callback for an order not awaiting payment", PAYMENTS.callback(), {"body": EVENT}, Ctx(rows=[order(state="OPEN")]), "PAYMENT_BAD_STATE"),
            ("provider amount differs", PAYMENTS.callback(), {"body": EVENT}, Ctx(rows=[order()], reply=paid(amount=4999)), "PAYMENT_MISMATCH"),
            ("provider currency differs", PAYMENTS.callback(), {"body": EVENT}, Ctx(rows=[order()], reply=paid(currency="EUR")), "PAYMENT_MISMATCH"),
            ("status not understood", PAYMENTS.reconcile(), {"order": 7}, Ctx(rows=[order()], reply={"status": 200, "body": {"state": "weird"}}), "PAYMENT_PROVIDER_REJECTED"),
            ("refund of an order never paid", PAYMENTS.refund(), {"order": 7}, Ctx(rows=[order(state="OPEN")]), "PAYMENT_BAD_STATE"),
        ]
        for label, job, body, ctx, code in cases:
            self.assertEqual(refusal(job(body, ctx)), code, label)

    def test_confirms_only_what_the_provider_states(self):
        ctx = Ctx(rows=[order()], reply={"status": 200, "body": {"state": "open"}})
        self.assertFalse(run(PAYMENTS.reconcile()({"order": 7}, ctx))["confirmed"])
        self.assertEqual(ctx.applied, [])
        ctx = Ctx(rows=[order()], reply=paid())
        self.assertEqual(run(PAYMENTS.reconcile()({"order": 7}, ctx))["state"], "PAID")
        self.assertEqual([a[1] for a in ctx.applied], ["markPaid"])
        with self.assertRaises(Retry):
            run(PAYMENTS.reconcile()({"order": 7}, Ctx(rows=[order()], reply={"status": 503, "body": {}})))

    def test_refund_authorizes_before_the_provider_and_keys_are_stable(self):
        ctx = Ctx(rows=[order(state="PAID")], reply={"status": 200, "body": {"state": "refunded"}})
        self.assertEqual(run(PAYMENTS.refund()({"order": 7}, ctx))["state"], "REFUNDED")
        self.assertEqual([a[1] for a in ctx.applied], ["requestRefund", "markRefunded"])
        self.assertEqual(ctx.calls[0]["key"], "pay-refund-7")
        self.assertEqual(ctx.calls[0]["input"], {"session": "cs_1", "amount": 5000, "currency": "USD", "reference": "7"})


    def test_refund_provider_refusals_never_mark_the_order_refunded(self):
        for reply in ({"status": 422, "body": {}}, {"status": 503, "body": {}}, {"status": 200, "body": {"state": "failed"}}):
            ctx = Ctx(rows=[order(state="PAID")], reply=reply)
            self.assertEqual(refusal(PAYMENTS.refund()({"order": 7}, ctx)), "PAYMENT_PROVIDER_REJECTED")
            self.assertEqual([a[1] for a in ctx.applied], ["requestRefund"])
            self.assertEqual(len(ctx.calls), 1)

    def test_refund_lost_provider_reply_is_propagated_without_marking_completion_or_sending_again(self):
        class Lost(Exception):
            pass

        ctx = Ctx(rows=[order(state="REFUND_PENDING")])
        lost = Lost("synthetic refund transport result unavailable")

        async def unavailable(name, input, key):
            ctx.calls.append({"name": name, "input": input, "key": key})
            raise lost

        ctx.http.call = unavailable
        with self.assertRaises(Lost) as raised:
            run(PAYMENTS.refund()({"order": 7}, ctx))
        self.assertIs(raised.exception, lost)
        self.assertEqual(ctx.applied, [])
        self.assertEqual(len(ctx.calls), 1)

    def test_refund_pending_is_not_completion_and_already_completed_refund_calls_nothing(self):
        pending = Ctx(rows=[order(state="REFUND_PENDING")], reply={"status": 200, "body": {"state": "pending"}})
        self.assertEqual(run(PAYMENTS.refund()({"order": 7}, pending)), {"state": "REFUND_PENDING", "already": False, "refund": "pending"})
        self.assertEqual(pending.applied, [])
        self.assertEqual(len(pending.calls), 1)
        completed = Ctx(rows=[order(state="REFUNDED")])
        self.assertEqual(run(PAYMENTS.refund()({"order": 7}, completed)), {"state": "REFUNDED", "already": True, "refund": "refunded"})
        self.assertEqual(completed.applied, [])
        self.assertEqual(completed.calls, [])


if __name__ == "__main__":
    unittest.main()
