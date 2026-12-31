"""Managed object-storage, message-queue and RAG helpers (OPS-06: parity with the TypeScript `objects`, `messages` and `rag`).

Same routes, bodies, bounds and response checks as `spikes/spike-v6-transport/client/{infrastructure,rag}.ts`; results keep the
TypeScript key names (camelCase) so one fixture decodes the same way in both SDKs. Every call goes through `Client._managed`,
which signs the request, checks the pinned contract fingerprint and raises `AipError` for a server refusal.
"""
from __future__ import annotations

import json
import re
from typing import Any, Optional, cast
from urllib.parse import urlsplit

from . import AipError, _encode_request, _request_id, _retry, _unicode_scalar_text

_UUID = re.compile(r"^[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$", re.I)
_QUEUE = re.compile(r"^[A-Za-z0-9_.-]{1,128}$")
_CONTENT_TYPE = re.compile(r"^[A-Za-z0-9.+-]+/[A-Za-z0-9.+-]+$")
_CORPUS = re.compile(r"^[A-Za-z_][A-Za-z0-9_.-]*$")
_HEADER_NAME = re.compile(r"^[!#$%&'*+.^_`|~0-9A-Za-z-]{1,128}$")
_CONTROL = re.compile(r"[\x00-\x1f\x7f-\x9f\ud800-\udfff]")
_FORBIDDEN_SIGNED_HEADERS = {"authorization", "proxy-authorization", "cookie"}
_MESSAGE_STATES = {"READY", "CLAIMED", "ACKED", "DEAD"}
_MAX_OBJECT_BYTES = 5 * 1024 * 1024 * 1024
_MAX_PAYLOAD_BYTES = 512 << 10
_MAX_DLQ_ITEMS = 50
_MAX_DLQ_PAGE_BYTES = 1 << 20
_MAX_UPLOAD_ID = 2048
_MAX_CHUNK_SCALARS = 2048
_MAX_CORPUS_CHUNKS = 100_000


def _bad() -> AipError:
    return AipError("WIRE.BAD_VALUE", "인프라 요청 값이 잘못되었습니다")


def _protocol(reply: Any = None) -> AipError:
    return AipError("CLIENT.PROTOCOL_ERROR", "인프라 응답 형식이 잘못되었습니다", _request_id(reply), _retry(reply))


def _int(value: Any, low: int, high: int) -> bool:
    return type(value) is int and low <= value <= high


def _text(value: Any, maximum: int, allow_empty: bool = False) -> bool:
    return (isinstance(value, str) and _unicode_scalar_text(value) and len(value.encode("utf-8")) <= maximum
            and (allow_empty or len(value) > 0) and _CONTROL.search(value) is None)


def _uuid(value: Any) -> bool:
    return isinstance(value, str) and _UUID.fullmatch(value) is not None


def _content_type(value: Any) -> bool:
    return isinstance(value, str) and len(value) <= 127 and _CONTENT_TYPE.fullmatch(value) is not None


def _json_snapshot(value: Any, receipt: bool = False, reply: Any = None) -> Any:
    try:
        encoded = _encode_request(value)
        if len(encoded) > _MAX_PAYLOAD_BYTES:
            raise ValueError("too large")
        return json.loads(encoded)
    except (AipError, ValueError, RecursionError):
        raise (_protocol(reply) if receipt else _bad()) from None


def _object_url(value: Any, reply: Any) -> str:
    if (not isinstance(value, str) or not _unicode_scalar_text(value) or len(value.encode("utf-16-le")) // 2 > 8192
            or re.search(r"[\x00-\x20\x7f-\x9f]", value)):
        raise _protocol(reply)
    # Preserve the signed URL bytes; never repair a malformed authority or fragment.
    if "\\" in value or "#" in value or value.startswith("//"):
        raise _protocol(reply)
    if value.startswith("/"):
        return value
    if value[:8].lower() != "https://":
        raise _protocol(reply)
    authority = re.split(r"[/?#]", value[8:], maxsplit=1)[0]
    if not authority or "@" in authority or re.search(r"[<>^|]", authority):
        raise _protocol(reply)
    try:
        parsed = urlsplit(value)
        if parsed.scheme != "https" or not parsed.hostname:
            raise ValueError("missing HTTPS host")
        # Accessing port validates its syntax and range.
        _ = parsed.port
    except ValueError:
        raise _protocol(reply) from None
    return value


