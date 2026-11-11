// What a system notification says (plan slice T5). Pure: the localized wording (`NotificationCopy`,
// the catalog's `notifications.toast`) and the facts go in; a title and a body come out.
//   - A Space channel message: the title is "Space > #channel"; the body is the message text,
//     with the sender's name in front when the device knows one, or "New message" when the reader
//     turned "show message content" off.
//   - A direct message: the title is the sender; the body is the text, or "New message".
//   - A friend request and its acceptance: their own title and a line naming the person.
//   - Anything while the app is locked (test round 1, T30): one fixed notice that tells of news
//     and nothing of it -- no person, Space, channel or text.
// Text is folded to one line and cut, so a long message or an attachment list stays a notification.
// A Space invite or join link, a `YAPPERS:` lookup code or a `yappers.io/#` link in the text is a
// capability: it becomes words ("Invite link", "Friend code"), never notice text a lock screen
// shows. A notice may also name the conversation a click on it opens (`noticeTarget.ts`); the
// watchers add it beside these words, and the locked notice names none.

import { withoutSpaceLinks } from "../../features/messageBody/spaceLinks";
import {
  PERMANENT_CODE_BODY_LENGTH,
  PERMANENT_CODE_LINK_HOST,
  PERMANENT_CODE_PREFIX,
  isLookupCodeBody,
} from "../../features/shortCodes/shortCode";
import type { MessageCatalog } from "../../i18n/types";
import { notificationsMessages as en } from "../../i18n/catalogs/en/notifications";
import { notificationsMessages as tr } from "../../i18n/catalogs/tr/notifications";
import type { NoticeTarget, NotificationHistory } from "./noticeTarget";

/** The wording the notifications use, from the catalog (`notifications.toast`). */
export type NotificationCopy = MessageCatalog["notifications"]["toast"];

export function notificationCopy(locale: string): NotificationCopy {
  return (locale === "tr" ? tr : en).toast;
}

export interface Notice {
  title: string;
  body: string;
  /** The conversation a click opens; none for a notice that names one, like the locked notice. */
  target?: NoticeTarget;
  history?: NotificationHistory;
}

/** The longest body, in characters; a system notification shows about three lines. */
export const MAX_NOTICE_BODY = 160;
const ELLIPSIS = "\u{2026}";

/** `text` on one line, cut at `max` characters with an ellipsis; empty stays empty. */
export function noticeExcerpt(text: string, max: number = MAX_NOTICE_BODY): string {
  const line = text.replace(/\s+/gu, " ").trim();
  const characters = Array.from(line);
  if (characters.length <= max) return line;
  return `${characters.slice(0, max - 1).join("").trimEnd()}${ELLIPSIS}`;
}

/** A lookup code's body character, as a message may spell it. */
const CODE_BODY_CHARACTER = /[A-Za-z0-9]/u;
/** What may stand between a code's groups in a pasted message (as in `shortCode.ts`). */
const CODE_SEPARATOR = /[\s\-\u2010-\u2015\u2212]/u;
/** A word character before a prefix means it is no code (as the Space link scanner reads links). */
const WORD_BEFORE = /[A-Za-z0-9]/u;

function escaped(text: string): string {
  return text.replace(/[.*+?^${}()|[\]\\]/gu, "\\$&");
}

const CODE_PREFIX = new RegExp(escaped(PERMANENT_CODE_PREFIX), "giu");
const CODE_LINK_PREFIX = new RegExp(`(?:https?:\\/\\/)?${escaped(PERMANENT_CODE_LINK_HOST)}`, "giu");

/**
 * Where the lookup code whose body starts at `start` ends, or null when no whole code follows (a
 * cut or mistyped paste). The body may be in any case and grouped with spaces, dashes or the
 * Unicode hyphens; a trailing separator is not part of it.
 */
