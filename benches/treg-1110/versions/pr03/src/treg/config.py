# Stand-in for the bench: upstream treg.config is a pydantic settings class; only the fields
# the sliced code reads are here.
from dataclasses import dataclass, field

PUBLIC_HOST_ALIASES: tuple[str, ...] = ()


@dataclass
class Settings:
    public_url: str = "http://localhost:8000"
    public_host_aliases: tuple[str, ...] = field(default_factory=tuple)
    session_secret: str = "bench-session-secret"
    secret_key: str = ""


_SETTINGS = Settings()


def get_settings() -> Settings:
    return _SETTINGS