def _signed_headers(value: Any, reply: Any) -> dict[str, Any]:
    if not isinstance(value, dict) or len(value) > 32:
        raise _protocol(reply)
    headers: dict[str, Any] = {}
    for name, header in value.items():
        if (not isinstance(name, str) or not _HEADER_NAME.fullmatch(name) or not isinstance(header, str)
                or not _unicode_scalar_text(header) or len(header.encode("utf-16-le")) // 2 > 4096
                or re.search(r"[\r\n\x00]", header)):
            raise _protocol(reply)
        lower = name.lower()
        if lower in _FORBIDDEN_SIGNED_HEADERS or lower in headers or lower == "__proto__":
            raise _protocol(reply)
        headers[lower] = header
    return headers


class _Objects:
    """Signed object-storage uploads and downloads (`client.objects`)."""

    def __init__(self, client: Any):
        self._client = client

    def sign(self, method: str, size: Optional[int] = None, content_type: Optional[str] = None, id: Optional[str] = None) -> dict[str, Any]:
        if method not in ("PUT", "GET", "HEAD", "DELETE"):
            raise _bad()
        if method == "PUT":
            if not _int(size, 0, _MAX_OBJECT_BYTES) or not _content_type(content_type) or (id is not None and not _uuid(id)):
                raise _bad()
        elif not _uuid(id) or size is not None or content_type is not None:
            raise _bad()
        body: dict[str, Any] = {"method": method}
        if size is not None:
            body["size"] = size
        if content_type is not None:
            body["contentType"] = content_type
        if id is not None:
            body["id"] = id.lower()
        # GET/HEAD issue a read capability, not an object reservation or deletion.
        # Do not deliver an old observation to a renewed client session.
        if method in ("GET", "HEAD"):
            reply = self._client._managed_read("/objects/sign", body, self._client._session_generation)
        else:
            reply = self._client._managed("/objects/sign", body)
        rid = reply.get("id")
        if (not _uuid(rid) or rid.lower() != body.get("id", rid.lower()) or reply.get("method") != method
                or not _int(reply.get("expiresIn"), 1, 604800)):
            raise _protocol(reply)
        url = _object_url(reply.get("url"), reply)
        headers = _signed_headers(reply["headers"], reply) if "headers" in reply else {}
        if method == "PUT" and (headers.get("content-length") != str(size) or headers.get("content-type") != content_type):
            raise _protocol(reply)
        return {"id": rid.lower(), "method": method, "url": url, "headers": headers, "expiresIn": reply["expiresIn"]}

    def confirm(self, id: str) -> dict[str, Any]:
        if not _uuid(id):
            raise _bad()
        reply = self._client._managed("/objects/confirm", {"id": id.lower()})
        if reply.get("id") != id.lower() or not _int(reply.get("size"), 0, (1 << 53) - 1):
            raise _protocol(reply)
        return {"id": id.lower(), "size": reply["size"]}

    def multipart_start(self, content_type: str) -> dict[str, Any]:
        if not _content_type(content_type):
            raise _bad()
        reply = self._client._managed("/objects/multipart/start", {"contentType": content_type})
        if not _uuid(reply.get("id")) or not _text(reply.get("uploadId"), _MAX_UPLOAD_ID):
            raise _protocol(reply)
        return {"id": reply["id"].lower(), "uploadId": reply["uploadId"]}

    def part(self, id: str, upload_id: str, part_number: int, size: int) -> dict[str, Any]:
        if (not _uuid(id) or not _text(upload_id, _MAX_UPLOAD_ID) or not _int(part_number, 1, 10_000)
                or not _int(size, 1, _MAX_OBJECT_BYTES)):
            raise _bad()
        body = {"id": id.lower(), "uploadId": upload_id, "partNumber": part_number, "size": size}
        reply = self._client._managed("/objects/multipart/part", body)
        reply_part_number = reply.get("partNumber")
        if (not _uuid(reply.get("id")) or reply["id"].lower() != body["id"]
                or type(reply_part_number) not in (int, float) or reply_part_number != part_number
                or reply.get("method") != "PUT"):
            raise _protocol(reply)
        url = _object_url(reply.get("url"), reply)
        headers = _signed_headers(reply["headers"], reply) if "headers" in reply else {}
        if headers.get("content-length") != str(size) or not _int(reply.get("expiresIn"), 1, 604800):
            raise _protocol(reply)
        return {**body, "method": "PUT", "url": url, "headers": headers, "expiresIn": reply["expiresIn"]}

    def complete(self, id: str, upload_id: str, parts: list[Any]) -> dict[str, Any]:
        if not _uuid(id) or not _text(upload_id, _MAX_UPLOAD_ID):
            raise _bad()
        if type(parts) is not list or not 1 <= len(parts) <= 10_000:
            raise _bad()
        wire_parts = []
        previous = 0
        for part in parts:
            if type(part) is not dict or not _int(part.get("number"), previous + 1, 10_000) or not _text(part.get("etag"), 256):
                raise _bad()
            previous = part["number"]
            wire_parts.append({"number": part["number"], "etag": part["etag"]})
        body = {"id": id.lower(), "uploadId": upload_id, "parts": wire_parts}
        reply = self._client._managed("/objects/multipart/complete", body)
        if not _uuid(reply.get("id")) or reply["id"].lower() != body["id"] or reply.get("completed") is not True:
            raise _protocol(reply)
        return {"id": body["id"], "completed": True}

    def abort(self, id: str, upload_id: str) -> dict[str, Any]:
        if not _uuid(id) or not _text(upload_id, _MAX_UPLOAD_ID):
            raise _bad()
        body = {"id": id.lower(), "uploadId": upload_id}
        reply = self._client._managed("/objects/multipart/abort", body)
        if not _uuid(reply.get("id")) or reply["id"].lower() != body["id"]:
            raise _protocol(reply)
        return {"id": body["id"], "aborted": True}


