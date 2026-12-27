"""Bounded parsing of the existing AIP query snapshot SSE wire (stdlib only)."""
from __future__ import annotations

import copy
import http.client
import json
import re
import urllib.error
import urllib.request
from typing import Any, Callable, Generator, NoReturn, Optional

from . import (
    AipError, SDK_IDENTITY, _FINGERPRINT, _OPENER, _SAFE_REQUEST_ID,
    _check_url, _encode_request, _finite_json_float, _read_bounded_response,
    _reject_json_constant, _reply_request_id, _retry, _valid_json,
)

_MAX_LINE = 64 * 1024
_MAX_EVENT = 256 * 1024
_DELIMITER = re.compile(br"[\r\n]")


class _Cancelled(Exception):
    pass


def _parse_json(raw: Any, request_id: Optional[str]) -> Any:
    try:
        if isinstance(raw, (bytes, bytearray)):
            raw = raw.decode("utf-8-sig")
        result = json.loads(raw, parse_float=_finite_json_float,
                            parse_constant=_reject_json_constant)
        if not _valid_json(result):
            raise ValueError("invalid JSON value")
        return result
    except (ValueError, TypeError, RecursionError, OverflowError):
        raise AipError("CLIENT.PROTOCOL_ERROR", "Read SSE JSON invalid", request_id) from None


def _frames(response: Any, guard: Callable[[], None], request_id: Optional[str]) -> Generator[tuple[str, Optional[str], bytes], None, None]:
    """Only dispatch blank-line-delimited complete events. EOF never dispatches data."""
    pending = bytearray()
    data: list[bytes] = []
    event_name = ""
    event_id: Optional[str] = None
    event_bytes = 0
    first_line = True

    def line(raw: bytes) -> Optional[tuple[str, Optional[str], bytes]]:
        nonlocal first_line, data, event_name, event_id, event_bytes
        if len(raw) > _MAX_LINE:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Read SSE line too large", request_id)
        try:
            text = raw.decode("utf-8-sig" if first_line else "utf-8", errors="strict")
        except UnicodeError:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Read SSE UTF-8 invalid", request_id) from None
        first_line = False
        if not text:
            if not data:
                event_name = ""
                return None
            value = (event_name or "message", event_id, b"\n".join(data))
            data, event_name, event_bytes = [], "", 0
            return value
        if text.startswith(":"):
            return None
        field, _, value_text = text.partition(":")
        if value_text.startswith(" "):
            value_text = value_text[1:]
        if field == "data":
            value_bytes = value_text.encode("utf-8")
            event_bytes += len(value_bytes) + (1 if data else 0)
            if event_bytes > _MAX_EVENT:
                raise AipError("CLIENT.PROTOCOL_ERROR", "Read SSE event too large", request_id)
            data.append(value_bytes)
        elif field == "id" and "\0" not in value_text:
            event_id = value_text
        elif field == "event":
            event_name = value_text
        # retry is intentionally ignored: callers decide when to open fresh.
        return None

    while True:
        guard()
        try:
            # read1 is incremental even on a long-lived response without a
            # Content-Length; read(n) can wait to fill n or until EOF.
            chunk = response.read1(16 * 1024)
        except (OSError, http.client.HTTPException):
            guard()
            raise AipError("CLIENT.NETWORK_ERROR", "Read SSE body interrupted", request_id) from None
        guard()
        eof = not chunk
        if eof and getattr(response, "length", None):
            # Like the bounded JSON reader, a short fixed-length body is a
            # framing failure, even if the last complete event was valid.
            raise AipError("CLIENT.NETWORK_ERROR", "Read SSE body ended early", request_id)
        pending.extend(chunk)
        start = 0
        while True:
            match = _DELIMITER.search(pending, start)
            if match is None:
                break
            end = match.start()
            if not eof and pending[end] == 13 and end == len(pending) - 1:
                break
            raw = bytes(pending[start:end])
            start = end + (2 if pending[end:end + 2] == b"\r\n" else 1)
            event = line(raw)
            guard()
            if event is not None:
                yield event
                guard()
        if start:
            del pending[:start]
        if len(pending) - int(pending.endswith(b"\r")) > _MAX_LINE:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Read SSE line too large", request_id)
        if eof:
            if pending:
                # Check malformed trailing UTF-8 but do not dispatch a partial event.
                line(bytes(pending))
            return


