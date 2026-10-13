# Crypto v1 known-answer tests

This directory holds backend-neutral known-answer test (KAT) inputs for the
Phase 02 cryptographic boundary. The files copy selected values from published
standards so every permitted provider must produce the same result.

Their presence does not approve a dependency or relax ADR 0005. The bounded
MVP HPKE exception is accepted, while its production audit blocker remains.

## Included vectors

- `rfc8032-ed25519-test-1.txt`: RFC 8032 section 7.1, Ed25519 test 1.
- `rfc9180-base-x25519-sha256-chacha.txt`: a selected RFC 9180 appendix A.2.1
  base-mode vector for DHKEM(X25519, HKDF-SHA256), HKDF-SHA256, and
  ChaCha20Poly1305.
- `rfc9180-psk-x25519-sha256-chacha.txt`: the matching RFC 9180 appendix A
  PSK-mode vector for the QR-pairing provider gate.
- `hub-pairing-psk-confirmation.txt`: Hub transcript/exporter schedule and
  bidirectional QR confirmation outputs over deterministic test keys.
- `rfc5869-sha256-test-1.txt`: RFC 5869 appendix A.1 HKDF-SHA256.
- `xchacha20poly1305-draft-a1.txt`: XChaCha20-Poly1305 draft appendix A.1.
- `argon2id-v19-kat.txt`: Argon2id v19 reference/draft KAT.
- `hub-account-zero-entropy.txt`: Hub account derivation from the standard
  all-zero 128-bit BIP39 entropy vector, independently recomputed with Python
  PBKDF2/HKDF and `cryptography` Ed25519.
- `hub-account-zero-entropy-24.txt`: official 24-word BIP39 vector plus the
  independently recomputed empty-passphrase Hub account derivation.
- `hub-protocol-crypto-v1.txt`: deterministic device binding, root authorize,
  pending (schema 2) root authorize and the new device's own `DEVICE_ACTIVATED`,
  manifest, root checkpoint, and encrypted packet canonical bytes.
- `vault-password-legacy-v1.hex`: deterministic legacy password-vault record
  consumed by the KDF migration test.

Sources:

- <https://www.rfc-editor.org/rfc/rfc8032.html#section-7.1>
- <https://www.rfc-editor.org/rfc/rfc9180.html#appendix-A.2.1>
- <https://www.rfc-editor.org/rfc/rfc5869.html#appendix-A.1>
- <https://datatracker.ietf.org/doc/html/draft-irtf-cfrg-xchacha#appendix-A.1>
- <https://datatracker.ietf.org/doc/draft-irtf-cfrg-argon2/>

All hexadecimal fields are lowercase and unprefixed. Empty values are written
as an empty value after `=`. Length fields are decimal byte counts unless a
field name says otherwise.

## Provider acceptance matrix

Before Phase 02 exits, tests must cover all of the following through Hub-owned
provider interfaces:

| Area | Required positive evidence | Required negative evidence |
| --- | --- | --- |
| BIP39 | Official 12-word and 24-word vectors; English import; Hub root derivation with empty BIP39 passphrase and exact domain labels | Invalid checksum, word count, language, and changed domain label |
| Ed25519 | RFC 8032 KAT; deterministic signing; strict verification | Changed message/signature/key, malformed encodings, weak or non-canonical inputs |
| X25519/HPKE | RFC 9180 setup, encapsulation, shared secret, key, nonce, seal/open, and export values | Wrong `info`, AAD, recipient key, encapsulated key, and tampered ciphertext |
| XChaCha20-Poly1305 | Published provider/libsodium KAT; round trip at size limits | Nonce/key length errors, changed AAD/ciphertext/tag, oversize plaintext |
| HKDF-SHA256 | RFC 5869 KAT plus every exact Hub domain label | Changed salt, context, output length, and domain label |
| Argon2id | RFC 9106/provider KAT and the ADR 0005 vault parameters | Out-of-policy parameters, wrong password/salt, allocation bound, interrupted unlock |
| RNG | Fallible OS RNG path and deterministic test injection | Provider failure propagates without key/nonce output or panic |
| Secrets | Zeroization tests where observable and redacted `Debug`/error paths | Secret bytes absent from logs, panics, serialization, and ordinary clones |

Hub-specific device-binding, envelope, vault, and governance vectors must be
generated, independently reviewed, and frozen here before their persisted or
signed formats are considered stable.
