# Stand-in for the bench: the few parts of httpx the OAuth code and its tests use, no network.
from __future__ import annotations

import base64
import json as _json
from urllib.parse import urlencode


class Headers(dict):
    """Case-insensitive header map (keys stored lowercase)."""

    def __init__(self, items=None):
        super().__init__()
        for k, v in (items or {}).items():
            self[k] = v

    def __setitem__(self, k, v):
        super().__setitem__(k.lower(), v)

    def __getitem__(self, k):
        return super().__getitem__(k.lower())

    def __contains__(self, k):
        return super().__contains__(k.lower())

    def get(self, k, default=None):
        return super().get(k.lower(), default)


class Request:
    def __init__(self, method: str, url: str, headers=None, content: bytes = b""):
        self.method = method
        self.url = url
        self.headers = Headers(headers)
        self.content = content

    def read(self) -> bytes:
        return self.content


class HTTPStatusError(Exception):
    def __init__(self, message, *, request=None, response=None):
        super().__init__(message)
        self.request = request
        self.response = response


class Response:
    def __init__(self, status_code: int, json=None, text: str | None = None, headers=None):
        self.status_code = status_code
        self.headers = Headers(headers)
        if json is not None:
            self.content = _json.dumps(json).encode()
        else:
            self.content = (text or "").encode()
        self.request = None

    @property
    def is_success(self) -> bool:
        return 200 <= self.status_code < 300

    @property
    def text(self) -> str:
        return self.content.decode()

    def json(self):
        return _json.loads(self.content)

    def raise_for_status(self):
        if not self.is_success:
            raise HTTPStatusError(f"HTTP {self.status_code}", request=self.request, response=self)
        return self


class MockTransport:
    def __init__(self, handler):
        self.handler = handler

    def handle(self, request: Request) -> Response:
        return self.handler(request)


class AsyncClient:
    def __init__(self, transport: MockTransport | None = None, **_):
        self.transport = transport

    async def __aenter__(self):
        return self

    async def __aexit__(self, *exc):
        return None

    async def aclose(self):
        return None

    async def _send(self, method, url, *, data=None, params=None, auth=None):
        headers = {}
        content = b""
        if params:
            url = f"{url}{'&' if '?' in url else '?'}{urlencode(params)}"
        if data is not None:
            content = urlencode(data).encode()
            headers["content-type"] = "application/x-www-form-urlencoded"
        if auth is not None:
            user, password = auth
            headers["authorization"] = "Basic " + base64.b64encode(f"{user}:{password}".encode()).decode()
        request = Request(method, str(url), headers, content)
        if self.transport is None:
            raise RuntimeError("this stand-in has no network; pass transport=MockTransport(...)")
        response = self.transport.handle(request)
        response.request = request
        return response

    async def post(self, url, *, data=None, params=None, auth=None, **_):
        return await self._send("POST", url, data=data, params=params, auth=auth)

    async def get(self, url, *, params=None, auth=None, **_):
        return await self._send("GET", url, params=params, auth=auth)
