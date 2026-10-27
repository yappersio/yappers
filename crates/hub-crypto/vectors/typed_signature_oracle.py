"""Independently frame and sign the typed mailbox signature vector corpus.

Dependencies: Python 3.11+, blake3==1.0.9, cryptography==48.0.0.
No network access or project imports are required. Test keys are synthetic.

Run this script with typed_signature_inputs.tsv and the output golden TSV path.
The committed synthetic corpus supplies unsigned canonical bodies. This oracle independently
checks the recovery metadata digest and scalar encodings, constructs every TX,
and computes every Ed25519 signature. It rejects disagreement with typed signers.
"""

from argparse import ArgumentParser
from pathlib import Path

from blake3 import blake3
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey


CONTEXT_COUNTS = {
    "allocation": 0,
    "slot-roster": 0,
    "catalog": 0,
    "request-work": 1,
    "request": 1,
    "ticket-exchange": 2,
    "artifact-authority": 1,
    "device-receipt": 0,
    "record": 2,
    "recovery-record": 8,
    "account-authority": 0,
}


def transcript(domain: bytes, fields: list[bytes]) -> bytes:
    """Explicit protocol TX with big-endian framing, not scalar values."""
    return (
        len(domain).to_bytes(2, "big")
        + domain
        + len(fields).to_bytes(2, "big")
        + b"".join(len(field).to_bytes(4, "big") + field for field in fields)
    )


def read_postcard_uint(encoded: bytes, position: int = 0) -> tuple[int, int]:
    """Read the unsigned LEB128 length/count encoding used by Postcard."""
    value = 0
    shift = 0
    while True:
        byte = encoded[position]
        position += 1
        value |= (byte & 127) << shift
        if not byte & 128:
            return value, position
        shift += 7


def check_recovery(context: list[bytes], unsigned: bytes) -> None:
    """Pin the exact metadata bytes, explicit scalar encodings and body copies."""
    metadata_length, start = read_postcard_uint(unsigned)
    metadata_end = start + metadata_length
    metadata = unsigned[start:metadata_end]
    assert context[3] == b"\x80\x80\x01"  # RecordHead.revision: 16384 u64
    assert context[4] == blake3(metadata).digest()
    assert context[5] == b"\x81\x01"  # governance_pages: 129 u32
    assert context[6] == b"\x80\x80\x01"  # governance_bytes: 16384 u32
    page_count, after_pages = read_postcard_uint(unsigned, metadata_end)
    byte_count, after_bytes = read_postcard_uint(unsigned, after_pages)
    assert (page_count, byte_count) == (129, 16384)
    assert context[7] == unsigned[after_bytes:after_bytes + 32]
    assert context[3] != (16384).to_bytes(8, "big")


def check_context(name: str, context: list[bytes], unsigned: bytes) -> None:
    """Assert field identity/order against fixture values, not exported claims."""
    account = Ed25519PrivateKey.from_private_bytes(bytes([9]) * 32).public_key().public_bytes_raw()
    store = bytes([0x11]) * 16
    expected = {
        "allocation": [],
        "slot-roster": [],
        "catalog": [],
        "request-work": [store],
        "request": [account],
        "ticket-exchange": [account, bytes([0x42]) * 32],
        "artifact-authority": [account],
        "device-receipt": [],
        "record": [store, bytes([0x22]) * 32],
        "account-authority": [],
    }
    if name == "recovery-record":
        assert context[:3] == [account, store, bytes([0x23]) * 32]
        check_recovery(context, unsigned)
    else:
        assert context == expected[name], name
    if name == "record":
        kind, position = read_postcard_uint(unsigned)
        revision, position = read_postcard_uint(unsigned, position)
        assert (kind, revision) == (0, 16384)
        assert unsigned[position:position + 32] == bytes([0x23]) * 32


def generate(source: Path, destination: Path) -> None:
    rows = {}
    for line in source.read_text(encoding="utf-8").splitlines():
        name, seed_hex, context_hex, unsigned_hex, actual_hex = line.split("\t")
        assert name not in rows, f"duplicate exported vector {name}"
        context = [bytes.fromhex(field) for field in context_hex.split(",")] if context_hex else []
        assert len(context) == CONTEXT_COUNTS[name]
        expected_seed = {
            "allocation": 0x33,
            "slot-roster": 0x44,
            "catalog": 0x33,
            "request-work": 0x33,
            "record": 0x55,
        }.get(name, 7)
        assert bytes.fromhex(seed_hex) == bytes([expected_seed]) * 32, name
        unsigned = bytes.fromhex(unsigned_hex)
        check_context(name, context, unsigned)
        message = transcript(f"hub.mailbox.{name}.v1".encode("ascii"), [*context, unsigned])
        signer = Ed25519PrivateKey.from_private_bytes(bytes.fromhex(seed_hex))
        expected_signature = signer.sign(message)
        assert expected_signature == bytes.fromhex(actual_hex), name
        signer.public_key().verify(expected_signature, message)
        rows[name] = f"{name}\t{blake3(unsigned).hexdigest()}\t{message.hex()}\t{expected_signature.hex()}"
    assert rows.keys() == CONTEXT_COUNTS.keys(), "missing typed helper vectors"
    destination.write_text("\n".join(rows[name] for name in sorted(rows)) + "\n", encoding="utf-8")
    print(f"Verified {len(rows)} independent typed signature vectors")


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("export", type=Path)
    parser.add_argument("goldens", type=Path)
    arguments = parser.parse_args()
    generate(arguments.export, arguments.goldens)
