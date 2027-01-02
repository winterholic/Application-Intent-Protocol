"""First-party accounts in the Python SDK, against an in-process HTTP server that reproduces the route contract of the MySQL credential
adapter (crates/aip-service/src/mysql_auth.rs) and the PostgreSQL provider's additions (crates/aip-service/src/pg_accounts.rs: session-less
recovery variants, eight digit recovery codes, `signup_closed`, `resend_too_soon`, `rate_limited`, `name_required`): statuses,
`{ok, code, reason}` refusals, the token reply and the refresh cookie's exact Set-Cookie form. The TypeScript SDK is tested against the same wire (`sdk-accounts.test.ts`); the node test `sdk-accounts-parity.test.mjs`
runs both against one server and compares what they send."""
import json
import os
import secrets
import sys
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Any, Optional

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "python"))

from aip_sdk import (  # noqa: E402
    AccountError, AipError, MemoryCookieStore, RefreshCookie, WriteUnsettled, create_accounts,
)

FP = "a" * 64
EMAIL = "member@example.test"
PASSWORD = "S3cretPassw0rd!"
SET_COOKIE = "refresh_token={token}; Max-Age={age}; Path=/auth; HttpOnly; Secure; SameSite=None"
AUTH_ROUTES = {"/auth/check-email", "/auth/signup", "/auth/login", "/auth/reissue", "/auth/logout", "/auth/email/verification",
               "/auth/email/verify", "/auth/password/verification", "/auth/password"}


def fail(status: int, code: str, reason: str, cookie: Optional[str] = None) -> tuple:
    return status, {"ok": False, "code": code, "reason": reason}, cookie


def ok(status: int, body: dict, cookie: Optional[str] = None) -> tuple:
    return status, {"ok": True, **body}, cookie


