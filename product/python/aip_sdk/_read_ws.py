"""Explicit injected WebSocket adapter over the existing browser read query protocol."""
from __future__ import annotations

import copy
import math
import re
import time
import urllib.parse
from typing import Any, Callable, Generator, Optional, cast

from . import AipError, _FINGERPRINT, _check_url, _encode_request
from ._read_sse import _parse_json

MAX_FRAME_BYTES = 256 * 1024
MAX_SUBSCRIPTION_BYTES = 16 * 1024
MAX_AUTH_SECONDS = 5.0


class _Cancelled(Exception):
    pass


def socket_url(base: str, origin: str) -> str:
    try:
        if (not base.isascii() or not origin.isascii() or re.search(r"[\s\\\x00-\x1f\x7f]", base + origin)):
            raise ValueError("invalid explicit WebSocket URL")
        _check_url(base)
        parts = urllib.parse.urlsplit(base)
        # Force validation of an explicitly present port.
        _ = parts.port
        if parts.query:
            raise ValueError("service URL query")
        op = urllib.parse.urlsplit(origin)
        _ = op.port
        if (op.scheme not in ("https", "http") or not op.hostname or op.username is not None
                or op.password is not None or op.query or op.fragment or op.path
                or not isinstance(origin, str) or re.search(r"[\s\x00-\x1f\x7f]", origin)):
            raise ValueError("invalid Origin")
        return urllib.parse.urlunsplit(("wss" if parts.scheme == "https" else "ws",
                                       parts.netloc, parts.path.rstrip("/") + "/events/socket", "", ""))
    except (ValueError, TypeError):
        raise AipError("WIRE.BAD_VALUE", "Invalid read WebSocket service URL or Origin") from None


