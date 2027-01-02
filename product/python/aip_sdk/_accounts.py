"""First-party account client (parity with `product/sdk/transport/accounts.ts`): sign up, log in, reissue, log out, email code,
password change and API keys over the routes a service's built-in account provider serves (`/auth/*`, all POST and JSON; the
refresh token is an HttpOnly cookie, the access token is in the body).

The server decides every outcome; this module carries the credentials and keeps a connected client usable:

* an access token the server refuses as expired triggers ONE reissue (concurrent refusals share it) and the refused call runs once
  more. A refusal is a definite "not executed" answer, and a write still in doubt is re-sent under its own idempotency key by the
  existing client, so this never runs a write twice;
* the connected client takes the new token through its own `replace_session`, so the session generation fence, the same-principal
  check and the pending-write recovery are the client's, not a copy. A renewal that yields another principal retires the client;
* a failed reissue ends the session (typed `AccountError`); it is never retried into a loop.

Token, refresh cookie and password values are never put in an error, a message or a log line. Results keep the TypeScript key names
(camelCase), like the other helpers of this SDK.

`session="cookie"` is the service's opt-in server-session mode (`accounts.session.mode = "cookie"`): there is no access token and no
reissue. The session cookie authenticates every call on its own, together with the `X-AIP-Session: 1` header this client adds to every
request (the server ignores a cookie without it, which is its CSRF defense). `reissue()` then only asks whether the session is still
live and slides its idle window; a refused call means the session ended, so the client signs out and raises `session-ended`. A connected
client is bound to the login it was made under: a later login or logout retires it (`principal-changed`), because its cookie could now
belong to someone else.
"""
from __future__ import annotations

import http.client
import json
import re
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass
from email.utils import parsedate_to_datetime
from typing import Any, Callable, Literal, Mapping, Optional, Protocol, Sequence, Tuple, Union, cast

from . import (
    SDK_IDENTITY, AipError, Client, WriteUnsettled, _check_url, _OPENER, _parse_wire_json, _read_bounded_response, _reply_request_id,
    _retry, _urllib_transport as _client_transport, _valid_json, connect as _connect,
)

AccountErrorKind = Literal[
    "invalid-credentials", "email-taken", "invalid-input", "account-disabled", "verification-invalid", "too-many-attempts",
    "rate-limited", "signup-closed", "resend-too-soon", "not-enabled", "unauthenticated", "session-ended", "signed-out", "already-signed-in", "api-key-mode",
    "invalid-api-key", "principal-changed", "managed-session", "unavailable", "network", "protocol", "rejected",
]

_MESSAGES: dict[str, str] = {
    "invalid-credentials": "The email or password is not correct",
    "email-taken": "An account with this email already exists",
    "invalid-input": "A value was refused by the account service",
    "account-disabled": "The account is disabled",
    "verification-invalid": "The code or reset token is wrong, expired or used",
    "too-many-attempts": "Too many wrong attempts; request a new code",
    "rate-limited": "The account service is busy; try again shortly",
    "signup-closed": "Sign-up is closed on this service",
    "resend-too-soon": "A code was sent a moment ago; wait before asking for another",
    "not-enabled": "This account feature is not enabled on the service",
    "unauthenticated": "The access token was refused",
    "session-ended": "The session has ended; log in again",
    "signed-out": "Not signed in",
    "already-signed-in": "Already signed in; log out first",
    "api-key-mode": "This client uses an API key; account login is not available",
    "invalid-api-key": "The API key is malformed",
    "principal-changed": "The session now belongs to another principal; create a new client",
    "managed-session": "The session of an account client is managed by the account client",
    "unavailable": "The account service is unavailable; try again later",
    "network": "The account service could not be reached",
    "protocol": "The account service answered with an unexpected reply",
    "rejected": "The account service refused the request",
}


_SESSION_STAND_IN = "aip-session-cookie"


