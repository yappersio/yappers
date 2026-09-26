import {
  classifyScopedSpaceLink,
  parseOpenIntent,
  type ScopedSpaceLinkKind,
} from "../../app/open-intents/parseOpenIntent";

const EMOJI_ONLY =
  /^(?:\p{Extended_Pictographic}|\p{Emoji_Presentation}|\p{Emoji_Modifier}|\p{Regional_Indicator}|\u200d|\ufe0f)+$/u;

export function isEmojiOnlyMessage(text: string): boolean {
  const compact = text.replace(/\s+/gu, "");
  return compact.length > 0 && EMOJI_ONLY.test(compact);
}

export interface SpaceInviteLinkMessage {
  kind: ScopedSpaceLinkKind;
  link: string;
}

/**
 * A message renders as a Space-invitation card (MVP plan section 2.4, DM
 * timeline item) only when its trimmed text is *exactly* one recognized
 * link -- a raw `hubinvite1:`/`hubjoin1:` link, or an
 * `iroh-hub://spaces/join?link=...` deep link wrapping one -- never for a
 * link merely present somewhere inside a longer message, which still
 * renders as plain text. The deep-link form is recognized by reusing
 * `parseOpenIntent` itself rather than re-parsing the URL here, so a
 * message body and an actual deep link agree on shape by construction; both
 * forms bottom out in `classifyScopedSpaceLink`, the one shared validator
 * `parseOpenIntent.ts` also uses for the `spaces/join` route. Like that
 * validator, this never decodes the ticket -- only its syntactic shape and,
 * for the deep-link form, which query key wrapped it.
 */
export function detectSpaceInviteLinkMessage(
  text: string,
): SpaceInviteLinkMessage | null {
  const trimmed = text.trim();
  const directKind = classifyScopedSpaceLink(trimmed);
  if (directKind !== null) return { kind: directKind, link: trimmed };

  const parsed = parseOpenIntent(trimmed);
  if (!parsed.ok) return null;
  const intent = parsed.intent;
  if (intent.kind !== "join-space") return null;
  const kind = classifyScopedSpaceLink(intent.link);
  return kind === null ? null : { kind, link: intent.link };
}
