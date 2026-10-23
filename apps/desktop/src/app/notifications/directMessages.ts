// Which direct messages of a friend are news (plan slice T5). Pure: a conversation's loaded
// messages and the read marks go in, with the newest sequence the watcher already looked at; the
// incoming messages to tell the reader about come out. A message is news when the friend wrote it
// (an outgoing message is the reader's or another device's), neither read mark covers it -- the
// archive sequence one, which already counts the reader's own live replies, and the synchronized
// timestamp one another device of the account wrote -- and it is new to the watcher: past the
// sequence it looked at, or -- the first time it sees the conversation -- admitted on this device
// after the watcher started (`admittedAtMs` is this device's own clock, so the mailbox backlog of
// an earlier run is not news).

import type { ConversationMessageSnapshot } from "../../bridge/backend";
import { compareDecimalStrings } from "../../features/messages/messagesModel";

export interface NewDirectMessagesInput {
  /** The newest archive sequence looked at; `undefined` the first time the conversation is seen. */
  seen: string | undefined;
  /** The conversation's loaded messages, newest first. */
  messages: readonly ConversationMessageSnapshot[];
  readThroughSeq: string | null;
  /** The newest creation time another device of the account read through, if any. */
  readThroughCreatedAtMs: number | null;
  /** When the watcher started, in this device's Unix milliseconds. */
  startedAtMs: number;
}

export interface NewDirectMessages {
  /** The messages to tell the reader about, newest first. */
  fresh: ConversationMessageSnapshot[];
  /** The newest archive sequence now looked at. */
  seen: string | undefined;
}

export function detectNewDirectMessages(input: NewDirectMessagesInput): NewDirectMessages {
  const { seen, messages, readThroughSeq, readThroughCreatedAtMs, startedAtMs } = input;
  const fresh = messages.filter(
    (message) =>
      message.direction === "incoming" &&
      (readThroughSeq === null || compareDecimalStrings(message.archiveSeq, readThroughSeq) > 0) &&
      (readThroughCreatedAtMs === null || message.createdAtMs > readThroughCreatedAtMs) &&
      (seen === undefined
        ? message.admittedAtMs >= startedAtMs
        : compareDecimalStrings(message.archiveSeq, seen) > 0),
  );
  let newest = seen;
  for (const message of messages) {
    if (newest === undefined || compareDecimalStrings(message.archiveSeq, newest) > 0) {
      newest = message.archiveSeq;
    }
  }
  return { fresh, seen: newest };
}
