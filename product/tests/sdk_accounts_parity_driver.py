"""Runs the account scenario of `sdk-accounts-parity.test.mjs` with the Python SDK against a server at argv[1] and prints what it saw
as JSON. The TypeScript SDK runs the same steps in the node test; the test compares the two transcripts and the requests the server
recorded. The server's `/__test/expire-all` route ends every access token issued so far."""
import json
import os
import sys
import urllib.request

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "python"))

from aip_sdk import AipError, MemoryCookieStore, create_accounts  # noqa: E402

base, email, password, fingerprint = sys.argv[1:5]
transcript = []


def step(name, run):
    try:
        value = run()
        transcript.append({"step": name, "ok": True, "value": value})
    except AipError as error:
        transcript.append({"step": name, "ok": False, "kind": getattr(error, "kind", None), "code": error.code,
                           "reason": getattr(error, "reason", None), "status": getattr(error, "status", None)})


def expire():
    urllib.request.urlopen(urllib.request.Request(base + "/__test/expire-all", data=b"{}", headers={"content-type": "application/json"})).read()


accounts = create_accounts(base, cookies=MemoryCookieStore())
holder = {}
step("check-email", lambda: accounts.check_email(email))
step("bad-login", lambda: accounts.log_in(email, "wrong-password-1"))
step("login", lambda: sorted(accounts.log_in(email, password)))
holder["client"] = accounts.connect(fingerprint)
step("read", lambda: holder["client"].read({"read": "Entry", "select": ["id"]}))
expire()
step("read-after-expiry", lambda: holder["client"].read({"read": "Entry", "select": ["id"]}))
expire()
step("write-after-expiry", lambda: holder["client"].apply({"apply": "Entry.mark", "target": {"ids": [1]}}, key="parity-write")["ok"])
step("email-code", lambda: accounts.send_email_verification())
step("wrong-code", lambda: accounts.verify_email("000000"))
step("logout", lambda: accounts.log_out())
step("read-after-logout", lambda: holder["client"].read({"read": "Entry", "select": ["id"]}))
keyed = create_accounts(base, api_key="aipk_parity0123456789")
step("api-key-read", lambda: keyed.connect(fingerprint).read({"read": "Entry", "select": ["id"]}))
step("api-key-login", lambda: keyed.log_in(email, password))
# Logged-out recovery: the same steps with no session, the code read from the double's "mailbox".
NEW_PASSWORD = "N3wPassw0rd!Parity"


def recovery_code(email):
    request = urllib.request.Request(base + "/__test/recovery-code", data=json.dumps({"email": email}).encode(), headers={"content-type": "application/json"})
    return json.loads(urllib.request.urlopen(request).read())["code"]


def verified():
    holder["token"] = accounts.verify_recovery_code(email, code)["resetToken"]
    return ["resetToken"]


step("recovery-request-unknown", lambda: accounts.request_password_recovery("nobody@example.test"))
step("recovery-request", lambda: accounts.request_password_recovery(email))
code = recovery_code(email)
step("recovery-wrong-code", lambda: accounts.verify_recovery_code(email, "00000001" if code == "00000000" else "00000000"))
step("recovery-verify", verified)
step("recovery-wrong-token", lambda: accounts.recover_password(email, "f" * 32, NEW_PASSWORD))
step("recovery-reset", lambda: accounts.recover_password(email, holder["token"], NEW_PASSWORD))
step("recovery-old-password", lambda: accounts.log_in(email, password))
step("recovery-new-password", lambda: sorted(accounts.log_in(email, NEW_PASSWORD)))
step("recovery-logout", lambda: accounts.log_out())
json.dump(transcript, sys.stdout)
