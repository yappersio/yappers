"""Independent canonical preimages and signatures for nested mailbox proofs.

Dependencies: Python 3.11+, blake3==1.0.9, cryptography==48.0.0.
Run offline: python crates/hub-crypto/vectors/nested_proof_oracle.py
Synthetic fixture fields are encoded here, without Rust exports or project imports.
The committed output is checked byte for byte; --write regenerates that output.
"""

from argparse import ArgumentParser
from pathlib import Path

from blake3 import blake3
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey


def scalar(value: int) -> bytes:
    """Canonical unsigned Postcard varint."""
    result = bytearray()
    while value >= 128:
        result.append((value & 127) | 128)
        value >>= 7
    result.append(value)
    return bytes(result)


def child(value: bytes) -> bytes:
    return scalar(len(value)) + value


def transcript(domain: str, fields: list[bytes]) -> bytes:
    label = domain.encode("ascii")
    return (
        len(label).to_bytes(2, "big")
        + label
        + len(fields).to_bytes(2, "big")
        + b"".join(len(field).to_bytes(4, "big") + field for field in fields)
    )


def vectors() -> str:
    exporter = bytes([4]) * 32
    request_id = bytes([5]) * 16
    parent_extension = bytes([3, 4, 1, 8])

    recovery = Ed25519PrivateKey.from_private_bytes(bytes([1]) * 32)
    unsigned_signup = (
        bytes([2]) * 32
        + recovery.public_key().public_bytes_raw()
        + bytes([3]) * 32
        + bytes([0, 0])  # No requested plan and no work proof.
        + bytes([3, 2, 1, 9])
    )
    signup_body = bytes([1]) + child(unsigned_signup) + parent_extension
    signup_message = transcript(
        "hub.mailbox.signup.v1", [exporter, request_id, scalar(1), signup_body]
    )

    reader = Ed25519PrivateKey.from_private_bytes(bytes([2]) * 32)
    read_id = blake3(
        transcript(
            "hub.mailbox.authority-read-id.v1",
            [bytes([1]) * 16, reader.public_key().public_bytes_raw()],
        )
    ).digest()[:16]
    # Complete proof has 144 bytes; omitting its signature changes CB's varint width.
    unsigned_read = read_id + bytes([63, 2, 61]) + bytes([9]) * 61
    read_body = (
        scalar(2)
        + bytes([1]) + bytes([3]) * 32
        + scalar(300)
        + bytes([1]) + child(unsigned_read)
        + parent_extension
    )
    read_message = transcript(
        "hub.mailbox.command.v1", [exporter, request_id, scalar(9), read_body]
    )
    rows = [
        ("signup", signup_body, signup_message, recovery.sign(signup_message)),
        ("read", read_body, read_message, reader.sign(read_message)),
    ]
    return "".join(
        "\t".join([name, body.hex(), message.hex(), signature.hex()]) + "\n"
        for name, body, message, signature in rows
    )


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true")
    args = parser.parse_args()
    target = Path(__file__).with_name("nested_proof_goldens.tsv")
    expected = vectors()
    if args.write:
        target.write_text(expected, encoding="utf-8")
    elif target.read_text(encoding="utf-8") != expected:
        raise SystemExit("nested proof goldens differ")
    print("verified two nested-proof preimages, transcripts and signatures")
