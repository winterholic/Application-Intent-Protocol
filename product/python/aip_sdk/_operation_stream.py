"""Client side of `POST /operation/stream`: typed chunks from one `operation stream`, then a terminal frame (stdlib only).

Wire: `event: chunk` frames `{"seq":n,"chunk":{...}}`, then exactly one `event: done` `{"ok":true,"output":{...},"chunks":N,
"contractFingerprint":...}` or `event: error` `{"ok":false,"code":...}`. A response that ends without a terminal frame is
`CLIENT.STREAM_TRUNCATED`: the chunks received are never a complete result unless the terminal `done` frame arrived.
"""
from __future__ import annotations

import asyncio
import copy
import http.client
import socket
import urllib.error
import urllib.request
from typing import Any, Generator, Generic, Iterator, Optional, TypeVar, cast

from . import (
    AipError, SDK_IDENTITY, _Body, _OPENER, _check_url, _encode_request, _reply_request_id, _retry,
    extension_rejection, validate_operation_output,
)
from ._read_sse import _Cancelled, _frames, _parse_json, _refusal


ChunkT = TypeVar("ChunkT")
OutputT = TypeVar("OutputT")


class OperationStream(Generic[ChunkT, OutputT]):
    """One streaming call. Iterate it for the validated chunks (dicts); read `result` for the validated terminal output.

    * The request is sent when iteration starts; the stream is its own iterator and cannot be restarted.
    * `result` is the output of the terminal `done` frame. It is available only after the iteration ended normally; before that it raises
      `CLIENT.STREAM_UNFINISHED`. A terminal error, a truncated stream or a closed stream never produces a result.
    * `close()` (or leaving a `with` block, or garbage collecting a half-read iterator) closes the connection, which cancels the operation on the server.
    """

    def __init__(self, client: Any, name: str, snapshot: dict[str, Any], descriptor: dict[str, Any], generation: int):
        self._client = client
        self._name = name
        self._snapshot = snapshot
        # The request was admitted against this contract when stream() was
        # called. Rediscovery before iteration must not retarget it silently.
        self._descriptor = copy.deepcopy(descriptor)
        self._fingerprint = client.contract_fingerprint
        self._wire = client._id_wire
        self._generation = generation
        self._token = client._token
        self._response: Any = None
        self._closed = False
        self._started = False
        self._output: Optional[dict[str, Any]] = None
        self._chunks = 0
        self._iterator: Optional[Generator[ChunkT, None, None]] = None

    # -- public -------------------------------------------------------------------------------
    def __iter__(self) -> "OperationStream[ChunkT, OutputT]":
        # Like a generator, the stream is its own iterator: it cannot be restarted or rewound.
        if not self._started:
            self._started = True
            self._iterator = self._run()
        return self

    def __next__(self) -> ChunkT:
        if self._iterator is None:
            iter(self)
        assert self._iterator is not None
        return next(self._iterator)

    def __enter__(self) -> "OperationStream[ChunkT, OutputT]":
        return self

    def __exit__(self, *exc: object) -> None:
        self.close()

    def close(self) -> None:
        """Stop the stream. Safe to call from another thread: a blocked read ends and the server cancels the operation."""
        self._closed = True
        response = self._response
        if response is not None:
            # Closing a socket does not wake a thread blocked in recv on it; shutting it down does. The attribute path is
            # http.client's own layout, so a failure here falls back to a plain close.
            try:
                response.fp.raw._sock.shutdown(socket.SHUT_RDWR)
            except Exception:
                pass
            try:
                response.close()
            except Exception:
                pass
        if self._iterator is not None:
            try:
                self._iterator.close()
            except ValueError:
                # The generator is running in another thread; its guard sees `_closed` and stops.
                pass

    @property
    def result(self) -> OutputT:
        if self._output is None:
            raise AipError("CLIENT.STREAM_UNFINISHED", "operation stream이 아직 정상 종료되지 않음")
        return copy.deepcopy(self._output)  # type: ignore[return-value]

    @property
    def chunk_count(self) -> int:
        return self._chunks

    # -- wire ---------------------------------------------------------------------------------
    def _run(self) -> Generator[ChunkT, None, None]:
        client = self._client
        fingerprint = self._fingerprint
        descriptor = self._descriptor
        wire = self._wire
        max_chunks = descriptor["maxChunks"]
        request_id: Optional[str] = None

        def guard() -> None:
            if self._closed:
                raise _Cancelled()
            client._check_scope(self._generation)
            if client.contract_fingerprint != fingerprint or client._id_wire != wire:
                raise AipError("WIRE.CONTRACT_MISMATCH", "operation stream contract changed")

        try:
            guard()
            url = client._base + "/operation/stream"
            _check_url(url)
            headers = {"content-type": "application/json", "accept": "text/event-stream",
                       "x-aip-contract": fingerprint, "x-aip-sdk": SDK_IDENTITY}
            if self._token is not None:
                headers["authorization"] = "Bearer " + self._token
            request = urllib.request.Request(url, data=_encode_request({"operation": self._name, "input": self._snapshot}),
                                             headers=headers, method="POST")
            try:
                response = _OPENER.open(request, timeout=client._timeout)
            except urllib.error.HTTPError as error:
                with error:
                    guard()
                    request_id = _reply_request_id(error.headers)
                    if 300 <= error.code < 400:
                        raise AipError("CLIENT.PROTOCOL_ERROR", "Service redirect refused", request_id)
                    _refusal(error, request_id, guard)
            self._response = response
            with response:
                guard()
                request_id = _reply_request_id(response.headers)
                media = (response.headers.get("content-type") or "").split(";", 1)[0].strip().lower()
                encoding = (response.headers.get("content-encoding") or "identity").strip().lower()
                if response.status == 200 and encoding == "identity" and (media == "application/json" or media.endswith("+json")):
                    # Everything refused before the stream starts is an ordinary JSON failure.
                    _refusal(response, request_id, guard)
                if response.status != 200 or media != "text/event-stream" or encoding != "identity":
                    raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid operation stream response", request_id)
                terminal: Optional[dict[str, Any]] = None
                for event, _event_id, payload in _frames(response, guard, request_id):
                    guard()
                    if terminal is not None:
                        raise AipError("CLIENT.PROTOCOL_ERROR", "operation stream frame after the terminal frame", request_id)
                    value = _parse_json(payload.decode("utf-8"), request_id)
                    if type(value) is not dict:
                        raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid operation stream frame", request_id)
                    if event == "chunk":
                        chunk = value.get("chunk")
                        if (value.keys() != {"seq", "chunk"} or type(value["seq"]) is not int or value["seq"] != self._chunks + 1
                                or self._chunks >= max_chunks or type(chunk) is not dict):
                            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid operation stream chunk frame", request_id)
                        try:
                            checked = validate_operation_output(chunk, descriptor["chunk"], wire)
                        except AipError as error:
                            raise AipError(error.code, "Operation stream chunk does not match the generated contract", request_id) from None
                        self._chunks = value["seq"]
                        yield cast(ChunkT, checked)
                    elif event == "done":
                        if (value.get("ok") is not True or type(value.get("chunks")) not in (int, float)
                                or value["chunks"] != self._chunks
                                or value.get("contractFingerprint") != fingerprint or "output" not in value):
                            raise AipError("CLIENT.PROTOCOL_ERROR", "Invalid operation stream terminal frame", request_id)
                        try:
                            terminal = validate_operation_output(value["output"], descriptor["output"], wire)
                        except AipError as error:
                            raise AipError(error.code, "Operation stream output does not match the generated contract", request_id) from None
                    elif event == "error" and value.get("ok") is False and isinstance(value.get("code"), str):
                        # The HTTP header owns correlation for all frames. Reuse the ordinary
                        # business-rejection validator without taking identity or diagnostics from an
                        # unvalidated frame. Previously the server's actionable app code was lost.
                        if value["code"] == "WIRE.EXTENSION_REJECTED":
                            business = _Body(ok=False, code=value["code"], appCode=value.get("appCode"),
                                             msg=value.get("msg"), retry=value.get("retry"))
                            business.request_id = request_id
                            rejection = extension_rejection(business)
                            if rejection is not None:
                                raise rejection
                        # Keep the platform classification, but never expose malformed business
                        # text or unofficial retry guidance. A failure never publishes a result.
                        raise AipError(value["code"], None, request_id, _retry(value))
                    else:
                        raise AipError("CLIENT.PROTOCOL_ERROR", "Unknown operation stream frame", request_id)
                guard()
                if terminal is None:
                    raise AipError("CLIENT.STREAM_TRUNCATED", "operation stream이 종료 프레임 없이 끝남", request_id)
            # Publish only after framed EOF and response closure, never after a later failure or cancellation.
            guard()
            self._output = terminal
        except _Cancelled:
            return
        except (AttributeError, ValueError):
            # `close()` from another thread can pull the socket out from under a blocked read; that is a cancellation, nothing else.
            if self._closed:
                return
            raise
        except (OSError, http.client.HTTPException, urllib.error.URLError):
            try:
                guard()
            except _Cancelled:
                return
            raise AipError("CLIENT.NETWORK_ERROR", "operation stream connection interrupted", request_id) from None
        finally:
            self._response = None


