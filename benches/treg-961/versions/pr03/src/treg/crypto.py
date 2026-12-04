# Stand-in for the bench: treg encrypts secrets at rest (Fernet upstream); here a value is stored as is.


def encrypt(value: str) -> str:
    return value


def decrypt(value: str) -> str:
    return value