class Accounts:
    """The server state, shared by every request handler."""

    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.users: dict = {}
        self.refresh: dict = {}
        self.families: dict = {}
        self.access: dict = {}
        self.actors: dict = {}
        self.log: list = []
        self.reissues = 0
        self.apply_executions = 0
        self.applied: dict = {}
        self.delay_reissue = 0.0
        self.fail_next_reissue: Optional[str] = None
        self.actor_override: dict = {}
        self.challenge: dict = {"code": None, "attempts": 0}
        self.reset_token: Optional[str] = None
        self.serial = 0
        self.expired_status = 200
        self.signup_open = True
        self.signup_takes_name = True
        self.fail_next: dict = {}  # route -> (status, code, reason): the next call of that route is refused like this, once
        self.recovery: dict = {}  # email -> {"code", "attempts"} (the "mail")
        self.recovery_tokens: dict = {}
        self.recovery_mails = 0

    def seed(self, email: str, password: str) -> str:
        subject = f"u{len(self.users) + 1}"
        self.users[email] = {"id": subject, "password": password}
        self.actors[subject] = str(1000 + len(self.users))
        return subject

    def expire_all(self) -> None:
        for entry in self.access.values():
            entry["expired"] = True

    def session(self, token: Optional[str]) -> tuple:
        if token is not None and token.startswith("aipk_") and not token.startswith("aipk_revoked"):
            return "live", {"subject": "svc", "family": "key", "expired": False}
        entry = self.access.get(token) if token else None
        if entry is None:
            return "unknown", None
        if self.families[entry["family"]]["revoked"]:
            return "revoked", entry
        return ("expired" if entry["expired"] else "live"), entry

    def tokens(self, subject: str, family: str, status: int) -> tuple:
        value = secrets.token_hex(32)
        self.refresh[value] = {"family": family, "subject": subject, "used": False}
        self.serial += 1
        token = f"at.{self.serial}.{secrets.token_hex(6)}"
        self.access[token] = {"subject": subject, "family": family, "expired": False}
        return ok(status, {"access_token": token, "expires_at": 1_900_000_000 + self.serial, "token_type": "Bearer"},
                  SET_COOKIE.format(token=value, age=604800))

    def opened(self, subject: str, status: int) -> tuple:
        family = f"f{len(self.families) + 1}"
        self.families[family] = {"subject": subject, "revoked": False}
        return self.tokens(subject, family, status)

    @staticmethod
    def refresh_from(header: Optional[str]) -> Optional[str]:
        found = None
        for part in (header or "").split(";"):
            part = part.strip()
            if part.startswith("refresh_token="):
                value = part[len("refresh_token="):]
                if found is not None or len(value) != 64 or any(c not in "0123456789abcdefABCDEF" for c in value):
                    return None
                found = value
        return found

    def auth(self, route: str, body: Any, headers: Any) -> tuple:
        clear = SET_COOKIE.format(token="", age=0)

        def only(keys: list) -> bool:
            return isinstance(body, dict) and all(k in keys for k in body)

        def valid_email(e: Any) -> bool:
            return isinstance(e, str) and "@" in e and " " not in e and "." in e.split("@", 1)[1]

        forced = self.fail_next.pop(route, None)
        if forced is not None:
            return fail(*forced)
        if route in ("/auth/check-email", "/auth/signup") and not self.signup_open:
            return fail(403, "WIRE.ACCESS_DENIED", "signup_closed")
        if route == "/auth/check-email":
            if not only(["email"]):
                return fail(422, "WIRE.BAD_VALUE", "unknown_field")
            if not valid_email(body["email"]):
                return fail(422, "WIRE.BAD_VALUE", "email_invalid")
            duplicate = body["email"] in self.users
            return ok(200, {"is_duplicate": duplicate, "message": "x"})
        if route == "/auth/signup":
            if not only(["email", "password", "name", "favorite_genres"] if self.signup_takes_name else ["email", "password", "favorite_genres"]):
                return fail(422, "WIRE.BAD_VALUE", "unknown_field")
            if not valid_email(body.get("email")):
                return fail(422, "WIRE.BAD_VALUE", "email_invalid")
            if not (8 <= len(body.get("password", "")) <= 128):
                return fail(422, "WIRE.BAD_VALUE", "password_length")
            if self.signup_takes_name and not isinstance(body.get("name"), str):
                return fail(422, "WIRE.BAD_VALUE", "name_required")
            if self.signup_takes_name and not (2 <= len(body["name"]) <= 10):
                return fail(422, "WIRE.BAD_VALUE", "name_length")
            if body["email"] in self.users:
                return fail(409, "WIRE.ALREADY_EXISTS", "duplicate_email")
            subject = self.seed(body["email"], body["password"])
            return self.opened(subject, 201)
        if route == "/auth/login":
            if not only(["email", "password"]):
                return fail(422, "WIRE.BAD_VALUE", "unknown_field")
            if not valid_email(body.get("email")):
                return fail(422, "WIRE.BAD_VALUE", "email_invalid")
            user = self.users.get(body["email"])
            if not user or user["password"] != body.get("password"):
                return fail(401, "WIRE.UNAUTHENTICATED", "invalid_credentials")
            return self.opened(user["id"], 200)
        if route == "/auth/reissue":
            self.reissues += 1
            if self.delay_reissue:
                threading.Event().wait(self.delay_reissue)
            presented = self.refresh_from(headers.get("cookie"))
            denied = lambda reason: (*fail(401, "WIRE.UNAUTHENTICATED", reason)[:2], clear)  # noqa: E731
            if self.fail_next_reissue:
                reason, self.fail_next_reissue = self.fail_next_reissue, None
                return denied(reason)
            if presented is None:
                return denied("refresh_token_missing")
            held = self.refresh.get(presented)
            if held is None:
                return denied("refresh_token_invalid")
            if held["used"]:
                self.families[held["family"]]["revoked"] = True
                return denied("refresh_token_reused")
            if self.families[held["family"]]["revoked"]:
                return denied("session_revoked")
            held["used"] = True
            return self.tokens(self.actor_override.get(held["subject"], held["subject"]), held["family"], 200)
        if route == "/auth/logout":
            presented = self.refresh_from(headers.get("cookie"))
            held = self.refresh.get(presented) if presented else None
            if held:
                self.families[held["family"]]["revoked"] = True
            return ok(200, {"message": "bye"}, clear)
        authorization = headers.get("authorization")
        bearer = authorization[7:] if isinstance(authorization, str) and authorization.startswith("Bearer ") else None
        if bearer is None:
            recovered = self.recover(route, body, only, valid_email)
            if recovered is not None:
                return recovered
        state, entry = self.session(bearer)
        if state != "live":
            return fail(401, "WIRE.UNAUTHENTICATED", "token_invalid")
        if route == "/auth/email/verification":
            self.serial += 1
            self.challenge = {"code": str(100000 + self.serial % 900000), "attempts": 0}
            return ok(200, {"message": "sent"})
        if route in ("/auth/email/verify", "/auth/password/verification"):
            code = body.get("code") if isinstance(body, dict) else None
            if not isinstance(code, str) or len(code) not in (6, 8) or not code.isdigit():
                return fail(422, "WIRE.BAD_VALUE", "code_invalid")
            if self.challenge["attempts"] >= 5:
                return fail(429, "WIRE.RATE_LIMITED", "too_many_attempts")
            if self.challenge["code"] is None or self.challenge["code"] != code:
                self.challenge["attempts"] += 1
                return fail(400, "WIRE.BAD_VALUE", "verification_invalid")
            self.challenge["code"] = None
            if route == "/auth/email/verify":
                return ok(200, {"message": "verified"})
            self.reset_token = secrets.token_hex(16)
            return ok(200, {"reset_token": self.reset_token, "message": "ok"})
        if route == "/auth/password":
            if not only(["reset_token", "new_password"]):
                return fail(422, "WIRE.BAD_VALUE", "unknown_field")
            if len(body.get("new_password", "")) < 8:
                return fail(422, "WIRE.BAD_VALUE", "password_length")
            if self.reset_token is None or body.get("reset_token") != self.reset_token:
                return fail(400, "WIRE.BAD_VALUE", "reset_token_invalid")
            self.reset_token = None
            for user in self.users.values():
                if user["id"] == entry["subject"]:
                    user["password"] = body["new_password"]
            return ok(200, {"message": "changed"})
        return fail(404, "WIRE.NOT_FOUND", "unknown_route")

    def recover(self, route: str, body: Any, only: Any, valid_email: Any) -> Optional[tuple]:
        """The session-less variants: the PostgreSQL provider reads "no bearer" as account recovery for the address in the body."""
        if route not in ("/auth/email/verification", "/auth/password/verification", "/auth/password"):
            return None
        keys = {"/auth/email/verification": ["email"], "/auth/password/verification": ["email", "code"],
                "/auth/password": ["email", "reset_token", "new_password"]}[route]
        if not only(keys):
            return fail(422, "WIRE.BAD_VALUE", "unknown_field")
        email = body.get("email")
        if route == "/auth/password":
            if not isinstance(body.get("reset_token"), str) or body["reset_token"] == "":
                return fail(422, "WIRE.BAD_VALUE", "reset_token_required")
            password = body.get("new_password")
            if not isinstance(password, str):
                return fail(422, "WIRE.BAD_VALUE", "password_required")
            if not 8 <= len(password) <= 128:
                return fail(422, "WIRE.BAD_VALUE", "password_length")
        if not isinstance(email, str):
            return fail(422, "WIRE.BAD_VALUE", "email_required")
        if not valid_email(email):
            return fail(422, "WIRE.BAD_VALUE", "email_invalid")
        if route == "/auth/email/verification":
            if email in self.users:  # the same 200 for every address; the mail only exists for a known one
                self.serial += 1
                self.recovery[email] = {"code": str(10_000_000 + self.serial * 7919 % 90_000_000), "attempts": 0}
                self.recovery_mails += 1
            return ok(200, {"message": "sent"})
        if route == "/auth/password/verification":
            code = body.get("code")
            if not isinstance(code, str) or len(code) not in (6, 8) or not code.isdigit():
                return fail(422, "WIRE.BAD_VALUE", "code_invalid")
            held = self.recovery.get(email)
            if held is None or held["attempts"] >= 5 or held["code"] != code:
                if held is not None:
                    held["attempts"] += 1
                return fail(400, "WIRE.BAD_VALUE", "verification_invalid")
            del self.recovery[email]
            token = secrets.token_hex(16)
            self.recovery_tokens[email] = token
            return ok(200, {"reset_token": token, "message": "ok"})
        user = self.users.get(email)
        if user is None or self.recovery_tokens.get(email) != body["reset_token"]:
            return fail(400, "WIRE.BAD_VALUE", "reset_token_invalid")
        del self.recovery_tokens[email]
        user["password"] = body["new_password"]
        for family in self.families.values():
            if family["subject"] == user["id"]:
                family["revoked"] = True
        return ok(200, {"message": "changed"})

    def data(self, route: str, body: Any, headers: Any) -> tuple:
        authorization = headers.get("authorization")
        bearer = authorization[7:] if isinstance(authorization, str) and authorization.startswith("Bearer ") else None
        state, entry = self.session(bearer)

        def refused(code: str) -> tuple:
            return self.expired_status, {"ok": False, "code": code}, None

        if route == "/session":
            if bearer is None:
                return 200, {"ok": True, "principal": {"actorId": None}, "remainingMs": None}, None
            if state == "expired":
                return refused("WIRE.TOKEN_EXPIRED")
            if state != "live":
                return refused("WIRE.UNAUTHENTICATED")
            actor = "9" if entry["subject"] == "svc" else self.actors.get(entry["subject"], "1")
            return 200, {"ok": True, "principal": {"actorId": actor}, "remainingMs": 60000}, None
        if state == "expired":
            return refused("WIRE.TOKEN_EXPIRED")
        if state != "live":
            return refused("WIRE.UNAUTHENTICATED")
        if route == "/read":
            return 200, {"ok": True, "contractFingerprint": FP, "rows": [{"id": 1}], "deps": ["Entry"], "maxAgeMs": 0}, None
        if route == "/apply":
            key = body.get("key")
            if key not in self.applied:
                self.apply_executions += 1
                self.applied[key] = {"ok": True, "changed": list(body["request"]["target"]["ids"]), "unchanged": [], "tags": ["Entry"]}
                return 200, self.applied[key], None
            return 200, {**self.applied[key], "replayed": True}, None
        return 200, {"ok": False, "code": "WIRE.NOT_FOUND"}, None


