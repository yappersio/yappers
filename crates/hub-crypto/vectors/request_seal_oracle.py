"""Independent offline RFC 9180/Postcard oracle for the fixed mailbox seals.

Dependencies: Python 3.11+, cryptography==48.0.0, blake3==1.0.9.
Run: python crates/hub-crypto/vectors/request_seal_oracle.py
The script performs no network or filesystem I/O and prints only synthetic
fixed-input test vectors. Production code does not import or execute it.
"""

import hashlib
import hmac

from blake3 import blake3
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives.asymmetric.x25519 import X25519PrivateKey
from cryptography.hazmat.primitives.ciphers.aead import ChaCha20Poly1305
from cryptography.hazmat.primitives.serialization import Encoding, PublicFormat


# RFC 9180 DHKEM(X25519, HKDF-SHA256), HKDF-SHA256, ChaCha20Poly1305.
KEM_SUITE = b"KEM" + bytes.fromhex("0020")
HPKE_SUITE = b"HPKE" + bytes.fromhex("002000010003")


def transcript(label, fields):
    domain = label.encode("ascii")
    return (
        len(domain).to_bytes(2, "big")
        + domain
        + len(fields).to_bytes(2, "big")
        + b"".join(len(field).to_bytes(4, "big") + field for field in fields)
    )


def extract(salt, input_key_material):
    return hmac.new(salt, input_key_material, hashlib.sha256).digest()