class AccountError(AipError):
    """A typed account failure. `kind` is the value to branch on; `code` keeps the registry vocabulary (`WIRE.*` from the server,
    client registry codes from the SDK); `reason` is the server's short machine reason when it sent a well-formed one; `status` is the HTTP
    status. The message is fixed text: it never contains a request or reply value."""

    def __init__(self, kind: AccountErrorKind, code: str, *, reason: Optional[str] = None, status: Optional[int] = None,
                 request_id: Optional[str] = None, retry: Optional[str] = None) -> None:
        super().__init__(code, _MESSAGES[kind], request_id, retry)
        self.kind: AccountErrorKind = kind
        self.reason = reason
        self.status = status


@dataclass(frozen=True)
class RefreshCookie:
    """The refresh cookie as the service set it. A caller-supplied store persists exactly this record. `expires_at` is epoch seconds."""

    name: str
    value: str
    path: str
    expires_at: Optional[float]
    secure: bool


class RefreshCookieStore(Protocol):
    def load(self) -> Optional[RefreshCookie]: ...
    def save(self, cookie: Optional[RefreshCookie]) -> None: ...


class MemoryCookieStore:
    """The default cookie holder: memory only. Nothing is written to disk."""

    def __init__(self) -> None:
        self._held: Optional[RefreshCookie] = None

    def load(self) -> Optional[RefreshCookie]:
        return self._held

    def save(self, cookie: Optional[RefreshCookie]) -> None:
        self._held = cookie


# (url, headers, body, timeout) -> (status, header pairs, body bytes). The default is urllib without redirects.
AccountsTransport = Callable[[str, dict[str, str], bytes, float], Tuple[int, Sequence[Tuple[str, str]], bytes]]

_REFUSAL = {"WIRE.TOKEN_EXPIRED", "WIRE.UNAUTHENTICATED"}
_LOCAL = {"pending", "discard_pending"}
_REASON = re.compile(r"^[a-z][a-z0-9_]{0,63}$")
_WIRE_CODE = re.compile(r"^WIRE\.[A-Z][A-Z0-9_]*$")
_API_KEY = re.compile(r"^aipk_[A-Za-z0-9_-]{8,500}$")
_COOKIE_NAME = re.compile(r"^[A-Za-z0-9_-]{1,64}$")
_COOKIE_VALUE = re.compile(r"^[\x21-\x7e]{0,4096}$")
_TOKEN = re.compile(r"^[\x21-\x7e]{1,4096}$")
_LOOPBACK = {"localhost", "127.0.0.1", "::1"}


def _urllib_transport(url: str, headers: dict[str, str], body: bytes, timeout: float) -> Tuple[int, Sequence[Tuple[str, str]], bytes]:
    _check_url(url)
    request = urllib.request.Request(url, data=body, headers=headers, method="POST")
    try:
        response = _OPENER.open(request, timeout=timeout)
    except urllib.error.HTTPError as error:
        with error:
            if 300 <= error.code < 400:
                raise AipError("CLIENT.PROTOCOL_ERROR", "Service redirect refused", _reply_request_id(error.headers))
            return error.code, list(error.headers.items()), _read_bounded_response(error)
    except http.client.HTTPException as error:
        if isinstance(error, OSError):
            raise
        raise AipError("CLIENT.NETWORK_ERROR", "Response HTTP framing incomplete") from None
    with response:
        return int(response.status), list(response.headers.items()), _read_bounded_response(response)


class _Call:
    def __init__(self) -> None:
        self.done = threading.Event()
        self.error: Optional[BaseException] = None


class _SingleFlight:
    """Callers that arrive while a run is in progress wait for it and share its outcome."""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._current: Optional[_Call] = None

    def run(self, work: Callable[[], None]) -> None:
        with self._lock:
            call = self._current
            leader = call is None
            if call is None:
                call = self._current = _Call()
        if leader:
            try:
                work()
            except BaseException as error:  # shared with every waiter
                call.error = error
            finally:
                with self._lock:
                    self._current = None
                call.done.set()
        else:
            call.done.wait()
        if call.error is not None:
            raise call.error