def _queue(value: Any) -> str:
    if not isinstance(value, str) or not _QUEUE.fullmatch(value):
        raise _bad()
    return value


def _lease_wire(value: Any, queue: str, reply: Any = None, from_input: bool = False) -> dict[str, Any]:
    fail = _bad if from_input else (lambda: _protocol(reply))
    if (type(value) is not dict or not _uuid(value.get("id")) or not _text(value.get("owner"), 512) or value.get("queue") != queue
            or not _int(value.get("deliveries"), 1, 100) or not _int(value.get("max_deliveries"), 1, 100)
            or value["deliveries"] > value["max_deliveries"] or not _int(value.get("epoch"), 1, (1 << 53) - 1)
            or not _uuid(value.get("token")) or not _text(value.get("worker"), 256) or not _text(value.get("lease_until"), 64)
            or "payload" not in value):
        raise fail()
    return {**value, "payload": _json_snapshot(value["payload"], not from_input, reply), "id": value["id"].lower(),
            "token": value["token"].lower()}


def _lease_public(wire: dict[str, Any]) -> dict[str, Any]:
    return {"id": wire["id"], "owner": wire["owner"], "queue": wire["queue"], "payload": wire["payload"],
            "deliveries": wire["deliveries"], "maxDeliveries": wire["max_deliveries"], "epoch": wire["epoch"],
            "token": wire["token"], "worker": wire["worker"], "leaseUntil": wire["lease_until"]}


def _lease_to_wire(lease: Any, queue: str) -> dict[str, Any]:
    if type(lease) is not dict or "payload" not in lease:
        raise _bad()
    candidate = {"id": lease.get("id"), "owner": lease.get("owner"), "queue": lease.get("queue"), "payload": lease["payload"],
                 "deliveries": lease.get("deliveries"), "max_deliveries": lease.get("maxDeliveries"), "epoch": lease.get("epoch"),
                 "token": lease.get("token"), "worker": lease.get("worker"), "lease_until": lease.get("leaseUntil")}
    return _lease_wire(candidate, queue, from_input=True)


