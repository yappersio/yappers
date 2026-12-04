import {
  classifyScopedSpaceLink,
  parseOpenIntent,
  type ScopedSpaceLinkKind,
} from "../../app/open-intents/parseOpenIntent";
import { shareCodeFromLink } from "../shortCodes/shortCode";
import { emojiOnlyCount } from "../../shared/emoji/emojiUnicode";

const SCHEMELESS_SHARE_LINK = /^yapp\.contact\//iu;

export function isEmojiOnlyMessage(text: string): boolean {
  return emojiOnlyCount(text) !== null;
}

export interface SpaceInviteLinkMessage {
  /** `code`: a Space code (`XXXXX-XXXXX` or `YAPPERS:`) shared as a `yapp.contact/space#` link. */
  kind: ScopedSpaceLinkKind | "code";
  /** The raw link, or the code in its canonical form, which a preview and Join look up. */
  link: string;
}

/**
 * What a text is when its trimmed form is *exactly* one recognized Space
 * link -- a raw `yapinvite1:`/`yapjoin1:` link, a `yapp.contact/#` link
 * carrying one, an `yappers://spaces/join?link=...` deep link wrapping one, or
 * a Space code's `yapp.contact/space#` link (a short or lookup code, which
 * `parseOpenIntent` hands on in its canonical form) -- else null. It decides each candidate link of a message
 * (`messageBody/spaceLinks.ts`, which finds them in longer text and gives each
 * a card, test round 1, T7). The deep-link form is recognized by reusing
 * `parseOpenIntent` itself rather than re-parsing the URL here, so a message
 * body and an actual deep link agree on shape by construction; every form
 * bottoms out in `classifyScopedSpaceLink`, the one shared validator
 * `parseOpenIntent.ts` also uses for the `spaces/join` route. Like that
 * validator, this never decodes the ticket -- only its syntactic shape and,
 * for a wrapped form, which scheme or query key wrapped it.
 */
export function detectSpaceInviteLinkMessage(
  text: string,
): SpaceInviteLinkMessage | null {
  const trimmed = text.trim();
  const raw = shareCodeFromLink(trimmed) ?? trimmed;
  const directKind = classifyScopedSpaceLink(raw);
  if (directKind !== null) return { kind: directKind, link: raw };

  // A shared link pasted without its scheme opens as the `https` link it stands for.
  const parsed = parseOpenIntent(SCHEMELESS_SHARE_LINK.test(trimmed) ? `https://${trimmed}` : trimmed);
  if (!parsed.ok) return null;
  const intent = parsed.intent;
  if (intent.kind !== "join-space") return null;
  // `spaces/join` takes a long link or a Space code; anything it passed that is no long link is a code.
  return { kind: classifyScopedSpaceLink(intent.link) ?? "code", link: intent.link };
}
