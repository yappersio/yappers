"""Independent approved mailbox governance framing vectors; no repository imports.

Run locally with the already installed Python blake3 package. Output deliberately
uses public shape fixtures, not signing keys or authenticated account state.
"""
import json
import blake3


def leb128(value):
    encoded = bytearray()
    while value >= 128:
        encoded.append((value & 127) | 128)
        value >>= 7
    encoded.append(value)
    return bytes(encoded)


# index=0, operations=[], last=true, absent empty extension region.
page = b"\x00\x00\x01"
one = leb128(len(page)) + page
vectors = {
    "zero_pages": {"hex": "", "pages": 0, "bytes": 0, "digest": blake3.blake3(b"").hexdigest()},
    "one_empty_page": {"hex": one.hex(), "pages": 1, "bytes": len(one), "digest": blake3.blake3(one).hexdigest()},
    "length_prefixes": {str(n): leb128(n).hex() for n in [262000, 262001, 328162, 328163, 65282781, 65282782, 67108864, 67108865]},
}
print(json.dumps(vectors, sort_keys=True, indent=2))
