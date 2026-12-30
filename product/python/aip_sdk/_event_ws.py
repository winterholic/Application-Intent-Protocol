"""Bounded opt-in event stream consumer over the existing injected adapter."""
from __future__ import annotations

import inspect
import re
import ssl
import time
from typing import Any, Callable, Optional, cast

from . import (AipError, EventReconnectPolicy, EventResumeError, ReadWebSocketAdapter, _FINGERPRINT,
               _encode_request, _unicode_scalar_text, _urllib_transport, _valid_stream_timeout)
from ._read_sse import _parse_json
from ._read_ws import MAX_AUTH_SECONDS, MAX_FRAME_BYTES, socket_url

_TRANSIENT = {"CLIENT.NETWORK_ERROR", "WIRE.DB_UNAVAILABLE", "WIRE.SERVER_BUSY"}


class _Cancelled(Exception):
    pass


def _cursor(value: Any) -> bool:
    return (type(value) is str and re.fullmatch(r"0|[1-9][0-9]{0,18}", value) is not None
            and int(value) <= (1 << 63) - 1)


def consume(client: Any, stream: str, after: str, origin: str, factory: Any,
            callback: Callable[[dict[str, Any]], None], policy: EventReconnectPolicy,
            cancelled: Optional[Callable[[], bool]]) -> str:
    fingerprint, credential, generation = client.contract_fingerprint, client._token, client._session_generation
    if not client._pinned or not isinstance(fingerprint, str) or not _FINGERPRINT.fullmatch(fingerprint):
        raise AipError("CLIENT.PROTOCOL_ERROR", "Event WebSocket requires a pinned contract")
    if client._transport is not _urllib_transport:
        raise AipError("CLIENT.PROTOCOL_ERROR", "Event WebSocket requires default HTTP session transport")
    if credential is None:
        raise AipError("WIRE.UNAUTHENTICATED", "Event WebSocket requires a token")
    if (not _unicode_scalar_text(credential) or len(credential.encode("utf-8")) > 4096
            or re.search(r"[\s\x00-\x1f\x7f-\x9f]", credential)):
        raise AipError("WIRE.BAD_VALUE", "Invalid event WebSocket token")
    if (type(stream) is not str or re.fullmatch(r"[A-Za-z][A-Za-z0-9_.-]{0,127}", stream) is None
            or not _cursor(after) or type(origin) is not str
            or not callable(factory) or not callable(callback)
            or (cancelled is not None and not callable(cancelled))
            or type(policy) is not EventReconnectPolicy):
        raise AipError("WIRE.BAD_VALUE", "Invalid explicit event WebSocket options")
    max_reconnects, initial_delay, max_delay = policy.max_reconnects, policy.initial_delay_ms, policy.max_delay_ms
    if (type(max_reconnects) is not int or not 1 <= max_reconnects <= 5
            or type(initial_delay) is not int or type(max_delay) is not int or not 50 <= initial_delay <= max_delay <= 5000
            or type(client._timeout) not in (int, float)):
        raise AipError("WIRE.BAD_VALUE", "Invalid event WebSocket reconnect policy")
    if not _valid_stream_timeout(client._timeout):
        raise AipError("WIRE.BAD_VALUE", "Invalid event WebSocket timeout")
    url = socket_url(client._base, origin)
    cursor = after
    expiry: Optional[float] = None
    adapter: Optional[ReadWebSocketAdapter] = None

    def guard() -> None:
        if cancelled is not None and cancelled():
            raise _Cancelled()
        client._check_scope(generation)
        if client.contract_fingerprint != fingerprint:
            raise AipError("WIRE.CONTRACT_MISMATCH")
        if expiry is not None and time.monotonic() >= expiry:
            raise AipError("WIRE.TOKEN_EXPIRED")

    def timeout(deadline: Optional[float] = None) -> float:
        guard()
        now = time.monotonic()
        result = client._timeout if expiry is None else min(client._timeout, expiry - now)
        if deadline is not None:
            result = min(result, deadline - now)
        if result <= 0:
            guard()
            raise AipError("CLIENT.AUTH_TIMEOUT")
        return cast(float, result)

    def io_error(error: Exception, deadline: Optional[float]) -> AipError:
        guard()
        if isinstance(error, AipError):
            return error
        if isinstance(error, TimeoutError):
            return AipError("CLIENT.AUTH_TIMEOUT" if deadline is not None else "CLIENT.NETWORK_ERROR")
        if isinstance(error, ssl.SSLError):
            return AipError("CLIENT.PROTOCOL_ERROR")
        if isinstance(error, OSError):
            return AipError("CLIENT.NETWORK_ERROR")
        return AipError("CLIENT.PROTOCOL_ERROR")

    def receive(deadline: Optional[float] = None) -> Optional[dict[str, Any]]:
        bound = timeout(deadline)
        if adapter is None:
            raise AipError("CLIENT.PROTOCOL_ERROR")
        try:
            raw = adapter.receive(timeout=bound)
        except Exception as error:
            raise io_error(error, deadline) from None
        guard()
        if deadline is not None and time.monotonic() >= deadline:
            raise AipError("CLIENT.AUTH_TIMEOUT")
        if raw is None:
            return None
        if type(raw) is not str or len(raw) > MAX_FRAME_BYTES:
            raise AipError("CLIENT.PROTOCOL_ERROR")
        try:
            if len(raw.encode("utf-8", errors="strict")) > MAX_FRAME_BYTES:
                raise AipError("CLIENT.PROTOCOL_ERROR")
        except UnicodeError:
            raise AipError("CLIENT.PROTOCOL_ERROR") from None
        value = _parse_json(raw, None)
        if type(value) is not dict:
            raise AipError("CLIENT.PROTOCOL_ERROR")
        if value.get("type") == "error" and isinstance(value.get("code"), str):
            raise AipError(value["code"])
        return value

    def send(value: dict[str, Any], deadline: float) -> None:
        bound = timeout(deadline)
        if adapter is None:
            raise AipError("CLIENT.PROTOCOL_ERROR")
        try:
            adapter.send(_encode_request(value).decode("utf-8"), timeout=bound)
        except Exception as error:
            raise io_error(error, deadline) from None
        guard()
        if time.monotonic() >= deadline:
            raise AipError("CLIENT.AUTH_TIMEOUT")

    try:
        for attempt in range(max_reconnects + 1):
            guard()
            try:
                try:
                    actor = client._ensure_principal()
                    guard()
                    started = time.monotonic()
                    raw = client._post("/session", {}, token=credential, contract=False)
                except OSError as error:
                    # The default HTTP transport lets URLError/RemoteDisconnected through. A refused or dropped session check is
                    # the same transient network loss as a dropped socket, and is classified the same way.
                    raise io_error(error, None) from None
                guard()
                result = client._checked(raw, expect_contract=False)
                principal, remaining = result.get("principal"), result.get("remainingMs")
                if (type(principal) is not dict or not isinstance(principal.get("actorId"), str)
                        or type(remaining) not in (int, float) or not 0 < remaining < float("inf") or actor is None):
                    raise AipError("CLIENT.PROTOCOL_ERROR")
                if principal["actorId"] != actor:
                    raise AipError("WIRE.UNAUTHENTICATED")
                fresh = started + remaining / 1000
                expiry = fresh if expiry is None else min(expiry, fresh)
                deadline = time.monotonic() + MAX_AUTH_SECONDS
                bound = timeout(deadline)
                try:
                    adapter = factory(url, origin, bound, MAX_FRAME_BYTES)
                except Exception as error:
                    raise io_error(error, deadline) from None
                guard()
                try:
                    matches = (adapter is not None and adapter.url == url
                               and all(callable(getattr(adapter, name, None)) for name in ("send", "receive", "close")))
                except Exception:
                    matches = False
                if not matches:
                    raise AipError("CLIENT.PROTOCOL_ERROR")
                send({"type":"auth","token":credential}, deadline)
                ack = receive(deadline)
                if ack is None or ack.get("type") != "authenticated":
                    raise AipError("CLIENT.PROTOCOL_ERROR")
                send({"type":"subscribe","stream":stream,"after":cursor,"contractFingerprint":fingerprint}, deadline)
                while True:
                    frame = receive()
                    if frame is None:
                        raise AipError("CLIENT.NETWORK_ERROR")
                    current = frame.get("cursor")
                    if (frame.get("type") != "event" or not isinstance(current, str) or not _cursor(current)
                            or int(current) != int(cursor) + 1 or "payload" not in frame):
                        raise AipError("CLIENT.PROTOCOL_ERROR")
                    # A synchronous callback either finishes locally or fails
                    # uncertain. Never pass its errors into transport retry.
                    try:
                        consumed = cast(Callable[[dict[str, Any]], Any], callback)({"cursor":current,"payload":frame["payload"]})
                        if inspect.isawaitable(consumed):
                            if inspect.iscoroutine(consumed):
                                consumed.close()
                            raise AipError("CLIENT.CONSUMER_ERROR")
                    except Exception:
                        raise AipError("CLIENT.CONSUMER_ERROR") from None
                    guard()
                    cursor = current
            except AipError as error:
                if (error.code not in _TRANSIENT or error.retry in ("never", "check-first", "reauthenticate")
                        or attempt >= max_reconnects):
                    raise
            finally:
                if adapter is not None:
                    try:
                        adapter.close()
                    except Exception:
                        pass
                    adapter = None
            # Small cooperative checks during bounded backoff; expiry never
            # extends even if a fresh session response reports a longer TTL.
            until = time.monotonic() + min(max_delay, initial_delay * 2 ** attempt) / 1000
            while time.monotonic() < until:
                guard()
                time.sleep(min(0.05, max(0.0, until - time.monotonic())))
    except _Cancelled:
        return cursor
    except AipError as error:
        raise EventResumeError(error, cursor) from None
    return cursor