def _message(value: Any, queue: str, reply: Any) -> dict[str, Any]:
    if (type(value) is not dict or not _uuid(value.get("id")) or not _text(value.get("owner"), 512) or value.get("queue") != queue
            or not isinstance(value.get("state"), str) or value["state"] not in _MESSAGE_STATES
            or not _int(value.get("deliveries"), 0, 100)
            or not _int(value.get("max_deliveries"), 1, 100) or value["deliveries"] > value["max_deliveries"]
            or "payload" not in value or "last_error" not in value
            or not (value["last_error"] is None or _text(value["last_error"], 512))):
        raise _protocol(reply)
    return {"id": value["id"].lower(), "owner": value["owner"], "queue": queue,
            "payload": _json_snapshot(value["payload"], True, reply), "state": value["state"],
            "deliveries": value["deliveries"], "maxDeliveries": value["max_deliveries"], "lastError": value["last_error"]}


def _dead_letter(value: Any, queue: str, reply: Any) -> dict[str, Any]:
    if (type(value) is not dict or not _uuid(value.get("id")) or not _text(value.get("owner"), 512) or value.get("queue") != queue
            or not _int(value.get("deliveries"), 1, (1 << 53) - 1) or not _int(value.get("max_deliveries"), 1, 100)
            or "payload" not in value or "last_error" not in value
            or not (value["last_error"] is None or _text(value["last_error"], 512)) or not _text(value.get("created_at"), 64)):
        raise _protocol(reply)
    return {"id": value["id"].lower(), "owner": value["owner"], "queue": queue,
            "payload": _json_snapshot(value["payload"], True, reply), "deliveries": value["deliveries"],
            "maxDeliveries": value["max_deliveries"], "lastError": value["last_error"], "createdAt": value["created_at"]}


