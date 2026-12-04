// MIT License. Copyright (c) 2026 Yappers contributors.
//
// Requests only the holder can read and answers only their member can read. Webxdc updates
// reach every member of the chat, so the person-hosted ledger seals both ways: the holder
// announces a P-256 public key and every request body is sealed to it; the request carries the
// asking device's own public key and its answer is sealed to that. Each seal derives an AES-GCM
// key with a fresh key pair (ECDH) and sends its public half. The plaintext is padded to a fixed
// size bucket first, so a ciphertext's length tells nothing about the action, the amount or the
// name inside. Other members see ids, addresses and ciphertext of one size.

const subtle = () => globalThis.crypto.subtle;
const CURVE = { name: "ECDH", namedCurve: "P-256" };

function toBase64(bytes) {
  let text = "";
  for (const byte of new Uint8Array(bytes)) text += String.fromCharCode(byte);
  return btoa(text).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function fromBase64(text) {
  if (typeof text !== "string" || !/^[A-Za-z0-9_-]{1,16000}$/.test(text)) throw new Error("bad base64");
  const padded = text.replace(/-/g, "+").replace(/_/g, "/") + "=".repeat((4 - (text.length % 4)) % 4);
  return Uint8Array.from(atob(padded), (char) => char.charCodeAt(0));
}

/** A device key pair: `{ pk, jwk }`, the public key to send and the private key to keep. */
export async function newKeyPair() {
  const pair = await subtle().generateKey(CURVE, true, ["deriveKey"]);
  return {
    pk: toBase64(await subtle().exportKey("raw", pair.publicKey)),
    jwk: await subtle().exportKey("jwk", pair.privateKey),
  };
}

/** Whether `pk` looks like a raw P-256 public key (65 bytes). */
export function isPublicKey(pk) {
  try {
    return fromBase64(pk).length === 65;
  } catch {
    return false;
  }
}

/** Whether `pair` looks like a device key pair `newKeyPair` made. */
export function isKeyPair(pair) {
  const jwk = pair?.jwk;
  return (
    isPublicKey(pair?.pk) &&
    Boolean(jwk) &&
    jwk.kty === "EC" &&
    jwk.crv === "P-256" &&
    ["d", "x", "y"].every((field) => typeof jwk[field] === "string" && jwk[field].length <= 64)
  );
}

async function aesKey(privateKey, publicKey) {
  return subtle().deriveKey({ name: "ECDH", public: publicKey }, privateKey, { name: "AES-GCM", length: 256 }, false, [
    "encrypt",
    "decrypt",
  ]);
}

/** Plaintext sizes a seal pads to: every request and answer fits the first. */
export const BUCKETS = Object.freeze([512, 2048, 8192]);

/** `text`'s bytes padded with spaces (JSON ignores them) to the smallest bucket that holds it. */
function padded(text) {
  const bytes = new TextEncoder().encode(text);
  const size = BUCKETS.find((bucket) => bucket >= bytes.length) ?? Math.ceil(bytes.length / 8192) * 8192;
  const out = new Uint8Array(size).fill(0x20);
  out.set(bytes);
  return out;
}

/** The authenticated context a seal is bound to, when there is one. */
function context(aad) {
  return aad === undefined ? {} : { additionalData: new TextEncoder().encode(aad) };
}

/**
 * `value` sealed to the holder of `pk`, padded: `{ epk, iv, ct }`. `aad` binds the seal to its
 * sender (a copy of the ciphertext under another sender or answer key does not open).
 */
export async function seal(pk, value, aad) {
  const recipient = await subtle().importKey("raw", fromBase64(pk), CURVE, false, []);
  const ephemeral = await subtle().generateKey(CURVE, true, ["deriveKey"]);
  const key = await aesKey(ephemeral.privateKey, recipient);
  const iv = globalThis.crypto.getRandomValues(new Uint8Array(12));
  const plain = padded(JSON.stringify(value));
  return {
    epk: toBase64(await subtle().exportKey("raw", ephemeral.publicKey)),
    iv: toBase64(iv),
    ct: toBase64(await subtle().encrypt({ name: "AES-GCM", iv, ...context(aad) }, key, plain)),
  };
}

/** The value sealed to `jwk`'s key, or null when it is not for this key. */
export async function unseal(jwk, sealed, aad) {
  try {
    const own = await subtle().importKey("jwk", jwk, CURVE, false, ["deriveKey"]);
    const sender = await subtle().importKey("raw", fromBase64(sealed.epk), CURVE, false, []);
    const key = await aesKey(own, sender);
    const plain = await subtle().decrypt({ name: "AES-GCM", iv: fromBase64(sealed.iv), ...context(aad) }, key, fromBase64(sealed.ct));
    return JSON.parse(new TextDecoder().decode(plain).trimEnd());
  } catch {
    return null;
  }
}