function lookupCodeEnd(text: string, start: number): number | null {
  let at = start;
  let body = "";
  let end = start;
  while (at < text.length && body.length < PERMANENT_CODE_BODY_LENGTH) {
    const character = text.charAt(at);
    if (CODE_BODY_CHARACTER.test(character)) {
      body += character;
      at += 1;
      end = at;
    } else if (CODE_SEPARATOR.test(character)) {
      at += 1;
    } else {
      return null;
    }
  }
  // A code's body is exactly 26 characters: a longer run is some other text, not a cut code.
  if (end < text.length && CODE_BODY_CHARACTER.test(text.charAt(end))) return null;
  return isLookupCodeBody(body.toUpperCase()) ? end : null;
}

/** `text` with each whole code behind `prefix` replaced by `label`; other text stays as it is. */
function withoutPrefixedCodes(text: string, prefix: RegExp, label: string): string {
  let out = "";
  let cursor = 0;
  for (const match of text.matchAll(prefix)) {
    const start = match.index;
    if (start < cursor || (start > 0 && WORD_BEFORE.test(text[start - 1]!))) continue;
    const end = lookupCodeEnd(text, start + match[0].length);
    if (end === null) continue;
    out += `${text.slice(cursor, start)}${label}`;
    cursor = end;
  }
  return `${out}${text.slice(cursor)}`;
}

/**
 * `text` with every lookup code read as words: a raw code becomes `codeLabel` (an invite in a
 * channel, a friend code in a direct chat), and the `yappers.io/#` link spelling -- with or
 * without a scheme -- always a friend code.
 */
function withoutLookupCodes(text: string, codeLabel: string, friendCodeLabel: string): string {
  const withoutLinks = withoutPrefixedCodes(text, CODE_LINK_PREFIX, friendCodeLabel);
  return withoutPrefixedCodes(withoutLinks, CODE_PREFIX, codeLabel);
}

/**
 * The text a notice may show of a message: links and codes hidden, one line, cut; empty when
 * hidden. `codeLabel` is what a raw lookup code becomes; the link spelling always reads as a
 * friend code.
 */
function messageExcerpt(copy: NotificationCopy, text: string, showContent: boolean, codeLabel: string): string {
  if (!showContent) return "";
  const withoutLinks = withoutSpaceLinks(text, copy.inviteLink);
  return noticeExcerpt(withoutLookupCodes(withoutLinks, codeLabel, copy.friendCode));
}

export interface ChannelNoticeInput {
  /** `null` while the Space's name is not known. */
  spaceName: string | null;
  channelName: string;
  /** The sender's name, when the device knows one. */
  sender: string | null;
  /** The message as the timeline shows it in one line (empty when it has no readable content). */
  text: string;
  mention: boolean;
  showContent: boolean;
}

export function channelNotice(copy: NotificationCopy, input: ChannelNoticeInput): Notice {
  const title =
    input.spaceName === null || input.spaceName.trim().length === 0
      ? copy.channelOnlyTitle(input.channelName)
      : copy.channelTitle(input.spaceName, input.channelName);
  const text = messageExcerpt(copy, input.text, input.showContent, copy.inviteLink);
  if (text.length === 0) return { title, body: input.mention ? copy.newMention : copy.newMessage };
  const sender = input.sender?.trim() ?? "";
  if (sender.length === 0) return { title, body: text };
  const body = input.mention ? copy.mentionBody(sender, text) : copy.channelBody(sender, text);
  return { title, body };
}

export interface DirectNoticeInput {
  sender: string;
  text: string;
  showContent: boolean;
}

export function directNotice(copy: NotificationCopy, input: DirectNoticeInput): Notice {
  const text = messageExcerpt(copy, input.text, input.showContent, copy.friendCode);
  return { title: input.sender, body: text.length > 0 ? text : copy.newMessage };
}

export function friendRequestNotice(copy: NotificationCopy, name: string): Notice {
  return { title: copy.friendRequestTitle, body: copy.friendRequestBody(name) };
}

export function friendAcceptedNotice(copy: NotificationCopy, name: string): Notice {
  return { title: copy.friendAcceptedTitle, body: copy.friendAcceptedBody(name) };
}

/** The one notice a locked app shows, whatever the news. */
export function lockedNotice(copy: NotificationCopy): Notice {
  return { title: copy.lockedTitle, body: copy.lockedBody };
}
