"""Minimal HTTP client for loopback inference servers (L05 transport).

- http.client only: no proxy support exists, so environment proxies can never apply.
- Redirects are refused (3xx -> REDIRECT_REJECTED), never followed.
- One total deadline per request plus operator cancellation, both enforced by a watchdog thread
  that shuts the socket down, which unblocks any read in progress immediately.
- Response bodies are bounded (RESPONSE_TOO_LARGE).
"""

from __future__ import annotations

import http.client
import json
import socket
import threading
import time
import urllib.parse
from typing import Any, Dict, Iterator, Optional

MAX_RESPONSE_BYTES = 4 * 1024 * 1024
MAX_LINE_BYTES = 256 * 1024


class InferenceError(RuntimeError):
    def __init__(self, code: str, message: str) -> None:
        super().__init__(f"{code}: {message}")
        self.code = code
        self.message = message


class _Watchdog:
    def __init__(self, deadline: float, cancel: Optional[threading.Event]) -> None:
        self.deadline, self.cancel = deadline, cancel
        self.conn: Optional[http.client.HTTPConnection] = None
        self.fired: Optional[str] = None
        self._done = threading.Event()
        threading.Thread(target=self._run, daemon=True, name="linum-http-watchdog").start()

    def _run(self) -> None:
        while not self._done.is_set():
            remaining = self.deadline - time.monotonic()
            if remaining <= 0:
                return self._fire("DEADLINE_EXCEEDED")
            if self.cancel is not None and self.cancel.is_set():
                return self._fire("CANCELLED")
            self._done.wait(min(0.1, remaining))
        return None

    def _fire(self, code: str) -> None:
        self.fired = code
        sock = self.conn.sock if self.conn is not None else None
        if sock is not None:
            try:
                sock.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass

    def stop(self) -> None:
        self._done.set()


class Response:
    """An open HTTP response guarded by the watchdog. Always use as a context manager."""

    def __init__(self, conn: http.client.HTTPConnection, resp: http.client.HTTPResponse,
                 wd: _Watchdog, url: str) -> None:
        self.conn, self.resp, self.wd, self.url = conn, resp, wd, url
        self.bytes_read = 0

    def __enter__(self) -> "Response":
        return self

    def __exit__(self, *exc: object) -> None:
        self.wd.stop()
        self.conn.close()

    def _guard(self, exc: BaseException) -> InferenceError:
        if self.wd.fired:
            return InferenceError(self.wd.fired, self.url)
        return InferenceError("INFERENCE_UNAVAILABLE", f"{self.url}: {exc.__class__.__name__}: {exc}")

    def _count(self, n: int) -> None:
        self.bytes_read += n
        if self.bytes_read > MAX_RESPONSE_BYTES:
            raise InferenceError("RESPONSE_TOO_LARGE", self.url)

    def read_json(self) -> Any:
        chunks = []
        try:
            while True:
                part = self.resp.read(65536)
                if not part:
                    break
                self._count(len(part))
                chunks.append(part)
        except (OSError, http.client.HTTPException) as exc:
            raise self._guard(exc) from exc
        if self.wd.fired:
            raise InferenceError(self.wd.fired, self.url)
        try:
            return json.loads(b"".join(chunks).decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            raise InferenceError("MALFORMED_RESPONSE", f"{self.url}: not JSON") from exc

    def lines(self) -> Iterator[str]:
        while True:
            try:
                raw = self.resp.readline(MAX_LINE_BYTES + 1)
            except (OSError, http.client.HTTPException, ValueError) as exc:
                raise self._guard(exc) from exc
            if self.wd.fired:
                raise InferenceError(self.wd.fired, self.url)
            if not raw:
                return
            if len(raw) > MAX_LINE_BYTES:
                raise InferenceError("RESPONSE_TOO_LARGE", f"{self.url}: line exceeds {MAX_LINE_BYTES} bytes")
            self._count(len(raw))
            yield raw.decode("utf-8", errors="replace")


def open_request(url: str, payload: Optional[Dict[str, Any]], deadline: float,
                 cancel: Optional[threading.Event] = None) -> Response:
    u = urllib.parse.urlsplit(url)
    if u.scheme != "http" or not u.hostname:
        raise InferenceError("UNSUPPORTED_SCHEME", f"only http:// loopback endpoints are supported: {url}")
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise InferenceError("DEADLINE_EXCEEDED", url)
    if cancel is not None and cancel.is_set():
        raise InferenceError("CANCELLED", url)
    wd = _Watchdog(deadline, cancel)
    conn = http.client.HTTPConnection(u.hostname, u.port or 80, timeout=max(0.5, remaining))
    wd.conn = conn
    body = json.dumps(payload).encode("utf-8") if payload is not None else None
    path = (u.path or "/") + (f"?{u.query}" if u.query else "")
    try:
        conn.request("POST" if body is not None else "GET", path, body=body,
                     headers={"Content-Type": "application/json", "Accept": "application/json, text/event-stream"})
        resp = conn.getresponse()
    except (OSError, http.client.HTTPException) as exc:
        wd.stop()
        conn.close()
        code = wd.fired or "INFERENCE_UNAVAILABLE"
        raise InferenceError(code, f"{url}: {exc.__class__.__name__}: {exc}") from exc
    if 300 <= resp.status < 400:
        wd.stop()
        conn.close()
        raise InferenceError("REDIRECT_REJECTED", f"{url} -> HTTP {resp.status} {resp.getheader('Location')}")
    if resp.status >= 400:
        wd.stop()
        conn.close()
        raise InferenceError("HTTP_ERROR", f"{url} -> HTTP {resp.status}")
    return Response(conn, resp, wd, url)


def http_json(url: str, payload: Optional[Dict[str, Any]], timeout_s: float,
              cancel: Optional[threading.Event] = None) -> Any:
    with open_request(url, payload, time.monotonic() + timeout_s, cancel) as r:
        return r.read_json()
