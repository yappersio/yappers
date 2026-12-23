# Public test vectors

This directory contains deliberately public protocol fixtures and known-answer
vectors, including RFC 8032, RFC 5869, RFC 9180 and Argon2 test material.
The zero-entropy account/recovery examples, repeated-byte keys, mnemonic words,
passwords, identities and signed records are synthetic test inputs, never
credentials for an account or service. Do not use them as real secrets.

Golden wire records, cryptographic values and fuzz seeds are part of the
protocol compatibility tests. Their presence does not authorize copying real
user data into a fixture. Project-authored fixture code/data follows the code
license; published RFC vectors retain their upstream notices where applicable.
