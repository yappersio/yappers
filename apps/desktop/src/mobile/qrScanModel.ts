import { classifyScopedSpaceLink, isFriendInvite, parseOpenIntent } from "../app/open-intents/parseOpenIntent";
import { parseInviteInput } from "../features/shortCodes/shortCode";

export type QrScanKind = "friend" | "space" | "pair";

/** Cheap route validation only. Existing backend decoders remain authoritative. */
export function classifyScannedQr(raw: string, kind: QrScanKind): string | null {
  if (raw.length > 9000 || new TextEncoder().encode(raw).byteLength > 9000 || /[\u0000-\u001f\u007f]/u.test(raw)) return null;
  const value = raw.trim();
  if (kind === "pair") return /^hubpair:[ybndrfg8ejkmcpqxot1uwisza345h769]+$/u.test(value) && value.length <= 1647 ? value : null;
  const input = parseInviteInput(value);
  if (input.kind === "code") return input.code.replaceAll("-", "").length === (kind === "friend" ? 10 : 8) ? input.code : null;
  if (kind === "friend" && isFriendInvite(value)) return value;
  if (kind === "space" && classifyScopedSpaceLink(value) !== null) return value;
  const parsed = parseOpenIntent(value);
  if (!parsed.ok) return null;
  if (kind === "friend" && parsed.intent.kind === "add-friend") return parsed.intent.invite;
  if (kind === "space" && parsed.intent.kind === "join-space") return parsed.intent.link;
  return null;
}
