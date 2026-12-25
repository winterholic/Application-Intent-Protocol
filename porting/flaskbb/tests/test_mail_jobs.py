"""F02/F14 mail job unit tests: payload content and broker call without sockets.

The worker builds a provider request body purely and hands it to the declared
`mail` HTTP integration through `ctx.http.call`; a fake ctx stands in for the
broker here. The real serve path (worker network isolation, broker delivery to
Mailpit) is covered by mail-jobs.test.mjs.
"""
import asyncio
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "mail"))

import flaskbb_mail


class FakeHttp:
    def __init__(self, status=200):
        self.status = status
        self.calls = []

    async def call(self, name, payload, key):
        self.calls.append((name, payload, key))
        return {"status": self.status, "body": {}}


class FakeCtx:
    def __init__(self, status=200):
        self.http = FakeHttp(status)


class MailJobTests(unittest.TestCase):
    def setUp(self):
        keys = ("FLASKBB_MAIL_SENDER", "FLASKBB_ACTIVATION_BASE_URL")
        self.old = {k: os.environ.get(k) for k in keys}
        os.environ.update({
            "FLASKBB_MAIL_SENDER": "noreply@flaskbb.test",
            "FLASKBB_ACTIVATION_BASE_URL": "http://127.0.0.1:58080",
        })

    def tearDown(self):
        for k, v in self.old.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v

    def test_activation_email_carries_token_link(self):
        payload = flaskbb_mail.build_activation_email("alice@example.test", "member-alice", "tok-activation-123")
        self.assertEqual(payload["To"][0]["Email"], "alice@example.test")
        self.assertEqual(payload["From"]["Email"], "noreply@flaskbb.test")
        self.assertEqual(payload["Subject"], "Activate your FlaskBB account")
        self.assertIn("member-alice", payload["Text"])
        self.assertIn("http://127.0.0.1:58080/auth/activate/tok-activation-123", payload["Text"])

    def test_password_reset_email_carries_token_link(self):
        payload = flaskbb_mail.build_password_reset_email("bob@example.test", "admin-bob", "tok-reset-456")
        self.assertEqual(payload["To"][0]["Email"], "bob@example.test")
        self.assertEqual(payload["Subject"], "Reset your FlaskBB password")
        self.assertIn("http://127.0.0.1:58080/auth/reset/tok-reset-456", payload["Text"])

    def test_send_goes_through_the_named_integration_with_a_stable_key(self):
        ctx = FakeCtx()
        data = {"email": "alice@example.test", "username": "member-alice", "token": "tok-1"}
        self.assertEqual(asyncio.run(flaskbb_mail.send_activation_email(data, ctx)), {"accepted": True})
        asyncio.run(flaskbb_mail.send_activation_email(data, ctx))
        self.assertEqual([c[0] for c in ctx.http.calls], ["mail", "mail"])
        self.assertEqual(ctx.http.calls[0][2], ctx.http.calls[1][2])
        self.assertLessEqual(len(ctx.http.calls[0][2]), 100)

    def test_activation_and_reset_use_distinct_keys(self):
        a = flaskbb_mail.effect_key("activation", "x@example.test", "t")
        b = flaskbb_mail.effect_key("reset", "x@example.test", "t")
        self.assertNotEqual(a, b)

    def test_provider_rejection_fails_the_job(self):
        ctx = FakeCtx(status=503)
        with self.assertRaises(RuntimeError):
            asyncio.run(flaskbb_mail.send_password_reset_email(
                {"email": "x@example.test", "username": "u", "token": "t"}, ctx))

    def test_mailed_token_is_opaque_and_unvalidated(self):
        # PRODUCT-GAPS G-13: the original mints operation-scoped 1-hour timed
        # tokens and verifies signature/expiry/operation on consume. The port
        # has no mint/verify/consume: whatever the caller passes is embedded
        # verbatim. If lifecycle enforcement ever lands, these flip to raises.
        tampered = "eyJpZCI6M30.tampered.signature"
        expired = "expired-opaque-token"
        wrong_operation = "reset-token-inside-activation-mail"
        for token in (tampered, expired, wrong_operation):
            payload = flaskbb_mail.build_activation_email("a@example.test", "u", token)
            self.assertIn(f"/auth/activate/{token}", payload["Text"])
            payload = flaskbb_mail.build_password_reset_email("a@example.test", "u", token)
            self.assertIn(f"/auth/reset/{token}", payload["Text"])

    def test_mail_links_point_outside_the_port(self):
        # PRODUCT-GAPS G-13: the renderer serves no consume route, so mailed
        # links are absolute URLs under the deployment base (default: the
        # original app's port). Consumption happens outside the port.
        payload = flaskbb_mail.build_activation_email("a@example.test", "u", "tok-1")
        self.assertIn("http://127.0.0.1:58080/auth/activate/tok-1", payload["Text"])

    def test_missing_sender_config_fails_closed(self):
        os.environ.pop("FLASKBB_MAIL_SENDER", None)
        with self.assertRaises(RuntimeError):
            flaskbb_mail.build_activation_email("x@example.test", "u", "t")
        ctx = FakeCtx()
        with self.assertRaises(RuntimeError):
            asyncio.run(flaskbb_mail.send_activation_email(
                {"email": "x@example.test", "username": "u", "token": "t"}, ctx))
        self.assertEqual(ctx.http.calls, [])


    def test_provider_status_acceptance_is_not_delivery_and_errors_omit_response_body(self):
        # Host status is a typed HTTP integer. A 2xx accepted receipt is not
        # a delivery receipt; arbitrary provider JSON never reaches the result.
        marker = "DUMMY_PRIVATE_PROVIDER_BODY"
        data = {"email": "fixture@example.test", "username": "fixture-user", "token": "fixture-token"}

        class ReplyHttp(FakeHttp):
            async def call(self, name, payload, key):
                self.calls.append((name, payload, key))
                return {"status": self.status, "body": {"private": marker, "accepted": False}}

        for send in (flaskbb_mail.send_activation_email, flaskbb_mail.send_password_reset_email):
            for status in (*range(200, 300), 100, 199, 300, 301, 400, 401, 403, 408, 409, 429, 500, 503, 599):
                with self.subTest(operation=send.__name__, status=status):
                    ctx = FakeCtx()
                    ctx.http = ReplyHttp(status)
                    if 200 <= status < 300:
                        self.assertEqual(asyncio.run(send(data, ctx)), {"accepted": True})
                    else:
                        with self.assertRaises(RuntimeError) as rejected:
                            asyncio.run(send(data, ctx))
                        self.assertEqual(str(rejected.exception), f"mail provider rejected the message with status {status}")
                        self.assertNotIn(marker, str(rejected.exception))
                    self.assertEqual(len(ctx.http.calls), 1)
                    self.assertEqual(ctx.http.calls[0][0], "mail")

    def test_distinct_mail_kind_recipient_and_token_produce_distinct_effect_keys(self):
        # Direct helper operates on already-authorized fixture values. No
        # recipient authorization or persistent journal is simulated here.
        sender = {"email": "fixture-one@example.test", "username": "fixture-one", "token": "fixture-token-one"}
        changed_recipient = {**sender, "email": "fixture-two@example.test", "username": "fixture-two"}
        changed_token = {**sender, "token": "fixture-token-two"}
        calls = []
        for send, data in (
            (flaskbb_mail.send_activation_email, sender),
            (flaskbb_mail.send_activation_email, changed_recipient),
            (flaskbb_mail.send_activation_email, changed_token),
            (flaskbb_mail.send_password_reset_email, sender),
        ):
            ctx = FakeCtx()
            self.assertEqual(asyncio.run(send(data, ctx)), {"accepted": True})
            self.assertEqual(asyncio.run(send(data, ctx)), {"accepted": True})
            self.assertEqual(ctx.http.calls[0], ctx.http.calls[1])
            route, payload, key = ctx.http.calls[0]
            self.assertEqual(route, "mail")
            self.assertEqual(payload["To"], [{"Email": data["email"], "Name": data["username"]}])
            self.assertNotIn(data["email"], key)
            self.assertNotIn(data["token"], key)
            calls.append(key)
        self.assertEqual(len(set(calls)), 4)

    def test_host_refusal_or_unknown_effect_propagates_without_automatic_resend(self):
        # These synthetic exceptions represent classifications already made by
        # the host. This test asserts the app helper never retries/reclassifies;
        # it does not assert actual host journal or external-provider behaviour.
        data = {"email": "fixture@example.test", "username": "fixture-user", "token": "fixture-token"}
        for send in (flaskbb_mail.send_activation_email, flaskbb_mail.send_password_reset_email):
            for code in ("WIRE.ACCESS_DENIED", "WIRE.DELIVERY_FAILED", "WIRE.INTEGRATION_AUTH_FAILED", "WIRE.CIRCUIT_OPEN", "WIRE.EFFECT_UNKNOWN"):
                with self.subTest(operation=send.__name__, code=code):
                    failure = RuntimeError(code)

                    class RefusalHttp(FakeHttp):
                        async def call(self, name, payload, key):
                            self.calls.append((name, payload, key))
                            raise failure

                    ctx = FakeCtx()
                    ctx.http = RefusalHttp()
                    with self.assertRaises(RuntimeError) as rejected:
                        asyncio.run(send(data, ctx))
                    self.assertIs(rejected.exception, failure)
                    self.assertEqual(len(ctx.http.calls), 1)
                    self.assertEqual(ctx.http.calls[0][0], "mail")


if __name__ == "__main__":
    unittest.main()