class AsyncOperationStream(Generic[ChunkT, OutputT]):
    """`async for` over an `OperationStream`; each blocking read runs in a worker thread so the event loop stays free.

    Cancelling the task or calling `aclose()` closes the connection, which cancels the operation on the server.
    """

    def __init__(self, stream: OperationStream[ChunkT, OutputT]):
        self._stream = stream
        self._iterator: Optional[Iterator[ChunkT]] = None
        # A synchronous generator cannot be advanced by two worker threads
        # at once. Queue async reads like the TypeScript async iterator.
        self._next_lock: Optional[asyncio.Lock] = None
        self._closed = False

    def __aiter__(self) -> "AsyncOperationStream[ChunkT, OutputT]":
        return self

    async def __anext__(self) -> ChunkT:
        # Python 3.9 binds Lock to the current loop when constructed. Stream
        # admission can occur before a loop exists; initialize on first use.
        lock = self._next_lock
        if lock is None:
            lock = asyncio.Lock()
            self._next_lock = lock
        try:
            async with lock:
                if self._closed:
                    raise StopAsyncIteration
                if self._iterator is None:
                    self._iterator = iter(self._stream)
                sentinel = object()
                value = await asyncio.to_thread(next, self._iterator, sentinel)
                if self._closed or value is sentinel:
                    self._closed = True
                    raise StopAsyncIteration
                return value  # type: ignore[return-value]
        except asyncio.CancelledError:
            # Keep the existing cancellation contract even for a waiter.
            # A cancelled to_thread future can leave its worker advancing the
            # generator until the socket closes; queued reads must not race it.
            self._closed = True
            self._stream.close()
            raise

    async def aclose(self) -> None:
        self._closed = True
        # The read may occupy the only executor worker. Use the existing
        # cancellation path: socket shutdown wakes the blocked read before
        # closing the response, without scheduling behind that read.
        self._stream.close()

    async def __aenter__(self) -> "AsyncOperationStream[ChunkT, OutputT]":
        return self

    async def __aexit__(self, *exc: object) -> None:
        await self.aclose()

    @property
    def result(self) -> OutputT:
        return self._stream.result
