"""Independent allocation ID binding vectors; offline, synthetic inputs only.
Requires Python 3.11+ and blake3==1.0.9; no Rust exports or project imports.
"""
import hashlib
import hmac
from blake3 import blake3


def tx(domain, fields):
    label = domain.encode("ascii")
    return (len(label).to_bytes(2, "big") + label + len(fields).to_bytes(2, "big")
            + b"".join(len(field).to_bytes(4, "big") + field for field in fields))


def mrs_tag(label, fields):
    prk = hmac.new(b"hub.mailbox.mrs.v1", bytes([0x55]) * 32, hashlib.sha256).digest()
    return hmac.new(prk, tx(label, fields) + bytes([1]), hashlib.sha256).digest()


def bound(domain, tag):
    return blake3(tx(domain, [bytes([0x44]) * 32, tag])).digest()[:16]


if __name__ == "__main__":
    grant = "hub.mailbox.grant-id.v1"
    entry = "hub.mailbox.request-entry-id.v1"
    vectors = [
        ("grant", grant, bytes([0x55]) * 32, "26382bc60aebc4781f5ee21303a29320"),
        ("request", entry, bytes([0x55]) * 32, "75533fd01f3dfa65286e95c627dc9eb3"),
        ("mrs_grant", grant, mrs_tag("grant-id", [bytes([0x11])*16, bytes([0x22])*32]), "4c13bb47689fc9b5a84ca43b95c792a9"),
        ("mrs_request", entry, mrs_tag("request-entry", [bytes([0x11])*16, bytes([0xac,2])]), "021f800dfcf36fb5c8f9ef8d4f82657a"),
    ]
    for name, domain, tag, expected in vectors:
        actual = bound(domain, tag).hex()
        assert actual == expected
        print(name, actual)