def start_server() -> tuple:
    state = Accounts()

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *_: Any) -> None:
            pass

        def do_POST(self) -> None:  # noqa: N802
            length = int(self.headers.get("content-length") or 0)
            raw = self.rfile.read(length).decode("utf-8")
            try:
                body = json.loads(raw) if raw else {}
            except ValueError:
                body = None
            authorization = self.headers.get("authorization")
            with state.lock:
                state.log.append({"route": self.path, "bearer": authorization[7:] if authorization and authorization.startswith("Bearer ") else None,
                                  "cookie": self.headers.get("cookie"), "sdk": self.headers.get("x-aip-sdk"), "body": body,
                                  "content_type": self.headers.get("content-type")})
            if body is None:
                status, payload, cookie = 400, {"ok": False, "code": "WIRE.BAD_REQUEST"}, None
            elif self.path in AUTH_ROUTES:
                status, payload, cookie = state.auth(self.path, body, self.headers)
            else:
                status, payload, cookie = state.data(self.path, body, self.headers)
            data = json.dumps(payload).encode("utf-8")
            self.send_response(status)
            self.send_header("content-type", "application/json")
            self.send_header("content-length", str(len(data)))
            self.send_header("x-request-id", f"req-{len(state.log):08d}")
            if cookie:
                self.send_header("set-cookie", cookie)
            self.end_headers()
            self.wfile.write(data)

    class Server(ThreadingHTTPServer):
        request_queue_size = 128  # the stress test opens many connections at once
        daemon_threads = True

    server = Server(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server, state, f"http://127.0.0.1:{server.server_address[1]}"


def leaks(error: BaseException, *secrets_: str) -> bool:
    text = json.dumps({"message": str(error), "repr": repr(error), "vars": {k: str(v) for k, v in vars(error).items()}})
    return any(secret in text for secret in secrets_)


class PythonSdkAccountsTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.server, cls.state, cls.base = start_server()
        cls.state.seed(EMAIL, PASSWORD)

    @classmethod
    def tearDownClass(cls) -> None:
        cls.server.shutdown()
        cls.server.server_close()

    def fresh(self, **options: Any) -> tuple:
        store = MemoryCookieStore()
        return create_accounts(self.base, cookies=store, **options), store

    def routes(self, start: int) -> list:
        return [entry["route"] for entry in self.state.log[start:]]

    def test_log_in_keeps_the_refresh_cookie_for_auth_only_and_exposes_no_secret(self) -> None:
        accounts, store = self.fresh()
        start = len(self.state.log)
        session = accounts.log_in(EMAIL, PASSWORD)
        self.assertEqual(list(session), ["expiresAt"])
        self.assertTrue(accounts.signed_in)
        cookie = store.load()
        assert cookie is not None
        self.assertEqual((cookie.name, cookie.path, cookie.secure, len(cookie.value)), ("refresh_token", "/auth", True, 64))
        client = accounts.connect(FP)
        client.read({"read": "Entry", "select": ["id"]})
        accounts.reissue()
        sent = self.state.log[start:]
        self.assertIsNone(next(e for e in sent if e["route"] == "/auth/login")["cookie"])
        import re
        self.assertRegex(next(e for e in sent if e["route"] == "/auth/reissue")["cookie"], re.compile(r"^refresh_token=[0-9a-f]{64}$"))
        for entry in sent:
            if not entry["route"].startswith("/auth/"):
                self.assertIsNone(entry["cookie"], f"{entry['route']} must not carry the refresh cookie")
        self.assertTrue(all(entry["sdk"].startswith("python/") for entry in sent))
        accounts.log_out()

    def test_expired_access_token_one_reissue_then_the_call_runs_again_with_the_new_token(self) -> None:
        accounts, _ = self.fresh()
        accounts.log_in(EMAIL, PASSWORD)
        client = accounts.connect(FP)
        self.assertEqual(client.read({"read": "Entry", "select": ["id"]}), [{"id": 1}])
        before, start = self.state.reissues, len(self.state.log)
        self.state.expire_all()
        self.assertEqual(client.read({"read": "Entry", "select": ["id"]}), [{"id": 1}])
        self.assertEqual(self.state.reissues - before, 1)
        reads = [e for e in self.state.log[start:] if e["route"] == "/read"]
        self.assertEqual(len(reads), 2)
        self.assertNotEqual(reads[0]["bearer"], reads[1]["bearer"])
        self.assertEqual(reads[1]["bearer"], accounts.access_token())
        accounts.log_out()

    def test_concurrent_refusals_share_one_reissue_and_every_write_runs_once(self) -> None:
        accounts, _ = self.fresh()
        accounts.log_in(EMAIL, PASSWORD)
        client = accounts.connect(FP)
        client.read({"read": "Entry", "select": ["id"]})
        self.state.delay_reissue = 0.05
        reissues, executions = self.state.reissues, self.state.apply_executions
        self.state.expire_all()
        results: dict = {}
        errors: list = []

        def read(i: int) -> None:
            try:
                results[f"r{i}"] = client.read({"read": "Entry", "select": ["id"], "limit": i})
            except BaseException as error:  # noqa: BLE001
                errors.append(error)

        def write(i: int) -> None:
            try:
                results[f"w{i}"] = client.apply({"apply": "Entry.mark", "target": {"ids": ["1"]}}, key=f"py-w{i}")
            except BaseException as error:  # noqa: BLE001
                errors.append(error)

        threads = [threading.Thread(target=read, args=(i,)) for i in range(1, 4)] + [threading.Thread(target=write, args=(i,)) for i in range(1, 4)]
        for thread in threads:
            thread.start()
        for thread in threads:
            thread.join()
        self.state.delay_reissue = 0
        self.assertEqual(errors, [])
        self.assertEqual(self.state.reissues - reissues, 1)
        self.assertEqual(self.state.apply_executions - executions, 3)
        for key in ("w1", "w2", "w3"):
            self.assertIs(results[key]["ok"], True)
        self.assertEqual(client.pending(), [])
        accounts.log_out()

    def test_a_refused_write_is_sent_again_under_the_same_key_once(self) -> None:
        accounts, _ = self.fresh()
        accounts.log_in(EMAIL, PASSWORD)
        client = accounts.connect(FP)
        client.read({"read": "Entry", "select": ["id"]})
        start = len(self.state.log)
        self.state.expire_all()
        outcome = client.apply({"apply": "Entry.mark", "target": {"ids": ["7"]}}, key="py-once")
        self.assertIs(outcome["ok"], True)
        applies = [e for e in self.state.log[start:] if e["route"] == "/apply"]
        self.assertEqual([e["body"]["key"] for e in applies], ["py-once", "py-once"])
        accounts.log_out()

    def test_http_401_for_an_expired_token_is_also_a_reissue_signal(self) -> None:
        self.state.expired_status = 401
        try:
            accounts, _ = self.fresh()
            accounts.log_in(EMAIL, PASSWORD)
            client = accounts.connect(FP)
            self.state.expire_all()
            before = self.state.reissues
            self.assertEqual(client.read({"read": "Entry", "select": ["id"]}), [{"id": 1}])
            self.assertEqual(self.state.reissues - before, 1)
            accounts.log_out()
        finally:
            self.state.expired_status = 200

    def test_a_failed_reissue_ends_the_session_with_a_typed_error_and_never_loops(self) -> None:
        accounts, store = self.fresh()
        accounts.log_in(EMAIL, PASSWORD)
        client = accounts.connect(FP)
        client.read({"read": "Entry", "select": ["id"]})
        reissues = self.state.reissues
        self.state.expire_all()
        self.state.fail_next_reissue = "refresh_token_reused"
        with self.assertRaises(AccountError) as caught:
            client.read({"read": "Entry", "select": ["id"]})
        error = caught.exception
        self.assertEqual((error.kind, error.code, error.reason, error.status), ("session-ended", "WIRE.UNAUTHENTICATED", "refresh_token_reused", 401))
        self.assertEqual(self.state.reissues - reissues, 1)
        self.assertFalse(accounts.signed_in)
        self.assertIsNone(store.load())
        with self.assertRaises(AccountError) as again:
            client.read({"read": "Entry", "select": ["id"]})
        self.assertEqual(again.exception.kind, "signed-out")
        with self.assertRaises(AccountError) as reissue:
            accounts.reissue()
        self.assertEqual(reissue.exception.kind, "signed-out")
        self.assertEqual(self.state.reissues - reissues, 1)

    def test_a_really_reused_refresh_token_is_refused_by_the_server(self) -> None:
        accounts, store = self.fresh()
        accounts.log_in(EMAIL, PASSWORD)
        spent = store.load()
        accounts.reissue()
        store.save(spent)
        with self.assertRaises(AccountError) as caught:
            accounts.reissue()
        self.assertEqual((caught.exception.kind, caught.exception.reason), ("session-ended", "refresh_token_reused"))
        self.assertFalse(accounts.signed_in)

    def test_log_out_revokes_on_the_server_and_always_clears_locally(self) -> None:
        accounts, store = self.fresh()
        accounts.log_in(EMAIL, PASSWORD)
        client = accounts.connect(FP)
        client.read({"read": "Entry", "select": ["id"]})
        token = accounts.access_token()
        accounts.log_out()
        self.assertFalse(accounts.signed_in)
        self.assertIsNone(accounts.access_token())
        self.assertIsNone(store.load())
        logout = [e for e in self.state.log if e["route"] == "/auth/logout"][-1]
        self.assertTrue(logout["cookie"].startswith("refresh_token="))
        self.assertTrue(self.state.families[self.state.access[token]["family"]]["revoked"])
        with self.assertRaises(AccountError) as caught:
            client.read({"read": "Entry", "select": ["id"]})
        self.assertEqual(caught.exception.kind, "signed-out")
        accounts.log_out()
        with self.assertRaises(AccountError):
            accounts.connect(FP)

    def test_log_out_clears_locally_even_when_the_server_cannot_be_reached(self) -> None:
        server, state, base = start_server()
        state.seed(EMAIL, PASSWORD)
        store = MemoryCookieStore()
        accounts = create_accounts(base, cookies=store)
        accounts.log_in(EMAIL, PASSWORD)
        server.shutdown()
        server.server_close()
        with self.assertRaises(AccountError) as caught:
            accounts.log_out()
        self.assertEqual(caught.exception.kind, "network")
        self.assertFalse(accounts.signed_in)
        self.assertIsNone(store.load())

    def test_api_key_mode_sends_the_key_never_reissues_and_refuses_mixing(self) -> None:
        key = "aipk_0123456789abcdefXYZ"
        accounts = create_accounts(self.base, api_key=key)
        self.assertEqual(accounts.mode, "apiKey")
        start = len(self.state.log)
        client = accounts.connect(FP)
        self.assertEqual(client.read({"read": "Entry", "select": ["id"]}), [{"id": 1}])
        sent = self.state.log[start:]
        self.assertTrue(len(sent) >= 1 and all(entry["bearer"] == key for entry in sent))
        self.assertTrue(all(not entry["route"].startswith("/auth/") and entry["cookie"] is None for entry in sent))
        attempts = [lambda: accounts.log_in(EMAIL, PASSWORD), lambda: accounts.sign_up(EMAIL, PASSWORD, "ab"), accounts.reissue, accounts.log_out,
                    accounts.resume, accounts.send_email_verification, lambda: accounts.check_email(EMAIL)]
        for attempt in attempts:
            with self.assertRaises(AccountError) as caught:
                attempt()
            self.assertEqual(caught.exception.kind, "api-key-mode")
            self.assertFalse(leaks(caught.exception, key, PASSWORD))
        self.assertEqual(len(self.state.log), start + len(sent), "refusals send nothing")
        with self.assertRaises(AccountError) as mixed:
            create_accounts(self.base, api_key=key, cookies=MemoryCookieStore())
        self.assertEqual(mixed.exception.kind, "api-key-mode")
        for bad in ("aipk_", "token", "Bearer aipk_0123456789", "aipk_ has space12345", ""):
            with self.assertRaises(AccountError) as invalid:
                create_accounts(self.base, api_key=bad)
            self.assertEqual(invalid.exception.kind, "invalid-api-key")
            self.assertFalse(bad and leaks(invalid.exception, bad))

    def test_api_key_refused_by_the_service_surfaces_unchanged_without_reissue(self) -> None:
        accounts = create_accounts(self.base, api_key="aipk_revokedrevoked")
        client = accounts.connect(FP)
        start = len(self.state.log)
        with self.assertRaises(AipError) as caught:
            client.read({"read": "Entry", "select": ["id"]})
        self.assertNotIsInstance(caught.exception, AccountError)
        self.assertEqual(caught.exception.code, "WIRE.UNAUTHENTICATED")
        self.assertTrue(all(not route.startswith("/auth/") for route in self.routes(start)))

    def test_errors_are_typed_from_the_servers_codes_and_carry_no_credential(self) -> None:
        accounts, _ = self.fresh()
        cases = [
            (lambda: accounts.log_in(EMAIL, "not-the-password"), "invalid-credentials", "WIRE.UNAUTHENTICATED", "invalid_credentials", 401),
            (lambda: accounts.sign_up(EMAIL, PASSWORD, "Dup"), "email-taken", "WIRE.ALREADY_EXISTS", "duplicate_email", 409),
            (lambda: accounts.sign_up("new@example.test", "short", "Newbie"), "invalid-input", "WIRE.BAD_VALUE", "password_length", 422),
            (lambda: accounts.log_in("not-an-email", PASSWORD), "invalid-input", "WIRE.BAD_VALUE", "email_invalid", 422),
        ]
        for run, kind, code, reason, status in cases:
            with self.assertRaises(AccountError) as caught:
                run()
            error = caught.exception
            self.assertEqual((error.kind, error.code, error.reason, error.status), (kind, code, reason, status))
            self.assertRegex(error.request_id or "", r"^req-")
            self.assertFalse(leaks(error, PASSWORD, "not-the-password", "short"))
        self.assertEqual(accounts.check_email(EMAIL), {"available": False})
        self.assertEqual(accounts.check_email("free@example.test"), {"available": True})
        before = len(self.state.log)
        for call in (lambda: accounts.log_in(EMAIL, ""), lambda: accounts.sign_up(EMAIL, PASSWORD, "x", {"password": "override"})):
            with self.assertRaises(AccountError) as local:
                call()
            self.assertEqual(local.exception.kind, "invalid-input")
        self.assertEqual(len(self.state.log), before)

    def test_sign_up_signs_in_and_extra_fields_travel_in_the_body(self) -> None:
        accounts, _ = self.fresh()
        start = len(self.state.log)
        accounts.sign_up(f"signup{start}@example.test", PASSWORD, "Newbie")
        self.assertTrue(accounts.signed_in)
        sent = next(e for e in self.state.log[start:] if e["route"] == "/auth/signup")
        self.assertEqual(sorted(sent["body"]), ["email", "name", "password"])
        with self.assertRaises(AccountError) as caught:
            accounts.sign_up("other@example.test", PASSWORD, "Other")
        self.assertEqual(caught.exception.kind, "already-signed-in")
        accounts.log_out()
        accounts.sign_up(f"x{start}@example.test", PASSWORD, "Extra", {"favorite_genres": ["a"]})
        self.assertEqual([e for e in self.state.log if e["route"] == "/auth/signup"][-1]["body"]["favorite_genres"], ["a"])
        accounts.log_out()

    def test_a_reissue_that_yields_another_principal_retires_the_connected_client(self) -> None:
        accounts, _ = self.fresh()
        other = self.state.seed(f"other{len(self.state.log)}@example.test", PASSWORD)
        self.state.actors[other] = "4242"
        accounts.log_in(EMAIL, PASSWORD)
        client = accounts.connect(FP)
        client.read({"read": "Entry", "select": ["id"]})
        me = list(self.state.access.values())[-1]["subject"]
        self.state.actor_override[me] = other
        self.state.expire_all()
        with self.assertRaises(AccountError) as caught:
            client.read({"read": "Entry", "select": ["id"]})
        self.assertEqual((caught.exception.kind, caught.exception.code), ("principal-changed", "CLIENT.SCOPE_CONFLICT"))
        with self.assertRaises(AccountError) as retired:
            client.read({"read": "Entry", "select": ["id"]})
        self.assertEqual(retired.exception.kind, "principal-changed")
        self.assertEqual(client.pending(), [])
        self.state.actor_override.clear()
        accounts.log_out()

    def test_email_code_password_reset_and_change_password(self) -> None:
        accounts, _ = self.fresh()
        email = f"reset{len(self.state.log)}@example.test"
        accounts.sign_up(email, PASSWORD, "Resetter")
        accounts.send_email_verification()
        with self.assertRaises(AccountError) as wrong:
            accounts.verify_email("000000")
        self.assertEqual((wrong.exception.kind, wrong.exception.status), ("verification-invalid", 400))
        with self.assertRaises(AccountError) as short:
            accounts.verify_email("12")
        self.assertEqual((short.exception.kind, short.exception.reason), ("invalid-input", "code_invalid"))
        accounts.verify_email(self.state.challenge["code"])
        accounts.request_password_reset()
        reissues = self.state.reissues
        self.state.expire_all()
        reset = accounts.confirm_password_reset(self.state.challenge["code"])
        self.assertEqual(self.state.reissues - reissues, 1)
        self.assertEqual(list(reset), ["resetToken"])
        with self.assertRaises(AccountError) as bad:
            accounts.change_password("f" * 32, "An0therPassw0rd!")
        self.assertEqual((bad.exception.kind, bad.exception.reason), ("verification-invalid", "reset_token_invalid"))
        self.assertFalse(leaks(bad.exception, "An0therPassw0rd!", "f" * 32))
        accounts.change_password(reset["resetToken"], "An0therPassw0rd!")
        accounts.log_out()
        with self.assertRaises(AccountError) as old:
            accounts.log_in(email, PASSWORD)
        self.assertEqual(old.exception.kind, "invalid-credentials")
        accounts.log_in(email, "An0therPassw0rd!")
        accounts.send_email_verification()
        for _ in range(5):
            try:
                accounts.verify_email("000001")
            except AccountError:
                pass
        with self.assertRaises(AccountError) as locked:
            accounts.verify_email("000001")
        self.assertEqual((locked.exception.kind, locked.exception.status), ("too-many-attempts", 429))
        accounts.log_out()
        with self.assertRaises(AccountError) as signed_out:
            accounts.send_email_verification()
        self.assertEqual(signed_out.exception.kind, "signed-out")

    def test_a_session_ended_on_the_server_is_reported_and_cleared(self) -> None:
        accounts, _ = self.fresh()
        accounts.log_in(EMAIL, PASSWORD)
        for family in self.state.families.values():
            family["revoked"] = True
        with self.assertRaises(AccountError) as caught:
            accounts.send_email_verification()
        self.assertEqual(caught.exception.kind, "session-ended")
        self.assertFalse(accounts.signed_in)

    def test_resume_restores_from_a_surviving_cookie_and_is_none_without_one(self) -> None:
        store = MemoryCookieStore()
        create_accounts(self.base, cookies=store).log_in(EMAIL, PASSWORD)
        reload = create_accounts(self.base, cookies=store)
        self.assertFalse(reload.signed_in)
        before = len(self.state.log)
        resumed = reload.resume()
        assert resumed is not None
        self.assertIsInstance(resumed["expiresAt"], int)
        self.assertTrue(reload.signed_in)
        self.assertEqual(len(self.state.log) - before, 1)
        mark = len(self.state.log)
        self.assertIsNone(create_accounts(self.base, cookies=MemoryCookieStore()).resume())
        self.assertEqual(len(self.state.log), mark, "no cookie, no request")
        reload.log_out()

    def test_a_caller_supplied_store_only_persists_the_record_and_an_expired_cookie_is_not_sent(self) -> None:
        clock = [1_000_000.0]
        held: list = [None]

        class Store:
            def load(self) -> Optional[RefreshCookie]:
                return held[0]

            def save(self, cookie: Optional[RefreshCookie]) -> None:
                held[0] = cookie

        accounts = create_accounts(self.base, cookies=Store(), now=lambda: clock[0])
        accounts.log_in(EMAIL, PASSWORD)
        self.assertEqual(held[0].expires_at, 1_000_000.0 + 604_800)
        clock[0] += 604_801
        before = len(self.state.log)
        with self.assertRaises(AccountError) as caught:
            accounts.reissue()
        self.assertEqual((caught.exception.kind, caught.exception.reason), ("session-ended", "refresh_token_missing"))
        self.assertEqual(len(self.state.log), before)
        self.assertIsNone(held[0])

    def test_an_unreachable_or_non_json_service_is_a_typed_error(self) -> None:
        down = create_accounts("http://127.0.0.1:1", cookies=MemoryCookieStore(), timeout=0.5)
        with self.assertRaises(AccountError) as refused:
            down.log_in(EMAIL, PASSWORD)
        self.assertEqual((refused.exception.kind, refused.exception.code), ("network", "CLIENT.NETWORK_ERROR"))
        self.assertFalse(leaks(refused.exception, PASSWORD))

        def portal(url: str, headers: dict, body: bytes, timeout: float) -> tuple:
            return 200, [("content-type", "text/html")], b"<html>login portal</html>"

        with self.assertRaises(AccountError) as html:
            create_accounts("https://a.example.test", transport=portal).log_in(EMAIL, PASSWORD)
        self.assertEqual(html.exception.kind, "protocol")

        def malformed(url: str, headers: dict, body: bytes, timeout: float) -> tuple:
            return 200, [("content-type", "application/json")], b'{"ok": true, "access_token": "", "expires_at": "soon"}'

        accounts = create_accounts("https://a.example.test", transport=malformed)
        with self.assertRaises(AccountError) as bad:
            accounts.log_in(EMAIL, PASSWORD)
        self.assertEqual(bad.exception.kind, "protocol")
        self.assertFalse(accounts.signed_in)

    def test_the_session_of_a_connected_client_is_managed_by_the_account_client(self) -> None:
        accounts, _ = self.fresh()
        accounts.log_in(EMAIL, PASSWORD)
        client = accounts.connect(FP)
        with self.assertRaises(AccountError) as caught:
            client.replace_session("another-token")
        self.assertEqual(caught.exception.kind, "managed-session")
        with self.assertRaises(AttributeError):
            client.anything = 1
        accounts.log_out()

    def test_repeated_expiry_under_concurrent_reads_and_writes_one_reissue_each_and_writes_once(self) -> None:
        accounts, _ = self.fresh()
        accounts.log_in(EMAIL, PASSWORD)
        client = accounts.connect(FP)
        client.read({"read": "Entry", "select": ["id"]})
        reissues, executions = self.state.reissues, self.state.apply_executions
        writes = 0
        for round_ in range(15):
            self.state.delay_reissue = 0.0 if round_ % 3 == 0 else 0.005
            self.state.expire_all()
            errors: list = []

            def run(i: int, round_: int = round_) -> None:
                try:
                    if i % 2 == 0:
                        client.read({"read": "Entry", "select": ["id"], "limit": i + 1})
                    else:
                        outcome = client.apply({"apply": "Entry.mark", "target": {"ids": [str(round_ * 10 + i)]}}, key=f"py-stress-{round_}-{i}")
                        if outcome.get("ok") is not True:
                            errors.append(outcome)
                except (AipError, WriteUnsettled) as error:
                    errors.append(error)

            threads = [threading.Thread(target=run, args=(i,)) for i in range(8)]
            writes += 4
            for thread in threads:
                thread.start()
            for thread in threads:
                thread.join()
            self.assertEqual(errors, [], f"round {round_}")
        self.state.delay_reissue = 0
        self.assertEqual(self.state.reissues - reissues, 15)
        self.assertEqual(self.state.apply_executions - executions, writes)
        self.assertEqual(client.pending(), [])
        accounts.log_out()

    # ---- logged-out password recovery (the PostgreSQL provider's session-less variants) -------------------------------------------

    def recovery_code(self, email: str) -> Optional[str]:
        held = self.state.recovery.get(email)
        return held["code"] if held else None

    def test_recovery_without_a_session_request_code_reset_token_new_password_and_every_session_ends(self) -> None:
        email = f"recover{len(self.state.log)}@example.test"
        new_password = "Rec0veredPassw0rd!"
        other, _ = self.fresh()
        other.sign_up(email, PASSWORD, "Forgetful")
        elsewhere = other.connect(FP)
        self.assertEqual(elsewhere.read({"read": "Entry", "select": ["id"]}), [{"id": 1}])
        accounts, _ = self.fresh()
        start = len(self.state.log)
        self.assertIsNone(accounts.request_password_recovery(email))
        code = self.recovery_code(email) or ""
        self.assertRegex(code, r"^[0-9]{8}$")
        with self.assertRaises(AccountError) as wrong:
            accounts.verify_recovery_code(email, "00000001" if code == "00000000" else "00000000")
        self.assertEqual((wrong.exception.kind, wrong.exception.code, wrong.exception.reason, wrong.exception.status),
                         ("verification-invalid", "WIRE.BAD_VALUE", "verification_invalid", 400))
        reset = accounts.verify_recovery_code(email, code)
        self.assertEqual(list(reset), ["resetToken"])
        with self.assertRaises(AccountError) as bad:
            accounts.recover_password(email, "e" * 32, new_password)
        self.assertEqual((bad.exception.kind, bad.exception.reason), ("verification-invalid", "reset_token_invalid"))
        self.assertFalse(leaks(bad.exception, new_password, "e" * 32, email))
        self.assertIsNone(accounts.recover_password(email, reset["resetToken"], new_password))
        self.assertFalse(accounts.signed_in)
        with self.assertRaises(AccountError) as spent:
            accounts.recover_password(email, reset["resetToken"], "An0therPassw0rd!")
        self.assertEqual(spent.exception.kind, "verification-invalid")
        with self.assertRaises(AccountError) as old:
            accounts.log_in(email, PASSWORD)
        self.assertEqual(old.exception.kind, "invalid-credentials")
        accounts.log_in(email, new_password)
        accounts.log_out()
        # The client that was signed in elsewhere finds its session ended.
        with self.assertRaises(AccountError) as ended:
            elsewhere.read({"read": "Entry", "select": ["id"]})
        self.assertEqual(ended.exception.kind, "session-ended")
        self.assertFalse(other.signed_in)
        sent = [e for e in self.state.log[start:] if e["route"] in ("/auth/email/verification", "/auth/password/verification", "/auth/password")]
        self.assertGreaterEqual(len(sent), 5)
        self.assertTrue(all(e["bearer"] is None and e["cookie"] is None for e in sent), "recovery sends neither a bearer nor a cookie")
        self.assertEqual(sent[0]["body"], {"email": email})
        self.assertEqual(sorted(next(e for e in sent if e["route"] == "/auth/password/verification")["body"]), ["code", "email"])
        self.assertEqual(sorted(next(e for e in sent if e["route"] == "/auth/password")["body"]), ["email", "new_password", "reset_token"])

    def test_recovery_reveals_no_account_and_a_locked_code_answers_like_a_wrong_one(self) -> None:
        accounts, _ = self.fresh()
        known = f"known{len(self.state.log)}@example.test"
        unknown = f"nobody{len(self.state.log)}@example.test"
        signer, _ = self.fresh()
        signer.sign_up(known, PASSWORD, "Known")
        signer.log_out()
        mails = self.state.recovery_mails
        self.assertIsNone(accounts.request_password_recovery(known))
        self.assertIsNone(accounts.request_password_recovery(unknown))
        self.assertEqual(self.state.recovery_mails - mails, 1)

        def refused(email: str, code: str) -> AccountError:
            with self.assertRaises(AccountError) as caught:
                accounts.verify_recovery_code(email, code)
            return caught.exception

        wrong_known, wrong_unknown = refused(known, "12345678"), refused(unknown, "12345678")
        self.assertEqual((wrong_known.kind, wrong_known.status, wrong_known.reason), (wrong_unknown.kind, wrong_unknown.status, wrong_unknown.reason))
        for _ in range(4):
            refused(known, "12345678")
        locked = refused(known, self.recovery_code(known) or "")
        self.assertEqual((locked.kind, locked.status, locked.reason), ("verification-invalid", 400, "verification_invalid"))
        six = refused(known, "123456")
        self.assertEqual((six.kind, six.reason), ("verification-invalid", "verification_invalid"))

    def test_the_new_reasons_are_typed(self) -> None:
        accounts, _ = self.fresh()

        def expect(run: Any, kind: str, code: str, reason: str, status: int, *values: str) -> None:
            with self.assertRaises(AccountError) as caught:
                run()
            error = caught.exception
            self.assertEqual((error.kind, error.code, error.reason, error.status), (kind, code, reason, status))
            self.assertRegex(error.request_id or "", r"^req-")
            self.assertFalse(leaks(error, *values))

        self.state.signup_open = False
        try:
            expect(lambda: accounts.sign_up("closed@example.test", PASSWORD, "Closed"), "signup-closed", "WIRE.ACCESS_DENIED", "signup_closed", 403, PASSWORD)
            expect(lambda: accounts.check_email("closed@example.test"), "signup-closed", "WIRE.ACCESS_DENIED", "signup_closed", 403)
            accounts.log_in(EMAIL, PASSWORD)
            accounts.log_out()
        finally:
            self.state.signup_open = True
        refuse = lambda route, status, code, reason: self.state.fail_next.__setitem__(route, (status, code, reason))  # noqa: E731
        refuse("/auth/email/verification", 429, "WIRE.RATE_LIMITED", "rate_limited")
        expect(lambda: accounts.request_password_recovery(EMAIL), "rate-limited", "WIRE.RATE_LIMITED", "rate_limited", 429, EMAIL)
        refuse("/auth/password/verification", 429, "WIRE.RATE_LIMITED", "rate_limited")
        expect(lambda: accounts.verify_recovery_code(EMAIL, "12345678"), "rate-limited", "WIRE.RATE_LIMITED", "rate_limited", 429, "12345678")
        refuse("/auth/password", 429, "WIRE.RATE_LIMITED", "rate_limited")
        expect(lambda: accounts.recover_password(EMAIL, "t" * 32, "An0therPassw0rd!"), "rate-limited", "WIRE.RATE_LIMITED", "rate_limited", 429,
               "t" * 32, "An0therPassw0rd!")
        refuse("/auth/password/verification", 429, "WIRE.RATE_LIMITED", "too_many_attempts")
        expect(lambda: accounts.verify_recovery_code(EMAIL, "12345678"), "too-many-attempts", "WIRE.RATE_LIMITED", "too_many_attempts", 429)
        accounts.log_in(EMAIL, PASSWORD)
        refuse("/auth/email/verification", 429, "WIRE.RATE_LIMITED", "resend_too_soon")
        expect(lambda: accounts.send_email_verification(), "resend-too-soon", "WIRE.RATE_LIMITED", "resend_too_soon", 429)
        accounts.log_out()
        refuse("/auth/email/verification", 404, "WIRE.NOT_FOUND", "unknown_route")
        expect(lambda: accounts.request_password_recovery(EMAIL), "not-enabled", "WIRE.NOT_FOUND", "unknown_route", 404)
        expect(lambda: accounts.sign_up("noname@example.test", PASSWORD), "invalid-input", "WIRE.BAD_VALUE", "name_required", 422, PASSWORD)
        self.state.signup_takes_name = False
        try:
            start = len(self.state.log)
            accounts.sign_up(f"nameless{start}@example.test", PASSWORD)
            self.assertEqual(sorted(next(e for e in self.state.log[start:] if e["route"] == "/auth/signup")["body"]), ["email", "password"])
            accounts.log_out()
            expect(lambda: accounts.sign_up("withname@example.test", PASSWORD, "Named"), "invalid-input", "WIRE.BAD_VALUE", "unknown_field", 422)
        finally:
            self.state.signup_takes_name = True
        refuse("/auth/signup", 422, "WIRE.BAD_VALUE", "account_invalid")
        expect(lambda: accounts.sign_up("bad@example.test", PASSWORD, "Bad"), "invalid-input", "WIRE.BAD_VALUE", "account_invalid", 422, PASSWORD)
        refuse("/auth/email/verification", 422, "WIRE.BAD_VALUE", "email_required")
        expect(lambda: accounts.request_password_recovery("x@example.test"), "invalid-input", "WIRE.BAD_VALUE", "email_required", 422)
        self.assertEqual(self.state.fail_next, {})

    def test_recovery_helpers_validate_locally_and_api_key_mode_refuses_without_a_request(self) -> None:
        accounts, _ = self.fresh()
        before = len(self.state.log)
        for call in (lambda: accounts.request_password_recovery(""), lambda: accounts.verify_recovery_code(EMAIL, ""),
                     lambda: accounts.recover_password(EMAIL, "", "An0therPassw0rd!"), lambda: accounts.recover_password(EMAIL, "t", None),  # type: ignore[arg-type]
                     lambda: accounts.request_password_recovery(None)):  # type: ignore[arg-type]
            with self.assertRaises(AccountError) as local:
                call()
            self.assertEqual(local.exception.kind, "invalid-input")
        self.assertEqual(len(self.state.log), before)
        keyed = create_accounts(self.base, api_key="aipk_recovery0123456789")
        for call in (lambda: keyed.request_password_recovery(EMAIL), lambda: keyed.verify_recovery_code(EMAIL, "12345678"),
                     lambda: keyed.recover_password(EMAIL, "t" * 32, "An0therPassw0rd!")):
            with self.assertRaises(AccountError) as refused:
                call()
            self.assertEqual(refused.exception.kind, "api-key-mode")
        self.assertEqual(len(self.state.log), before)
        broken = create_accounts(self.base, cookies=MemoryCookieStore(), transport=lambda *_: (200, [("content-type", "application/json")], b'{"ok":true}'))
        with self.assertRaises(AccountError) as protocol:
            broken.verify_recovery_code(EMAIL, "12345678")
        self.assertEqual(protocol.exception.kind, "protocol")

    def test_recovery_works_while_a_session_is_held_and_leaves_it_alone(self) -> None:
        accounts, _ = self.fresh()
        accounts.log_in(EMAIL, PASSWORD)
        start = len(self.state.log)
        accounts.request_password_recovery("someone-else@example.test")
        sent = [e for e in self.state.log[start:] if e["route"] == "/auth/email/verification"]
        self.assertEqual(len(sent), 1)
        self.assertIsNone(sent[0]["bearer"])
        self.assertTrue(accounts.signed_in)
        accounts.log_out()


if __name__ == "__main__":
    unittest.main()
