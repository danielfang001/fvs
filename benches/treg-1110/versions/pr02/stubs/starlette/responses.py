# Stand-in for the bench: a minimal starlette.responses.JSONResponse (an ASGI app).
import json


class JSONResponse:
    media_type = "application/json"

    def __init__(self, content, status_code: int = 200, headers: dict | None = None):
        self.status_code = status_code
        self.body = json.dumps(content, ensure_ascii=False, allow_nan=False, indent=None,
                               separators=(",", ":")).encode("utf-8")
        raw = [(k.lower().encode("latin-1"), v.encode("latin-1")) for k, v in (headers or {}).items()]
        keys = {k for k, _ in raw}
        if b"content-length" not in keys:
            raw.append((b"content-length", str(len(self.body)).encode("latin-1")))
        if b"content-type" not in keys:
            raw.append((b"content-type", self.media_type.encode("latin-1")))
        self.raw_headers = raw

    async def __call__(self, scope, receive, send):
        await send({"type": "http.response.start", "status": self.status_code, "headers": self.raw_headers})
        # Starlette sends an empty body for HEAD.
        body = b"" if scope.get("method") == "HEAD" else self.body
        await send({"type": "http.response.body", "body": body})
