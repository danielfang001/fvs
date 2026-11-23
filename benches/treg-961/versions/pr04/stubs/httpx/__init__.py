# Stand-in for the bench: a small subset of httpx (Headers, URL, Request, Response, AsyncClient, MockTransport).
"""Only what the slice and its tests use. Requests never leave the process: an AsyncClient sends
through its transport, which is a MockTransport in tests. Like httpx, building a request adds
`Content-Length` for a body of known size and `Transfer-Encoding: chunked` for a streamed body
that has none, plus the client's default headers."""

from __future__ import annotations

import inspect
import json as _json
from urllib.parse import parse_qsl, urlencode, urljoin, urlsplit, urlunsplit


class RequestNotRead(Exception):
    pass


def _s(x) -> str:
    return x.decode("latin-1") if isinstance(x, (bytes, bytearray)) else str(x)


class Headers:
    """A case-insensitive multidict that keeps order and duplicates."""

    def __init__(self, headers=None):
        self._items: list[tuple[str, str]] = []
        if headers is None:
            return
        if isinstance(headers, Headers):
            self._items = list(headers._items)
        elif isinstance(headers, dict):
            self._items = [(_s(k), _s(v)) for k, v in headers.items()]
        else:
            self._items = [(_s(k), _s(v)) for k, v in headers]

    def get(self, key, default=None):
        vals = self.get_list(key)
        return ", ".join(vals) if vals else default

    def get_list(self, key):
        k = _s(key).lower()
        return [v for n, v in self._items if n.lower() == k]

    def __getitem__(self, key):
        vals = self.get_list(key)
        if not vals:
            raise KeyError(key)
        return ", ".join(vals)

    def __setitem__(self, key, value):
        k = _s(key).lower()
        idx = next((i for i, (n, _) in enumerate(self._items) if n.lower() == k), None)
        self._items = [(n, v) for n, v in self._items if n.lower() != k]
        item = (_s(key).lower(), _s(value))
        if idx is None:
            self._items.append(item)
        else:
            self._items.insert(min(idx, len(self._items)), item)

    def __delitem__(self, key):
        k = _s(key).lower()
        if not any(n.lower() == k for n, _ in self._items):
            raise KeyError(key)
        self._items = [(n, v) for n, v in self._items if n.lower() != k]

    def __contains__(self, key):
        return bool(self.get_list(key))

    def __iter__(self):
        return iter(self.keys())

    def __len__(self):
        return len(self.keys())

    def keys(self):
        return list(dict.fromkeys(n.lower() for n, _ in self._items))

    def items(self):
        return [(k, self[k]) for k in self.keys()]

    def multi_items(self):
        return [(n.lower(), v) for n, v in self._items]

    @property
    def raw(self):
        return [(n.encode("latin-1"), v.encode("latin-1")) for n, v in self._items]

    def update(self, other):
        for k, v in Headers(other).items():
            self[k] = v

    def copy(self):
        return Headers(self)

    def __repr__(self):
        return f"Headers({self.multi_items()!r})"


class QueryParams:
    def __init__(self, pairs):
        self._pairs = list(pairs)

    def multi_items(self):
        return list(self._pairs)

    def get(self, key, default=None):
        return next((v for k, v in self._pairs if k == key), default)


class URL:
    def __init__(self, url=""):
        self._raw = str(url)
        parts = urlsplit(self._raw)
        self.scheme, self.path, self._query = parts.scheme, parts.path, parts.query
        self.host = parts.hostname or ""
        self._parts = parts

    @property
    def params(self) -> QueryParams:
        return QueryParams(parse_qsl(self._query, keep_blank_values=True))

    @property
    def query(self) -> bytes:
        return self._query.encode()

    def copy_add_param(self, key, value) -> "URL":
        pairs = parse_qsl(self._query, keep_blank_values=True) + [(str(key), str(value))]
        p = self._parts
        return URL(urlunsplit((p.scheme, p.netloc, p.path, urlencode(pairs), p.fragment)))

    def __str__(self):
        return self._raw

    def __repr__(self):
        return f"URL({self._raw!r})"

    def __eq__(self, other):
        return str(self) == str(other)

    def __hash__(self):
        return hash(self._raw)