def _parse_set_cookie(header: str, route_path: str, now: float) -> Union[RefreshCookie, str, None]:
    parts = [part.strip() for part in header.split(";")]
    pair, attributes = parts[0], parts[1:]
    eq = pair.find("=")
    if eq <= 0:
        return None
    name, value = pair[:eq].strip(), pair[eq + 1:].strip()
    if not _COOKIE_NAME.match(name) or not _COOKIE_VALUE.match(value):
        return None
    path = route_path[: max(1, route_path.rfind("/"))]
    max_age: Optional[int] = None
    expires: Optional[float] = None
    secure = False
    for attribute in attributes:
        at = attribute.find("=")
        key = (attribute if at < 0 else attribute[:at]).strip().lower()
        text = "" if at < 0 else attribute[at + 1:].strip()
        if key == "path" and text.startswith("/"):
            path = text
        elif key == "max-age" and re.fullmatch(r"-?[0-9]{1,12}", text):
            max_age = int(text)
        elif key == "expires":
            try:
                expires = parsedate_to_datetime(text).timestamp()
            except (TypeError, ValueError):
                pass
        elif key == "secure":
            secure = True
    if value == "" or (max_age is not None and max_age <= 0):
        return name
    expires_at = now + max_age if max_age is not None else expires
    if expires_at is not None and expires_at <= now:
        return name
    return RefreshCookie(name, value, path, expires_at, secure)


def _path_matches(route_path: str, cookie_path: str) -> bool:
    if route_path == cookie_path:
        return True
    return route_path.startswith(cookie_path) and (cookie_path.endswith("/") or route_path[len(cookie_path):len(cookie_path) + 1] == "/")


def _refused_error(error: BaseException) -> bool:
    return isinstance(error, AipError) and error.code in _REFUSAL


def _refused_outcome(value: Any) -> bool:
    return isinstance(value, dict) and value.get("ok") is False and value.get("code") in _REFUSAL


def _stale(error: BaseException) -> bool:
    return isinstance(error, WriteUnsettled) or (isinstance(error, AipError) and error.code == "CLIENT.SCOPE_CHANGED")


def _signed_out() -> AccountError:
    return AccountError("signed-out", "WIRE.UNAUTHENTICATED")


class _Binding:
    """One connected client: the version of the token it holds, and the fence that retires it."""

    def __init__(self, accounts: "Accounts", client: Client, version: int) -> None:
        self.accounts = accounts
        self.client = client
        self.loaded = version
        self.retired: Optional[AccountError] = None
        self._sync_flight = _SingleFlight()

    def sync(self) -> None:
        while True:
            if self.retired is not None:
                raise self.retired
            token, version = self.accounts._snapshot()
            if self.loaded == version:
                return
            if token is None:
                raise _signed_out()

            def replace(token: str = token, version: int = version) -> None:
                try:
                    self.client.replace_session(token)
                    self.loaded = version
                except AipError as error:
                    if error.code == "CLIENT.SCOPE_CONFLICT":
                        self.retired = AccountError("principal-changed", "CLIENT.SCOPE_CONFLICT")
                        raise self.retired from None
                    raise

            self._sync_flight.run(replace)

    def managed(self, *_args: Any, **_kwargs: Any) -> Any:
        raise AccountError("managed-session", "WIRE.BAD_VALUE")

    def again(self, dispatched: int, repeat: Callable[[], Any]) -> Any:
        self.accounts._renew(dispatched)
        self.sync()
        return repeat()

    def wrap(self, function: Callable[..., Any], name: str) -> Callable[..., Any]:
        def call(*args: Any, **kwargs: Any) -> Any:
            # In cookie mode the client holds no token to compare principals with, so a change of login (a logout, a new login) retires it.
            if self.accounts._cookie_mode and self.retired is None and self.loaded != self.accounts._snapshot()[1]:
                self.retired = AccountError("principal-changed", "CLIENT.SCOPE_CONFLICT")
            # A retired client sends nothing more; its local accessors (`pending`, `discard_pending`) still answer.
            if self.retired is not None and name not in _LOCAL:
                raise self.retired
            dispatched = self.loaded

            def repeat() -> Any:
                return function(*args, **kwargs)

            try:
                value = repeat()
            except AipError as error:
                # A newer token while the call ran also ends it as a scope change or an unsettled write; both are safe to send again.
                if not (_refused_error(error) or (_stale(error) and self.accounts._snapshot()[1] != dispatched)):
                    raise
                return self.again(dispatched, repeat)
            return self.again(dispatched, repeat) if _refused_outcome(value) else value

        call.__name__ = name
        return call