def subscribe(client: Any, query: dict[str, Any], fingerprint: str, credential: str, generation: int,
              url: str, origin: str, factory: Any, validate_rows: Callable[[dict[str, Any], list[Any]], bool],
              cancelled: Optional[Callable[[], bool]]) -> Generator[dict[str, Any], None, None]:
    expiry: Optional[float] = None
    adapter: Any = None

    def guard() -> None:
        if cancelled is not None and cancelled():
            raise _Cancelled()
        client._check_scope(generation)
        if client.contract_fingerprint != fingerprint:
            raise AipError("WIRE.CONTRACT_MISMATCH", "Read WebSocket contract changed")
        if expiry is not None and time.monotonic() >= expiry:
            raise AipError("WIRE.TOKEN_EXPIRED", "Read WebSocket session expired")

    def bounded_timeout(deadline: Optional[float] = None) -> float:
        guard()
        now = time.monotonic()
        remaining = client._timeout if expiry is None else min(client._timeout, expiry - now)
        if deadline is not None:
            if now >= deadline:
                raise AipError("CLIENT.AUTH_TIMEOUT", "Read WebSocket authentication timed out")
            remaining = min(remaining, deadline - now)
        if remaining <= 0:
            guard()
            raise AipError("CLIENT.AUTH_TIMEOUT", "Read WebSocket deadline ended")
        return cast(float, remaining)

    def receive(deadline: Optional[float] = None) -> Optional[dict[str, Any]]:
        limit = bounded_timeout(deadline)
        try:
            raw = adapter.receive(timeout=limit)
        except TimeoutError:
            guard()
            raise AipError("CLIENT.AUTH_TIMEOUT" if deadline is not None else "CLIENT.NETWORK_ERROR",
                           "Read WebSocket receive timed out") from None
        except Exception:
            guard()
            raise AipError("CLIENT.NETWORK_ERROR", "Read WebSocket receive interrupted") from None
        guard()
        if deadline is not None and time.monotonic() >= deadline:
            raise AipError("CLIENT.AUTH_TIMEOUT", "Read WebSocket authentication timed out")
        if raw is None:
            return None
        # The injected adapter must enforce this limit *before allocation*;
        # repeat it here before JSON parsing. Only text wire messages accepted.
        if type(raw) is not str or len(raw) > MAX_FRAME_BYTES:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid read WebSocket frame")
        try:
            size = len(raw.encode("utf-8", errors="strict"))
        except UnicodeError:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid read WebSocket Unicode") from None
        if size > MAX_FRAME_BYTES:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Read WebSocket frame too large")
        value = _parse_json(raw, None)
        if type(value) is not dict:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid read WebSocket object")
        if value.get("type") == "error" and isinstance(value.get("code"), str):
            raise AipError(value["code"])
        return value

    def send(text: str, deadline: float) -> None:
        limit = bounded_timeout(deadline)
        try:
            adapter.send(text, timeout=limit)
        except TimeoutError:
            guard()
            raise AipError("CLIENT.AUTH_TIMEOUT", "Read WebSocket send deadline expired") from None
        except Exception:
            guard()
            raise AipError("CLIENT.NETWORK_ERROR", "Read WebSocket send interrupted") from None
        guard()
        if time.monotonic() >= deadline:
            raise AipError("CLIENT.AUTH_TIMEOUT", "Read WebSocket authentication timed out")

    try:
        guard()
        actor = client._ensure_principal()
        guard()
        # A cached actor does not prove a fresh remaining token lifetime.
        started = time.monotonic()
        raw = client._post("/session", {}, token=credential, contract=False)
        guard()
        result = client._checked(raw, expect_contract=False)
        principal = result.get("principal")
        remaining = result.get("remainingMs")
        if (type(principal) is not dict or not isinstance(principal.get("actorId"), str)
                or type(remaining) not in (int, float)):
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid read WebSocket session")
        try:
            finite = math.isfinite(remaining)
        except OverflowError:
            finite = False
        if not finite or remaining <= 0 or actor is None:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid read WebSocket lifetime")
        if principal["actorId"] != actor:
            raise AipError("WIRE.UNAUTHENTICATED", "Read WebSocket principal changed")
        expiry = started + remaining / 1000
        deadline = time.monotonic() + MAX_AUTH_SECONDS
        connect_timeout = bounded_timeout(deadline)
        try:
            adapter = factory(url, origin, connect_timeout, MAX_FRAME_BYTES)
        except TimeoutError:
            guard()
            raise AipError("CLIENT.AUTH_TIMEOUT", "Read WebSocket connect timed out") from None
        except Exception:
            guard()
            raise AipError("CLIENT.NETWORK_ERROR", "Read WebSocket connect interrupted") from None
        guard()
        # Caller-supplied transport is trusted to preserve Origin/TLS and
        # reject redirects. Verify its reported URL before sending a token.
        try:
            matches_adapter = (adapter is not None and adapter.url == url
                               and all(callable(getattr(adapter, name, None)) for name in ("send", "receive", "close")))
        except Exception:
            matches_adapter = False
        if not matches_adapter:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Read WebSocket adapter URL or interface invalid")
        send(_encode_request({"type": "auth", "token": credential}).decode("utf-8"), deadline)
        ack = receive(deadline)
        if ack is None or ack.get("type") != "authenticated":
            raise AipError("CLIENT.PROTOCOL_ERROR", "Read WebSocket authentication ACK missing")
        send(_encode_request({"type": "subscribe", "query": query,
                              "contractFingerprint": fingerprint}).decode("utf-8"), deadline)
        last_digest = None
        while True:
            frame = receive()
            if frame is None:
                if last_digest is None:
                    raise AipError("CLIENT.PROTOCOL_ERROR", "Read WebSocket snapshot missing")
                return
            cursor, payload = frame.get("cursor"), frame.get("payload")
            expected = "snapshot" if last_digest is None else "changed"
            if (frame.get("type") != "event" or not isinstance(cursor, str)
                    or not _FINGERPRINT.fullmatch(cursor) or cursor == last_digest
                    or type(payload) is not dict or payload.get("type") != expected
                    or type(payload.get("rows")) is not list
                    or not all(type(row) is dict for row in payload["rows"])):
                raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid read WebSocket snapshot")
            try:
                valid = validate_rows(copy.deepcopy(query), copy.deepcopy(payload["rows"]))
            except Exception:
                raise AipError("CLIENT.PROTOCOL_ERROR", "Read WebSocket row validation failed") from None
            guard()
            if valid is not True:
                raise AipError("CLIENT.PROTOCOL_ERROR", "Read WebSocket row validation failed")
            last_digest = cursor
            yield {"type": expected, "rows": payload["rows"]}
    except _Cancelled:
        return
    finally:
        if adapter is not None:
            try:
                adapter.close()
            except Exception:
                pass
