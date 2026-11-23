# Stand-in for the bench: upstream encrypts with Fernet (TREG_SECRET_KEY). Here a reversible
# encoding, so a stored value is still not the plain text.
from __future__ import annotations

import base64


def encrypt(plaintext: str) -> str:
    return "enc:" + base64.urlsafe_b64encode(plaintext.encode()).decode()


def decrypt(token: str) -> str:
    if not token.startswith("enc:"):
        raise ValueError("not an encrypted value")
    return base64.urlsafe_b64decode(token[4:].encode()).decode()
