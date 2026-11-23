# Stand-in for the bench: the MCP SDK's tool context. A tool reads the inbound request's headers from it.


class Context:
    def __init__(self, headers: dict | None = None):
        self.headers = headers
