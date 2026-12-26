"""Minimal RFC 6455 text-frame client implementing the SDK's injected ReadWebSocketAdapter contract with the stdlib only.

Test support, not a product dependency: the SDK deliberately ships no WebSocket client. Classification follows the adapter
contract of `events.consume_websocket`: None only for a normal or going-away close, OSError for transport loss, a typed
AipError for a policy or protocol closure.
"""
import base64
import hashlib
import os
import socket
import struct
import threading
import time
import urllib.parse

from aip_sdk import AipError

_GUID = b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11"


class Adapter:
    def __init__(self, url, origin, timeout, max_bytes, stop):
        self._url, self._max, self._stop, self._buffer, self._closed = url, max_bytes, stop, b"", False
        parts = urllib.parse.urlsplit(url)
        self._sock = socket.create_connection((parts.hostname, parts.port), timeout=timeout)
        key = base64.b64encode(os.urandom(16)).decode()
        request = (f"GET {parts.path or '/'} HTTP/1.1\r\nHost: {parts.netloc}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                   f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\nOrigin: {origin}\r\n\r\n")
        self._sock.sendall(request.encode())
        head = b""
        deadline = time.monotonic() + timeout
        while b"\r\n\r\n" not in head:
            if time.monotonic() > deadline:
                raise TimeoutError()
            chunk = self._sock.recv(4096)
            if not chunk:
                raise ConnectionResetError("closed during handshake")
            head += chunk
        head, _, self._buffer = head.partition(b"\r\n\r\n")
        lines = head.decode("latin-1").split("\r\n")
        if not lines[0].startswith("HTTP/1.1 101"):
            raise ConnectionRefusedError(lines[0])
        headers = {k.lower(): v.strip() for k, _, v in (line.partition(":") for line in lines[1:])}
        accept = base64.b64encode(hashlib.sha1(key.encode() + _GUID).digest()).decode()
        if headers.get("sec-websocket-accept") != accept:
            raise AipError("CLIENT.PROTOCOL_ERROR")

    @property
    def url(self):
        return self._url

    def _write(self, opcode, payload):
        mask = os.urandom(4)
        header = bytes([0x80 | opcode])
        n = len(payload)
        header += bytes([0x80 | n]) if n < 126 else bytes([0x80 | 126]) + struct.pack(">H", n)
        self._sock.sendall(header + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(payload)))

    def send(self, text, *, timeout):
        self._sock.settimeout(timeout)
        self._write(0x1, text.encode())

    def _take(self, n, deadline):
        # Short slices so a cooperative cancel is noticed; the whole call stays bounded by the deadline.
        while len(self._buffer) < n:
            if self._stop.is_set() or time.monotonic() >= deadline:
                raise TimeoutError()
            self._sock.settimeout(0.1)
            try:
                chunk = self._sock.recv(65536)
            except (TimeoutError, socket.timeout):
                continue
            if not chunk:
                raise ConnectionResetError("connection closed without a close frame")
            self._buffer += chunk
        data, self._buffer = self._buffer[:n], self._buffer[n:]
        return data

    def receive(self, *, timeout):
        deadline = time.monotonic() + timeout
        while True:
            first, second = self._take(2, deadline)
            opcode, length = first & 0x0F, second & 0x7F
            if length == 126:
                length = struct.unpack(">H", self._take(2, deadline))[0]
            elif length == 127:
                length = struct.unpack(">Q", self._take(8, deadline))[0]
            if length > self._max:
                raise AipError("CLIENT.PROTOCOL_ERROR")
            payload = self._take(length, deadline)
            if opcode == 0x1:
                return payload.decode()
            if opcode == 0x9:
                self._write(0xA, payload)
            elif opcode == 0x8:
                code = struct.unpack(">H", payload[:2])[0] if len(payload) >= 2 else 1005
                if code in (1000, 1001, 1005):
                    return None
                if code == 1006:
                    raise ConnectionResetError("abnormal close")
                raise AipError("CLIENT.PROTOCOL_ERROR")
            elif opcode != 0xA:
                raise AipError("CLIENT.PROTOCOL_ERROR")

    def close(self):
        if not self._closed:
            self._closed = True
            try:
                self._write(0x8, struct.pack(">H", 1000))
            except OSError:
                pass
            self._sock.close()
