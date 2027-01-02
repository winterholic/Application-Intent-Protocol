"""Official Python caller SDK for an AIP service.

The server stays the final authority: this client only expresses reads, transitions, atomic bundles of exposed
creates and transitions, composes, operations and durable jobs that the deployed contract exposes. It mirrors the TypeScript
transport rules for contract fingerprints, session scope and unsettled-write recovery.
Only the standard library is used so it runs in scripts, workers and other backends.
"""

from __future__ import annotations

import base64
import copy
from dataclasses import dataclass
import http.client
import json
import re
import unicodedata
import urllib.error
import urllib.parse
import urllib.request
import uuid
import warnings
from typing import Any, Callable, Generator, Iterator, Literal, Mapping, NoReturn, Optional, Protocol, Sequence, TypedDict, Union, cast

__all__ = [
    "connect", "Client", "AipError", "ExtensionRejected", "RuleRefused", "WriteUnsettled", "ScopeConflict", "extension_rejection", "rule_refusal", "bulk_failures", "BulkFailure", "validate_operation_output", "PROTOCOL",
    "SDK_IDENTITY", "created", "AipProtocolWarning", "connect_compatibility_reads", "CompatibilityReadClient", "connect_compatibility", "CompatibilityClient",
    "ReadWebSocketAdapter", "ReadWebSocketFactory", "EventReconnectPolicy", "EventResumeError",
    "OperationStream", "AsyncOperationStream", "validate_declarations", "DECLARATIONS_VERSION",
    "JobState", "JobRejection", "JobCompensation", "JobCompensationStep", "JobRun", "RetryGuidance", "WriteFailure", "validate_read_rows",
    "create_accounts", "Accounts", "AccountError", "MemoryCookieStore", "RefreshCookie", "RefreshCookieStore",
]
__version__ = "1.0.0"
# 이 SDK가 말하는 wire protocol. 호환 경계는 major다. scripts/sync-version.mjs가 crates/aip-contract의 PROTOCOL_VERSION에서 쓴다.
PROTOCOL = "aip-protocol/1.0"
# 요청마다 `x-aip-sdk`로 보내는 자기 선언. 서버는 로그와 진단에만 쓰고 거부하지 않는다.
SDK_IDENTITY = f"python/{__version__}"

_PROTOCOL = re.compile(r"^aip-protocol/(\d+)\.\d+$")


class AipProtocolWarning(UserWarning):
    """The server reports an `aip-protocol` major this SDK does not speak. Only a warning: the contract fingerprint stays the
    compatibility check, and the call that follows may still work or fail with a typed error."""


def _protocol_major(value: Any) -> Optional[int]:
    match = _PROTOCOL.match(value) if isinstance(value, str) else None
    if not match:
        return None
    # Version metadata is untrusted and must not raise on oversized integers.
    try:
        return int(match.group(1))
    except ValueError:
        return None


_FINGERPRINT = re.compile(r"^[a-f0-9]{64}$")
_WIRE_ERROR_CODE = re.compile(r"WIRE\.[A-Z][A-Z0-9_]*")
_ACTOR_ID = re.compile(r"^(0|[1-9][0-9]*|-[1-9][0-9]*|[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})$")
# A write whose commit could not be confirmed is resent with the same key and body.
# A corrupted encrypted receipt can represent an already committed request.
_UNSETTLED = {"WIRE.COMMIT_UNKNOWN", "WIRE.INTERNAL", "WIRE.ENCRYPTION_CORRUPTED"}
# Rejections before execution say nothing about whether an earlier attempt with the key committed. That includes the codes the
# server gives before it reads the idempotency record (rate limit, deployment fence, concurrency caps): a retry that gets one of
# them must stay unsettled, or a write that did commit is reported as failed and the caller resends it under a new key.
_NOT_EXECUTED = {
    "WIRE.TOKEN_EXPIRED", "WIRE.UNAUTHENTICATED", "WIRE.BAD_REQUEST", "WIRE.PAYLOAD_TOO_LARGE", "WIRE.NOT_FOUND", "WIRE.CONTRACT_MISMATCH", "WIRE.COMPAT_UNSUPPORTED", "WIRE.CONTRACT_REQUIRED",
    "WIRE.ORIGIN_NOT_ALLOWED", "WIRE.REQUEST_TIMEOUT", "WIRE.DB_UNAVAILABLE", "WIRE.WORKER_BUSY", "WIRE.DEADLINE_EXCEEDED", "WIRE.CONFLICT",
    "WIRE.RATE_LIMITED", "WIRE.SERVER_BUSY", "WIRE.CIRCUIT_OPEN", "WIRE.DEPLOYMENT_CHANGED", "WIRE.SCHEMA_MISMATCH", "WIRE.ENCRYPTION_UNAVAILABLE",
}
_CONTRACT_PATHS = {"/read", "/apply", "/status", "/extension", "/operation", "/operation/stream"}
_MANAGED_PREFIXES = ("/jobs/", "/files/", "/events/read", "/events/head", "/oauth/", "/messages/", "/rag/", "/objects/", "/verify/", "/privacy/")
# Routes that honor `x-aip-on-behalf-of` (SEC-07). Every other route is sent without it.
_DELEGATED_PATHS = {"/read", "/apply", "/extension", "/jobs/enqueue"}
_SUBJECT = re.compile(r"[A-Za-z0-9-]{1,64}")
# Routes that carry the active tenant (SEC-02). Every other route is sent without `x-aip-tenant`.
_TENANT_PATHS = {"/read", "/apply", "/status", "/extension", "/operation"}
_TENANT = re.compile(r"[1-9][0-9]{0,18}|[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")


class AipError(Exception):
    """A typed server or protocol rejection. `code` is the stable AIP error code. `request_id` is the `requestId` of
    the failure body (the same value as the `x-request-id` response header; None when the reply had neither); report
    it so the operator can find the log line. `retry` is the server's guidance for the code, one of `never`, `later`,
    `check-first` or `reauthenticate` (None when the failure did not come from a server reply)."""

    def __init__(self, code: str, message: Optional[str] = None, request_id: Optional[str] = None, retry: Optional[str] = None,
                 app_code: Optional[str] = None):
        super().__init__(message or code)
        self.code = code
        self.request_id = request_id
        self.retry = retry
        # The validated business code a synchronous extension chose with ctx.reject; None for other failures.
        self.app_code = app_code


class EventResumeError(AipError):
    """Terminal event WebSocket refusal and the last committed consumption cursor."""

    def __init__(self, error: AipError, last_cursor: str):
        super().__init__(error.code, error.code, error.request_id, error.retry, error.app_code)
        self.last_cursor = last_cursor


@dataclass(frozen=True)
class EventReconnectPolicy:
    """Explicit total reconnect budget; milliseconds, not seconds."""

    max_reconnects: int
    initial_delay_ms: int
    max_delay_ms: int


class ExtensionRejected(AipError):
    """A synchronous extension or operation refused the call on business grounds (WIRE.EXTENSION_REJECTED).
    A transactional write extension rolls back its writes; this exception is not a durable job rollback receipt.
    `app_code` is the validated business code and `str(error)` is its user-facing text."""

    def __init__(self, app_code: str, message: str, request_id: Optional[str] = None, retry: Optional[str] = None):
        super().__init__("WIRE.EXTENSION_REJECTED", message, request_id, retry, app_code)


class RuleRefused(AipError):
    """A rule the definition declares (`require ... else NAME`) refused the call (WIRE.RULE_REFUSED). Nothing was written.
    `app_code` is the declared error name and `str(error)` its declared text; both are constants of the definition."""

    def __init__(self, app_code: str, message: str, request_id: Optional[str] = None, retry: Optional[str] = None):
        super().__init__("WIRE.RULE_REFUSED", message, request_id, retry, app_code)


class WriteUnsettled(AipError):
    """The write may or may not have committed. Retry with `client.retry_pending()` or the same key."""

    def __init__(self, key: str, request: Any, request_id: Optional[str] = None, retry: Optional[str] = None):
        super().__init__("CLIENT.WRITE_UNSETTLED", "쓰기 결과를 아직 확정하지 못함", request_id, retry)
        self.key = key
        self.request = request


class ScopeConflict(AipError):
    def __init__(self) -> None:
        super().__init__("CLIENT.SCOPE_CONFLICT", "다른 사용자 세션으로 미확정 쓰기를 이관할 수 없음")


# Match the Rust worker's rejection contract, including Unicode scalar text and
# its explicit invisible-format denylist. A proxy or older server is not a
# substitute for validation of a public business refusal.
_BUSINESS_CODE = re.compile(r"[A-Z][A-Z0-9_]{0,47}")
_BUSINESS_TEXT_DENIED = re.compile(
    r"[\x00-\x1f\x7f-\x9f\ud800-\udfff\u00ad\u061c\u180e\u200b-\u200f"
    r"\u2028-\u202e\u2060-\u206f\ufeff\U000e0000-\U000e007f]"
)


def _business_refusal(result: Any, code: str) -> Optional[tuple[str, str, Optional[str], Optional[str]]]:
    """The validated `(appCode, msg, request id, retry)` of a failure result with this business code, or None."""
    if not isinstance(result, dict) or result.get("ok") is not False or result.get("code") != code:
        return None
    app_code, text = result.get("appCode"), result.get("msg")
    if not isinstance(app_code, str) or not _BUSINESS_CODE.fullmatch(app_code):
        return None
    if not isinstance(text, str) or not text.strip() or len(text) > 200 or _BUSINESS_TEXT_DENIED.search(text):
        return None
    body_id = result.get("requestId")
    safe_id = body_id if isinstance(body_id, str) and _SAFE_REQUEST_ID.fullmatch(body_id) else None
    return app_code, text, _request_id(result) or safe_id, _retry(result)


def extension_rejection(result: Any) -> Optional[ExtensionRejected]:
    """The business refusal in the failure result of `write_extension()` (or `apply()`), or None for any other result.

    `/apply` rejections come back as result dicts, so `if (rejected := extension_rejection(result)): ... rejected.app_code`
    is how a caller reads the code and the text an extension gave with `ctx.reject`."""
    found = _business_refusal(result, "WIRE.EXTENSION_REJECTED")
    return None if found is None else ExtensionRejected(*found)


def rule_refusal(result: Any) -> Optional[RuleRefused]:
    """The declared refusal in the failure result of `apply()`, `bundle()`, `compose()` or `create()`, or None for any other result.

    A definition that says `require cond else NAME` answers a call that fails the condition with `WIRE.RULE_REFUSED`, the declared
    `appCode` and the declared text: `if (refused := rule_refusal(result)): ... refused.app_code`. An operation call (`operation()`)
    raises the same `RuleRefused` instead of returning it."""
    found = _business_refusal(result, "WIRE.RULE_REFUSED")
    return None if found is None else RuleRefused(*found)


_MAX_BULK_FAILURES = 10_000


def bulk_failures(result: Any) -> Optional[list[BulkFailure]]:
    """Every failed target of a refused bulk `apply()` sent with `report="all"`, refused rows first (in id order, the first is the row the top-level answer is about), then the targets nobody answered for, or None for any other result
    (a success, a refusal without the option, a whole-request refusal such as `WIRE.BULK_LIMIT`, or a malformed list).

    Nothing was written. A target the caller may not see is listed as `WIRE.MISSING_TARGET`, the same as one that does not exist,
    so the list never tells more than a single-target call would: `if (failed := bulk_failures(result)): ... failed[0]["target"]`."""
    if not isinstance(result, dict) or result.get("ok") is not False:
        return None
    listed = result.get("failures")
    if not isinstance(listed, list) or not listed or len(listed) > _MAX_BULK_FAILURES:
        return None
    found: list[BulkFailure] = []
    for entry in listed:
        if not isinstance(entry, dict) or set(entry) - {"target", "code", "appCode"}:
            return None
        target, code, app_code = entry.get("target"), entry.get("code"), entry.get("appCode")
        if type(target) is not str and type(target) is not int:
            return None
        if not isinstance(code, str) or _WIRE_ERROR_CODE.fullmatch(code) is None:
            return None
        if "appCode" in entry and (code != "WIRE.RULE_REFUSED" or not isinstance(app_code, str) or not _BUSINESS_CODE.fullmatch(app_code)):
            return None
        found.append(cast(BulkFailure, {"target": target, "code": code} if "appCode" not in entry else {"target": target, "code": code, "appCode": app_code}))
    return found


JobState = Literal["QUEUED", "RUNNING", "CANCEL_REQUESTED", "SUCCEEDED", "FAILED", "CANCELLED"]
# The server's retry guidance for a failure code: `never`, `later`, `check-first` or `reauthenticate`.
RetryGuidance = Literal["never", "later", "check-first", "reauthenticate"]
# The business reason of `ctx.reject(code, message)`: only on a FAILED run whose `error` is WIRE.EXTENSION_REJECTED.
JobRejection = TypedDict("JobRejection", {"appCode": str, "message": str})
# One undo step of a workflow's compensation. `state` is PENDING, RUNNING, SUCCEEDED, FAILED, UNKNOWN, SKIPPED or WAIVED; `job` is the
# compensating job (None until one exists); `error` (FAILED only) is the failure code; `unknown` (UNKNOWN only) is "step" or "compensation";
# `reason` (SKIPPED only) says why nothing was undone. Codes and ids only, never an input or an output.
JobCompensationStep = TypedDict("JobCompensationStep", {"step": str, "state": str, "job": Optional[str], "error": Optional[str], "unknown": str, "reason": Optional[str]}, total=False)
# The undo (saga compensation) of a workflow that ended without success, beside the workflow's own unchanged state and error. Only on a FAILED or
# CANCELLED run and only for its owner. `state` is RUNNING, HALTED (an operator must act) or COMPLETED; a halt names its `reason` (UNKNOWN,
# FAILED or HELD) and the matching `code` (WIRE.EFFECT_UNKNOWN, WIRE.COMPENSATION_FAILED or WIRE.UNAUTHENTICATED). `steps` are in execution order.
JobCompensation = TypedDict("JobCompensation", {"state": str, "reason": str, "code": str, "steps": list[JobCompensationStep]}, total=False)
JobRun = TypedDict("JobRun", {"id": str, "operation": str, "state": JobState, "attempt": int, "error": str, "rejection": JobRejection, "compensation": JobCompensation}, total=False)


class _WriteFailureBase(TypedDict):
    ok: Literal[False]
    code: str


class _BulkFailureBase(TypedDict):
    target: Union[int, str]
    code: str


class BulkFailure(_BulkFailureBase, total=False):
    """One refused target of a bulk `apply` sent with `report="all"`. `appCode` is present only for a declared `WIRE.RULE_REFUSED`."""

    appCode: str


class WriteFailure(_WriteFailureBase, total=False):
    """The failure result of `apply`, `create`, `upsert`, `bundle`, `compose` and `write_extension`: a definitive refusal that the
    server answered (and, for `WIRE.EXTENSION_REJECTED`, `appCode` and `msg`). It is returned, not raised; an outcome that could not be
    confirmed raises `WriteUnsettled` instead. `retry` is the server's guidance for `code`; the SDK keeps it only when it is one of the
    four documented values. `cause` and `detail` come from a development-mode server only."""

    msg: str
    recovered: bool
    requestId: str
    retry: RetryGuidance
    appCode: str
    cause: str
    detail: str
    failures: list["BulkFailure"]


def created(index: int) -> dict[str, Any]:
    """The row an earlier create of the same bundle made (`{"created": index}`): put it in a create's `refs`
    (`{"create": "OrderLine", "values": {...}, "refs": {"order": created(0)}}`) or as an apply target
    (`{"apply": "Order.confirm", "target": created(0)}`). `index` is the position in the operations list, not in
    the result's `created` list. The server resolves it to the new row's id before anything runs."""
    if isinstance(index, bool) or not isinstance(index, int) or index < 0:
        raise AipError("WIRE.BAD_VALUE", "created에는 0 이상의 연산 번호가 필요함")
    return {"created": index}


def _check_token(token: Optional[str]) -> None:
    """An empty token is not "no token": the service answers it with a session error that hides the cause."""
    if token is not None and (not isinstance(token, str) or not token.strip()):
        raise AipError("CLIENT.INVALID_TOKEN", "토큰이 비어 있습니다. 로그인하지 않은 호출은 빈 문자열이 아니라 None을 주세요")


def _unicode_scalar_text(value: str) -> bool:
    # Python may retain isolated surrogates decoded from escaped JSON strings.
    return re.search(r"[\ud800-\udfff]", value) is None


def _valid_request_key(value: Any) -> bool:
    return (isinstance(value, str) and bool(value) and _unicode_scalar_text(value)
            and len(value.encode("utf-8")) <= 100 and _BUSINESS_TEXT_DENIED.search(value) is None)


def _valid_json(value: object) -> bool:
    # Track only ancestors: shared subtrees are legal, cyclic containers are not.
    import math
    active: set[int] = set()
    pending: list[tuple[bool, Any]] = [(False, value)]
    while pending:
        leaving, item = pending.pop()
        if leaving:
            active.remove(id(item))
            continue
        if type(item) is str:
            if not _unicode_scalar_text(item):
                return False
            continue
        if item is None or type(item) is bool or type(item) is int:
            continue
        if type(item) is float and math.isfinite(item):
            continue
        # Container subclasses can override iteration/items during encoding;
        # only native JSON containers and native string keys are accepted.
        children: Any
        if type(item) is list:
            children = item
        elif type(item) is dict and all(type(key) is str and _unicode_scalar_text(key) for key in item):
            children = item.values()
        else:
            return False
        identity = id(item)
        if identity in active:
            return False
        active.add(identity)
        pending.append((True, item))
        pending.extend((False, child) for child in children)
    return True


def _reject_json_constant(value: str) -> Any:
    raise ValueError("Nonfinite JSON number")


def _finite_json_float(value: str) -> float:
    import math
    number = float(value)
    if not math.isfinite(number):
        raise ValueError("Nonfinite JSON number")
    return number



def _unique_json_members(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    """Reject ambiguous response objects before values reach any SDK surface."""
    result: dict[str, Any] = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate JSON member")
        result[key] = value
    return result


def _parse_wire_json(raw: Any) -> Any:
    # The same object-local member policy applies to HTTP, SSE and WebSocket.
    return json.loads(raw, object_pairs_hook=_unique_json_members,
                      parse_constant=_reject_json_constant, parse_float=_finite_json_float)


def _encode_request(body: Any) -> bytes:
    try:
        if not _valid_json(body):
            raise ValueError("Invalid JSON value")
        return json.dumps(body, ensure_ascii=False, allow_nan=False).encode("utf-8")
    except (TypeError, ValueError, RecursionError, OverflowError):
        raise AipError("WIRE.BAD_VALUE", "Invalid request JSON") from None


def _generated_input_object(value: Mapping[str, Any]) -> dict[str, Any]:
    """Internal binding guard: TypedDict values are plain dicts at runtime, not coercible iterables."""
    if type(value) is not dict:
        raise AipError("WIRE.BAD_VALUE", "Generated input must be a plain JSON object")
    # Keep the original native object. The client validates the complete
    # JSON tree and snapshots it before authentication or dispatch.
    return value


def _bounded_list_descriptor(kind: str, maximum: int) -> re.Match[str] | None:
    """Parse the same bounded list descriptor for shape and value validation."""
    match = re.fullmatch(r"List<(Text|Int|Bool),([1-9][0-9]?)>", kind)
    return match if match is not None and int(match[2]) <= maximum else None


def _valid_record_descriptor(descriptor: dict[str, Any], depth: int) -> bool:
    """Validate the full bounded declaration, independent of value presence."""
    if not isinstance(descriptor, dict) or not isinstance(descriptor.get("type"), str):
        return False
    kind = descriptor["type"]
    if kind == "Record":
        fields = descriptor.get("fields")
        if depth >= 2 or type(fields) is not dict or not 1 <= len(fields) <= 8:
            return False
        return all(type(key) is str and re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]{0,63}", key) is not None
                   and key not in ("__proto__", "constructor", "prototype")
                   and _valid_record_descriptor(field, depth + 1)
                   for key, field in fields.items())
    if kind in ("Text", "Int", "Bool"):
        return True
    return _bounded_list_descriptor(kind, 8) is not None


def _decimal_value(value: object, precision: int, scale: Optional[int] = None) -> bool:
    """Exact fixed-point representation; dynamic results know only the global precision."""
    if not isinstance(value, str) or len(value) > 41 or not 1 <= precision <= 38:
        return False
    number = re.fullmatch(r"-?(0|[1-9][0-9]*)(?:\.([0-9]+))?", value)
    if number is None:
        return False
    integer, fraction = number.groups()
    fraction_digits = len(fraction or "")
    # In the dynamic API, choose the smallest scale required by the value.
    # The value must fit at least one supported Decimal(p,s); this is not a
    # declaration-specific scale check or a request for capability discovery.
    effective_scale = fraction_digits if scale is None else scale
    return (0 <= effective_scale <= precision and fraction_digits <= effective_scale
            and (0 if integer == "0" else len(integer)) <= precision - effective_scale)