def expand(pseudorandom_key, info, length):
    output = b""
    previous = b""
    for counter in range(1, (length + 31) // 32 + 1):
        previous = hmac.new(
            pseudorandom_key, previous + info + bytes([counter]), hashlib.sha256
        ).digest()
        output += previous
    return output[:length]


def derive(seed, salt, label, fields):
    return expand(extract(salt.encode("ascii"), seed), transcript(label, fields), 32)


def postcard_uint(value):
    encoded = bytearray()
    while value >= 128:
        encoded.append((value & 127) | 128)
        value >>= 7
    encoded.append(value)
    return bytes(encoded)


def canonical_bytes(body):
    return postcard_uint(len(body)) + body


def signing_key(seed_byte):
    return Ed25519PrivateKey.from_private_bytes(bytes([seed_byte]) * 32)


def public_bytes(private_key):
    return private_key.public_key().public_bytes(Encoding.Raw, PublicFormat.Raw)


def labeled_extract(suite, salt, label, data):
    return extract(salt, b"HPKE-v1" + suite + label.encode("ascii") + data)


def labeled_expand(suite, pseudorandom_key, label, data, length):
    info = length.to_bytes(2, "big") + b"HPKE-v1" + suite + label.encode("ascii") + data
    return expand(pseudorandom_key, info, length)


def recipient_key(input_key_material):
    pseudorandom_key = labeled_extract(KEM_SUITE, b"", "dkp_prk", input_key_material)
    secret = labeled_expand(KEM_SUITE, pseudorandom_key, "sk", b"", 32)
    return X25519PrivateKey.from_private_bytes(secret)


def hpke_seal(recipient, seed, info, aad, plaintext):
    ephemeral = recipient_key(seed)
    encapsulation = public_bytes(ephemeral)
    shared_dh = ephemeral.exchange(recipient.public_key())
    extracted = labeled_extract(KEM_SUITE, b"", "eae_prk", shared_dh)
    shared_secret = labeled_expand(
        KEM_SUITE, extracted, "shared_secret", encapsulation + public_bytes(recipient), 32
    )
    key_context = (
        b"\x00"
        + labeled_extract(HPKE_SUITE, b"", "psk_id_hash", b"")
        + labeled_extract(HPKE_SUITE, b"", "info_hash", info)
    )
    secret = labeled_extract(HPKE_SUITE, shared_secret, "secret", b"")
    key = labeled_expand(HPKE_SUITE, secret, "key", key_context, 32)
    nonce = labeled_expand(HPKE_SUITE, secret, "base_nonce", key_context, 12)
    ciphertext = ChaCha20Poly1305(key).encrypt(nonce, plaintext, aad)
    return encapsulation, ciphertext


def signed(seed_byte, domain, context, unsigned, region=b""):
    signature = signing_key(seed_byte).sign(transcript(domain, [*context, unsigned + region]))
    return unsigned + signature + region


def request_anchor():
    """Hash the independent current-manifest fixture, including its empty region."""
    sender = public_bytes(signing_key(9))
    body = (postcard_uint(1) + sender + postcard_uint(1) + postcard_uint(0)
            + postcard_uint(1) + bytes([7]) * 32 + postcard_uint(1)
            + public_bytes(signing_key(7))
            + public_bytes(recipient_key(bytes([7]) * 32)) + bytes([11]) * 32)
    return blake3(body, derive_key_context="hub.manifest-id.v1").digest()


def request_fixture(store):
    """Assemble the frozen signed fixture independently in Postcard field order."""
    sender = public_bytes(signing_key(9))
    recipient = public_bytes(signing_key(0x44))
    device = bytes([7]) * 32
    encryption_key = public_bytes(recipient_key(bytes([7]) * 32))
    certificate = signed(
        9, "hub.mailbox.device-certificate.v1", [sender],
        device + postcard_uint(1) + public_bytes(signing_key(7))
        + encryption_key + b"\x01" + bytes([4]) * 32,
    )
    introduction = signed(
        6, "hub.mailbox.store-introduction.v1", [],
        store + bytes([8]) * 32 + public_bytes(signing_key(6))
        + canonical_bytes(b"") + postcard_uint(9000),
    )
    read_key = public_bytes(signing_key(2))
    read_id = blake3(transcript("hub.mailbox.grant-id.v1", [bytes([0x44]) * 32, read_key])).digest()[:16]
    route = canonical_bytes(introduction) + bytes(32) + read_id + bytes([2]) * 32
    locator = (
        bytes(32) + postcard_uint(0) + bytes(32) + bytes([8]) * 32
        + postcard_uint(1) + canonical_bytes(route)
    )
    access_hash = blake3(transcript(
        "hub.mailbox.authority-access.v1",
        [bytes([8]) * 32, store + public_bytes(signing_key(6)) + read_id + read_key],
    )).digest()
    bootstrap = signed(
        9, "hub.mailbox.request-bootstrap.v1", [sender],
        postcard_uint(1) + encryption_key + bytes([3]) * 32 + postcard_uint(1)
        + canonical_bytes(store + bytes([4]) * 16) + bytes([5]) * 32 + access_hash,
    )
    store_ticket = (
        store + bytes([9]) * 16 + postcard_uint(1) + bytes([9]) * 32 + encryption_key
        + postcard_uint(1) + bytes([10]) * 32 + postcard_uint(2592000)
    )
    ticket = signed(
        7, "hub.mailbox.ticket.v1", [sender, recipient],
        postcard_uint(1) + canonical_bytes(store_ticket) + device + postcard_uint(1),
    )
    credentials = (canonical_bytes(certificate) + canonical_bytes(ticket)
                   + canonical_bytes(bootstrap) + canonical_bytes(locator) + b"\0")
    entries = bytes([1, 32]) + request_anchor() + bytes([3]) + canonical_bytes(credentials)
    return signed(
        7, "hub.mailbox.request.v1", [sender],
        bytes([12]) * 16 + sender + canonical_bytes(b"sender") + recipient
        + canonical_bytes(b"hello") + postcard_uint(5000),
        region=canonical_bytes(entries),
    )



def print_vectors(vectors):
    for name, value in vectors:
        print(name, value.hex())


def request_vectors(store):
    request = request_fixture(store)
    mailbox_secret = bytes([0x55]) * 32
    epoch = postcard_uint(300)
    request_key = derive(mailbox_secret, "hub.mailbox.mrs.v1", "request-key", [epoch])
    copy_key = derive(mailbox_secret, "hub.mailbox.mrs.v1", "request-copy", [epoch])
    tag = derive(mailbox_secret, "hub.mailbox.mrs.v1", "request-entry", [store, epoch])
    entry = blake3(transcript("hub.mailbox.request-entry-id.v1", [bytes([0x44]) * 32, tag])).digest()[:16]
    copy_id = blake3(transcript(
        "hub.mailbox.copy-id.v1", [store, bytes([12]) * 16, bytes(4), postcard_uint(0)],
    ), key=copy_key).digest()
    header = copy_id + entry + epoch + postcard_uint(86105000) + postcard_uint(1) + postcard_uint(1)
    entropy = derive(
        bytes([0x66]) * 32, "hub.mailbox.retry.v1", "request-entropy",
        [store, header, blake3(request).digest()],
    )
    plaintext = len(request).to_bytes(4, "big") + request + bytes(4080 - 4 - len(request))
    encapsulation, ciphertext = hpke_seal(
        recipient_key(request_key), entropy, b"hub.mailbox.request-seal.v1",
        transcript("hub.mailbox.request-seal.v1", [store, header]), plaintext,
    )
    print_vectors([
        ("request_hash", blake3(request).digest()),
        ("header", header),
        ("request_entropy", entropy),
        ("request_enc", encapsulation),
        ("request_ciphertext_hash", blake3(ciphertext).digest()),
    ])
    print("request_len", len(request), "ciphertext_len", len(ciphertext))


def outer_vectors(store):
    inner = postcard_uint(3) + postcard_uint(9000) + b"\x00" + canonical_bytes(bytes([7]) * 24)
    header = (
        bytes([1]) * 32 + bytes([2]) * 16 + postcard_uint(300)
        + postcard_uint(9000) + postcard_uint(3) + postcard_uint(0)
    )
    entropy = derive(
        bytes([4]) * 32, "hub.mailbox.retry.v1", "hpke-entropy",
        [store, header, blake3(inner).digest()],
    )
    plaintext = len(inner).to_bytes(4, "big") + inner + bytes(1008 - 4 - len(inner))
    encapsulation, ciphertext = hpke_seal(
        recipient_key(bytes([8]) * 32), entropy, b"hub.mailbox.outer.v1",
        transcript("hub.mailbox.outer.v1", [store, header]), plaintext,
    )
    print_vectors([
        ("inner_hash", blake3(inner).digest()),
        ("outer_entropy", entropy),
        ("outer_enc", encapsulation),
        ("outer_ciphertext_hash", blake3(ciphertext).digest()),
    ])


if __name__ == "__main__":
    fixture_store = bytes([0x11]) * 16
    request_vectors(fixture_store)
    outer_vectors(fixture_store)