class _Messages:
    """At-least-once message queues with leases, a dead-letter list and redrive (`client.messages`)."""

    def __init__(self, client: Any):
        self._client = client

    def enqueue(self, queue: str, key: str, payload: Any, delay_ms: Optional[int] = None, ttl_ms: Optional[int] = None,
                max_deliveries: Optional[int] = None) -> dict[str, Any]:
        _queue(queue)
        if (not _text(key, 256) or (delay_ms is not None and not _int(delay_ms, 0, 86_400_000))
                or (ttl_ms is not None and not _int(ttl_ms, 1, 86_400_000))
                or (max_deliveries is not None and not _int(max_deliveries, 1, 100))):
            raise _bad()
        body: dict[str, Any] = {"queue": queue, "key": key, "payload": _json_snapshot(payload)}
        for name, value in (("delayMs", delay_ms), ("ttlMs", ttl_ms), ("maxDeliveries", max_deliveries)):
            if value is not None:
                body[name] = value
        reply = self._client._managed("/messages/enqueue", body)
        return _message(reply.get("message"), queue, reply)

    def claim(self, queue: str, worker: str, lease_ms: Optional[int] = None) -> Optional[dict[str, Any]]:
        _queue(queue)
        if not _text(worker, 256) or (lease_ms is not None and not _int(lease_ms, 100, 300_000)):
            raise _bad()
        body: dict[str, Any] = {"queue": queue, "worker": worker}
        if lease_ms is not None:
            body["leaseMs"] = lease_ms
        reply = self._client._managed("/messages/claim", body)
        # An empty queue is a present JSON null, not an incomplete receipt.
        if "lease" not in reply:
            raise _protocol(reply)
        if reply["lease"] is None:
            return None
        lease = _lease_wire(reply["lease"], queue, reply)
        if lease["worker"] != worker:
            raise _protocol(reply)
        return _lease_public(lease)

    def ack(self, queue: str, lease: dict[str, Any]) -> bool:
        _queue(queue)
        wire = _lease_to_wire(lease, queue)
        reply = self._client._managed("/messages/ack", {"queue": queue, "lease": wire})
        if type(reply.get("acknowledged")) is not bool:
            raise _protocol(reply)
        return cast(bool, reply["acknowledged"])

    def nack(self, queue: str, lease: dict[str, Any], error: Optional[str] = None) -> bool:
        _queue(queue)
        if error is not None and not _text(error, 512):
            raise _bad()
        body: dict[str, Any] = {"queue": queue, "lease": _lease_to_wire(lease, queue)}
        if error is not None:
            body["error"] = error
        reply = self._client._managed("/messages/nack", body)
        if type(reply.get("released")) is not bool:
            raise _protocol(reply)
        return cast(bool, reply["released"])

    def dead(self, queue: str, limit: int = _MAX_DLQ_ITEMS, cursor: Optional[str] = None) -> dict[str, Any]:
        _queue(queue)
        if not _int(limit, 1, _MAX_DLQ_ITEMS) or (cursor is not None and not _uuid(cursor)):
            raise _bad()
        body: dict[str, Any] = {"queue": queue, "limit": limit}
        if cursor is not None:
            body["after"] = cursor.lower()
        reply = self._client._managed_read("/messages/dead", body, self._client._session_generation)
        items = reply.get("items")
        # A missing cursor must not silently terminate dead-letter traversal.
        if "next_cursor" not in reply:
            raise _protocol(reply)
        next_cursor = reply["next_cursor"]
        if not isinstance(items, list) or len(items) > limit or not (next_cursor is None or _uuid(next_cursor)):
            raise _protocol(reply)
        normalized = [_dead_letter(item, queue, reply) for item in items]
        previous = body.get("after", "")
        for item in normalized:
            if item["id"] <= previous:
                raise _protocol(reply)
            previous = item["id"]
        if next_cursor is not None and (not normalized or next_cursor.lower() != previous):
            raise _protocol(reply)
        if len(json.dumps(normalized, ensure_ascii=False, separators=(",", ":")).encode("utf-8")) > _MAX_DLQ_PAGE_BYTES:
            raise _protocol(reply)
        return {"items": normalized, "nextCursor": None if next_cursor is None else next_cursor.lower()}

    def redrive(self, queue: str, id: str, max_deliveries: Optional[int] = None) -> bool:
        _queue(queue)
        if not _uuid(id) or (max_deliveries is not None and not _int(max_deliveries, 1, 100)):
            raise _bad()
        body: dict[str, Any] = {"queue": queue, "id": id.lower()}
        if max_deliveries is not None:
            body["maxDeliveries"] = max_deliveries
        reply = self._client._managed("/messages/redrive", body)
        if type(reply.get("redriven")) is not bool:
            raise _protocol(reply)
        return cast(bool, reply["redriven"])


def _rag_text(value: Any, maximum: int) -> bool:
    return (isinstance(value, str) and 0 < len(value) and "\0" not in value and _unicode_scalar_text(value)
            and len(value.encode("utf-8")) <= maximum)


def _rag_nonblank(value: str) -> bool:
    # Match Rust str::trim (Unicode White_Space), not Python str.strip's extra C0 separators.
    return re.search(r"[^\x09-\x0d\x20\x85\xa0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]", value) is not None


def _rag_options(top_k: Optional[int], min_score: Optional[float]) -> dict[str, Any]:
    if top_k is not None and not _int(top_k, 1, 100):
        raise _bad()
    if min_score is not None and (type(min_score) not in (int, float) or isinstance(min_score, bool)
                                  or not -1 <= min_score <= 1):
        raise _bad()
    options: dict[str, Any] = {}
    if top_k is not None:
        options["topK"] = top_k
    if min_score is not None:
        options["minScore"] = min_score
    return options


def _citation(value: Any, reply: Any) -> dict[str, Any]:
    if (type(value) is not dict or not _rag_text(value.get("sourceId"), 256) or not _rag_text(value.get("documentId"), 256)
            or not _rag_text(value.get("source"), 2048) or not _int(value.get("chunkIndex"), 0, _MAX_CORPUS_CHUNKS - 1)):
        raise _protocol(reply)
    return {"sourceId": value["sourceId"], "documentId": value["documentId"], "chunkIndex": value["chunkIndex"],
            "source": value["source"]}