class Request:
    def __init__(self, method, url, *, headers=None, content=None):
        self.method = method.upper()
        self.url = url if isinstance(url, URL) else URL(url)
        self.headers = Headers(headers)
        self._content = None
        self.stream = None
        if isinstance(content, (bytes, bytearray)):
            self._content = bytes(content)
        elif isinstance(content, str):
            self._content = content.encode()
        elif content is not None:
            self.stream = content

    @property
    def content(self) -> bytes:
        if self._content is None:
            if self.stream is None:
                return b""
            raise RequestNotRead()
        return self._content

    async def aread(self) -> bytes:
        if self._content is None:
            if self.stream is None:
                self._content = b""
            elif hasattr(self.stream, "__aiter__"):
                self._content = b"".join([c async for c in self.stream])
            else:
                self._content = b"".join(self.stream)
        return self._content

    def read(self) -> bytes:
        return self.content


class Response:
    def __init__(self, status_code, *, headers=None, content=None, json=None, text=None, request=None):
        self.status_code = status_code
        self.headers = Headers(headers)
        if json is not None:
            content = _json.dumps(json).encode()
            if "content-type" not in self.headers:
                self.headers["content-type"] = "application/json"
        elif text is not None:
            content = text.encode()
        self.content = content or b""
        self.request = request
        self.is_closed = False

    @property
    def text(self) -> str:
        return self.content.decode("utf-8", "replace")

    def json(self):
        return _json.loads(self.content)

    async def aread(self) -> bytes:
        return self.content

    async def aiter_raw(self):
        if self.content:
            yield self.content

    async def aclose(self) -> None:
        self.is_closed = True


class Timeout:
    def __init__(self, *args, **kwargs):
        self.args, self.kwargs = args, kwargs


class MockTransport:
    def __init__(self, handler):
        self.handler = handler

    async def handle_async_request(self, request: Request) -> Response:
        out = self.handler(request)
        if inspect.isawaitable(out):
            out = await out
        return out


class ASGITransport:
    """Upstream speaks to an ASGI app in process. The bench has no app; sending fails."""

    def __init__(self, app=None, **_):
        self.app = app

    async def handle_async_request(self, request: Request) -> Response:
        raise RuntimeError("the bench has no ASGI app to send to")


class AsyncClient:
    def __init__(self, *, transport=None, base_url="", timeout=None, headers=None, **_):
        self._transport = transport
        self.base_url = str(base_url)
        self.timeout = timeout
        self.headers = Headers(headers)

    async def __aenter__(self):
        return self

    async def __aexit__(self, *exc):
        await self.aclose()

    async def aclose(self):
        pass

    def build_request(self, method, url, *, headers=None, content=None, params=None, json=None):
        url = str(url)
        if self.base_url and not urlsplit(url).scheme:
            url = urljoin(self.base_url.rstrip("/") + "/", url.lstrip("/"))
        if params:
            u = URL(url)
            for k, v in (params.items() if isinstance(params, dict) else params):
                u = u.copy_add_param(k, v)
            url = str(u)
        merged = self.headers.copy()
        merged.update(Headers(headers))
        if json is not None:
            content = _json.dumps(json).encode()
            merged["content-type"] = "application/json"
        req = Request(method, url, headers=merged, content=content)
        if "host" not in req.headers:
            req.headers["host"] = req.url.host
        if req._content is not None:
            if "content-length" not in req.headers and (req._content or req.method not in ("GET", "HEAD")):
                req.headers["content-length"] = str(len(req._content))
        elif req.stream is not None and "content-length" not in req.headers:
            req.headers["transfer-encoding"] = "chunked"
        return req

    async def send(self, request: Request, *, stream: bool = False) -> Response:
        if self._transport is None:
            raise RuntimeError("the bench's httpx has no network; give the client a transport")
        resp = await self._transport.handle_async_request(request)
        resp.request = request
        return resp

    async def request(self, method, url, **kw):
        return await self.send(self.build_request(method, url, **kw))

    async def get(self, url, **kw):
        return await self.request("GET", url, **kw)

    async def post(self, url, **kw):
        return await self.request("POST", url, **kw)
