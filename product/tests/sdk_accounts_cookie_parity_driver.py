"""Runs the cookie-mode account scenario of `sdk-accounts-cookie-parity.test.mjs` with the Python SDK against the server at argv[1] and
prints what it saw as JSON. The TypeScript SDK runs the same steps in the node test; the test compares the two transcripts and the
requests the server recorded. The server's `/__test/end-sessions` route ends every session issued so far."""
import json
import os
import sys
import urllib.request

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "python"))

from aip_sdk import AipError, MemoryCookieStore, create_accounts  # noqa: E402

base, email, password, fingerprint = sys.argv[1:5]
transcript = []
QUERY = {"read": "Entry", "select": ["id"]}


def step(name, run):
    try:
        transcript.append({"step": name, "ok": True, "value": run()})
    except AipError as error:
        transcript.append({"step": name, "ok": False, "kind": getattr(error, "kind", None), "code": error.code,
                           "reason": getattr(error, "reason", None), "status": getattr(error, "status", None)})


def end_sessions():
    urllib.request.urlopen(urllib.request.Request(base + "/__test/end-sessions", data=b"{}", headers={"content-type": "application/json"})).read()


jar = MemoryCookieStore()
accounts = create_accounts(base, cookies=jar, session="cookie")
holder = {}
step("mode", lambda: accounts.session_mode)
step("signed-out-connect", lambda: accounts.connect(fingerprint))
step("bad-login", lambda: accounts.log_in(email, "wrong-password-1"))
step("login", lambda: sorted(accounts.log_in(email, password)))
step("token", lambda: accounts.access_token())
holder["client"] = accounts.connect(fingerprint)
step("read", lambda: holder["client"].read(QUERY))
step("reissue", lambda: sorted(accounts.reissue()))
step("email-code", lambda: accounts.send_email_verification())
step("wrong-code", lambda: accounts.verify_email("000000"))
step("resumed", lambda: sorted(create_accounts(base, cookies=jar, session="cookie").resume()))
end_sessions()
step("read-after-end", lambda: holder["client"].read(QUERY))
step("signed-in-after-end", lambda: accounts.signed_in)
step("reissue-after-end", lambda: accounts.reissue())
step("login-again", lambda: sorted(accounts.log_in(email, password)))
holder["second"] = accounts.connect(fingerprint)
step("read-second", lambda: holder["second"].read(QUERY))
step("logout", lambda: accounts.log_out())
step("read-after-logout", lambda: holder["second"].read(QUERY))
step("resume-nothing", lambda: create_accounts(base, cookies=MemoryCookieStore(), session="cookie").resume())
json.dump(transcript, sys.stdout)