def _citations(values: list[Any], reply: Any) -> list[Any]:
    seen: dict[str, Any] = {}
    out = []
    for index, value in enumerate(values):
        item = _citation(value, reply)
        if item["sourceId"] != f"S{index + 1}":
            raise _protocol(reply)
        chunks = seen.setdefault(item["documentId"], set())
        if item["chunkIndex"] in chunks:
            raise _protocol(reply)
        chunks.add(item["chunkIndex"])
        out.append(item)
    return out


def _f32(value: float) -> float:
    import struct
    return cast(float, struct.unpack("f", struct.pack("f", value))[0])


class _Rag:
    """Retrieval over the server's configured corpora (`client.rag`)."""

    def __init__(self, client: Any):
        self._client = client

    def _call(self, path: str, body: dict[str, Any]) -> dict[str, Any]:
        corpus = body["corpus"]
        if not isinstance(corpus, str) or len(corpus) > 128 or not _CORPUS.fullmatch(corpus):
            raise _bad()
        # Search/answer observe data; index/delete may commit durable changes.
        # Reuse the existing read scope fence, not a new automatic retry policy.
        if path in ("/rag/search", "/rag/answer"):
            return cast(dict[str, Any], self._client._managed_read(path, body, self._client._session_generation))
        return cast(dict[str, Any], self._client._managed(path, body))

    def search(self, corpus: str, query: str, top_k: Optional[int] = None, min_score: Optional[float] = None) -> list[Any]:
        if not _rag_text(query, 8192) or not _rag_nonblank(query):
            raise _bad()
        options = _rag_options(top_k, min_score)
        reply = self._call("/rag/search", {"corpus": corpus, "query": query, **options})
        hits = reply.get("hits")
        if not isinstance(hits, list) or len(hits) > (top_k or 5):
            raise _protocol(reply)
        previous = float("inf")
        for hit in hits:
            score: Any = hit.get("score") if type(hit) is dict else None
            if (type(hit) is not dict or not _rag_text(hit.get("text"), 8192) or len(hit["text"]) > _MAX_CHUNK_SCALARS
                    or type(score) not in (int, float) or isinstance(score, bool) or abs(score) > 1
                    or _f32(score) > _f32(previous) or (min_score is not None and _f32(score) < _f32(min_score))):
                raise _protocol(reply)
            previous = score
        checked = _citations([hit.get("citation") for hit in hits], reply)
        return [{"text": hit["text"], "score": hit["score"], "citation": checked[i]} for i, hit in enumerate(hits)]

    def answer(self, corpus: str, question: str, top_k: Optional[int] = None, min_score: Optional[float] = None) -> dict[str, Any]:
        if not _rag_text(question, 8192) or not _rag_nonblank(question):
            raise _bad()
        options = _rag_options(top_k, min_score)
        reply = self._call("/rag/answer", {"corpus": corpus, "question": question, **options})
        citations = reply.get("citations")
        if not _rag_text(reply.get("answer"), 1 << 20) or not isinstance(citations, list) or len(citations) > (top_k or 5):
            raise _protocol(reply)
        return {"answer": reply["answer"], "citations": _citations(citations, reply)}

    def index(self, corpus: str, document_id: str, source: str, content: str) -> int:
        if (not _rag_text(document_id, 256) or not _rag_text(source, 2048) or not _rag_text(content, 900 * 1024)
                or not _rag_nonblank(content)):
            raise _bad()
        reply = self._call("/rag/index", {"corpus": corpus, "documentId": document_id, "source": source, "text": content})
        if not _int(reply.get("chunks"), 1, _MAX_CORPUS_CHUNKS):
            raise _protocol(reply)
        return cast(int, reply["chunks"])

    def delete(self, corpus: str, document_id: str) -> int:
        if not _rag_text(document_id, 256):
            raise _bad()
        reply = self._call("/rag/delete", {"corpus": corpus, "documentId": document_id})
        if not _int(reply.get("deleted"), 0, _MAX_CORPUS_CHUNKS):
            raise _protocol(reply)
        return cast(int, reply["deleted"])