def _refusal(response: Any, request_id: Optional[str], guard: Callable[[], None]) -> NoReturn:
    # AIP's admission errors use the ordinary JSON envelope, including
    # HTTP 200. Only an explicit false result can be a typed refusal.
    # A JSON success envelope is never a successful SSE subscription.
    body = _parse_json(_read_bounded_response(response), request_id)
    guard()
    if type(body) is dict and body.get("ok") is False and isinstance(body.get("code"), str):
        body_id = body.get("requestId")
        if isinstance(body_id, str) and _SAFE_REQUEST_ID.fullmatch(body_id):
            request_id = body_id
        raise AipError(body["code"], None, request_id, _retry(body))
    raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid read SSE refusal", request_id)


def subscribe(client: Any, query: dict[str, Any], fingerprint: str, credential: Optional[str],
              generation: int, validate_rows: Callable[[dict[str, Any], list[Any]], bool],
              cancelled: Optional[Callable[[], bool]]) -> Generator[dict[str, Any], None, None]:
    def guard() -> None:
        if cancelled is not None and cancelled():
            raise _Cancelled()
        client._check_scope(generation)
        if client.contract_fingerprint != fingerprint:
            raise AipError("WIRE.CONTRACT_MISMATCH", "Read SSE contract changed")

    request_id = None
    try:
        guard()
        client._ensure_principal()
        guard()
        url = client._base + "/events/subscribe"
        _check_url(url)
        headers = {"content-type": "application/json", "accept": "text/event-stream",
                   "x-aip-contract": fingerprint, "x-aip-sdk": SDK_IDENTITY}
        if credential is not None:
            headers["authorization"] = "Bearer " + credential
        request = urllib.request.Request(url, data=_encode_request(
            {"query": query, "contractFingerprint": fingerprint}), headers=headers, method="POST")
        try:
            response = _OPENER.open(request, timeout=client._timeout)
        except urllib.error.HTTPError as error:
            with error:
                guard()
                request_id = _reply_request_id(error.headers)
                if 300 <= error.code < 400:
                    raise AipError("CLIENT.PROTOCOL_ERROR", "Service redirect refused", request_id)
                _refusal(error, request_id, guard)
        with response:
            guard()
            request_id = _reply_request_id(response.headers)
            media = (response.headers.get("content-type") or "").split(";", 1)[0].strip().lower()
            encoding = (response.headers.get("content-encoding") or "identity").strip().lower()
            if response.status == 200 and encoding == "identity" and (media == "application/json" or media.endswith("+json")):
                _refusal(response, request_id, guard)
            if response.status != 200 or media != "text/event-stream" or encoding != "identity":
                raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid read SSE response", request_id)
            last_digest = None
            for event, event_id, payload in _frames(response, guard, request_id):
                guard()
                value = _parse_json(payload.decode("utf-8"), request_id)
                if event == "error" and type(value) is dict and isinstance(value.get("code"), str):
                    raise AipError(value["code"], None, request_id)
                expected = "snapshot" if last_digest is None else "changed"
                if (event != "message" or event_id is None or not _FINGERPRINT.fullmatch(event_id)
                        or event_id == last_digest or type(value) is not dict
                        or value.get("type") != expected or type(value.get("rows")) is not list
                        or not all(type(row) is dict for row in value["rows"])):
                    raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid read SSE snapshot", request_id)
                # The Python SDK does not have TS's generated row descriptors.
                # Require explicit caller validation; never let a validator's
                # mutations change the wire snapshot or the request selection.
                try:
                    valid = validate_rows(copy.deepcopy(query), copy.deepcopy(value["rows"]))
                except Exception:
                    raise AipError("CLIENT.PROTOCOL_ERROR", "Read SSE row validation failed", request_id) from None
                guard()
                if valid is not True:
                    raise AipError("CLIENT.PROTOCOL_ERROR", "Read SSE row validation failed", request_id)
                last_digest = event_id
                yield {"type": expected, "rows": value["rows"]}
            guard()
            if last_digest is None:
                raise AipError("CLIENT.PROTOCOL_ERROR", "Read SSE snapshot missing", request_id)
    except _Cancelled:
        return
    except (OSError, http.client.HTTPException, urllib.error.URLError):
        try:
            guard()
        except _Cancelled:
            return
        raise AipError("CLIENT.NETWORK_ERROR", "Read SSE connection interrupted", request_id) from None