def _operation_scalar(value: object, descriptor: dict[str, Any], wire: str, depth: int = 0) -> bool:
    if not isinstance(descriptor, dict):
        return False
    kind = descriptor.get("type")
    if not isinstance(kind, str):
        return False
    if isinstance(value, str) and not _unicode_scalar_text(value):
        return False
    if kind == "Record":
        fields = descriptor.get("fields")
        if depth == 0 and not _valid_record_descriptor(descriptor, depth):
            return False
        if depth >= 2 or type(fields) is not dict:
            return False
        if value is None:
            return descriptor.get("nullable") is True
        if type(value) is not dict or any(key not in fields for key in value):
            return False
        return all(_operation_scalar(value[key], field, wire, depth + 1) if key in value
                   else field.get("optional") is True for key, field in fields.items())
    if depth > 0 and kind not in ("Text", "Int", "Bool") and not kind.startswith("List<"):
        return False
    if depth > 0 and kind == "Text" and value is not None:
        if type(value) is not str or "\0" in value:
            return False
        try:
            return len(value.encode("utf-8")) <= 4096
        except UnicodeEncodeError:
            return False
    if kind.startswith("List<"):
        match = _bounded_list_descriptor(kind, 8 if depth > 0 else 64)
        if match is None:
            return False
        if value is None:
            return descriptor.get("nullable") is True
        if type(value) is not list or len(value) > int(match[2]):
            return False
        for item in value:
            if match[1] == "Text":
                if type(item) is not str or "\0" in item:
                    return False
                try:
                    if len(item.encode("utf-8")) > 4096:
                        return False
                except UnicodeEncodeError:
                    return False
            elif match[1] == "Int":
                if type(item) is not int or not -9007199254740991 <= item <= 9007199254740991:
                    return False
            elif type(item) is not bool:
                return False
        return True
    if value is None:
        return kind == "Json" or descriptor.get("nullable") is True
    bounds = descriptor.get("range")
    if bounds is not None:
        if not isinstance(bounds, list) or len(bounds) != 2 or any(type(n) is not int for n in bounds):
            return False
        measured = len(value) if isinstance(value, str) else value if type(value) is int else None
        if measured is None or not bounds[0] <= measured <= bounds[1]:
            return False
    if kind == "Json":
        # Validate native containers before the encoder can invoke overridden
        # items/iteration methods. Keep the encoder's depth/number checks.
        if not _valid_json(value):
            return False
        try:
            json.dumps(value, allow_nan=False)
        except (TypeError, ValueError, RecursionError, OverflowError):
            return False
        return True
    if kind == "Bool":
        return type(value) is bool
    if kind == "Int":
        return type(value) is int and -9007199254740991 <= value <= 9007199254740991
    if kind == "Int64":
        return (type(value) is str and len(value) <= 20
                and re.fullmatch(r"0|-?[1-9][0-9]*", value) is not None
                and -9223372036854775808 <= int(value) <= 9223372036854775807)
    if kind == "Float":
        import math
        try:
            return type(value) in (int, float) and math.isfinite(cast(float, value))
        except OverflowError:
            return False
    if kind in ("Id", "Ref"):
        if wire == "safe-number-v13":
            return type(value) is int and 0 <= value <= 9007199254740991
        if not isinstance(value, str) or not value.isascii() or not value.isdigit():
            return False
        if wire == "legacy":
            return True
        return wire == "decimal-string-v13" and len(value) <= 19 and (value == "0" or value[0] != "0") and int(value) <= 9223372036854775807
    if kind == "Uuid":
        return isinstance(value, str) and re.fullmatch(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", value) is not None
    if kind == "Enum":
        values = descriptor.get("values")
        return isinstance(value, str) and isinstance(values, list) and value in values
    if kind in ("Text", "Url"):
        return isinstance(value, str) and "\0" not in value
    if kind == "Email":
        if not isinstance(value, str) or "\0" in value or re.search(r"[\x09-\x0d\x20\x85\xa0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]", value) is not None or value.count("@") != 1:
            return False
        local, domain = value.split("@")
        return bool(local and domain and "." in domain and not domain.startswith(".") and not domain.endswith("."))
    if kind in ("Date", "Time"):
        if not isinstance(value, str):
            return False
        pattern = r"([0-9]{4})-([0-9]{2})-([0-9]{2})"
        if kind == "Time":
            if not 20 <= len(value) <= 35:
                return False
            pattern += r"[Tt]([0-9]{2}):([0-9]{2}):([0-9]{2})(?:\.[0-9]+)?(?:[Zz]|[+-]([0-9]{2}):([0-9]{2}))"
        match = re.fullmatch(pattern, value)
        if match is None:
            return False
        year, month, day = map(int, match.groups()[:3])
        from datetime import date
        try:
            date(year, month, day)
        except ValueError:
            return False
        if kind == "Date":
            return True
        hour, minute, second = map(int, match.groups()[3:6])
        offset_hour, offset_minute = match.groups()[6:8]
        return hour <= 23 and minute <= 59 and second <= 60 and (offset_hour is None or (int(offset_hour) <= 23 and int(offset_minute) <= 59))
    if kind.startswith("Decimal<"):
        shape = re.fullmatch(r"Decimal<([1-9][0-9]?),([0-9]|[1-9][0-9])>", kind)
        if shape is None:
            return False
        precision, scale = map(int, shape.groups())
        return _decimal_value(value, precision, scale)
    return False


def _validate_structured_input(snapshot: object, descriptor: Optional[dict[str, Any]], wire: str) -> None:
    # Older catalogs can omit input descriptors. Preserve legacy scalar coercion
    # and share structured preflight across sync operations and durable jobs.
    declared = descriptor.get("input") if descriptor is not None else None
    if not isinstance(declared, dict):
        return
    for field, spec in declared.items():
        kind = spec.get("type") if isinstance(spec, dict) else None
        # Json is already a wire value, not a legacy coercible scalar.
        if isinstance(kind, str) and (kind in ("Record", "Int64", "Float", "Json") or kind.startswith("List<")):
            if not isinstance(snapshot, dict) or field not in snapshot or not _operation_scalar(snapshot[field], spec, wire):
                raise AipError("WIRE.BAD_VALUE", "Operation input does not match the declared structured value contract")
        elif isinstance(snapshot, dict) and isinstance(snapshot.get(field), str) and not _unicode_scalar_text(snapshot[field]):
            raise AipError("WIRE.BAD_VALUE", "Operation input contains invalid Unicode")


def validate_operation_output(value: object, fields: dict[str, Any], wire: str) -> dict[str, object]:
    """Check the shared public scalar descriptors before a generated TypedDict cast.

    Nullable output fields are present with None; missing or extra keys are protocol errors.
    Never include response values in this error, since operation outputs may contain private data.
    """
    # This helper is public (generated bindings call it), so its arguments
    # are not necessarily already-decoded wire JSON.
    if (type(fields) is not dict or type(value) is not dict
            or not _valid_json(fields) or not _valid_json(value)
            or value.keys() != fields.keys()
            or any(not _operation_scalar(value[name], descriptor, wire) for name, descriptor in fields.items())):
        raise AipError("CLIENT.PROTOCOL_ERROR", "Operation output does not match the generated contract")
    return dict(value)


def _validate_report_output(value: object, fields: dict[str, Any], wire: str,
                            time_buckets: dict[str, str]) -> dict[str, object]:
    """Generated stored value-group and Time-bucket rows, not general operation input/output."""
    boundaries = {
        "day": ("10000-01-01", "0001-12-31 BC"),
        "week": ("0001-12-25 BC",),
        "month": ("10000-01-01", "0001-12-01 BC"),
    }
    if (type(fields) is not dict or type(value) is not dict or type(time_buckets) is not dict
            or not _valid_json(fields) or not _valid_json(value) or not _valid_json(time_buckets)
            or value.keys() != fields.keys()
            or any(name not in fields or not isinstance(bucket, str) or bucket not in boundaries
                   or not isinstance(fields[name], dict) or fields[name].get("type") != "Date"
                   or fields[name].get("range") is not None for name, bucket in time_buckets.items())):
        raise AipError("CLIENT.PROTOCOL_ERROR", "Report output does not match the generated contract")
    for name, descriptor in fields.items():
        stored_int_group = (name in ("group0", "group1", "group2")
                            and isinstance(descriptor, dict) and descriptor.get("type") == "Int"
                            and descriptor.get("storedInt") is True)
        if (_read_scalar(value[name], descriptor, wire) if stored_int_group
                else _operation_scalar(value[name], descriptor, wire)):
            continue
        # The same precise UTC bucket dates as the server emits for legal
        # four-digit AD Time inputs crossing either supported year boundary.
        bucket = time_buckets.get(name)
        if bucket is None or type(value[name]) is not str or value[name] not in boundaries[bucket]:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Report output does not match the generated contract")
    return dict(value)


def _read_scalar(value: object, descriptor: dict[str, Any], wire: str) -> bool:
    if _operation_scalar(value, descriptor, wire):
        return True
    if not isinstance(descriptor, dict):
        return False
    if descriptor.get("type") == "Int" and descriptor.get("storedInt") is True:
        # Stored Int is PostgreSQL/MySQL signed bigint, not the operation
        # number domain. Python can retain it without losing any precision.
        if type(value) is not int or not -9223372036854775808 <= value <= 9223372036854775807:
            return False
        bounds = descriptor.get("range")
        return bounds is None or (type(bounds) is list and len(bounds) == 2
                                  and all(type(n) is int for n in bounds) and bounds[0] <= value <= bounds[1])
    if descriptor.get("type") != "Time" or not isinstance(value, str):
        return False
    # PostgreSQL can normalize a valid four-digit AD Time input across a UTC
    # year boundary. These are read results only, not valid worker input forms.
    match = re.fullmatch(
        r"(10000|0001)-([0-9]{2})-([0-9]{2})T([0-9]{2}):([0-9]{2}):([0-9]{2})(?:\.[0-9]{1,6})?\+00:00( BC)?",
        value,
    )
    if match is None or (match[1] == "0001") != (match[7] == " BC"):
        return False
    month, day, hour, minute, second = map(int, match.groups()[1:6])
    # 1 BC is astronomical year zero; both boundary years are leap years.
    days = (31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31)
    return (1 <= month <= 12 and 1 <= day <= days[month - 1]
            and hour <= 23 and minute <= 59 and second <= 60)


def _validate_window_output(value: object, fields: dict[str, Any], wire: str,
                            selected: Sequence[str]) -> dict[str, object]:
    """Stored projected fields use read semantics; computed windows use operation semantics."""
    if (type(fields) is not dict or type(value) is not dict or type(selected) is not list
            or not _valid_json(fields) or not _valid_json(value) or not _valid_json(selected)
            or value.keys() != fields.keys()
            or any(type(name) is not str or name not in fields for name in selected)
            or any(not (_read_scalar(value[name], descriptor, wire) if name in selected
                        else _operation_scalar(value[name], descriptor, wire))
                   for name, descriptor in fields.items())):
        raise AipError("CLIENT.PROTOCOL_ERROR", "Window output does not match the generated contract")
    return dict(value)


def validate_read_rows(rows: object, query: Mapping[str, Any], descriptors: Mapping[str, Any], wire: str) -> list[dict[str, Any]]:
    """Check the rows of a generated `read_<resource>` against the read descriptors of the binding before they are typed.

    The same rules as the TypeScript client: the rows fit the limit, every row has exactly the keys the query selected (a relation key
    holds `None` or one record for a to-one relation and a list for a to-many relation), and every scalar fits its descriptor
    (type, range, nullability, id wire). A mismatch is `CLIENT.PROTOCOL_ERROR`; the values are never put in the error.
    """
    def fail() -> NoReturn:
        raise AipError("CLIENT.PROTOCOL_ERROR", "Read rows do not match the generated contract")

    name = query.get("read")
    resource = descriptors.get(name) if isinstance(name, str) else None
    select = query.get("select")
    limit = query.get("limit")
    max_rows = resource.get("maxRows") if isinstance(resource, dict) else None
    if (not isinstance(resource, dict) or resource.get("root") is not True or type(select) is not list or not select
            or type(max_rows) is not int or max_rows < 1
            or ("limit" in query and (type(limit) is not int or not 1 <= limit <= max_rows))
            or type(rows) is not list or len(rows) > min(limit if limit is not None else max_rows, max_rows)):
        fail()
    depth = resource.get("traverseDepth", 2)
    if type(depth) is not int or depth not in (2, 3, 4):
        fail()

    # Selection validity is independent of row cardinality, just as in the
    # TypeScript typed read validator. Empty results and hidden to-one rows
    # must not turn an unknown/stale projection into a typed success.
    def check_selection(description: dict[str, Any], selection: list[Any],
                        allowed: Optional[list[Any]], remaining: int) -> None:
        fields = description.get("fields")
        traverse = description.get("traverse")
        if type(fields) is not dict or type(traverse) is not dict:
            fail()
        selected: set[str] = set()
        for item in selection:
            key = item if isinstance(item, str) else next(iter(item)) if isinstance(item, dict) and len(item) == 1 else fail()
            if not isinstance(key, str) or key in selected or (allowed is not None and key not in allowed):
                fail()
            selected.add(key)
            if isinstance(item, str):
                if key not in fields or fields[key] is None:
                    fail()
                continue
            sub = item[key]
            names = sub.get("select") if isinstance(sub, dict) else None
            if remaining < 1 or type(names) is not list:
                fail()
            if key in traverse:
                relation = traverse[key]
                target_name = relation.get("target") if isinstance(relation, dict) else None
                target = descriptors.get(target_name) if isinstance(target_name, str) else None
                allowed_fields = relation.get("select") if isinstance(relation, dict) else None
                if type(target) is not dict or type(allowed_fields) is not list or len(sub) != 1:
                    fail()
                check_selection(target, names, allowed_fields, remaining - 1)
                continue
            # Root-only bounded collection traversal permits scalar fields,
            # never a nested relation, even when the collection is empty.
            relations = description.get("traverseMany")
            relation = relations.get(key) if isinstance(relations, dict) else None
            target_name = relation.get("target") if isinstance(relation, dict) else None
            target = descriptors.get(target_name) if isinstance(target_name, str) else None
            allowed_fields = relation.get("select") if isinstance(relation, dict) else None
            max_limit = relation.get("maxLimit") if isinstance(relation, dict) else None
            if (allowed is not None or type(target) is not dict or type(allowed_fields) is not list or not names
                    or type(max_limit) is not int or max_limit < 1 or any(name not in ("select", "limit") for name in sub)):
                fail()
            child_limit = sub.get("limit", max_limit)
            if type(child_limit) is not int or not 1 <= child_limit <= max_limit:
                fail()
            check_selection(target, names, allowed_fields, 0)

    check_selection(resource, select, None, depth - 1)

    def record(value: object, description: dict[str, Any], selection: list[Any], allowed: Optional[list[Any]], remaining: int) -> None:
        if type(value) is not dict:
            fail()
        selected: set[str] = set()
        for item in selection:
            key = item if isinstance(item, str) else next(iter(item)) if isinstance(item, dict) and len(item) == 1 else fail()
            if key in selected or key not in value:
                fail()
            selected.add(key)
            if isinstance(item, str):
                field = description["fields"].get(key)
                if (allowed is not None and key not in allowed) or field is None or not _read_scalar(value[key], field, wire):
                    fail()
                continue
            sub = item[key]
            names = sub.get("select") if isinstance(sub, dict) else None
            if remaining < 1 or type(names) is not list or len(set(map(str, names))) != len(names):
                fail()
            to_one = description["traverse"].get(key)
            if to_one is not None:
                target = descriptors.get(to_one["target"])
                if target is None or len(sub) != 1 or (allowed is not None and key not in allowed):
                    fail()
                if value[key] is not None:
                    record(value[key], target, names, to_one["select"], remaining - 1)
                continue
            to_many = description.get("traverseMany", {}).get(key)
            target = descriptors.get(to_many["target"]) if to_many is not None else None
            if to_many is None or target is None or allowed is not None or not names or any(name not in ("select", "limit") for name in sub):
                fail()
            child_limit = sub.get("limit", to_many["maxLimit"])
            children = value[key]
            if (type(child_limit) is not int or not 1 <= child_limit <= to_many["maxLimit"] or type(children) is not list
                    or len(children) > child_limit or any(type(name) is not str or name not in to_many["select"] for name in names)):
                fail()
            for child in children:
                record(child, target, names, to_many["select"], 0)
        if len(value) != len(selected):
            fail()

    for row in rows:
        record(row, resource, select, None, depth - 1)
    return [dict(row) for row in rows]


# A transport returns the body, or `(body, response_headers)` when it can also give the response headers.
Transport = Callable[[str, dict[str, Any], bytes, float], Any]

_SAFE_REQUEST_ID = re.compile(r"^[A-Za-z0-9._-]{8,64}$")
_RETRY_GUIDANCE = {"never", "later", "check-first", "reauthenticate"}


def _valid_untyped_result_id(value: Any) -> bool:
    # Python preserves legacy signed i64 exactly. Accept canonical decimal
    # strings and UUIDs too, since the dynamic client can use any Id wire.
    if type(value) is int:
        return -(1 << 63) <= value < (1 << 63)
    if not isinstance(value, str) or len(value) > 36 or _ACTOR_ID.fullmatch(value) is None:
        return False
    if re.fullmatch(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", value):
        return True
    return len(value) <= 20 and -(1 << 63) <= int(value) < (1 << 63)


def _well_formed_applied_ids(row: Any, requested: Any = None, count: Optional[int] = None) -> bool:
    if not isinstance(row, dict) or not isinstance(row.get("changed"), list) or not isinstance(row.get("unchanged"), list):
        return False
    seen: set[str] = set()
    for ids in (row["changed"], row["unchanged"]):
        for value in ids:
            if not _valid_untyped_result_id(value) or str(value) in seen:
                return False
            seen.add(str(value))
    if count is not None and len(seen) != count:
        return False
    if isinstance(requested, list):
        expected = set()
        for value in requested:
            # Legacy input accepts leading-zero decimal IDs; output is canonical.
            if isinstance(value, str) and len(value) <= 19 and re.fullmatch(r"[0-9]+", value):
                value = str(int(value))
            if not _valid_untyped_result_id(value):
                return False
            expected.add(str(value))
        return len(expected) == len(requested) and seen == expected
    return True


def _well_formed_bundle_result(response: dict[str, Any], request: dict[str, Any]) -> bool:
    """Match the result to the requested operations before settling the pending write."""
    applied, created = response.get("applied"), response.get("created")
    if not isinstance(applied, list) or not isinstance(created, list):
        return False
    atomic = "atomic" in request
    operations = request.get("atomic") if atomic else [request]
    if not isinstance(operations, list) or not operations or not all(isinstance(op, dict) for op in operations):
        return False
    spans = response.get("ops")
    if "ops" in response and (not atomic or not isinstance(spans, list) or len(spans) != len(operations)):
        return False
    if atomic and spans is None and any("compose" in op for op in operations):
        return False
    a = c = 0
    created_by_operation: dict[int, dict[str, Any]] = {}

    def applied_row(requested: Any = None, count: Optional[int] = None) -> bool:
        nonlocal a
        if a >= len(applied):
            return False
        row = applied[a]
        a += 1
        return _well_formed_applied_ids(row, requested, count)

    def created_rows(resource: str, count: int) -> bool:
        nonlocal c
        if count > len(created) - c:
            return False
        for _ in range(count):
            row = created[c]
            c += 1
            if (not isinstance(row, dict) or row.get("resource") != resource or "id" not in row
                    or (row["id"] is not None and not _valid_untyped_result_id(row["id"]))):
                return False
        return True

    def exact_span(value: Any, start: int, end: int) -> bool:
        return isinstance(value, list) and len(value) == 2 and all(type(n) is int for n in value) and value == [start, end]

    for index, op in enumerate(operations):
        start_a, start_c = a, c
        if isinstance(op.get("apply"), str):
            kind = "apply"
            target = op.get("target")
            target = target if isinstance(target, dict) else {}
            if "created" in target:
                reference = target["created"]
                prior = created_by_operation.get(reference) if type(reference) is int and reference >= 0 else None
                if prior is None or prior["resource"] != op["apply"].split(".")[0]:
                    return False
                requested = [prior["id"]] if prior["id"] is not None else None
                if not applied_row(requested, 1):
                    return False
            elif not applied_row(target.get("ids")):
                return False
        elif isinstance(op.get("compose"), str):
            kind = "compose"
            targets = op.get("targets")
            steps = op.get("steps")
            if not isinstance(targets, dict) or not isinstance(steps, list) or not steps:
                return False
            from_created = "created" in targets
            ids = targets.get("ids")
            if from_created:
                # Only a nested atomic compose can reference an actual prior
                # direct created row with its own visible, id-bearing receipt.
                if not atomic or set(targets) != {"created"}:
                    return False
                reference = targets["created"]
                prior = created_by_operation.get(reference) if type(reference) is int and reference >= 0 else None
                if prior is None or prior["resource"] != op["compose"] or prior["id"] is None:
                    return False
                ids = [prior["id"]]
            if not isinstance(ids, list) or not ids:
                return False
            for step in steps:
                if not isinstance(step, dict):
                    return False
                if isinstance(step.get("transition"), str):
                    if not applied_row(None if step.get("on") == "self" else ids, 1 if step.get("on") == "self" or from_created else None):
                        return False
                elif isinstance(step.get("create"), str):
                    if not created_rows(step["create"], len(ids)):
                        return False
                else:
                    return False
        elif isinstance(op.get("create"), str):
            kind = "create"
            if not created_rows(op["create"], 1):
                return False
            created_by_operation[index] = created[start_c]
        else:
            return False
        if spans is not None:
            span = spans[index]
            if (not isinstance(span, dict) or span.get("kind") != kind
                    or not exact_span(span.get("applied"), start_a, a)
                    or not exact_span(span.get("created"), start_c, c)):
                return False
    return a == len(applied) and c == len(created)


def _well_formed_write_success(response: dict[str, Any], request: dict[str, Any]) -> bool:
    tags = response.get("tags")
    if not isinstance(tags, list) or not all(isinstance(tag, str) for tag in tags):
        return False
    if any(key in response and type(response[key]) is not bool for key in ("replayed", "recovered")):
        return False
    if "atomic" in request or "compose" in request:
        return _well_formed_bundle_result(response, request)
    if isinstance(request.get("extension"), str):
        return isinstance(response.get("output"), dict)
    if isinstance(request.get("upsert"), str):
        # created: the new row's id only; updated: the one conflicting row, in changed or unchanged.
        if any(field in response for field in ("applied", "ops")) or not _valid_untyped_result_id(response.get("id")):
            return False
        if response.get("outcome") == "created":
            created_id = response.get("created")
            return (_valid_untyped_result_id(created_id) and created_id == response["id"]
                    and "changed" not in response and "unchanged" not in response)
        return (response.get("outcome") == "updated" and "created" not in response
                and _well_formed_applied_ids(response, [response["id"]], 1))
    if isinstance(request.get("apply"), str):
        # Bundle-only fields cannot attest a standalone apply result.
        if any(field in response for field in ("applied", "created", "ops")):
            return False
        target = request.get("target")
        return _well_formed_applied_ids(response, target.get("ids") if isinstance(target, dict) else None)
    return False


@dataclass(frozen=True)
class _GeneratedCreateReceiptExpectation:
    resource: str
    identity: Literal["Id", "Uuid", "None"]
    wire: str


@dataclass(frozen=True)
class _GeneratedUpsertReceiptExpectation:
    resource: str
    identity: Literal["Id", "Uuid"]
    wire: str


_WriteReceiptExpectation = Union[tuple[dict[str, Any], str], _GeneratedCreateReceiptExpectation, _GeneratedUpsertReceiptExpectation]


def _same_write_expectation(left: _WriteReceiptExpectation, right: _WriteReceiptExpectation) -> bool:
    if not isinstance(left, tuple) or not isinstance(right, tuple):
        return left == right
    return left[1] == right[1] and json.dumps(left[0], sort_keys=True) == json.dumps(right[0], sort_keys=True)


def _valid_generated_write_success(response: dict[str, Any], expectation: Optional[_WriteReceiptExpectation],
                                   fingerprint: Optional[str]) -> bool:
    if expectation is None:
        return True  # The public dynamic write API retains its historical shape-only check.
    if isinstance(expectation, _GeneratedCreateReceiptExpectation):
        rows = response.get("created")
        if type(rows) is not list or len(rows) != 1 or type(rows[0]) is not dict:
            return False
        row = rows[0]
        if row.get("resource") != expectation.resource or "id" not in row:
            return False
        return (row["id"] is None if expectation.identity == "None" else
                _operation_scalar(row["id"], {"type": expectation.identity, "nullable": False}, expectation.wire))
    if isinstance(expectation, _GeneratedUpsertReceiptExpectation):
        descriptor = {"type": expectation.identity, "nullable": False}
        if not _operation_scalar(response.get("id"), descriptor, expectation.wire):
            return False
        if response.get("outcome") == "created":
            return _operation_scalar(response.get("created"), descriptor, expectation.wire)
        if response.get("outcome") == "updated":
            return all(type(response.get(field)) is list and all(
                _operation_scalar(value, descriptor, expectation.wire) for value in response[field])
                for field in ("changed", "unchanged"))
        return False
    if fingerprint is None or response.get("contractFingerprint") != fingerprint:
        return False
    try:
        validate_operation_output(response["output"], expectation[0], expectation[1])
    except AipError:
        return False
    return True


class _Body(dict[str, Any]):
    """A parsed JSON object that remembers the request id of its reply. The body itself is the server's, unchanged."""

    request_id: Optional[str] = None
    retry: Optional[str] = None


def _retry(response: Any) -> Optional[str]:
    value = response.get("retry") if isinstance(response, dict) else None
    return value if isinstance(value, str) and value in _RETRY_GUIDANCE else None


def _request_id(response: Any) -> Optional[str]:
    return getattr(response, "request_id", None)


def _reply_request_id(headers: Any) -> Optional[str]:
    if not headers:
        return None
    value = next((v for k, v in dict(headers).items() if str(k).lower() == "x-request-id"), None)
    return value if isinstance(value, str) and _SAFE_REQUEST_ID.fullmatch(value) else None


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    """urllib keeps the Authorization header across redirects, including to another origin. An AIP service never
    redirects an API call, so a 3xx is refused instead of followed and the bearer token stays with the configured origin."""

    def redirect_request(self, *args: Any, **kwargs: Any) -> None:
        return None


_OPENER = urllib.request.build_opener(_NoRedirect)
_LOOPBACK_HOSTS = {"localhost", "127.0.0.1", "::1"}
_MAX_RESPONSE_BYTES = 32 * 1024 * 1024  # Same default as the TypeScript transport.


def _check_url(url: str) -> None:
    parts = urllib.parse.urlsplit(url)
    if not parts.hostname or parts.username is not None or parts.password is not None or parts.fragment:
        raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid service URL")
    if parts.scheme == "https":
        return
    # The service listens on loopback behind a TLS proxy; a bearer token must not cross a network in clear text.
    if parts.scheme == "http" and parts.hostname in _LOOPBACK_HOSTS:
        return
    raise AipError("CLIENT.PROTOCOL_ERROR", "https 또는 loopback http 주소만 사용할 수 있음")


def _read_bounded_response(response: Any) -> bytes:
    request_id = _reply_request_id(response.headers)
    media = (response.headers.get("content-type") or "").split(";", 1)[0].strip().lower()
    if media not in ("", "application/json", "text/plain") and not media.endswith("+json"):
        raise AipError("CLIENT.PROTOCOL_ERROR", "Response is not JSON", request_id)
    declared = response.headers.get("content-length")
    status = getattr(response, "status", None)
    bodyless = status in (204, 304) or (isinstance(status, int) and 100 <= status < 200)
    chunked = (response.headers.get("transfer-encoding") or "").lower() == "chunked"
    # urllib uses only the first Content-Length. Conflicting decimal
    # lengths (including a proxy-combined list) cannot certify a
    # complete-looking JSON receipt. Keep the existing chunked/bodyless
    # handling, equal duplicates and single malformed-length/EOF path.
    if not chunked and not bodyless:
        get_all = getattr(response.headers, "get_all", None)
        lengths = get_all("content-length", []) if get_all is not None else ([declared] if declared is not None else [])
        values = [value.strip(" \t") for header in lengths for value in header.split(",")]
        if (len(values) > 1 and all(value.isascii() and value.isdigit() for value in values)
                and len({value.lstrip("0") or "0" for value in values}) > 1):
            raise AipError("CLIENT.PROTOCOL_ERROR", "Conflicting response lengths", request_id)
    declared_bytes = None
    if declared is not None and declared.isascii() and declared.isdigit():
        # Avoid converting attacker-controlled arbitrarily long integers.
        digits = declared.lstrip("0") or "0"
        if len(digits) > len(str(_MAX_RESPONSE_BYTES)) or int(digits) > _MAX_RESPONSE_BYTES:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Response exceeded byte limit", request_id)
        declared_bytes = int(digits)
    try:
        data = response.read(_MAX_RESPONSE_BYTES + 1)
    except http.client.IncompleteRead:
        # An incomplete chunked body raises HTTPException, not OSError.
        # Do not expose its partial payload or bypass the SDK's existing
        # event retry and unsettled-write handling.
        raise AipError("CLIENT.NETWORK_ERROR", "Response HTTP framing incomplete", request_id) from None
    except OSError:
        # The response headers are already available. A socket timeout or
        # connection reset while reading the body is also an incomplete
        # receipt; keep its correlation for read retry and pending writes.
        raise AipError("CLIENT.NETWORK_ERROR", "Response body connection interrupted", request_id) from None
    if len(data) > _MAX_RESPONSE_BYTES:
        raise AipError("CLIENT.PROTOCOL_ERROR", "Response exceeded byte limit", request_id)
    # HTTPResponse.read(n) can return early on EOF without raising. Even a
    # syntactically complete JSON prefix is not a complete fixed-length reply.
    # Match urllib/http.client's chunked and bodyless status semantics; keep
    # invalid or absent Content-Length on the existing parser path.
    if declared_bytes is not None and not chunked and not bodyless and len(data) < declared_bytes:
        raise AipError("CLIENT.NETWORK_ERROR", "Response ended before its declared length", request_id)
    return cast(bytes, data)


def _urllib_transport(url: str, headers: dict[str, Any], body: bytes, timeout: float) -> Any:
    _check_url(url)
    request = urllib.request.Request(url, data=body, headers=headers, method="POST")
    try:
        response = _OPENER.open(request, timeout=timeout)
    except urllib.error.HTTPError as error:
        with error:
            # Redirects are forbidden even if their body happens to contain
            # valid AIP JSON. A redirect receipt cannot prove a write outcome.
            if 300 <= error.code < 400:
                raise AipError("CLIENT.PROTOCOL_ERROR", "Service redirect refused", _reply_request_id(error.headers))
            # Non-redirect HTTP errors may carry an ordinary AIP JSON envelope.
            raw = _read_bounded_response(error)
            # A proxy/error status can carry an explicit AIP refusal, but
            # cannot certify a successful read, event page or write receipt.
            # Do not trust diagnostics from a contradictory success body.
            try:
                parsed = _parse_wire_json(raw)
            except (ValueError, TypeError, RecursionError):
                parsed = None
            if isinstance(parsed, dict) and parsed.get("ok") is True:
                raise AipError("CLIENT.PROTOCOL_ERROR", "Success over HTTP error refused", _reply_request_id(error.headers))
            return raw, {"x-request-id": error.headers.get("x-request-id")}
    except http.client.HTTPException as error:
        # An invalid status/header frame is not a confirmed receipt. Preserve
        # the existing pre-header OSError behavior (RemoteDisconnected is
        # both), and do not expose malformed response text or infer an ID.
        if isinstance(error, OSError):
            raise
        raise AipError("CLIENT.NETWORK_ERROR", "Response HTTP framing incomplete") from None
    with response:
        return _read_bounded_response(response), {"x-request-id": response.headers.get("x-request-id")}


class ReadWebSocketAdapter(Protocol):
    """Caller-injected synchronous text WebSocket; no SDK dependency.

    The adapter must preserve requested URL/Origin, refuse redirects, verify
    TLS, enforce max frame/message bytes before allocation, and bound every
    operation by the supplied timeout. receive returns None only on clean
    closure, raises TimeoutError on timeout and OSError on connection failure.
    close must be bounded and idempotent. The opt-in events.consume_websocket
    additionally requires closure classification: None only for normal or
    going-away closure, OSError only for genuine retryable transport loss;
    a nonretryable policy/protocol/unknown closure must raise a typed
    AipError (e.g. CLIENT.PROTOCOL_ERROR). No automatic adapter fallback.
    """
    @property
    def url(self) -> str: ...
    def send(self, text: str, *, timeout: float) -> None: ...
    def receive(self, *, timeout: float) -> Optional[str]: ...
    def close(self) -> None: ...


# url, origin, connect timeout (seconds), maximum inbound message bytes
ReadWebSocketFactory = Callable[[str, str, float, int], ReadWebSocketAdapter]


def _valid_stream_timeout(value: Any) -> bool:
    # Every synchronous I/O timeout, including streaming, must be finite
    # and representable by the platform. In particular, None disables timeouts.
    from threading import TIMEOUT_MAX
    return (type(value) is int or type(value) is float) and 0 < value <= TIMEOUT_MAX



DECLARATIONS_VERSION = "aip-public-declarations/1"
RUNTIME_FEATURES_VERSION = "aip-runtime-features/1"
_DECLARATION_ID_WIRES = frozenset({"legacy", "safe-number-v13", "decimal-string-v13"})
_DECLARATION_LIFETIMES = frozenset({"sync", "durable", "stream"})


_DECLARATION_EFFECTS = frozenset({"none", "db", "managed"})
_DECLARATION_PRIORITIES = frozenset({"low", "normal", "high"})
_DECLARATION_OPERATION_KEYS = frozenset({
    "lifetime", "effect", "deadlineMs", "dependencies", "input", "output", "chunk",
    "maxChunks", "maxBytes", "priority", "accessKinds", "workflow", "errors",
})


def _declaration_positive_integer(value: Any) -> bool:
    # JSON numbers such as 1.0 are integral on both SDKs; bool is not a number.
    return type(value) in (int, float) and 0 < value <= 9_007_199_254_740_991 and value % 1 == 0


def _declaration_operation_problem(descriptor: Any) -> Optional[str]:
    # Operation-level constraints of spec/public-declarations.schema.json, not a full recursive schema validator.
    if not isinstance(descriptor, dict) or set(descriptor) - _DECLARATION_OPERATION_KEYS:
        return "operation descriptor"
    lifetime, effect = descriptor.get("lifetime"), descriptor.get("effect")
    if (not isinstance(lifetime, str) or lifetime not in _DECLARATION_LIFETIMES
            or not isinstance(effect, str) or effect not in _DECLARATION_EFFECTS
            or not _declaration_positive_integer(descriptor.get("deadlineMs"))
            or not isinstance(descriptor.get("input"), dict) or not isinstance(descriptor.get("output"), dict)):
        return "operation descriptor"
    dependencies = descriptor.get("dependencies")
    if (not isinstance(dependencies, dict) or not {"worker", "authorization"}.issubset(dependencies)
            or "nativePlan" in dependencies):
        return "operation dependencies"
    if lifetime == "stream":
        if (not isinstance(descriptor.get("chunk"), dict)
                or not _declaration_positive_integer(descriptor.get("maxChunks"))
                or descriptor["maxChunks"] > 100_000
                or not _declaration_positive_integer(descriptor.get("maxBytes"))):
            return "stream descriptor"
    elif "chunk" in descriptor or "maxChunks" in descriptor:
        return "non-stream chunk descriptor"
    if "maxBytes" in descriptor and not _declaration_positive_integer(descriptor["maxBytes"]):
        return "operation byte limit"
    if "priority" in descriptor and (lifetime != "durable" or not isinstance(descriptor["priority"], str)
                                     or descriptor["priority"] not in _DECLARATION_PRIORITIES):
        return "operation priority"
    if "workflow" in descriptor and (lifetime != "durable" or not isinstance(descriptor["workflow"], dict)):
        return "operation workflow"
    if "accessKinds" in descriptor:
        kinds = descriptor["accessKinds"]
        if (not isinstance(kinds, list)
                or any(not isinstance(kind, str) or not re.fullmatch(r"[a-z]+", kind) for kind in kinds)
                or len(set(kinds)) != len(kinds)):
            return "operation access kinds"
    return None


# BEGIN GENERATED PUBLIC DECLARATION SCHEMA
_PUBLIC_DECLARATION_SCHEMA = json.loads("{\"$schema\":\"https://json-schema.org/draft/2020-12/schema\",\"$id\":\"urn:aip:schema:public-declarations:1\",\"title\":\"aip-public-declarations/1\",\"description\":\"The caller-visible declarations of a deployed definition. `aip service catalog --public` (declarations member), the opt-in `POST /capabilities {\\\"projection\\\":\\\"aip-public-declarations/1\\\"}` reply (declarations member) and the TypeScript and Python SDKs all carry exactly this value. It declares what a caller can form a request from; it is never a permission. Source of truth for the projector: engine/aip-codegen/src/public_catalog.rs.\",\"type\":\"object\",\"required\":[\"version\",\"scope\",\"authorization\",\"idWire\",\"resources\",\"operations\",\"featuresInUse\",\"featureCatalog\"],\"additionalProperties\":false,\"properties\":{\"version\":{\"const\":\"aip-public-declarations/1\"},\"scope\":{\"const\":\"declared-public\"},\"authorization\":{\"const\":\"checked-on-call\"},\"idWire\":{\"enum\":[\"legacy\",\"safe-number-v13\",\"decimal-string-v13\"]},\"resources\":{\"type\":\"object\",\"additionalProperties\":{\"$ref\":\"#/$defs/resource\"}},\"operations\":{\"type\":\"object\",\"additionalProperties\":{\"$ref\":\"#/$defs/operation\"}},\"featuresInUse\":{\"description\":\"Feature ids (see feature-catalog.schema.json) the definition uses, each with the resource or operation names that use it.\",\"type\":\"object\",\"additionalProperties\":{\"type\":\"array\",\"items\":{\"type\":\"string\"},\"uniqueItems\":true}},\"featureCatalog\":{\"const\":\"aip-feature-catalog/1\"}},\"$defs\":{\"scalar\":{\"type\":\"object\",\"required\":[\"type\",\"nullable\"],\"properties\":{\"type\":{\"type\":\"string\"},\"nullable\":{\"type\":\"boolean\"},\"range\":{\"type\":[\"array\",\"null\"],\"items\":{\"type\":\"integer\"},\"minItems\":2,\"maxItems\":2},\"values\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"optional\":{\"type\":\"boolean\"},\"fields\":{\"type\":\"object\",\"additionalProperties\":{\"$ref\":\"#/$defs/scalar\"}}}},\"fields\":{\"type\":\"object\",\"additionalProperties\":{\"$ref\":\"#/$defs/scalar\"}},\"budget\":{\"type\":\"object\",\"properties\":{\"rows\":{\"type\":\"integer\"},\"depth\":{\"type\":\"integer\"},\"deadlineMs\":{\"type\":\"integer\"},\"cost\":{\"type\":\"integer\"},\"windowRows\":{\"type\":\"integer\"},\"offset\":{\"type\":\"integer\"},\"cursor\":{\"type\":\"boolean\"}}},\"read\":{\"type\":\"object\",\"required\":[\"root\",\"fields\",\"traverse\",\"maxRows\",\"filter\",\"sort\",\"budget\"],\"properties\":{\"root\":{\"type\":\"boolean\"},\"fields\":{\"$ref\":\"#/$defs/fields\"},\"traverse\":{\"type\":\"object\"},\"traverseMany\":{\"type\":\"object\"},\"traverseDepth\":{\"type\":\"integer\"},\"maxRows\":{\"type\":\"integer\"},\"filter\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"sort\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"budget\":{\"$ref\":\"#/$defs/budget\"},\"report\":{\"type\":\"object\",\"required\":[\"maxRows\",\"fields\"],\"properties\":{\"maxRows\":{\"type\":\"integer\"},\"fields\":{\"$ref\":\"#/$defs/fields\"},\"filter\":{\"type\":\"array\",\"minItems\":1,\"uniqueItems\":true,\"items\":{\"type\":\"string\",\"pattern\":\"^[^\\\\u0000-\\\\u0020.\\\\u007f]+\\\\.(eq|in|contains|prefix|gte|lte|gt|lt|isNull)(?![\\\\s\\\\S])\"}}},\"not\":{\"required\":[\"definition\"]}},\"window\":{\"type\":\"object\",\"required\":[\"maxRows\",\"fields\",\"windows\"],\"properties\":{\"maxRows\":{\"type\":\"integer\"},\"fields\":{\"$ref\":\"#/$defs/fields\"},\"windows\":{\"type\":\"object\",\"additionalProperties\":{\"type\":\"object\",\"required\":[\"ranking\",\"partition\",\"type\"]}}},\"not\":{\"required\":[\"definition\"]}}}},\"resource\":{\"type\":\"object\",\"minProperties\":1,\"additionalProperties\":false,\"properties\":{\"read\":{\"$ref\":\"#/$defs/read\"},\"apply\":{\"type\":\"object\",\"additionalProperties\":{\"type\":\"object\"}},\"create\":{\"type\":\"object\",\"required\":[\"fields\",\"idOutput\",\"optional\"]},\"compose\":{\"type\":\"object\",\"required\":[\"creates\",\"idInput\",\"idOutput\",\"maxRows\",\"transitions\"],\"properties\":{\"creates\":{\"type\":\"object\",\"additionalProperties\":{\"not\":{\"anyOf\":[{\"required\":[\"sources\"]},{\"required\":[\"constants\"]}]}}}}},\"upsert\":{\"type\":\"object\",\"required\":[\"key\",\"onConflict\"],\"properties\":{\"key\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}}}},\"aggregates\":{\"type\":\"object\",\"additionalProperties\":{\"type\":\"object\",\"required\":[\"ty\",\"output\"]}},\"readExtensions\":{\"type\":\"object\",\"additionalProperties\":{\"$ref\":\"#/$defs/extension\"}},\"writeExtensions\":{\"type\":\"object\",\"additionalProperties\":{\"$ref\":\"#/$defs/extension\"}}}},\"extension\":{\"type\":\"object\",\"required\":[\"input\",\"output\"],\"properties\":{\"input\":{\"$ref\":\"#/$defs/fields\"},\"output\":{\"$ref\":\"#/$defs/fields\"}},\"not\":{\"required\":[\"access\"]}},\"workflow\":{\"type\":\"object\",\"required\":[\"expireMs\",\"failure\",\"steps\",\"signals\",\"result\"],\"additionalProperties\":false,\"properties\":{\"expireMs\":{\"type\":\"integer\"},\"failure\":{\"enum\":[\"failFast\",\"collect\"]},\"result\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"signals\":{\"type\":\"object\",\"additionalProperties\":{\"type\":\"object\",\"required\":[\"step\",\"payload\"],\"properties\":{\"step\":{\"type\":\"string\"},\"payload\":{\"$ref\":\"#/$defs/fields\"}}}},\"steps\":{\"type\":\"array\",\"items\":{\"type\":\"object\",\"required\":[\"name\",\"after\",\"kind\"],\"properties\":{\"name\":{\"type\":\"string\"},\"after\":{\"type\":\"array\",\"items\":{\"type\":\"string\"}},\"kind\":{\"enum\":[\"operation\",\"wait\"]},\"operation\":{\"type\":\"string\"},\"signal\":{\"type\":\"string\"},\"timeoutMs\":{\"type\":\"integer\"},\"fanOut\":{\"type\":\"object\",\"required\":[\"bound\",\"max\"],\"properties\":{\"bound\":{\"type\":\"integer\"},\"max\":{\"type\":\"integer\"}}}},\"allOf\":[{\"if\":{\"properties\":{\"kind\":{\"const\":\"wait\"}}},\"then\":{\"required\":[\"signal\",\"timeoutMs\"]},\"else\":{\"required\":[\"operation\"]}}]}}}},\"operation\":{\"type\":\"object\",\"required\":[\"lifetime\",\"effect\",\"deadlineMs\",\"dependencies\",\"input\",\"output\"],\"additionalProperties\":false,\"properties\":{\"lifetime\":{\"enum\":[\"sync\",\"durable\",\"stream\"]},\"effect\":{\"enum\":[\"none\",\"db\",\"managed\"]},\"deadlineMs\":{\"type\":\"integer\",\"minimum\":1},\"dependencies\":{\"type\":\"object\",\"required\":[\"worker\",\"authorization\"],\"not\":{\"required\":[\"nativePlan\"]}},\"input\":{\"$ref\":\"#/$defs/fields\"},\"output\":{\"$ref\":\"#/$defs/fields\"},\"chunk\":{\"$ref\":\"#/$defs/fields\"},\"maxChunks\":{\"type\":\"integer\",\"minimum\":1,\"maximum\":100000},\"maxBytes\":{\"type\":\"integer\",\"minimum\":1},\"priority\":{\"enum\":[\"low\",\"normal\",\"high\"]},\"accessKinds\":{\"type\":\"array\",\"items\":{\"type\":\"string\",\"pattern\":\"^[a-z]+$\"},\"uniqueItems\":true},\"workflow\":{\"$ref\":\"#/$defs/workflow\"},\"errors\":{\"description\":\"Declared business errors this operation can refuse with (`WIRE.RULE_REFUSED`), name to text. Present only when it declares `require ... else NAME`.\",\"type\":\"object\",\"additionalProperties\":{\"type\":\"string\"}}},\"allOf\":[{\"if\":{\"properties\":{\"lifetime\":{\"const\":\"stream\"}}},\"then\":{\"required\":[\"chunk\",\"maxChunks\",\"maxBytes\"]},\"else\":{\"not\":{\"anyOf\":[{\"required\":[\"chunk\"]},{\"required\":[\"maxChunks\"]}]}}},{\"if\":{\"required\":[\"priority\"]},\"then\":{\"properties\":{\"lifetime\":{\"const\":\"durable\"}}}},{\"if\":{\"required\":[\"workflow\"]},\"then\":{\"properties\":{\"lifetime\":{\"const\":\"durable\"}}}}]}}}")
# END GENERATED PUBLIC DECLARATION SCHEMA

def _declaration_schema_matches(value: Any, rule: dict[str, Any], root: dict[str, Any], depth: int = 0) -> bool:
    if depth > 128:
        return False
    obj = isinstance(value, dict)
    if "$ref" in rule:
        name = rule["$ref"][len("#/$defs/"):]
        if name not in root["$defs"] or not _declaration_schema_matches(value, root["$defs"][name], root, depth + 1):
            return False
    if "type" in rule:
        types = rule["type"] if isinstance(rule["type"], list) else [rule["type"]]
        kind = ("null" if value is None else "boolean" if type(value) is bool else "number"
                if type(value) in (int, float) else "string" if isinstance(value, str) else "array"
                if isinstance(value, list) else "object" if obj else "")
        integral = type(value) is int or (type(value) is float and value.is_integer())
        if kind not in types and not ("integer" in types and integral):
            return False
    if "const" in rule and (type(value) is not type(rule["const"]) or value != rule["const"]):
        return False
    if "enum" in rule and not any(type(value) is type(member) and value == member for member in rule["enum"]):
        return False
    if type(value) in (int, float):
        if ("minimum" in rule and value < rule["minimum"]) or ("maximum" in rule and value > rule["maximum"]):
            return False
    if isinstance(value, str) and "pattern" in rule and re.search(rule["pattern"], value) is None:
        return False
    if obj:
        if len(value) < rule.get("minProperties", 0) or any(key not in value for key in rule.get("required", [])):
            return False
        properties = rule.get("properties", {})
        additional = rule.get("additionalProperties", True)
        for key, member in value.items():
            if key in properties:
                if not _declaration_schema_matches(member, properties[key], root, depth + 1):
                    return False
            elif additional is False:
                return False
            elif isinstance(additional, dict) and not _declaration_schema_matches(member, additional, root, depth + 1):
                return False
    if isinstance(value, list):
        if len(value) < rule.get("minItems", 0) or ("maxItems" in rule and len(value) > rule["maxItems"]):
            return False
        if "items" in rule and any(not _declaration_schema_matches(item, rule["items"], root, depth + 1) for item in value):
            return False
        # The generator admits uniqueItems only for string arrays.
        if rule.get("uniqueItems") is True and (any(not isinstance(item, str) for item in value) or len(set(value)) != len(value)):
            return False
    if "not" in rule and _declaration_schema_matches(value, rule["not"], root, depth + 1):
        return False
    if "allOf" in rule and not all(_declaration_schema_matches(value, sub, root, depth + 1) for sub in rule["allOf"]):
        return False
    if "anyOf" in rule and not any(_declaration_schema_matches(value, sub, root, depth + 1) for sub in rule["anyOf"]):
        return False
    if "if" in rule:
        next_rule = rule.get("then" if _declaration_schema_matches(value, rule["if"], root, depth + 1) else "else")
        if next_rule is not None and not _declaration_schema_matches(value, next_rule, root, depth + 1):
            return False
    return True


def validate_declarations(response: Any, pinned: Optional[str] = None) -> dict[str, Any]:
    """Validates a `/capabilities` projection reply (the same checks as the TypeScript `validateDeclarations`)."""
    rid = _request_id(response) if isinstance(response, dict) else None

    def bad(why: str) -> "AipError":
        return AipError("CLIENT.PROTOCOL_ERROR", f"Invalid capability declarations: {why}", rid)

    if isinstance(response, dict) and response.get("ok") is False and isinstance(response.get("code"), str):
        raise AipError(response["code"], response["code"], rid, _retry(response))
    if not isinstance(response, dict) or response.get("ok") is not True:
        raise bad("not a successful reply")
    fingerprint = response.get("contractFingerprint")
    if not isinstance(fingerprint, str) or not _FINGERPRINT.fullmatch(fingerprint):
        raise bad("contract fingerprint")
    if pinned is not None and fingerprint != pinned:
        raise AipError("WIRE.CONTRACT_MISMATCH", "pinned contract differs from the server contract", rid)
    id_wire = response.get("idWire", "legacy")
    if not isinstance(id_wire, str) or id_wire not in _DECLARATION_ID_WIRES:
        raise bad("id wire")
    declarations = response.get("declarations")
    if not isinstance(declarations, dict):
        raise bad("declarations missing (server does not support the projection)")
    if (declarations.get("version") != DECLARATIONS_VERSION or declarations.get("scope") != "declared-public"
            or declarations.get("authorization") != "checked-on-call"):
        raise bad("version")
    if declarations.get("idWire") != id_wire:
        raise bad("declarations id wire differs")
    resources = declarations.get("resources")
    if not isinstance(resources, dict) or any(not isinstance(entry, dict) for entry in resources.values()):
        raise bad("resources")
    operations = declarations.get("operations")
    if not isinstance(operations, dict):
        raise bad("operations")
    for descriptor in operations.values():
        problem = _declaration_operation_problem(descriptor)
        if problem is not None:
            raise bad(problem)
    features = declarations.get("featuresInUse")
    if (not isinstance(features, dict)
            or any(not isinstance(names, list) or any(not isinstance(name, str) for name in names) for names in features.values())):
        raise bad("featuresInUse")
    if not _declaration_schema_matches(declarations, _PUBLIC_DECLARATION_SCHEMA, _PUBLIC_DECLARATION_SCHEMA):
        raise bad("public declaration schema")
    result: dict[str, Any] = {"contractFingerprint": fingerprint, "idWire": id_wire, "declarations": copy.deepcopy(declarations)}
    if "runtime" in response:
        runtime = response["runtime"]
        if (not isinstance(runtime, dict) or runtime.get("version") != RUNTIME_FEATURES_VERSION
                or not isinstance(runtime.get("configured"), dict)
                or any(type(on) is not bool for on in runtime["configured"].values())):
            raise bad("runtime")
        result["runtime"] = copy.deepcopy(runtime)
    if isinstance(response.get("protocol"), str):
        result["protocol"] = response["protocol"]
    return result

def _session_info(response: Any, authenticated: bool) -> Optional[dict[str, Any]]:
    """Validate the shared session envelope without assuming permission."""
    if not isinstance(response, dict) or response.get("ok") is not True:
        return None
    principal = response.get("principal")
    if not isinstance(principal, dict) or "actorId" not in principal or "remainingMs" not in response:
        return None
    actor, remaining = principal["actorId"], response["remainingMs"]
    if not authenticated:
        return {"actorId": None, "remainingMs": None} if actor is None and remaining is None else None
    if (not isinstance(actor, str) or len(actor) > 36 or _ACTOR_ID.fullmatch(actor) is None
            or type(remaining) not in (int, float) or not 0 < remaining <= (1 << 53) - 1
            or remaining % 1 != 0):
        return None
    if not re.fullmatch(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}", actor):
        if len(actor) > 20 or not -(1 << 63) <= int(actor) < (1 << 63):
            return None
    return {"actorId": actor, "remainingMs": int(remaining)}


class Client:
    def __init__(self, base_url: str, token: Optional[str], contract_fingerprint: Optional[str] = None,
                 timeout: float = 30.0, transport: Optional[Transport] = None, on_behalf_of: Optional[str] = None,
                 tenant: Union[str, int, None] = None):
        _check_token(token)
        # Active tenant (SEC-02): an intent the server resolves against the caller's active membership (one WIRE.TENANT_FORBIDDEN
        # otherwise). A client is bound to one tenant for its life; create a second client to act in another tenant.
        if tenant is not None and (isinstance(tenant, bool) or not isinstance(tenant, (str, int)) or not _TENANT.fullmatch(str(tenant))):
            raise AipError("WIRE.BAD_VALUE", "tenant 형식 오류")
        self._tenant = None if tenant is None else str(tenant)
        # Delegated administrator access: names the subject on /read, /apply, /extension and /jobs/enqueue. The server still needs an
        # operator-created, unexpired, unrevoked grant for exactly this administrator, subject and operation, and refuses everything
        # else with one WIRE.FORBIDDEN. The request runs as the signed-in administrator under their own policies.
        if on_behalf_of is not None and (not isinstance(on_behalf_of, str) or not _SUBJECT.fullmatch(on_behalf_of)):
            raise AipError("WIRE.BAD_VALUE", "위임 대상 형식 오류")
        self._on_behalf_of = on_behalf_of
        if contract_fingerprint is not None and (not isinstance(contract_fingerprint, str) or not _FINGERPRINT.fullmatch(contract_fingerprint)):
            raise AipError("CLIENT.PROTOCOL_ERROR", "계약 식별값 형식 오류")
        self._base = base_url.rstrip("/")
        self._token = token
        self._session_generation = 0
        self._pinned = contract_fingerprint is not None
        self.contract_fingerprint = contract_fingerprint
        if not _valid_stream_timeout(timeout):
            raise AipError("WIRE.BAD_VALUE", "Invalid client timeout")
        self._timeout = timeout
        self._transport = transport or _urllib_transport
        self._principal: Any = ...
        self._principal_changed = False
        self._principal_epoch = 0
        self._pending: dict[str, Any] = {}
        # Generated write helpers retain their output contract only while the key is unsettled.
        self._pending_write_expectations: dict[str, _WriteReceiptExpectation] = {}
        self._active_writes: set[str] = set()
        self._operations: dict[str, dict[str, Any]] = {}
        self._capabilities_loaded = False
        # Pinned clients that have never requested discovery retain the older
        # untyped job receipt path. Once discovery is requested, an invalidated
        # catalog must not be mistaken for that legacy mode.
        self._capabilities_requested = False
        self._capabilities_discovering: Optional[int] = None
        self._id_wire = "legacy"
        self.jobs = _Jobs(self)
        self.privacy = _Privacy(self)
        self.files = _Files(self)
        self.events = _Events(self)
        self.oauth = _OAuth(self)
        self.objects = _Objects(self)
        self.messages = _Messages(self)
        self.rag = _Rag(self)

    # -- wire ---------------------------------------------------------------------------------
    def _post(self, path: str, body: Any, token: Any = ..., contract: bool = True) -> Any:
        credential = self._token if token is ... else token
        headers = {"content-type": "application/json", "x-aip-sdk": SDK_IDENTITY}
        if credential:
            headers["authorization"] = f"Bearer {credential}"
        if contract and self.contract_fingerprint and (path == "/capabilities" or path in _CONTRACT_PATHS or path.startswith(_MANAGED_PREFIXES)):
            headers["x-aip-contract"] = self.contract_fingerprint
        if self._on_behalf_of is not None and path in _DELEGATED_PATHS:
            headers["x-aip-on-behalf-of"] = self._on_behalf_of
        if self._tenant is not None and path in _TENANT_PATHS:
            headers["x-aip-tenant"] = self._tenant
        raw = self._transport(self._base + path, headers, _encode_request(body), self._timeout)
        request_id = None
        try:
            if isinstance(raw, tuple):
                raw, headers_in = raw
                request_id = _reply_request_id(headers_in)
            if isinstance(raw, (bytes, bytearray)):
                if len(raw) > _MAX_RESPONSE_BYTES:
                    raise ValueError("Response exceeded byte limit")
                raw = raw.decode("utf-8-sig")
            elif isinstance(raw, str) and len(raw.encode("utf-8")) > _MAX_RESPONSE_BYTES:
                raise ValueError("Response exceeded byte limit")
            parsed = _parse_wire_json(raw)
        except (ValueError, TypeError, RecursionError):
            raise AipError("CLIENT.PROTOCOL_ERROR", "JSON 응답이 아님", request_id) from None
        if not _valid_json(parsed):
            # Reject the entire malformed payload; preserve only independently
            # validated diagnostic metadata, never its values or business text.
            body_id = parsed.get("requestId") if type(parsed) is dict else None
            if type(body_id) is str and _SAFE_REQUEST_ID.fullmatch(body_id):
                request_id = body_id
            raise AipError("CLIENT.PROTOCOL_ERROR", "JSON 응답이 아님", request_id, _retry(parsed))
        if not isinstance(parsed, dict):
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid response envelope", request_id)
        parsed = _Body(parsed)
        # The failure body names its request (same value as the header) and says whether to send it again.
        body_id = parsed.get("requestId")
        parsed.request_id = body_id if isinstance(body_id, str) and _SAFE_REQUEST_ID.fullmatch(body_id) else request_id
        if parsed.get("ok") is False and isinstance(parsed.get("retry"), str) and parsed["retry"] in _RETRY_GUIDANCE:
            parsed.retry = parsed["retry"]
        return parsed

    def _checked(self, response: Any, expect_contract: bool, *, fingerprint: Any = ...) -> dict[str, Any]:
        if isinstance(response, dict) and response.get("ok") is False and isinstance(response.get("code"), str):
            if response["code"] == "WIRE.RULE_REFUSED":
                refusal = rule_refusal(response)
                if refusal is not None:
                    raise refusal
                raise AipError(response["code"], None, _request_id(response), _retry(response))
            if response["code"] == "WIRE.EXTENSION_REJECTED":
                rejection = extension_rejection(response)
                if rejection is not None:
                    raise rejection
                # Keep the platform classification but do not expose malformed
                # business text or pretend it came from the extension contract.
                raise AipError(response["code"], None, _request_id(response), _retry(response))
            raise AipError(response["code"], response.get("msg") if isinstance(response.get("msg"), str) else None, _request_id(response), _retry(response))
        if not isinstance(response, dict) or response.get("ok") is not True:
            raise AipError("CLIENT.PROTOCOL_ERROR", "응답 형식 오류", _request_id(response))
        expected = self.contract_fingerprint if fingerprint is ... else fingerprint
        if expect_contract and response.get("contractFingerprint") != expected:
            raise AipError("WIRE.CONTRACT_MISMATCH", "고정한 계약과 서버 계약이 다름", _request_id(response))
        return response

    def _describe_session(self, token: Optional[str]) -> dict[str, Any]:
        response = self._post("/session", {}, token=token, contract=False)
        if isinstance(response, dict) and response.get("ok") is False and isinstance(response.get("code"), str):
            raise AipError(response["code"], None, _request_id(response), _retry(response))
        info = _session_info(response, token is not None)
        if info is None:
            raise AipError("CLIENT.PROTOCOL_ERROR", "세션 응답 계약 오류", _request_id(response))
        return info

    def _describe(self, token: Optional[str]) -> Optional[str]:
        return cast(Optional[str], self._describe_session(token)["actorId"])

    def _check_scope(self, generation: int) -> None:
        if generation != self._session_generation:
            raise AipError("CLIENT.SCOPE_CHANGED", "Read session changed")

    def _ensure_principal(self) -> Optional[str]:
        if self._principal_changed:
            raise AipError("WIRE.UNAUTHENTICATED", "Verified session principal changed")
        if self._principal is ...:
            generation = self._session_generation
            principal = self._describe(self._token)
            self._check_scope(generation)
            self._principal = principal
        return cast(Optional[str], self._principal)

    def session(self) -> dict[str, Any]:
        """Return the actor established by the AIP server, never one inferred from token claims.

        An anonymous client returns ``{"actorId": None}``. A bearer token is validated by the server's
        ``/session`` endpoint before its bound actor id is returned.
        """
        return {"actorId": self._ensure_principal() if self._principal is ... else self._principal}

    def check_session(self) -> dict[str, Any]:
        """Fresh server observation; does not renew the token or change the bound actor."""
        generation = self._session_generation
        info = self._describe_session(self._token)
        self._check_scope(generation)
        if self._principal is not ... and self._principal != info["actorId"]:
            self._principal_changed = True
            self._principal_epoch += 1
            self._session_generation += 1
            self._operations = {}
            self._capabilities_loaded = False
            raise AipError("WIRE.UNAUTHENTICATED", "Verified session principal changed")
        self._principal_changed = False
        self._principal = info["actorId"]
        return info

    def _ensure_contract(self) -> None:
        if self.contract_fingerprint is None:
            self.discover()

    def _ensure_operations(self) -> None:
        if not self._capabilities_loaded:
            self.discover()

    # -- discovery ----------------------------------------------------------------------------
    def discover(self) -> dict[str, Any]:
        """Authenticated capability catalog. Without a pinned fingerprint, adopts the server's."""
        generation = self._session_generation
        if self._capabilities_discovering == generation:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Operation catalog refresh already in progress")
        self._capabilities_requested = True
        self._capabilities_discovering = generation
        try:
            return self._discover_capabilities(generation)
        finally:
            # Reentrant session renewal can begin a new-generation discovery.
            # An older invocation must not clear that invocation's loading flag.
            if self._capabilities_discovering == generation:
                self._capabilities_discovering = None

    def _discover_capabilities(self, generation: int) -> dict[str, Any]:
        credential = self._token
        self._operations = {}
        self._capabilities_loaded = False
        self._ensure_principal()
        self._check_scope(generation)
        raw = self._post("/capabilities", {}, token=credential, contract=False)
        self._check_scope(generation)
        response = self._checked(raw, expect_contract=False)
        served = response.get("contractFingerprint")
        if not isinstance(served, str) or not _FINGERPRINT.fullmatch(served):
            raise AipError("CLIENT.PROTOCOL_ERROR", "계약 식별값이 없음", _request_id(response))
        if (self._pinned or self._pending) and served != self.contract_fingerprint:
            # An unsettled write belongs to its original deployment contract. Discovery must not retarget its retry.
            raise AipError("WIRE.CONTRACT_MISMATCH", "고정한 계약 또는 미확정 쓰기의 계약과 서버 계약이 다름", _request_id(response))
        id_wire = response.get("idWire", "legacy")
        if not isinstance(id_wire, str) or id_wire not in {"legacy", "safe-number-v13", "decimal-string-v13"}:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid discovered Id wire", _request_id(response))
        operations = response.get("operations", {})
        # Missing operations is allowed for older engines. A present malformed
        # catalog must not silently disable the output validator.
        if (not isinstance(operations, dict) or any(
                not isinstance(name, str) or not name or not isinstance(descriptor, dict)
                or not isinstance(descriptor.get("output"), dict)
                or ("input" in descriptor and not isinstance(descriptor["input"], dict))
                or ("lifetime" in descriptor and descriptor["lifetime"] not in ("sync", "durable", "stream"))
                or (descriptor.get("lifetime") == "stream" and (
                    not isinstance(descriptor.get("chunk"), dict) or type(descriptor.get("maxChunks")) is not int
                    or not 1 <= descriptor["maxChunks"] <= 100_000))
                for name, descriptor in operations.items())):
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid operation catalog", _request_id(response))
        # Optional field: engines before it was added omit it, and that is not a mismatch.
        served_protocol = response.get("protocol")
        if served_protocol is not None and _protocol_major(served_protocol) != _protocol_major(PROTOCOL):
            shown = served_protocol[:40] if isinstance(served_protocol, str) else type(served_protocol).__name__
            warnings.warn(
                AipProtocolWarning(f"서버 protocol {shown!r}의 major가 이 SDK의 {PROTOCOL}과 다릅니다. 서버와 같은 릴리스의 SDK와 binding을 쓰십시오"),
                stacklevel=2,
            )
        # Publish validated metadata together, after every check succeeded.
        self._check_scope(generation)
        self.contract_fingerprint = served
        self._id_wire = id_wire
        self._operations = copy.deepcopy(operations)
        self._capabilities_loaded = True
        return copy.deepcopy(response)

    def declarations(self) -> dict[str, Any]:
        """Public declaration catalog (DX-01/DX-02): `POST /capabilities` with the `aip-public-declarations/1` projection.

        Returns `{"contractFingerprint", "idWire", "declarations", ["runtime"], ["protocol"]}`, the same value `aip service
        catalog --public` prints for the definition. It declares what a caller can form a request from. It is not a
        permission: every call is authorized when it is made. A pinned fingerprint must match. This reads no session state
        and does not change the pinned contract or the operation catalog loaded by `discover`.
        """
        generation = self._session_generation
        credential = self._token
        self._ensure_principal()
        self._check_scope(generation)
        raw = self._post("/capabilities", {"projection": DECLARATIONS_VERSION}, token=credential, contract=False)
        self._check_scope(generation)
        response = self._checked(raw, expect_contract=False)
        return validate_declarations(response, self.contract_fingerprint if self._pinned else None)

    # -- data ---------------------------------------------------------------------------------
    def read(self, query: Mapping[str, Any]) -> list[Any]:
        rows, _ = self._read_rows(query)
        return rows

    def _read_rows(self, query: Mapping[str, Any]) -> tuple[list[Any], dict[str, Any]]:
        generation = self._session_generation
        snapshot = json.loads(_encode_request(query))
        response = self._managed_read("/read", {"query": snapshot}, generation)
        if not isinstance(response.get("rows"), list):
            raise AipError("CLIENT.PROTOCOL_ERROR", "읽기 응답 계약 오류", _request_id(response), _retry(response))
        return cast(list[Any], response["rows"]), response

    def aggregate(self, aggregate: str, input: Optional[Mapping[str, Any]] = None, filter: Optional[list[Any]] = None) -> Optional[int]:
        """One integer aggregate the contract exposes (`expose aggregate`), as `int` or `None` (no visible rows). A declared Decimal
        aggregate is `aggregate_decimal`; its exact string is never read as a number."""
        rows, response = self._aggregate_rows(aggregate, input, filter)
        value = rows[0]
        if value is not None and (type(value) is not int or abs(value) > (1 << 53) - 1):
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid integer aggregate response", _request_id(response), _retry(response))
        return value

    def aggregate_decimal(self, aggregate: str, input: Optional[Mapping[str, Any]] = None, filter: Optional[list[Any]] = None) -> str:
        """A declared standalone Decimal aggregate as an exact fixed-point string (for example `"9007199254740993.30"`)."""
        rows, response = self._aggregate_rows(aggregate, input, filter)
        value = rows[0]
        if not isinstance(value, str) or not _decimal_value(value, 38):
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid Decimal aggregate response", _request_id(response), _retry(response))
        return value

    def _aggregate_rows(self, aggregate: Any, input: Optional[Mapping[str, Any]], filter: Optional[list[Any]]) -> tuple[list[Any], dict[str, Any]]:
        if not isinstance(aggregate, str) or not re.fullmatch(r"[A-Z][A-Za-z0-9]*\.[a-z][A-Za-z0-9]*", aggregate):
            raise AipError("WIRE.BAD_VALUE", "aggregate 이름은 Resource.name 형식이어야 함")
        query: dict[str, Any] = {"aggregate": aggregate, "input": {} if input is None else input}
        # An aggregate that takes no caller filter refuses the key itself, so it is sent only when the caller gives one.
        if filter is not None:
            query["filter"] = filter
        rows, response = self._read_rows(query)
        if len(rows) != 1:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid aggregate response", _request_id(response), _retry(response))
        return rows, response

    def subscribe_read(self, query: dict[str, Any], *, validate_rows: Callable[[dict[str, Any], list[Any]], bool],
                       cancelled: Optional[Callable[[], bool]] = None) -> Generator[dict[str, Any], None, None]:
        """Open one synchronous query SSE subscription on the existing server route.

        Requires an explicitly pinned fingerprint, the default HTTP transport,
        and a caller-provided row validator returning exactly True. Every
        yielded snapshot/changed frame is a full replacement, never a diff.
        Close the iterator when no longer needed. A cancellation callback is
        checked between synchronous I/O operations; timeout bounds blocked I/O.
        Reopening starts a fresh snapshot and never automatically retries.
        """
        if not self._pinned or not isinstance(self.contract_fingerprint, str) or not _FINGERPRINT.fullmatch(self.contract_fingerprint):
            raise AipError("CLIENT.PROTOCOL_ERROR", "Read SSE requires a pinned contract")
        if self._transport is not _urllib_transport:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Read SSE requires the default streaming transport")
        if not callable(validate_rows) or (cancelled is not None and not callable(cancelled)):
            raise AipError("WIRE.BAD_VALUE", "Read SSE requires a callable row validator")
        if not _valid_stream_timeout(self._timeout):
            raise AipError("WIRE.BAD_VALUE", "Invalid read SSE timeout")
        if type(query) is not dict:
            raise AipError("WIRE.BAD_VALUE", "Read SSE query must be an object")
        snapshot = json.loads(_encode_request(query))
        # Capture the credential and session at iterator creation, including
        # dormant iterators that have not yet requested their first frame.
        from ._read_sse import subscribe
        return subscribe(self, snapshot, self.contract_fingerprint, self._token,
                         self._session_generation, validate_rows, cancelled)

    def subscribe_read_websocket(self, query: dict[str, Any], *, origin: str, socket_factory: ReadWebSocketFactory,
                                 validate_rows: Callable[[dict[str, Any], list[Any]], bool],
                                 cancelled: Optional[Callable[[], bool]] = None) -> Generator[dict[str, Any], None, None]:
        """Explicit opt-in read query WebSocket via a user-supplied adapter.

        No third-party transport is loaded by the SDK. Requires a pinned
        fingerprint, default HTTP session transport and explicit validator.
        The adapter receives no credential; the bearer is sent only as the
        existing first auth frame after validating the reported URL.
        Each fresh iterator starts a full snapshot; no cursor/auto retry.
        Cancellation is cooperative between bounded synchronous I/O calls.
        """
        from ._read_ws import MAX_SUBSCRIPTION_BYTES, socket_url, subscribe
        if not self._pinned or not isinstance(self.contract_fingerprint, str) or not _FINGERPRINT.fullmatch(self.contract_fingerprint):
            raise AipError("CLIENT.PROTOCOL_ERROR", "Read WebSocket requires a pinned contract")
        if self._transport is not _urllib_transport:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Read WebSocket requires the default HTTP session transport")
        credential = self._token
        if credential is None:
            raise AipError("WIRE.UNAUTHENTICATED", "Read WebSocket requires an authenticated token")
        if (not _unicode_scalar_text(credential) or len(credential.encode("utf-8")) > 4096
                or re.search(r"[\s\x00-\x1f\x7f-\x9f]", credential)):
            raise AipError("WIRE.BAD_VALUE", "Invalid read WebSocket token")
        if (not callable(socket_factory) or not callable(validate_rows)
                or (cancelled is not None and not callable(cancelled)) or type(origin) is not str
                or type(self._timeout) not in (int, float)):
            raise AipError("WIRE.BAD_VALUE", "Invalid explicit read WebSocket options")
        if not _valid_stream_timeout(self._timeout):
            raise AipError("WIRE.BAD_VALUE", "Invalid read WebSocket timeout")
        if type(query) is not dict:
            raise AipError("WIRE.BAD_VALUE", "Read WebSocket query must be an object")
        snapshot = json.loads(_encode_request(query))
        if type(snapshot.get("read")) is not str or type(snapshot.get("select")) is not list:
            raise AipError("WIRE.BAD_VALUE", "Read WebSocket requires a read selection")
        fingerprint = self.contract_fingerprint
        if len(_encode_request({"type": "subscribe", "query": snapshot, "contractFingerprint": fingerprint})) > MAX_SUBSCRIPTION_BYTES:
            raise AipError("WIRE.PAYLOAD_TOO_LARGE", "Read WebSocket subscription too large")
        url = socket_url(self._base, origin)
        return subscribe(self, snapshot, fingerprint, credential, self._session_generation, url, origin,
                         socket_factory, validate_rows, cancelled)

    def apply(self, request: Mapping[str, Any], key: Optional[str] = None, retries: int = 2) -> dict[str, Any]:
        """Runs an exposed transition or write extension. A lost or unconfirmed response is resent with
        the same key; if it still cannot be confirmed, `WriteUnsettled` keeps the key for later retry."""
        return self._apply(request, key, retries)

    def _apply(self, request: Mapping[str, Any], key: Optional[str], retries: int,
               expected_output: Optional[_WriteReceiptExpectation] = None) -> dict[str, Any]:
        generation = self._session_generation
        if type(retries) is not int or retries < 0:
            raise AipError("WIRE.BAD_VALUE", "Invalid write retry count")
        try:
            # Use JSON identity, not Python equality (True == 1).
            if type(request) is not dict or not _valid_json(request):
                raise ValueError("Invalid write request JSON")
            encoded = json.dumps(request, sort_keys=True, allow_nan=False)
            snapshot = json.loads(encoded)
            if not isinstance(snapshot, dict) or not _valid_json(snapshot):
                raise ValueError("Invalid write request JSON")
        except (TypeError, ValueError, RecursionError, OverflowError):
            raise AipError("WIRE.BAD_VALUE", "Invalid write request JSON") from None
        if key is not None and not _valid_request_key(key):
            raise AipError("WIRE.BAD_REQUEST", "Invalid write key")
        self._ensure_principal()
        self._check_scope(generation)
        self._ensure_contract()
        self._check_scope(generation)
        if key is None:
            # After a WriteUnsettled, calling again without a key must resend the pending write under its own key (as the TypeScript
            # transport does). A fresh key would run a write that may already have committed a second time. Sending the same body
            # twice on purpose takes two explicit, different keys.
            key = next((pending_key for pending_key, pending in self._pending.items() if json.dumps(pending, sort_keys=True, allow_nan=False) == encoded), None) or str(uuid.uuid4())
        previous = self._pending.get(key)
        if previous is not None and json.dumps(previous, sort_keys=True, allow_nan=False) != encoded:
            return {"ok": False, "code": "WIRE.IDEMPOTENCY_MISMATCH"}
        if key in self._active_writes:
            # A synchronous transport may reenter this client while its
            # original write is still awaiting a receipt. Do not compete
            # for ownership of that pending entry.
            raise WriteUnsettled(key, copy.deepcopy(snapshot))
        bound = self._pending_write_expectations.get(key)
        if bound is not None and expected_output is not None and not _same_write_expectation(bound, expected_output):
            # An in-doubt key keeps its original typed receipt contract.
            # A later incompatible generated caller cannot replace it.
            raise WriteUnsettled(key, copy.deepcopy(snapshot))
        expectation = bound if bound is not None else expected_output
        self._pending[key] = snapshot
        if expectation is not None:
            self._pending_write_expectations[key] = expectation
        self._active_writes.add(key)
        try:
            return self._send_pending_write(snapshot, key, previous, retries, expectation)
        finally:
            self._active_writes.remove(key)

    def _send_pending_write(self, snapshot: dict[str, Any], key: str, previous: Any, retries: int,
                            expectation: Optional[_WriteReceiptExpectation]) -> dict[str, Any]:
        last_request_id: Optional[str] = None
        last_retry: Optional[str] = None
        generation = self._session_generation
        credential = self._token
        fingerprint = self.contract_fingerprint
        principal_epoch = self._principal_epoch
        for attempt in range(retries + 1):
            if generation != self._session_generation or fingerprint != self.contract_fingerprint:
                break
            try:
                response = self._post("/apply", {"request": snapshot, "key": key}, token=credential)
            except (OSError, AipError) as failure:
                last_request_id = getattr(failure, "request_id", None) or last_request_id
                continue
            last_retry = _retry(response) or last_retry
            last_request_id = _request_id(response) or last_request_id
            if principal_epoch != self._principal_epoch:
                # A same-actor token renewal may still return a valid old
                # receipt; an observed identity change cannot settle it.
                break
            code = response.get("code") if isinstance(response, dict) else None
            if not isinstance(response, dict) or (response.get("ok") is not True and (response.get("ok") is not False or not isinstance(code, str))):
                continue
            if "code" in response and not isinstance(code, str):
                continue
            # A malformed failure is not a definitive outcome. Accept future
            # WIRE codes by syntax rather than requiring a closed registry.
            if response.get("ok") is False:
                if _WIRE_ERROR_CODE.fullmatch(cast(str, code)) is None:
                    continue
                # A generated typed write expectation requires the same
                # refusal metadata as the typed TypeScript receipt. An
                # ill-formed refusal cannot settle the original key. Keep
                # historical dynamic-client compatibility without an expectation.
                if expectation is not None and (
                        ("msg" in response and type(response["msg"]) is not str)
                        or any(field in response and type(response[field]) is not bool
                               for field in ("replayed", "recovered"))):
                    continue
            # A pending key may have committed in an earlier apply() invocation, not just this retry loop.
            if code in _UNSETTLED or ((previous is not None or attempt > 0) and code in _NOT_EXECUTED):
                continue
            # A malformed success never settles a write. Keep the key for recovery in every request shape.
            if response.get("ok") is True and (not _well_formed_write_success(response, snapshot)
                    or ("contractFingerprint" in response and response["contractFingerprint"] != fingerprint)
                    or not _valid_generated_write_success(response, expectation, fingerprint)):
                continue
            del self._pending[key]
            self._pending_write_expectations.pop(key, None)
            request_id = _request_id(response)
            if previous is not None or attempt > 0:
                response = {**response, "recovered": True}
            # A failed outcome names its request so that the rejection can be reported; a success carries nothing extra.
            if response.get("ok") is False and (response.get("requestId") != request_id or (request_id is None and "requestId" in response)):
                response = dict(response)
                if request_id is None:
                    response.pop("requestId", None)
                else:
                    response["requestId"] = request_id
            if response.get("ok") is False and "retry" in response and _retry(response) is None:
                response = {k: v for k, v in response.items() if k != "retry"}
            return response
        raise WriteUnsettled(key, copy.deepcopy(snapshot), last_request_id, last_retry)

    def write_extension(self, name: str, input: Mapping[str, Any], key: Optional[str] = None, retries: int = 2) -> dict[str, Any]:
        """Runs a write extension of the contract (`"Resource.name"`) as the signed-in user. The result is
        `{"ok": True, "output": {...}, "tags": [...]}`, or a rejection: `WIRE.EXTENSION_REJECTED` with `appCode` and `msg` when the
        extension refused on business grounds (read it with `extension_rejection(result)`), `WIRE.EXTENSION_ERROR` when its code failed.
        The key, lost-response recovery and `WriteUnsettled` work as for `apply`: send the same key again to get the stored result."""
        if not isinstance(name, str) or not re.fullmatch(r"[A-Z][A-Za-z0-9]*\.[a-z][A-Za-z0-9]*", name):
            raise AipError("WIRE.BAD_REQUEST", "확장 이름은 Resource.name 형식이어야 함")
        return self.apply({"extension": name, "input": input}, key=key, retries=retries)

    def create(self, resource: str, values: Mapping[str, Any], key: Optional[str] = None, retries: int = 2) -> dict[str, Any]:
        """Creates one row of an exposed create (`expose create`) as a one-operation atomic bundle. The result is
        `{"ok": True, "created": [{"resource", "id"}], ...}` or a rejection; the id of the new row is `result["created"][0]["id"]`.
        Use `bundle()` to create or change several rows in one atomic request."""
        if not isinstance(resource, str) or not resource:
            raise AipError("WIRE.BAD_REQUEST", "create에는 resource 이름이 필요함")
        return self.bundle([{"create": resource, "values": values}], key=key, retries=retries)

    def upsert(self, resource: str, values: Mapping[str, Any], update: Optional[Mapping[str, Any]] = None, key: Optional[str] = None, retries: int = 2) -> dict[str, Any]:
        """Natural-key write of an exposed upsert (`expose upsert`): creates the row from `values`, or, when a row with the
        same key is visible to the caller, applies the conflict transition the definition names with `update` as its input
        (`{"values": .., "expect": .., "input": ..}`). The key and the transition are the server's, never the caller's.
        The result is `{"ok": True, "outcome": "created" | "updated", "id", ...}`; a conflict with a row the caller cannot
        read is the same `WIRE.ALREADY_EXISTS` a create gives. The key and the lost-response recovery work as for `apply`."""
        if not isinstance(resource, str) or not resource:
            raise AipError("WIRE.BAD_REQUEST", "upsert에는 resource 이름이 필요함")
        request: dict[str, Any] = {"upsert": resource, "values": values}
        if update is not None:
            request["update"] = update
        return self.apply(request, key=key, retries=retries)

    def bundle(self, operations: Union[list[Any], tuple[Any, ...]], key: Optional[str] = None, retries: int = 2) -> dict[str, Any]:
        """Runs exposed transitions (`{"apply": "R.t", "target": {...}}`) and exposed creates
        (`{"create": "R", "values": {...}, "refs": {"field": created(i)}}`) as one atomic request: all succeed or nothing
        changes. A create's `refs` and an apply's `target` may name an earlier create with `created(i)`. An exposed compose
        (`{"compose": "R", "targets": {"ids": [...]}, "steps": [...]}`) is one more operation. Within the bundle only,
        its `targets` can instead be `created(i)` for an earlier direct create of the same resource with an ID.
        The index is the operation position, not a created-result position. When the bundle has a compose, the result
        also carries `"ops": [{"kind", "applied": [start, end], "created": [start, end]}...]`, the slice of `applied` and `created`
        that belongs to each operation (a compose adds one `applied` per step). The result is
        `{"ok": True, "applied": [{"changed", "unchanged"}...], "created": [{"resource", "id"}...], "tags"}` or a
        rejection. The key, lost-response recovery and `WriteUnsettled` work as for `apply`.
        The outer operations sequence may be a native list or tuple; nested values must be native JSON."""
        # The outer tuple is a documented convenience only. Do not invoke
        # caller-controlled __len__/__iter__ before common JSON validation.
        if (type(operations) is not list and type(operations) is not tuple) or not operations:
            raise AipError("WIRE.BAD_REQUEST", "묶음에는 연산이 하나 이상 있어야 함")
        return self.apply({"atomic": list(operations)}, key=key, retries=retries)

    def compose(self, resource: str, ids: Union[list[Any], tuple[Any, ...]], steps: Union[list[Any], tuple[Any, ...]], key: Optional[str] = None, retries: int = 2) -> dict[str, Any]:
        """Runs an exposed compose: fixed transition steps (`{"transition": "t"}`) and create steps
        (`{"create": "R", "values": {field: {"item": "path"} | {"const": value}}}`) use the server's declared contract.
        When the definition explicitly exposes a patch-bearing compose transition, its target step has
        `{"transition": "t", "values": {"field": value}}` with at least one declared caller-valued field.
        Omission leaves that field unchanged; explicit null is permitted only by its declared type.
        This form is target-only, not a self-row step. The server validates the declared fields and values.
        The outer ids and steps sequences may be native lists or tuples; nested values must be native JSON."""
        # Unlike list(arbitrary_iterable), these native sequence conversions
        # cannot run caller-defined callbacks or split a string into IDs.
        if type(ids) is not list and type(ids) is not tuple:
            raise AipError("WIRE.BAD_REQUEST", "조합에는 대상 ID 목록이 필요함")
        if (type(steps) is not list and type(steps) is not tuple) or not steps:
            raise AipError("WIRE.BAD_REQUEST", "조합에는 단계가 하나 이상 있어야 함")
        return self.apply({"compose": resource, "targets": {"ids": list(ids)}, "steps": list(steps)}, key=key, retries=retries)

    def status(self, request: Mapping[str, Any], key: str) -> dict[str, Any]:
        """Committed result for a key and identical request, or `WIRE.NOT_FOUND` if none is committed yet."""
        if not _valid_request_key(key):
            raise AipError("WIRE.BAD_REQUEST", "Invalid write key")
        try:
            if type(request) is not dict or not _valid_json(request):
                raise ValueError("Invalid write request JSON")
            snapshot = json.loads(json.dumps(request, allow_nan=False))
            if not isinstance(snapshot, dict) or not _valid_json(snapshot):
                raise ValueError("Invalid write request JSON")
        except (TypeError, ValueError, RecursionError, OverflowError):
            raise AipError("WIRE.BAD_VALUE", "Invalid write request JSON") from None
        pending = self._pending.get(key)
        expectation = (self._pending_write_expectations.get(key) if pending is not None and
                       json.dumps(pending, sort_keys=True) == json.dumps(snapshot, sort_keys=True) else None)
        response = self._scoped_read_reply("/status", {"request": snapshot, "key": key}, self._session_generation)
        if response.get("ok") is True:
            if (not _well_formed_write_success(response, snapshot)
                    or ("contractFingerprint" in response and response["contractFingerprint"] != self.contract_fingerprint)):
                raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid committed write receipt", _request_id(response),
                               _retry(response) if expectation is not None else None)
            if not _valid_generated_write_success(response, expectation, self.contract_fingerprint):
                raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid generated write receipt", _request_id(response), _retry(response))
        elif (response.get("ok") is not False or not isinstance(response.get("code"), str)
              or _WIRE_ERROR_CODE.fullmatch(response["code"]) is None):
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid write status response", _request_id(response))
        # Status is observational: NOT_FOUND or a malformed reply does not
        # settle a pending write or authorize a fresh key.
        return response

    def pending(self) -> list[Any]:
        return list(self._pending)

    def discard_pending(self, key: str) -> bool:
        """Forgets an unsettled write. Use it only when you are sure the server never ran the request (for example the same key
        got `BAD_REQUEST`): a write that may have committed and is discarded can never be confirmed. An unknown key or a request
        still in flight returns False."""
        if key not in self._pending or key in self._active_writes:
            return False
        del self._pending[key]
        self._pending_write_expectations.pop(key, None)
        return True

    def retry_pending(self) -> list[Any]:
        settled = []
        generation = self._session_generation
        for key, request in list(self._pending.items()):
            if generation != self._session_generation:
                break
            # A nested renewal may already have settled a later snapshot
            # entry. Never replay it as a fresh write, or steal an active key.
            if key in self._active_writes or self._pending.get(key) is not request:
                continue
            try:
                settled.append({**self.apply(cast(Mapping[str, Any], request), key=key, retries=0), "key": key})
            except WriteUnsettled:
                pass
        return settled

    def replace_session(self, token: str) -> list[Any]:
        """Swaps to a renewed token for the same principal and retries unsettled writes."""
        _check_token(token)
        if token is None:
            raise AipError("CLIENT.INVALID_TOKEN", "새 토큰이 없습니다. replace_session에는 갱신된 토큰 문자열이 필요합니다")
        generation = self._session_generation
        current = self._ensure_principal() if self._principal is ... else self._principal
        self._check_scope(generation)
        following = self._describe(token)
        # An injected transport can renew this client while /session is in
        # flight. The older reply must not overwrite that newer credential
        # or trigger another pending-write recovery pass.
        self._check_scope(generation)
        if current is None or following != current:
            raise ScopeConflict()
        self._token = token
        self._session_generation += 1
        self._principal_changed = False
        # A renewed credential may expose different operation capabilities.
        # Keep the pinned/unfinished-write fingerprint; re-discover only before
        # the next descriptor-dependent operation.
        self._operations = {}
        self._capabilities_loaded = False
        return self.retry_pending()

    # -- operations ---------------------------------------------------------------------------
    def operation(self, name: str, input: Mapping[str, Any]) -> Any:
        generation = self._session_generation
        if not _job_text(name) or type(input) is not dict:
            raise AipError("WIRE.BAD_VALUE", "Invalid operation name or input")
        # Freeze the request before authentication/discovery can reenter caller
        # code, just as durable submission does. Invalid JSON never dispatches.
        snapshot = json.loads(_encode_request(input))
        self._check_scope(generation)
        self._ensure_principal()
        self._check_scope(generation)
        self._ensure_contract()
        self._check_scope(generation)
        self._ensure_operations()
        self._check_scope(generation)
        descriptor = self._operations.get(name)
        wire = self._id_wire
        if descriptor is not None and descriptor.get("lifetime") == "stream":
            raise AipError("CLIENT.STREAM_ONLY", "Operation is declared stream; call stream()")
        _validate_structured_input(snapshot, descriptor, wire)
        response = self._managed_read("/operation", {"operation": name, "input": snapshot},
                                      generation, operations=True)
        if "output" not in response:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Missing operation output", _request_id(response))
        output = response["output"]
        if descriptor is not None:
            try:
                validate_operation_output(output, descriptor["output"], wire)
            except AipError as error:
                raise AipError(error.code, str(error), _request_id(response)) from error
        return output

    def extension(self, name: str, input: Mapping[str, Any]) -> Any:
        """Calls a read extension of the contract (`"Resource.name"`) as the signed-in user and returns its output. The same
        contract-fingerprint pin and session-scope checks as `read` apply; nothing is written or retried."""
        generation = self._session_generation
        if not isinstance(name, str) or not re.fullmatch(r"[A-Z][A-Za-z0-9]*\.[a-z][A-Za-z0-9]*", name) or type(input) is not dict:
            raise AipError("WIRE.BAD_VALUE", "확장 이름은 Resource.name 형식이어야 하고 입력은 객체여야 함")
        snapshot = json.loads(_encode_request(input))
        response = self._managed_read("/extension", {"extension": name, "input": snapshot}, generation)
        if "output" not in response:
            raise AipError("CLIENT.PROTOCOL_ERROR", "확장 출력 누락", _request_id(response))
        return response["output"]

    def stream(self, name: str, input: Mapping[str, Any]) -> "OperationStream[Any, Any]":
        """Open one `operation stream`: iterate the result for typed chunks, then read `.result` for the typed output.

        The call is validated against the discovered operation descriptor before anything is sent. Nothing is requested from the stream
        route until iteration starts. Requires the default streaming transport.
        """
        from ._operation_stream import OperationStream
        generation = self._session_generation
        if not _job_text(name) or type(input) is not dict:
            raise AipError("WIRE.BAD_VALUE", "Invalid operation name or input")
        if self._transport is not _urllib_transport:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Operation streams require the default streaming transport")
        if not _valid_stream_timeout(self._timeout):
            raise AipError("WIRE.BAD_VALUE", "Invalid operation stream timeout")
        snapshot = json.loads(_encode_request(input))
        self._check_scope(generation)
        self._ensure_principal()
        self._check_scope(generation)
        self._ensure_contract()
        self._check_scope(generation)
        self._ensure_operations()
        self._check_scope(generation)
        descriptor = self._operations.get(name)
        if descriptor is None:
            raise AipError("WIRE.NOT_EXPOSED", "Operation is not in the discovered catalog")
        if descriptor.get("lifetime") != "stream":
            raise AipError("CLIENT.NOT_STREAM", "Operation is not declared stream")
        _validate_structured_input(snapshot, descriptor, self._id_wire)
        return OperationStream(self, name, snapshot, descriptor, generation)

    def astream(self, name: str, input: Mapping[str, Any]) -> "AsyncOperationStream[Any, Any]":
        """Like `stream`, as an async iterator (`async for chunk in client.astream(...)`). Blocking I/O runs in worker threads."""
        from ._operation_stream import AsyncOperationStream
        return AsyncOperationStream(self.stream(name, input))

    def _managed(self, path: str, body: dict[str, Any]) -> dict[str, Any]:
        generation = self._session_generation
        credential = self._token
        self._ensure_principal()
        self._check_scope(generation)
        self._ensure_contract()
        self._check_scope(generation)
        # Mutations can already have committed when a synchronous transport
        # reenters discovery. Check their receipt against the sent contract,
        # not whichever contract the client has adopted since then.
        fingerprint = self.contract_fingerprint
        principal_epoch = self._principal_epoch
        response = self._post(path, body, token=credential)
        if principal_epoch != self._principal_epoch:
            raise AipError("CLIENT.SCOPE_CHANGED", "Principal changed during managed request", _request_id(response))
        return self._checked(response, expect_contract=True, fingerprint=fingerprint)

    def _managed_read(self, path: str, body: dict[str, Any], generation: int, *, operations: bool = False) -> dict[str, Any]:
        raw = self._scoped_read_reply(path, body, generation, operations=operations)
        return self._checked(raw, expect_contract=True)

    def _scoped_read_reply(self, path: str, body: dict[str, Any], generation: int, *, operations: bool = False) -> dict[str, Any]:
        # Read-only requests never switch credentials mid-flight. Mutating
        # calls keep their existing outcome/reconciliation semantics.
        # Write-status queries intentionally return the original envelope,
        # including a committed business rejection, for caller inspection.
        self._check_scope(generation)
        credential = self._token
        self._ensure_principal()
        self._check_scope(generation)
        self._ensure_contract()
        self._check_scope(generation)
        if operations:
            self._ensure_operations()
            self._check_scope(generation)
        fingerprint = self.contract_fingerprint
        raw = self._post(path, body, token=credential)
        self._check_scope(generation)
        if fingerprint != self.contract_fingerprint:
            raise AipError("WIRE.CONTRACT_MISMATCH", "Read contract changed", _request_id(raw))
        return cast(dict[str, Any], raw)


_JOB_STATES = {"QUEUED", "RUNNING", "CANCEL_REQUESTED", "SUCCEEDED", "FAILED", "CANCELLED"}


def _job_text(value: Any) -> bool:
    # Older Python callers use opaque job identifiers. Keep that compatibility
    # while rejecting values that cannot be meaningful wire identifiers.
    return isinstance(value, str) and bool(value.strip()) and "\0" not in value and _unicode_scalar_text(value)


_REJECT_CODE = re.compile(r"[A-Z][A-Z0-9_]*")
_REJECT_INVISIBLE = re.compile("[\u00ad\u061c\u180e\u200b-\u200f\u2028-\u202e\u2060-\u206f\ufeff\U000e0000-\U000e007f]")


def _valid_rejection(value: Any) -> bool:
    """The business reason of a rejected job, under the limits the server applies before it stores one: a code of at most 48 bytes
    and a message of 1 to 200 characters without control or invisible formatting characters."""
    if not isinstance(value, dict) or set(value) != {"appCode", "message"}:
        return False
    code, message = value["appCode"], value["message"]
    return (isinstance(code, str) and len(code) <= 48 and _REJECT_CODE.fullmatch(code) is not None
            and isinstance(message, str) and bool(message.strip()) and len(message) <= 200
            and _unicode_scalar_text(message)
            and not any(unicodedata.category(c) == "Cc" for c in message)
            and _REJECT_INVISIBLE.search(message) is None)


_COMPENSATION_HALTS = {"UNKNOWN": "WIRE.EFFECT_UNKNOWN", "FAILED": "WIRE.COMPENSATION_FAILED", "HELD": "WIRE.UNAUTHENTICATED"}
_COMPENSATION_STEP_STATES = frozenset({"PENDING", "RUNNING", "SUCCEEDED", "FAILED", "UNKNOWN", "SKIPPED", "WAIVED"})
_COMPENSATION_DONE = frozenset({"SUCCEEDED", "SKIPPED", "WAIVED"})
_COMPENSATION_STEP_KEYS = frozenset({"step", "state", "job", "error", "unknown", "reason"})
_MAX_COMPENSATION_STEPS = 256


def _valid_compensation_step(value: Any) -> bool:
    if not isinstance(value, dict) or not set(value) <= _COMPENSATION_STEP_KEYS:
        return False
    state = value.get("state")
    job = value.get("job")
    return (_job_text(value.get("step")) and len(value["step"]) <= 128
            and isinstance(state, str) and state in _COMPENSATION_STEP_STATES
            and (job is None or _job_text(job))
            and ("error" not in value or (state == "FAILED" and (value["error"] is None or (_job_text(value["error"]) and len(value["error"]) <= 256))))
            and (state != "UNKNOWN" or value.get("unknown") in ("step", "compensation"))
            and ("unknown" not in value or state == "UNKNOWN")
            and ("reason" not in value or (state == "SKIPPED" and (value["reason"] is None or (_job_text(value["reason"]) and len(value["reason"]) <= 256)))))


def _valid_compensation(value: Any) -> bool:
    """The `compensation` section of a run's status: known keys and states only, codes and ids only. A halt names its reason and the
    code that goes with it; a run that is not halted names neither; a completed undo has no open step."""
    if not isinstance(value, dict) or not set(value) <= {"state", "reason", "code", "steps"}:
        return False
    state, reason, code, steps = value.get("state"), value.get("reason"), value.get("code"), value.get("steps")
    if state not in ("RUNNING", "HALTED", "COMPLETED") or not isinstance(steps, list) or len(steps) > _MAX_COMPENSATION_STEPS:
        return False
    if state == "HALTED":
        if not isinstance(reason, str) or _COMPENSATION_HALTS.get(reason) != code:
            return False
    elif "reason" in value or "code" in value:
        return False
    if not all(_valid_compensation_step(step) for step in steps):
        return False
    names = [step["step"] for step in steps]
    if len(set(names)) != len(names):
        return False
    return state != "COMPLETED" or all(step["state"] in _COMPENSATION_DONE for step in steps)


def _job_run(reply: dict[str, Any], expected_id: Optional[str] = None, expected_operation: Optional[str] = None,
             require_state: bool = True, require_typed_receipt: bool = False) -> JobRun:
    run = reply.get("run")
    if not isinstance(run, dict) or not _job_text(run.get("id")):
        raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid job response", _request_id(reply), _retry(reply))
    state = run.get("state", run.get("status"))
    if ((expected_id is not None and run["id"] != expected_id)
            or ("operation" in run and not _job_text(run["operation"]))
            or (expected_operation is not None and (require_typed_receipt or "operation" in run)
                and run.get("operation") != expected_operation)
            or ((require_state or require_typed_receipt or "state" in run or "status" in run)
                and (not isinstance(state, str) or state not in _JOB_STATES))
            or ("state" in run and "status" in run and run["state"] != run["status"])
            or (run.get("error") is not None and (not _job_text(run["error"]) or len(run["error"]) > 256))
            or (state == "SUCCEEDED" and run.get("error") is not None)
            or ("rejection" in run
                and not (state == "FAILED" and run.get("error") == "WIRE.EXTENSION_REJECTED" and _valid_rejection(run["rejection"])))
            or ("compensation" in run
                and not (state in ("FAILED", "CANCELLED") and _valid_compensation(run["compensation"])))
            or ((require_typed_receipt or "attempt" in run)
                and (type(run.get("attempt")) is not int or not 0 <= run["attempt"] <= (1 << 53) - 1))):
        raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid job response", _request_id(reply), _retry(reply))
    return cast(JobRun, run)


_PRIVACY_NAME = re.compile(r"[a-z][a-z0-9_]{0,31}")


def _privacy_text(value: Any, maximum: int) -> str:
    if (not isinstance(value, str) or not value or len(value) > maximum or any(ord(c) < 0x20 for c in value)
            or not _unicode_scalar_text(value) or len(value.encode("utf-8")) > maximum):
        raise AipError("WIRE.BAD_VALUE", "Invalid privacy request value")
    return value


def _privacy_purpose(value: Any) -> str:
    if not isinstance(value, str) or not _PRIVACY_NAME.fullmatch(value):
        raise AipError("WIRE.BAD_VALUE", "Invalid privacy purpose")
    return value


def _privacy_receipt(path: str, reply: dict[str, Any]) -> dict[str, Any]:
    def invalid() -> NoReturn:
        raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid privacy receipt", _request_id(reply), _retry(reply))

    def purpose(value: object) -> bool:
        return isinstance(value, str) and _PRIVACY_NAME.fullmatch(value) is not None

    def text(value: object, limit: int) -> bool:
        return (isinstance(value, str) and bool(value) and _unicode_scalar_text(value)
                and len(value.encode("utf-8")) <= limit and not any(ord(c) < 0x20 for c in value))

    def integer(value: object, minimum: int, maximum: int) -> bool:
        return type(value) is int and minimum <= value <= maximum

    if path == "/verify/start":
        if reply.get("accepted") is not True or not integer(reply.get("expiresInSecs"), 30, 86400):
            invalid()
    elif path == "/verify/status":
        verified = reply.get("verified")
        if (reply.get("state") not in ("PENDING", "ACTIVE", "SUSPENDED", "CLOSED")
                or type(verified) is not list or not all(purpose(value) for value in verified)
                or len(set(verified)) != len(verified)):
            invalid()
    elif path == "/privacy/consents":
        items = reply.get("consents")
        if type(items) is not list:
            invalid()
        seen = set()
        for item in items:
            if (type(item) is not dict or not purpose(item.get("purpose")) or not text(item.get("version"), 32)
                    or type(item.get("given")) is not bool or not text(item.get("at"), 128) or item["purpose"] in seen):
                invalid()
            seen.add(item["purpose"])
    elif path == "/privacy/export":
        ident = reply.get("id")
        if (not isinstance(ident, str) or re.fullmatch(r"[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}", ident) is None
                or not text(reply.get("expiresAt"), 128) or not integer(reply.get("bytes"), 1, 5 * 1024 * 1024)):
            invalid()
    elif path == "/privacy/export/get":
        if type(reply.get("export")) is not dict or not text(reply.get("expiresAt"), 128):
            invalid()
    return reply


def _erase_receipt(reply: dict[str, Any], require_complete: bool) -> dict[str, Any]:
    def invalid() -> NoReturn:
        raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid erase receipt", _request_id(reply), _retry(reply))

    def stamp(value: object) -> bool:
        return (isinstance(value, str) and bool(value) and _unicode_scalar_text(value)
                and len(value.encode("utf-8")) <= 128 and not any(ord(c) < 0x20 for c in value))

    def safe_integer(value: object) -> bool:
        return type(value) is int and abs(value) <= (1 << 53) - 1

    request = reply.get("request")
    if (type(request) is not dict or not safe_integer(request.get("id")) or request["id"] <= 0
            or not safe_integer(request.get("actorId")) or not stamp(request.get("createdAt"))
            or "completedAt" not in request or (request["completedAt"] is not None and not stamp(request["completedAt"]))
            or type(request.get("targets")) is not list):
        invalid()
    seen = set()
    failed = pending = False
    for target in request["targets"]:
        if (type(target) is not dict or not isinstance(target.get("target"), str) or not target["target"]
                or target["target"] in seen or target.get("state") not in ("DONE", "PENDING", "FAILED")
                or type(target.get("attempts")) is not int or not 0 <= target["attempts"] <= 2147483647
                or "code" not in target or (target["code"] is not None and not isinstance(target["code"], str))):
            invalid()
        seen.add(target["target"])
        failed |= target["state"] == "FAILED"
        pending |= target["state"] == "PENDING"
    state = "FAILED" if failed else "PENDING" if pending else "DONE"
    if request.get("state") != state or (require_complete and reply.get("complete") is not (state == "DONE")):
        invalid()
    return request


def _privacy_mutation_receipt(path: str, body: dict[str, Any], reply: dict[str, Any]) -> None:
    if path == "/verify/confirm":
        valid = reply.get("verified") is True and reply.get("purpose") == body["purpose"]
    elif path == "/privacy/consent":
        valid = (reply.get("purpose") == body["purpose"] and reply.get("version") == body["version"]
                 and reply.get("given") is (body["action"] == "give"))
    else:
        return
    if not valid:
        raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid privacy mutation receipt", _request_id(reply), _retry(reply))


class _Privacy:
    """Identity verification, consent, data export and erase for the signed-in account (SEC-13, SEC-14).

    Every call acts only on the signed-in account; the server refuses a delegation on these routes. `erase()` returns the state of
    every target and `complete` is true only when all of them are DONE."""

    def __init__(self, client: Client):
        self._client = client

    def verify_start(self, purpose: str, target: str) -> dict[str, Any]:
        """The answer is the same whether a code was sent, the resend floor held it back or the destination belongs to another account."""
        reply = self._client._managed("/verify/start", {"purpose": _privacy_purpose(purpose), "target": _privacy_text(target, 254)})
        _privacy_receipt("/verify/start", reply)
        return {"expires_in_secs": reply.get("expiresInSecs")}

    def verify_confirm(self, purpose: str, target: str, code: str) -> None:
        """A wrong, expired, locked or unknown code all raise `WIRE.VERIFICATION_FAILED`."""
        body = {"purpose": _privacy_purpose(purpose), "target": _privacy_text(target, 254), "code": _privacy_text(code, 16)}
        _privacy_mutation_receipt("/verify/confirm", body, self._client._managed("/verify/confirm", body))

    def verify_status(self) -> dict[str, Any]:
        reply = self._client._managed_read("/verify/status", {}, self._client._session_generation)
        _privacy_receipt("/verify/status", reply)
        if not isinstance(reply.get("state"), str) or not isinstance(reply.get("verified"), list):
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid verification status", _request_id(reply), _retry(reply))
        return {"state": reply["state"], "verified": list(reply["verified"])}

    def consent_give(self, purpose: str, version: str) -> None:
        body = {"purpose": _privacy_purpose(purpose), "version": _privacy_text(version, 32), "action": "give"}
        _privacy_mutation_receipt("/privacy/consent", body, self._client._managed("/privacy/consent", body))

    def consent_withdraw(self, purpose: str, version: str) -> None:
        body = {"purpose": _privacy_purpose(purpose), "version": _privacy_text(version, 32), "action": "withdraw"}
        _privacy_mutation_receipt("/privacy/consent", body, self._client._managed("/privacy/consent", body))

    def consents(self) -> list[Any]:
        reply = self._client._managed_read("/privacy/consents", {}, self._client._session_generation)
        _privacy_receipt("/privacy/consents", reply)
        if not isinstance(reply.get("consents"), list):
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid consent list", _request_id(reply), _retry(reply))
        return [dict(c) for c in reply["consents"]]

    def export_data(self) -> dict[str, Any]:
        reply = self._client._managed("/privacy/export", {})
        _privacy_receipt("/privacy/export", reply)
        if not isinstance(reply.get("id"), str) or not isinstance(reply.get("expiresAt"), str):
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid export receipt", _request_id(reply), _retry(reply))
        return {"id": reply["id"], "expires_at": reply["expiresAt"], "bytes": reply.get("bytes")}

    def get_export(self, id: str) -> dict[str, Any]:
        reply = self._client._managed_read("/privacy/export/get", {"id": _privacy_text(id, 36)}, self._client._session_generation)
        _privacy_receipt("/privacy/export/get", reply)
        return {"export": reply.get("export"), "expires_at": reply.get("expiresAt")}

    def erase(self) -> dict[str, Any]:
        reply = self._client._managed("/privacy/erase", {"confirm": "erase-my-data"})
        request = _erase_receipt(reply, True)
        return {"complete": reply["complete"], "request": request}

    def erase_status(self) -> dict[str, Any]:
        reply = self._client._managed_read("/privacy/erase/status", {}, self._client._session_generation)
        return _erase_receipt(reply, False)


class _Jobs:
    def __init__(self, client: Client):
        self._client = client

    def enqueue(self, operation: str, input: Mapping[str, Any], key: str, delay_ms: int = 0) -> JobRun:
        if not _valid_request_key(key) or type(delay_ms) is not int or not 0 <= delay_ms <= 86_400_000:
            raise AipError("WIRE.BAD_VALUE", "Invalid job key or delay")
        if not _job_text(operation) or type(input) is not dict:
            raise AipError("WIRE.BAD_VALUE", "Invalid job operation or input")
        # Validate and snapshot before any authentication or discovery request.
        snapshot = json.loads(_encode_request(input))
        generation = self._client._session_generation
        self._client._ensure_principal()
        self._client._check_scope(generation)
        self._client._ensure_contract()
        self._client._check_scope(generation)
        self._client._ensure_operations()
        self._client._check_scope(generation)
        descriptor = self._client._operations.get(operation)
        if descriptor is not None and descriptor.get("lifetime") in ("sync", "stream"):
            raise AipError("CLIENT.NOT_DURABLE", "Operation is not declared durable")
        _validate_structured_input(snapshot, descriptor, self._client._id_wire)
        reply = self._client._managed("/jobs/enqueue", {"operation": operation, "input": snapshot, "key": key, "delayMs": delay_ms})
        # Modern durable descriptors require the same operation/state/attempt
        # receipt as the typed TS client. Older catalogs retain their existing
        # untyped receipt compatibility.
        return _job_run(reply, expected_operation=operation, require_state=False,
                        require_typed_receipt=descriptor is not None and descriptor.get("lifetime") == "durable")

    def _lookup_run(self, path: str, id: str, generation: Optional[int] = None) -> JobRun:
        if not _job_text(id):
            raise AipError("WIRE.BAD_VALUE", "Invalid job id")
        if generation is None:
            started = self._client._session_generation
            self._client._ensure_principal()
            self._client._check_scope(started)
            self._client._ensure_contract()
            self._client._check_scope(started)
            if self._client._capabilities_requested:
                self._client._ensure_operations()
                self._client._check_scope(started)
            # Discovery and renewal replace the catalog, never mutate it in
            # place. Preserve the dispatch-time validation for cancel receipts.
            operations = self._client._operations
            reply = self._client._managed(path, {"id": id})
        else:
            self._client._check_scope(generation)
            self._client._ensure_principal()
            self._client._check_scope(generation)
            self._client._ensure_contract()
            self._client._check_scope(generation)
            if self._client._capabilities_requested:
                self._client._ensure_operations()
                self._client._check_scope(generation)
            operations = self._client._operations
            reply = self._client._managed_read(path, {"id": id}, generation)
        run = _job_run(reply, expected_id=id)
        # Respect pinned-fingerprint clients that have not requested discovery.
        # Once descriptors are available, a receipt must bind to that catalog.
        if operations:
            descriptor = operations.get(cast(str, run.get("operation")))
            if descriptor is None or descriptor.get("lifetime") in ("sync", "stream"):
                raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid job operation", _request_id(reply), _retry(reply))
            if descriptor.get("lifetime") == "durable":
                _job_run(reply, expected_id=id, require_typed_receipt=True)
        return run

    def status(self, id: str) -> JobRun:
        return self._lookup_run("/jobs/status", id, self._client._session_generation)

    def cancel(self, id: str) -> JobRun:
        return self._lookup_run("/jobs/cancel", id)

    def signal(self, id: str, signal: str, payload: Mapping[str, Any], key: str) -> dict[str, Any]:
        """Satisfy a workflow's wait step.

        The server decides who may signal from the wait step's declared policy and answers WIRE.NOT_FOUND for every refusal, so a
        caller cannot probe which runs exist. Retrying the same key and payload is safe: the reply then has ``replayed`` set.
        """
        if not _job_text(id) or not isinstance(signal, str) or re.fullmatch(r"[A-Za-z][A-Za-z0-9_]{0,63}", signal) is None:
            raise AipError("WIRE.BAD_VALUE", "Invalid job id or signal name")
        if not _valid_request_key(key):
            raise AipError("WIRE.BAD_VALUE", "Invalid signal key")
        if type(payload) is not dict:
            raise AipError("WIRE.BAD_VALUE", "Signal payload must be an object")
        snapshot = json.loads(_encode_request(payload))
        if not all(value is None or type(value) in (str, int, float, bool) for value in snapshot.values()):
            raise AipError("WIRE.BAD_VALUE", "Signal payload must contain scalar values")
        reply = self._client._managed("/jobs/signal", {"id": id, "signal": signal, "key": key, "payload": snapshot})
        if reply.get("accepted") is not True or type(reply.get("replayed")) is not bool:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid signal response", _request_id(reply), _retry(reply))
        return {"accepted": True, "replayed": reply["replayed"]}

    def result(self, id: str) -> Any:
        return self._result(id)

    def _result(self, id: str, expected: Optional[tuple[str, dict[str, Any], str]] = None) -> Any:
        expected_operation = expected[0] if expected is not None else None
        if not _job_text(id):
            raise AipError("WIRE.BAD_VALUE", "Invalid job id")
        if expected is not None:
            # Generated output descriptors are mutable caller-owned JSON.
            # Preserve the admitted expectation before discovery or transport
            # can refresh the module while this result is in flight.
            try:
                fields = json.loads(_encode_request(expected[1]))
            except AipError:
                raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid generated job output descriptor") from None
            if type(fields) is not dict:
                raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid generated job output descriptor")
            expected = (expected[0], fields, expected[2])
        generation = self._client._session_generation
        self._client._ensure_principal()
        self._client._check_scope(generation)
        self._client._ensure_contract()
        self._client._check_scope(generation)
        self._client._ensure_operations()
        self._client._check_scope(generation)
        # Discovery may reenter the transport and replace the catalog even
        # under the same fingerprint. Validate against the dispatch snapshot.
        operations = self._client._operations
        wire = self._client._id_wire
        reply = self._client._managed_read("/jobs/result", {"id": id}, generation, operations=True)
        operation = reply.get("operation")
        # A catalog with known descriptors cannot validate an unbound result.
        # Omitting operation used to bypass the descriptor check entirely.
        # Only descriptor-less older catalogs retain the optional identity fields.
        # Generated typed helpers additionally bind the requested operation
        # to the original receipt, even when two jobs have identical outputs.
        # The dynamic result(id) retains descriptor-less legacy compatibility.
        require_identity = bool(operations) or expected_operation is not None
        if ("output" not in reply
                or ((require_identity or "id" in reply) and ("id" not in reply or reply["id"] != id))
                or ((require_identity or "operation" in reply) and not _job_text(operation))
                or (expected_operation is not None and operation != expected_operation)):
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid job result response", _request_id(reply), _retry(reply))
        descriptor = operations.get(operation) if isinstance(operation, str) else None
        if descriptor is not None:
            if descriptor.get("lifetime") in ("sync", "stream"):
                raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid job operation", _request_id(reply), _retry(reply))
            try:
                validate_operation_output(reply["output"], descriptor["output"], wire)
            except AipError:
                raise AipError("CLIENT.PROTOCOL_ERROR", "Job result does not match the generated contract", _request_id(reply), _retry(reply)) from None
        elif operations and "operation" in reply:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Job result operation is not in the discovered contract", _request_id(reply), _retry(reply))
        if expected is not None:
            # Validate the generated contract even for an older server whose
            # catalog has no descriptors, preserving the receipt's diagnostics.
            try:
                validate_operation_output(reply["output"], expected[1], expected[2])
            except AipError:
                raise AipError("CLIENT.PROTOCOL_ERROR", "Job result does not match the generated contract", _request_id(reply), _retry(reply)) from None
        return reply["output"]

    def wait(self, id: str, timeout: float = 30.0, interval: float = 0.2) -> JobRun:
        import math
        import time
        try:
            valid = (type(timeout) in (int, float) and type(interval) in (int, float)
                     and math.isfinite(timeout) and math.isfinite(interval) and timeout >= 0 and interval > 0)
        except OverflowError:
            valid = False
        if not valid:
            raise AipError("WIRE.BAD_VALUE", "Invalid job wait timing")
        generation = self._client._session_generation
        deadline = time.monotonic() + timeout
        while True:
            run = self._lookup_run("/jobs/status", id, generation)
            self._client._check_scope(generation)
            remaining = deadline - time.monotonic()
            if run.get("state", run.get("status")) not in ("QUEUED", "RUNNING", "CANCEL_REQUESTED") or remaining <= 0:
                return run
            # Very large finite intervals can exceed the platform sleep range.
            # Report overflow as the same stable validation error.
            try:
                time.sleep(min(interval, remaining))
            except OverflowError:
                raise AipError("WIRE.BAD_VALUE", "Invalid job wait timing") from None
            self._client._check_scope(generation)
            # Return the last observation if the polling budget has expired.
            # In particular, do not start another HTTP request after sleeping
            # until the deadline. An in-flight HTTP request still has its own
            # transport timeout.
            if time.monotonic() >= deadline:
                return run


_MAX_MANAGED_FILE_BYTES = 768 * 1024 - 1024


def _file_component(value: Any) -> bool:
    # Native JSON text only, matching the encoder and TypeScript primitive
    # strings. Avoid subclass length/equality/encoding or class spoof hooks.
    return type(value) is str and len(value) <= 128 and value not in (".", "..") and re.fullmatch(r"[A-Za-z0-9_.-]+", value) is not None


def _file_media_type(value: Any) -> bool:
    return type(value) is str and len(value) <= 127 and re.fullmatch(r"[A-Za-z0-9.+-]+/[A-Za-z0-9.+-]+", value) is not None


def _file_id(value: Any) -> bool:
    return (type(value) is str and bool(value) and "\x00" not in value
            and _unicode_scalar_text(value) and len(value.encode("utf-16-le")) <= 1024)


def _file_metadata(value: Any, reply: Any = None) -> dict[str, Any]:
    if (not isinstance(value, dict) or not _file_id(value.get("id"))
            or not _file_component(value.get("bucket")) or not _file_component(value.get("name"))
            or not _file_media_type(value.get("mediaType")) or type(value.get("size")) is not int
            or not 0 <= value["size"] <= _MAX_MANAGED_FILE_BYTES):
        raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid managed file metadata", _request_id(reply), _retry(reply))
    return value


class _Files:
    def __init__(self, client: Client):
        self._client = client

    def put(self, bucket: str, name: str, data: bytes, media_type: str) -> dict[str, Any]:
        if (not _file_component(bucket) or not _file_component(name) or not _file_media_type(media_type)
                or not issubclass(type(data), bytes) or bytes.__len__(data) > _MAX_MANAGED_FILE_BYTES):
            raise AipError("WIRE.BAD_VALUE", "Invalid managed file input")
        # Read the intrinsic immutable bytes, not a subclass's __len__,
        # __bytes__, __getitem__ or (Python 3.12+) __buffer__ callbacks.
        # Bound before copying; the same plain snapshot supplies the body
        # and the expected receipt size.
        snapshot = bytes.__getitem__(data, slice(None))
        body = {"bucket": bucket, "name": name, "mediaType": media_type, "base64": base64.b64encode(snapshot).decode("ascii")}
        reply = self._client._managed("/files/put", body)
        file = _file_metadata(reply.get("file"), reply)
        if (file["bucket"], file["name"], file["mediaType"], file["size"]) != (bucket, name, media_type, len(snapshot)):
            raise AipError("CLIENT.PROTOCOL_ERROR", "Managed file response does not match upload", _request_id(reply), _retry(reply))
        return file

    def get(self, id: str) -> bytes:
        if not _file_id(id):
            raise AipError("WIRE.BAD_VALUE", "Invalid managed file id")
        reply = self._client._managed_read("/files/get", {"id": id}, self._client._session_generation)
        file = _file_metadata(reply.get("file"), reply)
        encoded = reply.get("base64")
        if file["id"] != id or not isinstance(encoded, str) or len(encoded) > ((_MAX_MANAGED_FILE_BYTES + 2) // 3) * 4:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid managed file response", _request_id(reply), _retry(reply))
        try:
            data = base64.b64decode(encoded, validate=True)
        except (ValueError, TypeError):
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid managed file base64", _request_id(reply), _retry(reply)) from None
        if len(data) != file["size"] or base64.b64encode(data).decode("ascii") != encoded:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Managed file body does not match metadata", _request_id(reply), _retry(reply))
        return data

    def delete(self, id: str) -> bool:
        if not _file_id(id):
            raise AipError("WIRE.BAD_VALUE", "Invalid managed file id")
        reply = self._client._managed("/files/delete", {"id": id})
        if reply.get("deleted") is not True:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid managed file delete response", _request_id(reply), _retry(reply))
        return True


def _event_cursor(value: Any) -> bool:
    # Cursors are opaque strings. Measure UTF-16 units to match the TS SDK bound.
    return (isinstance(value, str) and _unicode_scalar_text(value)
            and len(value.encode("utf-16-le")) <= 2048)


_OAUTH_PROVIDER = re.compile(r"[A-Za-z0-9_-]{1,64}")
_OAUTH_STATE = re.compile(r"[A-Za-z0-9_-]{43}")
_OAUTH_CODE = re.compile(r"[\x21-\x7e]{1,2048}")


class _OAuth:
    """User OAuth (HTTP-06): the signed-in principal links its own account at a provider the operator configured.

    `begin` returns the provider page to open in the user's browser. The redirect URI belongs to the operator; the page that
    receives it calls `complete` with the `state` and `code` it was given, in the same signed-in session. Jobs of this principal
    then call integrations that name the provider with this user's token. No token reaches the client or the job."""

    def __init__(self, client: Client):
        self._client = client

    @staticmethod
    def _provider(provider: str) -> None:
        if not isinstance(provider, str) or _OAUTH_PROVIDER.fullmatch(provider) is None:
            raise AipError("WIRE.BAD_VALUE", "Invalid OAuth provider")

    def _post(self, path: str, body: dict[str, Any]) -> dict[str, Any]:
        return self._client._managed_read(path, body, self._client._session_generation)

    @staticmethod
    def _link(value: Any, response: dict[str, Any], provider: Optional[str] = None) -> dict[str, Any]:
        ok = (isinstance(value, dict) and set(value) == {"provider", "scopes", "expiresAt", "needsReauthorization"}
              and isinstance(value["provider"], str) and _OAUTH_PROVIDER.fullmatch(value["provider"]) is not None
              and (provider is None or value["provider"] == provider)
              and type(value["expiresAt"]) is int and abs(value["expiresAt"]) <= (1 << 53) - 1
              and type(value["needsReauthorization"]) is bool
              and isinstance(value["scopes"], list) and len(value["scopes"]) <= 32
              and all(isinstance(scope, str) and len(scope) <= 128 for scope in value["scopes"]))
        if not ok:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid OAuth link", _request_id(response), _retry(response))
        return cast(dict[str, Any], value)

    def begin(self, provider: str) -> dict[str, Any]:
        self._provider(provider)
        response = self._post("/oauth/begin", {"provider": provider})
        url, ttl = response.get("authorizeUrl"), response.get("expiresInSeconds")
        if (not isinstance(url, str) or re.fullmatch(r"https?://\S+", url) is None or len(url) > 4096
                or type(ttl) is not int or not 0 < ttl <= (1 << 53) - 1):
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid OAuth begin response", _request_id(response), _retry(response))
        return {"authorizeUrl": url, "expiresInSeconds": ttl}

    def complete(self, state: str, code: str) -> dict[str, Any]:
        if (not isinstance(state, str) or _OAUTH_STATE.fullmatch(state) is None
                or not isinstance(code, str) or _OAUTH_CODE.fullmatch(code) is None):
            raise AipError("WIRE.BAD_VALUE", "Invalid OAuth state or code")
        response = self._post("/oauth/complete", {"state": state, "code": code})
        return self._link(response.get("link"), response)

    def status(self, provider: str) -> Optional[dict[str, Any]]:
        self._provider(provider)
        response = self._post("/oauth/status", {"provider": provider})
        if "link" not in response:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid OAuth status", _request_id(response), _retry(response))
        link = response["link"]
        return None if link is None else self._link(link, response, provider)

    def unlink(self, provider: str) -> dict[str, Any]:
        self._provider(provider)
        response = self._post("/oauth/unlink", {"provider": provider})
        unlinked, revoked = response.get("unlinked"), response.get("revoked")
        if type(unlinked) is not bool or "revoked" not in response or (revoked is not None and type(revoked) is not bool):
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid OAuth unlink response", _request_id(response), _retry(response))
        return {"unlinked": unlinked, "revoked": revoked}


class _Events:
    def __init__(self, client: Client):
        self._client = client

    def read(self, stream: str, after: str = "0", limit: int = 100) -> dict[str, Any]:
        return self._read(stream, after, limit, self._client._session_generation)

    def _read(self, stream: str, after: str, limit: int, generation: int) -> dict[str, Any]:
        if (not isinstance(stream, str) or re.fullmatch(r"[A-Za-z][A-Za-z0-9_.-]{0,127}", stream) is None
                or not _event_cursor(after) or type(limit) is not int or not 1 <= limit <= 100):
            raise AipError("WIRE.BAD_VALUE", "Invalid event stream, cursor or limit")
        response = self._client._managed_read("/events/read", {"stream": stream, "after": after, "limit": limit}, generation)
        events, cursor = response.get("events"), response.get("cursor")
        if (not isinstance(events, list) or len(events) > limit or not _event_cursor(cursor)
                or any(not isinstance(event, dict) or not _event_cursor(event.get("cursor"))
                       or "payload" not in event for event in events)):
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid event page", _request_id(response), _retry(response))
        # Opaque tokens need no numeric ordering to detect a repeated event
        # or a page that returns to its starting/earlier cursor.
        seen = {after}
        for event in events:
            if event["cursor"] in seen:
                raise AipError("CLIENT.PROTOCOL_ERROR", "Duplicate event cursor", _request_id(response), _retry(response))
            seen.add(event["cursor"])
        if events and cursor in seen and cursor != events[-1]["cursor"]:
            raise AipError("CLIENT.PROTOCOL_ERROR", "Nonprogressing event page", _request_id(response), _retry(response))
        return {"events": events, "cursor": cursor}

    def head(self, stream: str) -> str:
        """Cursor of the newest event of the caller's own stream ("0" if none). After `WIRE.CURSOR_EXPIRED` read the head, then the
        application state, then resume after the head; events committed in between are replayed, so consume idempotently."""
        if not isinstance(stream, str) or re.fullmatch(r"[A-Za-z][A-Za-z0-9_.-]{0,127}", stream) is None:
            raise AipError("WIRE.BAD_VALUE", "Invalid event stream")
        response = self._client._managed_read("/events/head", {"stream": stream}, self._client._session_generation)
        cursor = response.get("cursor")
        if not _event_cursor(cursor):
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid event head", _request_id(response), _retry(response))
        return cast(str, cursor)

    def consume_websocket(self, stream: str, after: str, *, origin: str,
                          socket_factory: ReadWebSocketFactory, on_event: Callable[[dict[str, Any]], None],
                          reconnect: EventReconnectPolicy,
                          cancelled: Optional[Callable[[], bool]] = None) -> str:
        """Explicit synchronous event stream reconnect; not a query snapshot.

        Requires an injected WebSocket adapter with classified closure errors,
        a pinned contract and an explicit bounded reconnect policy. A callback
        must finish synchronously; an uncertain effect is never auto-replayed.
        Returns the last consumed cursor on cooperative cancellation; terminal
        EventResumeError carries last_cursor. Retention expiry is not reset.
        """
        from ._event_ws import consume
        return consume(self._client, stream, after, origin, socket_factory, on_event, reconnect, cancelled)

    def watch(self, stream: str, after: str = "0", interval: float = 1.0) -> Iterator[dict[str, Any]]:
        # Bind the session when the iterator is created, not on its first next().
        return self._watch(stream, after, interval, self._client._session_generation)

    def _watch(self, stream: str, after: str, interval: float, generation: int) -> Iterator[dict[str, Any]]:
        import time
        if type(interval) not in (int, float) or not 0.05 <= interval <= 30:
            raise AipError("WIRE.BAD_VALUE", "Invalid event polling interval")
        cursor = after
        failures = 0
        retryable = {"WIRE.DB_UNAVAILABLE", "WIRE.REQUEST_TIMEOUT", "WIRE.COMMIT_UNKNOWN", "WIRE.WORKER_BUSY",
                     "WIRE.INTERNAL", "CLIENT.OFFLINE", "CLIENT.NETWORK_ERROR", "CLIENT.SERVICE_UNAVAILABLE"}
        while generation == self._client._session_generation:
            try:
                page = self._read(stream, cursor, 100, generation)
            except (AipError, OSError) as error:
                if generation != self._client._session_generation:
                    return
                if isinstance(error, AipError) and (error.code not in retryable
                        or error.retry in ("never", "check-first", "reauthenticate")):
                    raise
                if failures >= 5:
                    raise
                failures += 1
                time.sleep(min(interval * 2 ** (failures - 1), 5))
                continue
            failures = 0
            if generation != self._client._session_generation:
                return
            for event in page["events"]:
                if generation != self._client._session_generation:
                    return
                yield event
            if generation != self._client._session_generation:
                return
            cursor = page["cursor"]
            if not page["events"]:
                time.sleep(interval)


def _generated_create(client: Client, resource: str, values: Mapping[str, Any], key: Optional[str],
                      identity: Literal["Id", "Uuid", "None"], wire: str) -> dict[str, Any]:
    """Internal opt-in binding helper: validate the declared created ID before settling the key."""
    if not isinstance(resource, str) or not resource:
        raise AipError("WIRE.BAD_REQUEST", "create에는 resource 이름이 필요함")
    if identity not in ("Id", "Uuid", "None") or wire not in ("decimal-string-v13", "safe-number-v13"):
        raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid generated create receipt descriptor")
    return client._apply({"atomic": [{"create": resource, "values": _generated_input_object(values)}]}, key, 2,
                         _GeneratedCreateReceiptExpectation(resource, identity, wire))


def _generated_upsert(client: Client, resource: str, values: Mapping[str, Any], update: Optional[Mapping[str, Any]],
                      key: Optional[str], identity: Literal["Id", "Uuid"], wire: str) -> dict[str, Any]:
    """Internal opt-in helper: keep the declared upsert receipt identity until settlement."""
    if not isinstance(resource, str) or not resource:
        raise AipError("WIRE.BAD_REQUEST", "upsert에는 resource 이름이 필요함")
    if identity not in ("Id", "Uuid") or wire not in ("decimal-string-v13", "safe-number-v13"):
        raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid generated upsert receipt descriptor")
    request: dict[str, Any] = {"upsert": resource, "values": _generated_input_object(values)}
    if update is not None:
        request["update"] = _generated_input_object(update)
    return client._apply(request, key, 2, _GeneratedUpsertReceiptExpectation(resource, identity, wire))


def _generated_write_extension(client: Client, name: str, input: Mapping[str, Any], key: Optional[str],
                               output: dict[str, Any], wire: str) -> dict[str, Any]:
    """Internal binding helper: retain validated typed receipt expectations until a definitive result."""
    if not isinstance(name, str) or not re.fullmatch(r"[A-Z][A-Za-z0-9]*\.[a-z][A-Za-z0-9]*", name):
        raise AipError("WIRE.BAD_REQUEST", "확장 이름은 Resource.name 형식이어야 함")
    # Capture the generated descriptor before authentication or transport can reenter caller code.
    expected = json.loads(_encode_request(output))
    if type(expected) is not dict:
        raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid generated write output descriptor")
    return client._apply({"extension": name, "input": input}, key, 2, (expected, wire))


def _generated_job_result(client: Client, id: str, operation: str, output: dict[str, Any], wire: str) -> Any:
    """Internal binding helper: validate the job identity and output before dropping receipt metadata."""
    return client.jobs._result(id, (operation, output, wire))


def connect(base_url: str, token: Optional[str], contract_fingerprint: Optional[str] = None, **options: Any) -> Client:
    """Pin `contract_fingerprint` (from `aip service gen` output or a reviewed deployment) to detect drift;
    without it the client adopts the fingerprint reported by `/capabilities`."""
    return Client(base_url, token, contract_fingerprint, **options)


_COMPATIBILITY_VERSION = "aip-operation-compatibility/1"


def _compatibility_canonical(value: Any) -> str:
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False, allow_nan=False)


class CompatibilityReadClient:
    """Fixed-credential, explicit read-only compatibility client; no writes,
    key migration, retries of pending writes, or default discovery fallback.
    Local descriptors and peer pins must come from trusted operator config.
    """

    def __init__(self, base_url: str, token: str, contract_fingerprint: str, id_wire: str,
                 operation_descriptors: dict[str, Any], *, server_fingerprint: str, server_facts_digest: str,
                 allowed_operations: list[str], timeout: float = 30.0, transport: Optional[Transport] = None):
        _check_token(token)
        if not isinstance(token, str):
            raise AipError("CLIENT.INVALID_TOKEN", "Compatibility reads require an authenticated token")
        if (not all(type(pin) is str and _FINGERPRINT.fullmatch(pin) for pin in (contract_fingerprint, server_fingerprint, server_facts_digest))
                or contract_fingerprint == server_fingerprint or id_wire not in ("decimal-string-v13", "safe-number-v13")):
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid compatibility selection")
        self._selected = contract_fingerprint
        self._wire = id_wire
        self._identity = {"version": _COMPATIBILITY_VERSION, "serverFingerprint": server_fingerprint,
                          "serverFactsDigest": server_facts_digest}
        local = json.loads(_encode_request(operation_descriptors))
        names = json.loads(_encode_request(allowed_operations))
        if (type(local) is not dict or type(names) is not list or not 1 <= len(names) <= 128
                or not all(type(name) is str and 0 < len(name) <= 128 for name in names) or len(set(names)) != len(names)):
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid compatibility allowlist")
        for name in names:
            descriptor = local.get(name)
            if (type(descriptor) is not dict or descriptor.get("lifetime") != "sync" or descriptor.get("effect") != "none"
                    or type(descriptor.get("input")) is not dict or type(descriptor.get("output")) is not dict):
                raise AipError("WIRE.NOT_EXPOSED", "Not a locally declared synchronous read operation")
        self._local = local
        self._allowed = frozenset(names)
        # Reuse the existing JSON, diagnostic, redirect and bounded transport
        # code; do not expose this internal client's mutable/write methods.
        self._client = Client(base_url, token, contract_fingerprint, timeout=timeout,
                              transport=transport)

    def _post(self, path: str, body: dict[str, Any]) -> dict[str, Any]:
        if path not in ("/capabilities", "/operation"):
            raise AipError("WIRE.NOT_EXPOSED", "Compatibility client only supports discovery and synchronous reads")
        reply = self._client._checked(self._client._post(path, body), expect_contract=True, fingerprint=self._selected)
        if (reply.get("idWire") != self._wire or type(reply.get("compatibility")) is not dict
                or _compatibility_canonical(reply["compatibility"]) != _compatibility_canonical(self._identity)):
            raise AipError("WIRE.CONTRACT_MISMATCH", "Explicit compatibility identity was not matched", _request_id(reply))
        return reply

    def discover(self) -> dict[str, Any]:
        reply = self._post("/capabilities", {"compatibility": _COMPATIBILITY_VERSION})
        operations = reply.get("operations")
        if (type(operations) is not dict or operations.keys() != self._allowed
                or any(_compatibility_canonical(descriptor) != _compatibility_canonical(self._local[name]) for name, descriptor in operations.items())):
            raise AipError("WIRE.CONTRACT_MISMATCH", "Compatibility operation catalog differs from explicit local allowlist", _request_id(reply))
        return copy.deepcopy(reply)

    def operation(self, name: str, input: Mapping[str, Any]) -> Any:
        if type(name) is not str or name not in self._allowed:
            raise AipError("WIRE.NOT_EXPOSED", "Operation is outside compatibility allowlist")
        snapshot = json.loads(_encode_request(input))
        descriptor = self._local[name]
        declared = descriptor["input"]
        if (type(snapshot) is not dict or snapshot.keys() != declared.keys()
                or not all(_operation_scalar(snapshot[field], kind, self._wire) for field, kind in declared.items())):
            raise AipError("WIRE.BAD_VALUE", "Operation input does not match the declared contract")
        self.discover()
        reply = self._post("/operation", {"operation": name, "input": snapshot})
        try:
            return validate_operation_output(reply.get("output"), descriptor["output"], self._wire)
        except AipError as error:
            raise AipError(error.code, str(error), _request_id(reply)) from error


def connect_compatibility_reads(base_url: str, token: str, contract_fingerprint: str, id_wire: str,
                                operation_descriptors: dict[str, Any], **options: Any) -> CompatibilityReadClient:
    """Opt in explicitly using the local generated/catalog descriptor and operator peer pins."""
    return CompatibilityReadClient(base_url, token, contract_fingerprint, id_wire, operation_descriptors, **options)


_COMPATIBILITY_VERSION_2 = "aip-operation-compatibility/2"


def _compat_actions(request: Any) -> Optional[list[str]]:
    """The action names an `/apply` or `/status` request carries (one per bundle step), as the server reads them."""
    def action(step: Any) -> Optional[str]:
        if type(step) is not dict:
            return None
        for key, suffix in (("apply", ""), ("extension", ""), ("create", ".$create"), ("compose", ".$compose"), ("upsert", ".$upsert")):
            if type(step.get(key)) is str:
                return cast(str, step[key]) + suffix
        return None
    if type(request) is not dict:
        return None
    if "atomic" in request:
        steps = request["atomic"]
        if type(steps) is not list or not 1 <= len(steps) <= 256:
            return None
        names = [action(step) for step in steps]
    else:
        names = [action(request)]
    return None if any(name is None for name in names) else cast(list[str], names)


class CompatibilityClient:
    """Explicit cross-version client (OPS-01, manifest version 2): the reads, writes and durable jobs an operator approved for the
    peer contract this process was built for. Every call is checked against the operator's lists before it is sent, the server's
    catalog must equal those lists, and every reply must echo the pin and name the approved peer. The caller supplies the idempotency
    key of a write or an enqueue and decides about retries; nothing here retries, migrates keys or falls back to the default client.
    """

    def __init__(self, base_url: str, token: str, contract_fingerprint: str, id_wire: str, operation_descriptors: dict[str, Any], *,
                 server_fingerprint: str, server_facts_digest: str, operations: Optional[list[str]] = None,
                 resource_reads: Optional[list[str]] = None, writes: Optional[list[str]] = None, jobs: Optional[list[str]] = None,
                 timeout: float = 30.0, transport: Optional[Transport] = None):
        _check_token(token)
        if not isinstance(token, str):
            raise AipError("CLIENT.INVALID_TOKEN", "Compatibility requires an authenticated token")
        if (not all(type(pin) is str and _FINGERPRINT.fullmatch(pin) for pin in (contract_fingerprint, server_fingerprint, server_facts_digest))
                or contract_fingerprint == server_fingerprint or id_wire not in ("decimal-string-v13", "safe-number-v13")):
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid compatibility selection")
        self._selected = contract_fingerprint
        self._wire = id_wire
        self._identity = {"version": _COMPATIBILITY_VERSION_2, "serverFingerprint": server_fingerprint,
                          "serverFactsDigest": server_facts_digest}
        local = json.loads(_encode_request(operation_descriptors))
        lists = []
        for names in (operations, resource_reads, writes, jobs):
            names = json.loads(_encode_request(names or []))
            if (type(names) is not list or len(names) > 128 or not all(type(name) is str and 0 < len(name) <= 128 for name in names)
                    or len(set(names)) != len(names)):
                raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid compatibility allowlist")
            lists.append(frozenset(names))
        self._operations, self._resource_reads, self._writes, self._jobs = lists
        if type(local) is not dict or not any(lists):
            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid compatibility allowlist")
        for name in self._operations:
            descriptor = local.get(name)
            if (type(descriptor) is not dict or descriptor.get("lifetime") != "sync" or descriptor.get("effect") != "none"
                    or type(descriptor.get("input")) is not dict or type(descriptor.get("output")) is not dict):
                raise AipError("WIRE.NOT_EXPOSED", "Not a locally declared synchronous read operation")
        for name in self._jobs:
            descriptor = local.get(name)
            if type(descriptor) is not dict or descriptor.get("lifetime") != "durable" or type(descriptor.get("input")) is not dict:
                raise AipError("WIRE.NOT_EXPOSED", "Not a locally declared durable job")
        self._local = local
        self._client = Client(base_url, token, contract_fingerprint, timeout=timeout, transport=transport)

    def _post(self, path: str, body: dict[str, Any]) -> dict[str, Any]:
        reply = self._client._checked(self._client._post(path, body), expect_contract=True, fingerprint=self._selected)
        if (reply.get("idWire") != self._wire or type(reply.get("compatibility")) is not dict
                or _compatibility_canonical(reply["compatibility"]) != _compatibility_canonical(self._identity)):
            raise AipError("WIRE.CONTRACT_MISMATCH", "Explicit compatibility identity was not matched", _request_id(reply))
        return reply

    def discover(self) -> dict[str, Any]:
        reply = self._post("/capabilities", {"compatibility": _COMPATIBILITY_VERSION_2})
        operations = reply.get("operations")
        expected = self._operations | self._jobs
        def same_names(value: Any, approved: frozenset[str]) -> bool:
            # The catalog is an exact set expressed as JSON names, not a bag.
            # Reject malformed entries before hashing so protocol failures retain AipError metadata.
            return (type(value) is list and len(value) == len(approved)
                    and all(type(name) is str for name in value) and frozenset(value) == approved)
        if (type(operations) is not dict or operations.keys() != expected
                or any(_compatibility_canonical(descriptor) != _compatibility_canonical(self._local[name]) for name, descriptor in operations.items())
                or any(not same_names(reply.get(key), approved)
                       for key, approved in (("resourceReads", self._resource_reads), ("writes", self._writes), ("jobs", self._jobs)))):
            raise AipError("WIRE.CONTRACT_MISMATCH", "Compatibility catalog differs from the explicit local allowlist", _request_id(reply))
        return copy.deepcopy(reply)

    def _input(self, name: str, input: Any) -> dict[str, Any]:
        snapshot = json.loads(_encode_request(input))
        declared = self._local[name]["input"]
        if (type(snapshot) is not dict or snapshot.keys() != declared.keys()
                or not all(_operation_scalar(snapshot[field], kind, self._wire) for field, kind in declared.items())):
            raise AipError("WIRE.BAD_VALUE", "Input does not match the declared contract")
        return snapshot

    def operation(self, name: str, input: Mapping[str, Any]) -> Any:
        if type(name) is not str or name not in self._operations:
            raise AipError("WIRE.NOT_EXPOSED", "Operation is outside compatibility allowlist")
        snapshot = self._input(name, input)
        self.discover()
        reply = self._post("/operation", {"operation": name, "input": snapshot})
        try:
            return validate_operation_output(reply.get("output"), self._local[name]["output"], self._wire)
        except AipError as error:
            raise AipError(error.code, str(error), _request_id(reply)) from error

    def read(self, query: Mapping[str, Any]) -> dict[str, Any]:
        snapshot = json.loads(_encode_request(query))
        name = snapshot.get("aggregate") or snapshot.get("read") if type(snapshot) is dict else None
        if type(name) is not str or name not in self._resource_reads:
            raise AipError("WIRE.NOT_EXPOSED", "Read is outside compatibility allowlist")
        self.discover()
        return self._post("/read", {"query": snapshot})

    def _write(self, path: str, key: str, request: Mapping[str, Any]) -> dict[str, Any]:
        snapshot = json.loads(_encode_request(request))
        names = _compat_actions(snapshot)
        if names is None or any(name not in self._writes for name in names):
            raise AipError("WIRE.NOT_EXPOSED", "Write is outside compatibility allowlist")
        if type(key) is not str or not key:
            raise AipError("WIRE.BAD_REQUEST", "A write needs the caller's idempotency key")
        self.discover()
        return self._post(path, {"key": key, "request": snapshot})

    def apply(self, key: str, request: Mapping[str, Any]) -> dict[str, Any]:
        return self._write("/apply", key, request)

    def status(self, key: str, request: Mapping[str, Any]) -> dict[str, Any]:
        return self._write("/status", key, request)

    def enqueue(self, name: str, input: Mapping[str, Any], key: str, delay_ms: int = 0) -> dict[str, Any]:
        if type(name) is not str or name not in self._jobs:
            raise AipError("WIRE.NOT_EXPOSED", "Job is outside compatibility allowlist")
        if type(key) is not str or not key or type(delay_ms) is not int:
            raise AipError("WIRE.BAD_REQUEST", "An enqueue needs the caller's idempotency key")
        snapshot = self._input(name, input)
        self.discover()
        return self._post("/jobs/enqueue", {"operation": name, "input": snapshot, "key": key, "delayMs": delay_ms})

    def _job(self, path: str, id: Any) -> dict[str, Any]:
        if not self._jobs:
            raise AipError("WIRE.NOT_EXPOSED", "No job is approved by the compatibility allowlist")
        self.discover()
        return self._post(path, {"id": id})

    def job_status(self, id: Any) -> dict[str, Any]:
        return self._job("/jobs/status", id)

    def job_result(self, id: Any) -> dict[str, Any]:
        return self._job("/jobs/result", id)

    def job_cancel(self, id: Any) -> dict[str, Any]:
        return self._job("/jobs/cancel", id)


def connect_compatibility(base_url: str, token: str, contract_fingerprint: str, id_wire: str,
                          operation_descriptors: dict[str, Any], **options: Any) -> CompatibilityClient:
    """Opt in explicitly using the local generated descriptors and the operator's version 2 manifest lists."""
    return CompatibilityClient(base_url, token, contract_fingerprint, id_wire, operation_descriptors, **options)


# Imported last: the stream module reads the helpers above.
from ._operation_stream import AsyncOperationStream, OperationStream  # noqa: E402


from ._infrastructure import _Messages, _Objects, _Rag  # noqa: E402  (needs the names defined above)
from ._accounts import Accounts, AccountError, MemoryCookieStore, RefreshCookie, RefreshCookieStore, create_accounts  # noqa: E402