class _Guarded:
    """The connected client, or one of its helper namespaces (`jobs`, `files`, ...), with every call guarded."""

    def __init__(self, binding: _Binding, target: Any) -> None:
        object.__setattr__(self, "_binding", binding)
        object.__setattr__(self, "_target", target)

    def __getattr__(self, name: str) -> Any:
        binding: _Binding = object.__getattribute__(self, "_binding")
        target = object.__getattribute__(self, "_target")
        value = getattr(target, name)
        if name == "replace_session":
            return binding.managed
        if callable(value) and not isinstance(value, type):
            return binding.wrap(value, name)
        if type(value).__module__.split(".")[0] == "aip_sdk" and not isinstance(value, (str, int, float, bool, list, dict, tuple, type(None))):
            return _Guarded(binding, value)
        return value

    def __setattr__(self, name: str, value: Any) -> None:
        raise AttributeError("a connected account client is read-only")


class Accounts:
    """Use `create_accounts(...)`."""

    def __init__(self, base_url: str, *, api_key: Optional[str], cookies: Optional[RefreshCookieStore], transport: Optional[AccountsTransport],
                 timeout: float, origin: Optional[str], now: Callable[[], float], session: str = "token") -> None:
        if not isinstance(base_url, str) or session not in ("token", "cookie"):
            raise AccountError("protocol", "WIRE.BAD_VALUE")
        if session == "cookie" and api_key is not None:
            raise AccountError("api-key-mode", "WIRE.BAD_VALUE")
        self._cookie_mode = session == "cookie"
        self._base = base_url.rstrip("/")
        parts = urllib.parse.urlsplit(self._base)
        if parts.scheme not in ("http", "https") or not parts.hostname:
            raise AccountError("protocol", "WIRE.BAD_VALUE")
        self._https = parts.scheme == "https"
        self._loopback = parts.hostname in _LOOPBACK
        if api_key is not None:
            if not isinstance(api_key, str) or not _API_KEY.match(api_key):
                raise AccountError("invalid-api-key", "CLIENT.INVALID_TOKEN")
            if cookies is not None:
                raise AccountError("api-key-mode", "WIRE.BAD_VALUE")
        self._api_key = api_key
        self._jar: Optional[RefreshCookieStore] = None if api_key is not None else (cookies if cookies is not None else MemoryCookieStore())
        self._transport = transport or _urllib_transport
        self._timeout = timeout
        self._origin = origin
        self._now = now
        self._lock = threading.RLock()
        self._token: Optional[str] = api_key
        # The signed-in flag of cookie mode, where no token is held; `_version` changes when the login changes, never on a renewal there.
        self._live = False
        self._expires_at: Optional[int] = None
        self._version = 0
        self._starting = False
        self._reissue_flight = _SingleFlight()

    # -- state --------------------------------------------------------------------------------
    @property
    def mode(self) -> Literal["session", "apiKey"]:
        return "apiKey" if self._api_key is not None else "session"

    @property
    def session_mode(self) -> Literal["token", "cookie"]:
        """`"cookie"` for a client made with `session="cookie"`; `"token"` otherwise (also with an API key)."""
        return "cookie" if self._cookie_mode else "token"

    @property
    def signed_in(self) -> bool:
        return self._signed()

    def _signed(self) -> bool:
        return self._live if self._cookie_mode else self._token is not None

    @property
    def expires_at(self) -> Optional[int]:
        """Epoch seconds at which the current access token expires, as the server reported it. In cookie mode: when the session ends if
        it is not used."""
        return self._expires_at

    def access_token(self) -> Optional[str]:
        """The bearer value, for a transport this client does not manage. Treat it as a secret. Always None in cookie mode: the credential
        is the session cookie."""
        return self._token

    def _snapshot(self) -> Tuple[Optional[str], int]:
        with self._lock:
            return self._token, self._version

    def _session_mode(self) -> None:
        if self._api_key is not None:
            raise AccountError("api-key-mode", "WIRE.BAD_VALUE")

    def _clear(self) -> None:
        with self._lock:
            self._token = None
            self._live = False
            self._expires_at = None
            self._version += 1
            if self._jar is not None:
                self._jar.save(None)

    # -- wire ---------------------------------------------------------------------------------
    def _cookie_header(self, route: str) -> Optional[str]:
        held = self._jar.load() if self._jar is not None else None
        if held is None:
            return None
        if held.expires_at is not None and held.expires_at <= self._now():
            assert self._jar is not None
            self._jar.save(None)
            return None
        if held.secure and not self._https and not self._loopback:
            return None
        return f"{held.name}={held.value}" if _path_matches(route, held.path) else None

    def _absorb(self, pairs: Sequence[Tuple[str, str]], route: str) -> None:
        if self._jar is None:
            return
        for key, line in pairs:
            if key.lower() != "set-cookie" or not line:
                continue
            parsed = _parse_set_cookie(line, route, self._now())
            if isinstance(parsed, RefreshCookie):
                self._jar.save(parsed)
            elif isinstance(parsed, str):
                held = self._jar.load()
                if held is not None and held.name == parsed:
                    self._jar.save(None)

    @staticmethod
    def _refusal(route: str, status: int, body: Mapping[str, Any], request_id: Optional[str]) -> AccountError:
        raw_code = body.get("code")
        code = raw_code if isinstance(raw_code, str) and _WIRE_CODE.match(raw_code) else "CLIENT.PROTOCOL_ERROR"
        raw_reason = body.get("reason")
        reason = raw_reason if isinstance(raw_reason, str) and _REASON.match(raw_reason) else None
        kind: AccountErrorKind
        if code == "CLIENT.PROTOCOL_ERROR":
            kind = "protocol"
        elif status == 401:
            kind = ("session-ended" if route == "/auth/reissue" or reason == "account_inactive"
                    else "invalid-credentials" if reason == "invalid_credentials" else "unauthenticated")
        elif status == 403:
            kind = "account-disabled" if reason == "account_disabled" else "signup-closed" if reason == "signup_closed" else "rejected"
        elif status == 409:
            kind = "email-taken"
        elif status == 404:
            kind = "not-enabled"
        elif status == 429:
            kind = ("too-many-attempts" if reason == "too_many_attempts"
                    else "resend-too-soon" if reason == "resend_too_soon" else "rate-limited")
        elif status in (400, 422):
            kind = "verification-invalid" if reason in ("verification_invalid", "reset_token_invalid") else "invalid-input"
        elif status >= 500:
            kind = "unavailable"
        else:
            kind = "rejected"
        return AccountError(kind, code, reason=reason, status=status, request_id=request_id, retry=_retry(body))

    def _call(self, route: str, body: Mapping[str, Any], *, bearer: Optional[str] = None, cookie: bool = False) -> dict[str, Any]:
        headers = {"content-type": "application/json", "x-aip-sdk": SDK_IDENTITY}
        if bearer:
            headers["authorization"] = f"Bearer {bearer}"
        # Only a call that acts for the cookie session carries the marker. Login, signup and the session-less recovery routes do not: a dead
        # cookie (idle end, reset elsewhere) must not make the server read them as a refused session.
        if self._cookie_mode and cookie:
            headers["x-aip-session"] = "1"
        if self._origin is not None:
            headers["origin"] = self._origin
        cookie_header = self._cookie_header(route) if cookie else None
        if cookie_header is not None:
            headers["cookie"] = cookie_header
        try:
            encoded = json.dumps(body, allow_nan=False, separators=(",", ":")).encode("utf-8")
        except (TypeError, ValueError):
            raise AccountError("invalid-input", "WIRE.BAD_VALUE") from None
        try:
            status, pairs, raw = self._transport(self._base + route, headers, encoded, self._timeout)
        except AccountError:
            raise
        except AipError as error:
            if error.code == "CLIENT.NETWORK_ERROR":
                raise AccountError("network", "CLIENT.NETWORK_ERROR", retry="later") from None
            raise AccountError("protocol", "CLIENT.PROTOCOL_ERROR") from None
        except (OSError, http.client.HTTPException, ValueError):
            raise AccountError("network", "CLIENT.NETWORK_ERROR", retry="later") from None
        self._absorb(pairs, route)
        request_id = _reply_request_id(dict(pairs))
        try:
            parsed = _parse_wire_json(raw.decode("utf-8-sig"))
        except (ValueError, TypeError, RecursionError):
            raise AccountError("protocol", "CLIENT.PROTOCOL_ERROR", status=status) from None
        if not isinstance(parsed, dict) or not _valid_json(parsed):
            raise AccountError("protocol", "CLIENT.PROTOCOL_ERROR", status=status)
        if parsed.get("ok") is True and 200 <= status < 300:
            return parsed
        raise self._refusal(route, status, parsed, request_id)

    def _adopt(self, reply: Mapping[str, Any]) -> dict[str, Any]:
        token = reply.get("access_token")
        expires_at = reply.get("expires_at")
        if (not isinstance(token, str) or not _TOKEN.match(token) or isinstance(expires_at, bool) or not isinstance(expires_at, int)
                or expires_at <= 0 or reply.get("token_type", "Bearer") != "Bearer"):
            raise AccountError("protocol", "CLIENT.PROTOCOL_ERROR")
        with self._lock:
            self._token = token
            self._expires_at = expires_at
            self._version += 1
        return {"expiresAt": expires_at}

    def _adopt_cookie(self, reply: Mapping[str, Any], new_login: bool) -> dict[str, Any]:
        """A cookie-mode reply carries no token: the cookie set with it is the credential. A status check does not bump the version, only
        a login does, so a connected client stays valid while the same login lives."""
        expires_at = reply.get("expires_at")
        if (reply.get("token_type") != "Cookie" or "access_token" in reply or isinstance(expires_at, bool) or not isinstance(expires_at, int)
                or expires_at <= 0):
            raise AccountError("protocol", "CLIENT.PROTOCOL_ERROR")
        with self._lock:
            self._live = True
            self._expires_at = expires_at
            if new_login:
                self._version += 1
        return {"expiresAt": expires_at}

    @staticmethod
    def _text(value: Any) -> str:
        if not isinstance(value, str) or value == "" or len(value) > 4096:
            raise AccountError("invalid-input", "WIRE.BAD_VALUE")
        return value

    def _begin(self, route: str, body: dict[str, Any]) -> dict[str, Any]:
        self._session_mode()
        with self._lock:
            if self._signed() or self._starting:
                raise AccountError("already-signed-in", "WIRE.BAD_VALUE")
            self._starting = True
        try:
            reply = self._call(route, body)
            return self._adopt_cookie(reply, True) if self._cookie_mode else self._adopt(reply)
        finally:
            with self._lock:
                self._starting = False

    # -- reissue ------------------------------------------------------------------------------
    def _reissue_once(self) -> None:
        if self._cookie_header("/auth/reissue") is None:
            self._clear()
            raise AccountError("session-ended", "WIRE.UNAUTHENTICATED", reason="refresh_token_missing", status=401)
        try:
            reply = self._call("/auth/reissue", {}, cookie=True)
            if self._cookie_mode:
                self._adopt_cookie(reply, False)
            else:
                self._adopt(reply)
        except AccountError as error:
            # A refusal is definite: the refresh token is spent or gone. A lost connection or a busy server is not, so the session stays.
            if error.kind == "session-ended":
                self._clear()
            raise

    def _renew(self, stale_version: int) -> None:
        """Called with the version of the token a refused call used. Another caller may already have renewed it."""
        if not self._signed():
            raise _signed_out()
        version = self._snapshot()[1]
        if version != stale_version:
            return
        # A server session cannot be renewed: a refused call means the session is over, so this client is signed out.
        if self._cookie_mode:
            self._clear()
            raise AccountError("session-ended", "WIRE.UNAUTHENTICATED", reason="session_ended", status=401)
        self._reissue_flight.run(self._reissue_once)

    def _cookie_call(self, route: str, body: Mapping[str, Any]) -> dict[str, Any]:
        """The routes that act for the signed-in account: the bearer in token mode, the marked cookie in cookie mode."""
        if not self._live:
            raise _signed_out()
        try:
            return self._call(route, body, cookie=True)
        except AccountError as error:
            if error.kind in ("session-ended", "unauthenticated"):
                self._clear()
                raise AccountError("session-ended", "WIRE.UNAUTHENTICATED", reason=error.reason or "session_ended", status=401) from None
            raise

    def _bearer_call(self, route: str, body: Mapping[str, Any]) -> dict[str, Any]:
        self._session_mode()
        if self._cookie_mode:
            return self._cookie_call(route, body)
        token, version = self._snapshot()
        if token is None:
            raise _signed_out()
        try:
            return self._call(route, body, bearer=token)
        except AccountError as error:
            if error.kind == "session-ended":
                self._clear()
            if error.kind != "unauthenticated":
                raise
        self._renew(version)
        return self._call(route, body, bearer=self._snapshot()[0])

    # -- public -------------------------------------------------------------------------------
    def check_email(self, email: str) -> dict[str, Any]:
        self._session_mode()
        reply = self._call("/auth/check-email", {"email": self._text(email)})
        if not isinstance(reply.get("is_duplicate"), bool):
            raise AccountError("protocol", "CLIENT.PROTOCOL_ERROR")
        return {"available": not reply["is_duplicate"]}

    def sign_up(self, email: str, password: str, name: Optional[str] = None, fields: Optional[Mapping[str, Any]] = None) -> dict[str, Any]:
        """Creates the account and signs in. `name` is for services whose account has a display name (`name_required` otherwise; a
        service without one refuses it). `fields` carries extra fields the service's account configuration defines."""
        body: dict[str, Any] = dict(fields or {})
        if any(key in body for key in ("email", "password", "name")):
            raise AccountError("invalid-input", "WIRE.BAD_VALUE")
        body["email"], body["password"] = self._text(email), self._text(password)
        if name is not None:
            body["name"] = self._text(name)
        return self._begin("/auth/signup", body)

    def log_in(self, email: str, password: str) -> dict[str, Any]:
        return self._begin("/auth/login", {"email": self._text(email), "password": self._text(password)})

    def reissue(self) -> dict[str, Any]:
        """Exchanges the refresh cookie for a new access token (single-flight). A refusal ends the session."""
        self._session_mode()
        if not self._signed():
            raise _signed_out()
        self._reissue_flight.run(self._reissue_once)
        return {"expiresAt": self._expires_at}

    def resume(self) -> Optional[dict[str, Any]]:
        """After a restart: a session from a surviving refresh cookie, or None when there is none."""
        self._session_mode()
        with self._lock:
            if self._signed():
                return {"expiresAt": self._expires_at}
            if self._starting:
                raise AccountError("already-signed-in", "WIRE.BAD_VALUE")
            self._starting = True
        try:
            self._reissue_flight.run(self._reissue_once)
            return {"expiresAt": self._expires_at}
        except AccountError as error:
            # No cookie, or one the server no longer honors: there is simply no session to resume.
            if error.kind == "session-ended":
                return None
            raise
        finally:
            with self._lock:
                self._starting = False

    def log_out(self) -> None:
        """Ends the session on the server and always clears it locally."""
        self._session_mode()
        failure: Optional[AccountError] = None
        if self._cookie_header("/auth/logout") is not None:
            try:
                self._call("/auth/logout", {}, cookie=True)
            except AccountError as error:
                failure = error
        self._clear()
        if failure is not None and failure.kind != "session-ended":
            raise failure

    def send_email_verification(self) -> None:
        self._bearer_call("/auth/email/verification", {})

    def verify_email(self, code: str) -> None:
        self._bearer_call("/auth/email/verify", {"code": self._text(code)})

    def request_password_reset(self) -> None:
        """Sends a code by email (the same message as `send_email_verification`); `confirm_password_reset` turns it into a reset token."""
        self._bearer_call("/auth/email/verification", {})

    def confirm_password_reset(self, code: str) -> dict[str, Any]:
        reply = self._bearer_call("/auth/password/verification", {"code": self._text(code)})
        token = reply.get("reset_token")
        if not isinstance(token, str) or token == "":
            raise AccountError("protocol", "CLIENT.PROTOCOL_ERROR")
        return {"resetToken": token}

    def change_password(self, reset_token: str, new_password: str) -> None:
        self._bearer_call("/auth/password", {"reset_token": self._text(reset_token), "new_password": self._text(new_password)})

    def request_password_recovery(self, email: str) -> None:
        """Logged-out "forgot password", step 1. Asks the service to mail an (eight digit) code to `email`. The service answers the same
        success for every well-formed address, known or not, so returning only means the request was accepted, never that a mail was sent.
        No session is needed and none is used; a signed-in client keeps its own session untouched."""
        self._session_mode()
        self._call("/auth/email/verification", {"email": self._text(email)})

    def verify_recovery_code(self, email: str, code: str) -> dict[str, Any]:
        """Step 2. Exchanges the mailed code (six or eight digits) for a one-time reset token. A wrong, spent, locked or unknown-address
        code is one `verification-invalid`."""
        self._session_mode()
        reply = self._call("/auth/password/verification", {"email": self._text(email), "code": self._text(code)})
        token = reply.get("reset_token")
        if not isinstance(token, str) or token == "":
            raise AccountError("protocol", "CLIENT.PROTOCOL_ERROR")
        return {"resetToken": token}

    def recover_password(self, email: str, reset_token: str, new_password: str) -> None:
        """Step 3. Sets the new password. The service ends every session of the account, so a client that was signed in to it finds out at
        its next call (`session-ended`). It does not sign in: call `log_in` afterwards."""
        self._session_mode()
        self._call("/auth/password", {"email": self._text(email), "reset_token": self._text(reset_token), "new_password": self._text(new_password)})

    def connect(self, contract_fingerprint: Optional[str] = None, **options: Any) -> Client:
        """A client whose calls carry the current access token, reissue once on an expired one and keep the session fence. With an
        API key the plain client is returned: the key is sent as the bearer value and nothing is reissued."""
        if self._api_key is not None:
            return _connect(self._base, self._api_key, contract_fingerprint, **options)
        if self._cookie_mode:
            if not self._live:
                raise _signed_out()
            version = self._snapshot()[1]
            inner = options.pop("transport", None) or _client_transport

            def marked(url: str, headers: dict[str, Any], body: bytes, timeout: float) -> Any:
                # Every data call carries the marker and the cookie from the jar (there is no browser here to attach it). The typed client needs
                # a credential to treat the session as authenticated; the cookie is the real one, so the stand-in bearer never leaves.
                headers = {key: value for key, value in headers.items() if key.lower() != "authorization"}
                headers["x-aip-session"] = "1"
                held = self._cookie_header("/read")
                if held is not None:
                    headers["cookie"] = held
                return inner(url, headers, body, timeout)

            client = _connect(self._base, _SESSION_STAND_IN, contract_fingerprint, transport=marked, **options)
            try:
                # The principal is established now, with the cookie alone, so the client has something to compare against.
                client.session()
            except AipError as error:
                if _refused_error(error):
                    self._renew(version)
                raise
            return cast(Client, _Guarded(_Binding(self, client, version), client))
        for attempt in range(2):
            token, version = self._snapshot()
            if token is None:
                raise _signed_out()
            client = _connect(self._base, token, contract_fingerprint, **options)
            try:
                # The bound principal is established while the token is fresh, so a later renewal has something to compare against.
                client.session()
            except AipError as error:
                if attempt == 0 and _refused_error(error):
                    self._renew(version)
                    continue
                raise
            return cast(Client, _Guarded(_Binding(self, client, version), client))
        raise AccountError("unauthenticated", "WIRE.UNAUTHENTICATED")  # pragma: no cover (the loop returns or raises)


def create_accounts(base_url: str, *, api_key: Optional[str] = None, cookies: Optional[RefreshCookieStore] = None,
                    transport: Optional[AccountsTransport] = None, timeout: float = 30.0, origin: Optional[str] = None,
                    now: Callable[[], float] = time.time, session: str = "token") -> Accounts:
    """Accounts for a service. `api_key` (`aipk_...`) is sent as the bearer value, turns reissue off and cannot be combined with
    `cookies`. Without it the refresh cookie is kept in `cookies` (default: memory only, scoped to the path the service set).
    `session="cookie"` is for a service that runs `accounts.session.mode = "cookie"`: one opaque session cookie is the whole credential
    (kept in `cookies`), every request carries `X-AIP-Session: 1`, and there is no access token. It must match the service."""
    return Accounts(base_url, api_key=api_key, cookies=cookies, transport=transport, timeout=timeout, origin=origin, now=now, session=session)
