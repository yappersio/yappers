// Space invitation links inside message text (test round 1, T7): where they are, so the parser
// keeps each whole (its letters include the underscore and the hyphen, which are also markup),
// and which of them get a card. Four forms are links: a raw invite link (`yapinvite1:...`), a
// raw join link (`yapjoin1:...`), the deep link that wraps one
// (`yappers://spaces/join?link=...`), and the shared link that wraps one
// (`https://yapp.contact/#yapinvite1:...` or `#yapjoin1:...`), and a Space code's link
// (`https://yapp.contact/space#XXXXX-XXXXX`, with or without the dash); the same rule that reads a whole
// message (`detectSpaceInviteLinkMessage`) decides each one, and this never decodes a ticket. A
// link is base64url, so a run of underscores right after one (the closing of `__link__`) reads as
// part of it; the marks that are not base64url (`**`, `~~`, `||`) end it.

import { SPACES_JOIN_OPEN_INTENT_MAX_URL_CHARS } from "../../app/open-intents/parseOpenIntent";
import { createMarkupParser } from "../../shared/ui/composite/messageMarkup/markupParser";
import { collectAtoms, type AtomNode } from "../../shared/ui/composite/messageMarkup/markupText";
import type { MarkupDocument, TextAtom } from "../../shared/ui/composite/messageMarkup/markupTypes";
import {
  detectSpaceInviteLinkMessage,
  type SpaceInviteLinkMessage,
} from "../messages/messagePresentation";

/** The word the parser keeps a Space link under. */
export const SPACE_LINK_TAG = "spaceLink";
/** At most this many cards under one message. */
export const MAX_INVITE_CARDS = 3;
/** A text is read for this many links at most. */
const MAX_SPACE_LINKS = 32;
/** A text is tried for this many candidates at most, however many of them turn out to be links. */
const MAX_CANDIDATES = 48;
/** How many trailing characters of a deep link are tried off before it is given up as invalid. */
const MAX_DEEP_LINK_TRIMS = 8;

const CANDIDATE = /(?:https?:\/\/)?yapp\.contact\/(?:space\/?)?#|yapinvite1:|yapjoin1:|yappers:\/\//giu;
const LINK_BODY = /[A-Za-z0-9_-]/u;
const WORD_BEFORE = /[A-Za-z0-9]/u;
const WHITESPACE = /\s/u;

/** Whether `prefix` is a URL that may carry the link in its fragment or query. */
function isWrappedPrefix(prefix: string): boolean {
  return prefix.startsWith("yappers://") || prefix.toLowerCase().includes("yapp.contact/");
}

/** Where the link that begins at `start` ends, or null when it is not one. */
function linkEnd(text: string, start: number, prefix: string): number | null {
  if (!isWrappedPrefix(prefix)) {
    let end = start + prefix.length;
    while (end < text.length && LINK_BODY.test(text[end]!)) end += 1;
    return detectSpaceInviteLinkMessage(text.slice(start, end)) === null ? null : end;
  }
  // A wrapped link is at most this long, so the scan never runs past it.
  const limit = Math.min(text.length, start + SPACES_JOIN_OPEN_INTENT_MAX_URL_CHARS);
  let end = start + prefix.length;
  while (end < limit && !WHITESPACE.test(text[end]!)) end += 1;
  // The words around a link ("...&link=yapinvite1:AAA.") end in punctuation, never a letter.
  for (let trims = 0; trims <= MAX_DEEP_LINK_TRIMS && end > start; trims += 1) {
    if (detectSpaceInviteLinkMessage(text.slice(start, end)) !== null) return end;
    if (LINK_BODY.test(text[end - 1]!)) return null;
    end -= 1;
  }
  return null;
}

/** The Space links of `text`, in order (the parser's `findAtoms`). */
export function findSpaceLinkAtoms(text: string): TextAtom[] {
  const atoms: TextAtom[] = [];
  if (!text.includes("yap")) return atoms;
  let cursor = 0;
  let tried = 0;
  for (const match of text.matchAll(CANDIDATE)) {
    if (atoms.length >= MAX_SPACE_LINKS || tried >= MAX_CANDIDATES) break;
    const start = match.index;
    if (start < cursor || (start > 0 && WORD_BEFORE.test(text[start - 1]!))) continue;
    tried += 1;
    const end = linkEnd(text, start, match[0]);
    if (end === null) continue;
    atoms.push({ start, end, tag: SPACE_LINK_TAG });
    cursor = end;
  }
  return atoms;
}

/** The parser of every message: markup, addresses and Space links. */
export const messageMarkup = createMarkupParser({ findAtoms: findSpaceLinkAtoms });

/** `text` with each Space invite or join link replaced by `label`; the link never reaches a preview. */
export function withoutSpaceLinks(text: string, label: string): string {
  let out = "";
  let cursor = 0;
  for (const atom of findSpaceLinkAtoms(text)) {
    out += `${text.slice(cursor, atom.start)}${label}`;
    cursor = atom.end;
  }
  return `${out}${text.slice(cursor)}`;
}

/** What a Space link atom stands for (`link` is the raw link, unwrapped from a deep link). */
export function spaceLinkOf(atom: Pick<AtomNode, "text">): SpaceInviteLinkMessage | null {
  return detectSpaceInviteLinkMessage(atom.text);
}

/**
 * The Space links of a message that get a card, in order: each link once, at most
 * `MAX_INVITE_CARDS`, none inside a spoiler or code.
 */
export function inviteCardLinks(document: MarkupDocument): SpaceInviteLinkMessage[] {
  const cards: SpaceInviteLinkMessage[] = [];
  for (const atom of collectAtoms(document, SPACE_LINK_TAG)) {
    const link = spaceLinkOf(atom);
    if (link === null || cards.some((card) => card.link === link.link)) continue;
    cards.push(link);
    if (cards.length === MAX_INVITE_CARDS) break;
  }
  return cards;
}
