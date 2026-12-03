#!/usr/bin/env python3
"""Sign a yappers-server release binary for `yappers-server update`, or a release's SHA256SUMS.

Usage:
    python sign-release.py --key PATH/update-signing.key --version 0.0.2 \
        --target x86_64-unknown-linux-gnu yappers-server
    python sign-release.py --key PATH/update-signing.key --version 0.0.2 --sums SHA256SUMS

Writes `<file>.sig` next to the file: padded base64 of the raw 64-byte
Ed25519 signature over
    b"yappers-server-update-v1\n" || version || "\n" || target || "\n" || sha256(binary)
which is what `crates/hub-self-update` verifies, or with `--sums` over
    b"yappers-release-sums-v1\n" || version || "\n" || sha256(SHA256SUMS)
which `deploy/docker/fetch-release.sh` verifies before it trusts any line of
SHA256SUMS (the mailbox, relay and push gateway binaries). The key file holds the
base64 32-byte seed; this script never prints it. Needs the `cryptography`
package.
"""

import argparse
import base64
import hashlib
import sys
from pathlib import Path

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives import serialization

DOMAIN = b"yappers-server-update-v1\n"
SUMS_DOMAIN = b"yappers-release-sums-v1\n"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--key", required=True, type=Path)
    parser.add_argument("--version", required=True)
    parser.add_argument("--target")
    parser.add_argument("--sums", action="store_true", help="sign a SHA256SUMS file")
    parser.add_argument("binary", type=Path)
    args = parser.parse_args()

    seed = base64.b64decode(args.key.read_text().strip(), validate=True)
    if len(seed) != 32:
        print("the key file must hold a base64 32-byte seed", file=sys.stderr)
        return 1
    key = Ed25519PrivateKey.from_private_bytes(seed)

    digest = hashlib.sha256(args.binary.read_bytes()).digest()
    if args.sums:
        if args.target is not None:
            print("--sums signs no target", file=sys.stderr)
            return 1
        message = SUMS_DOMAIN + args.version.encode() + b"\n" + digest
    elif args.target is None:
        print("--target is required for a binary", file=sys.stderr)
        return 1
    else:
        message = DOMAIN + args.version.encode() + b"\n" + args.target.encode() + b"\n" + digest
    signature = key.sign(message)
    key.public_key().verify(signature, message)

    sig_path = args.binary.with_name(args.binary.name + ".sig")
    sig_path.write_text(base64.b64encode(signature).decode() + "\n")
    public = key.public_key().public_bytes(
        serialization.Encoding.Raw, serialization.PublicFormat.Raw
    )
    print(f"wrote {sig_path} (public key {base64.b64encode(public).decode()})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
