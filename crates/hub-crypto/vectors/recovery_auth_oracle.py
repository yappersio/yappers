"""Independent offline Recovery Auth vector; fixed synthetic input only.

Uses the already-installed cryptography package. No network or filesystem I/O.
Run: python crates/hub-crypto/vectors/recovery_auth_oracle.py
"""
import hashlib
import hmac
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey


def _tx(label, fields):
    domain = label.encode("ascii")
    return (len(domain).to_bytes(2, "big") + domain + len(fields).to_bytes(2, "big")
            + b"".join(len(field).to_bytes(4, "big") + field for field in fields))


def _derive(label):
    prk = hmac.new(b"hub.mailbox.root.v1", bytes([7]) * 64, hashlib.sha256).digest()
    return hmac.new(prk, _tx(label, [bytes([1]) * 16]) + b"\x01", hashlib.sha256).digest()


if __name__ == "__main__":
    allocation = _derive("allocation")
    signing = Ed25519PrivateKey.from_private_bytes(_derive("recovery-signing"))
    # AuthRole RECOVERY=0, AllocationId B32, zero SlotId B16, activation None.
    # The empty E32 region is omitted; signature is excluded from its preimage.
    unsigned = b"\x00" + allocation + bytes(16) + b"\x00"
    message = _tx("hub.mailbox.command.v1", [bytes([8]) * 32, bytes([9]) * 16, b"\x02", unsigned])
    signature = signing.sign(message)
    signing.public_key().verify(signature, message)
    print("allocation", allocation.hex())
    print("recovery_public", signing.public_key().public_bytes_raw().hex())
    print("signature", signature.hex())
    print("auth", (unsigned + signature).hex())
