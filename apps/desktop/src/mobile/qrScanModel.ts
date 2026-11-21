import { classifyScopedSpaceLink, isFriendInvite, parseOpenIntent } from "../app/open-intents/parseOpenIntent";
import { parseInviteInput } from "../features/shortCodes/shortCode";

export type QrScanKind = "friend" | "space" | "pair" | "join";

/** `hub_core::limits::PAIRING_QR_VISIBLE_CHARS`: `hubpair:`/`hubjoin:` and up to 2,048 z-base-32 characters. */
export const PAIRING_QR_VISIBLE_CHARS = 2_056;

const ZBASE32_BODY = "[ybndrfg8ejkmcpqxot1uwisza345h769]+";

/**
 * UX-2: a typed pairing short code, `XXXXX-XXXXX`: ten Crockford base32 characters once dashes
 * and spaces drop, reading I and L as 1 and O as 0 as the backend does (`ShortCode::parse`).
 */
export function isPairingShortCode(raw: string): boolean {
  const chars = raw.trim().toUpperCase().replace(/[-\s]/gu, "").replace(/[IL]/gu, "1").replace(/O/gu, "0");
  return /^[0-9A-HJKMNP-TV-Z]{10}$/u.test(chars);
}

/** Cheap route validation only. Existing backend decoders remain authoritative. */
export function classifyScannedQr(raw: string, kind: QrScanKind): string | null {
  if (raw.length > 9000 || new TextEncoder().encode(raw).byteLength > 9000 || /[\u0000-\u001f\u007f]/u.test(raw)) return null;
  const value = raw.trim();
  if ((kind === "pair" || kind === "join") && isPairingShortCode(value)) return value;
  if (kind === "pair") return new RegExp(`^hubpair:${ZBASE32_BODY}$`, "u").test(value) && value.length <= PAIRING_QR_VISIBLE_CHARS ? value : null;
  if (kind === "join") return new RegExp(`^hubjoin:${ZBASE32_BODY}$`, "u").test(value) && value.length <= PAIRING_QR_VISIBLE_CHARS ? value : null;
  const input = parseInviteInput(value);
  if (input.kind === "code") return input.code;
  // A `yapp.contact/#` link arrives here as the raw code its fragment carries.
  const code = input.kind === "long" ? input.text : value;
  if (kind === "friend" && isFriendInvite(code)) return code;
  if (kind === "space" && classifyScopedSpaceLink(code) !== null) return code;
  const parsed = parseOpenIntent(value);
  if (!parsed.ok) return null;
  if (kind === "friend" && parsed.intent.kind === "add-friend") return parsed.intent.invite;
  if (kind === "space" && parsed.intent.kind === "join-space") return parsed.intent.link;
  return null;
}
