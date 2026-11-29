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
// A Space invite or join link, a `YAPPERS:` lookup code or a `yapp.contact/#` link in the text is
// a capability: it becomes words ("Invite link", "Code", "Friend code"), never notice text a lock
// screen shows. A direct chat's raw code is a plain "Code" because the same prefix may name a
// friend or a Space; the `yapp.contact/#` spelling takes the friend code's words.
// A notice may also name the conversation a click on it opens (`noticeTarget.ts`); the watchers add
// it beside these words, and the locked notice names none.

import { withoutLookupCodes } from "../../features/messageBody/lookupCodes";
import { withoutSpaceLinks } from "../../features/messageBody/spaceLinks";
import { enCatalog } from "../../i18n/catalogs/en";
import { loadedCatalog } from "../../i18n/catalogs/loadCatalog";
import type { Locale } from "../../i18n/locale";
import type { MessageCatalog } from "../../i18n/types";
import type { NoticeTarget, NotificationHistory } from "./noticeTarget";

/** The wording the notifications use, from the catalog (`notifications.toast`). */
export type NotificationCopy = MessageCatalog["notifications"]["toast"];

export function notificationCopy(locale: Locale): NotificationCopy {
  return (loadedCatalog(locale) ?? enCatalog).notifications.toast;
}

export interface ChatLockNoticeCopy {
  noticeOne: string;
  noticeMany: string;
  /** H6: the locked app's notice body; the host puts it on every notice while the app is locked. */
  appLocked?: string;
}

export interface Notice {
  title: string;
  body: string;
  /** The conversation a click opens; none for a notice that names one, like the locked notice. */
  target?: NoticeTarget;
  history?: NotificationHistory;
  /** #173: the chat is locked; the bell keeps no row and the OS notice is content-free. */
  locked?: boolean;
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

/**
 * The text a notice may show of a message: links and codes hidden, one line, cut; empty when
 * hidden. `codeLabel` is what a raw lookup code becomes; the link spelling always reads as a
 * friend code.
 */
function messageExcerpt(copy: NotificationCopy, text: string, showContent: boolean, codeLabel: string): string {
  if (!showContent) return "";
  const withoutLinks = withoutSpaceLinks(text, copy.inviteLink);
  return noticeExcerpt(withoutLookupCodes(withoutLinks, { code: codeLabel, friendCode: copy.friendCode }));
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
  const text = messageExcerpt(copy, input.text, input.showContent, copy.code);
  return { title: input.sender, body: text.length > 0 ? text : copy.newMessage };
}

export function friendRequestNotice(copy: NotificationCopy, name: string): Notice {
  return { title: copy.friendRequestTitle, body: copy.friendRequestBody(name) };
}

/** Several requests in one short window: one notice with their count, not one per person. */
export function friendRequestsNotice(copy: NotificationCopy, count: string): Notice {
  return { title: copy.friendRequestsTitle, body: copy.friendRequestsBody(count) };
}

export function friendAcceptedNotice(copy: NotificationCopy, name: string): Notice {
  return { title: copy.friendAcceptedTitle, body: copy.friendAcceptedBody(name) };
}

/** The one notice a locked app shows, whatever the news. */
export function lockedNotice(copy: NotificationCopy): Notice {
  return { title: copy.lockedTitle, body: copy.lockedBody };
}

/** #173: the content-free notice a locked chat shows; `target` opens the gate prompt. */
export function chatLockedNotice(
  copy: NotificationCopy,
  target?: Notice["target"],
  words?: ChatLockNoticeCopy,
): Notice {
  const chatLockCopy = words ?? {
    noticeOne: copy.newMessage,
    noticeMany: copy.newMessages("{count}"),
  };
  return {
    title: copy.lockedTitle,
    body: chatLockCopy.noticeOne,
    target,
    locked: true,
  };
}
