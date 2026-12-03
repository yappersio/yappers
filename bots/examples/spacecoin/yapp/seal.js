// MIT License. Copyright (c) 2026 Yappers contributors.
//
// Answers only their member can read. Webxdc updates reach every member of the chat, so the
// person-hosted ledger seals each answer to the asking device: the request carries a P-256
// public key the device keeps in its own storage; the host derives an AES-GCM key with a fresh
// key pair of its own (ECDH) and sends the sealed answer with its public half. Other members
// see an id, an address and ciphertext, never a balance.

const subtle = () => globalThis.crypto.subtle;
const CURVE = { name: "ECDH", namedCurve: "P-256" };

function toBase64(bytes) {
  let text = "";
  for (const byte of new Uint8Array(bytes)) text += String.fromCharCode(byte);
  return btoa(text).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function fromBase64(text) {
  if (typeof text !== "string" || !/^[A-Za-z0-9_-]{1,8000}$/.test(text)) throw new Error("bad base64");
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

async function aesKey(privateKey, publicKey) {
  return subtle().deriveKey({ name: "ECDH", public: publicKey }, privateKey, { name: "AES-GCM", length: 256 }, false, [
    "encrypt",
    "decrypt",
  ]);
}

/** `value` sealed to the holder of `pk`: `{ epk, iv, ct }`. */
export async function seal(pk, value) {
  const recipient = await subtle().importKey("raw", fromBase64(pk), CURVE, false, []);
  const ephemeral = await subtle().generateKey(CURVE, true, ["deriveKey"]);
  const key = await aesKey(ephemeral.privateKey, recipient);
  const iv = globalThis.crypto.getRandomValues(new Uint8Array(12));
  const plain = new TextEncoder().encode(JSON.stringify(value));
  return {
    epk: toBase64(await subtle().exportKey("raw", ephemeral.publicKey)),
    iv: toBase64(iv),
    ct: toBase64(await subtle().encrypt({ name: "AES-GCM", iv }, key, plain)),
  };
}

/** The value sealed to `jwk`'s key, or null when it is not for this key. */
export async function unseal(jwk, sealed) {
  try {
    const own = await subtle().importKey("jwk", jwk, CURVE, false, ["deriveKey"]);
    const sender = await subtle().importKey("raw", fromBase64(sealed.epk), CURVE, false, []);
    const key = await aesKey(own, sender);
    const plain = await subtle().decrypt({ name: "AES-GCM", iv: fromBase64(sealed.iv) }, key, fromBase64(sealed.ct));
    return JSON.parse(new TextDecoder().decode(plain));
  } catch {
    return null;
  }
}
