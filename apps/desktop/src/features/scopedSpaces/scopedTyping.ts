// Typing indicators in a Space channel (test round 1, T29d; plan slices S45b
// and S45c, ADR 0055 owner decisions 66 and 67): what a composer tells the
// backend while its user types, and what the line above the composer says of
// the people who type in the channel. No React, store or bridge calls: plain
// functions over the composer's text and the naming a Space view holds.
//
// Sending. `scopedSetTyping(true)` goes out on input, at most every five
// seconds (the backend repeats a signal at most every four, so a caller asking
// every five never loses one to a late clock), and `false` when the user
// sends, leaves the box (blur), clears it or leaves the channel. A signal is
// never retried or reported when it fails: typing is ephemeral and the next
// input tries again. Calls go out one at a time, in the order they were made,
// so a stop can never overtake the signal it ends.
//
// Showing. The backend's list of a channel's typers leaves out this account
// (every device of it), and the reader's blocked accounts as of the change it
// reports. A block that lands shows in a channel's next event only, so the
// line filters both again from the naming it holds now. With more than two
// typers the line names nobody.

import {
  scopedAuthor,
  scopedBlockedAuthors,
  type ScopedAuthorNaming,
} from "./scopedTimelineAdapter";

/** How often a composer may signal that its user types (`TYPING_REPEAT_MS` in `hub-core`). */
export const TYPING_SIGNAL_INTERVAL_MS = 5_000;

export interface TypingSenderDependencies {
  /** Tells the backend this device types (`true`) or stopped (`false`) in the sender's channel. */
  send(typing: boolean): Promise<void>;
  /** A monotonic clock in milliseconds. */
  now(): number;
}

/** One composer's outgoing typing signals. */
export interface TypingSender {
  /** The user changed the composer's text (never a text the app set itself). */
  input(text: string): void;
  /** The user sent, left the box or left the channel: the signal ends now if one is running. */
  stop(): void;
  /**
   * Whether the user writes a new message here. Where not (a read-only channel, an edit), a
   * signal running ends and input is ignored until it is true again. True at the start.
   */
  setEnabled(enabled: boolean): void;
  /**
   * A message the user sent has settled. The backend ends this device's typing when a send lands,
   * so a signal running for the next message is repeated on the very next input.
   */
  rearm(): void;
}

export function createTypingSender({ send, now }: TypingSenderDependencies): TypingSender {
  let enabled = true;
  let typing = false;
  let lastSignalMs = 0;
  const waiting: boolean[] = [];
  let running = false;

  function pump(): void {
    if (running) return;
    const next = waiting.shift();
    if (next === undefined) return;
    running = true;
    let done: Promise<void>;
    try {
      done = send(next);
    } catch {
      done = Promise.resolve();
    }
    void Promise.resolve(done)
      .catch(() => undefined)
      .then(() => {
        running = false;
        pump();
      });
  }

  function enqueue(value: boolean): void {
    // A repeat of the call still waiting adds nothing.
    if (waiting[waiting.length - 1] !== value) waiting.push(value);
    pump();
  }

  function stop(): void {
    if (!typing) return;
    typing = false;
    enqueue(false);
  }

  return {
    input(text) {
      if (!enabled) return;
      if (text.trim().length === 0) {
        stop();
        return;
      }
      const at = now();
      if (typing && at - lastSignalMs < TYPING_SIGNAL_INTERVAL_MS) return;
      typing = true;
      lastSignalMs = at;
      enqueue(true);
    },
    stop,
    setEnabled(next) {
      enabled = next;
      if (!next) stop();
    },
    rearm() {
      if (typing) lastSignalMs = Number.NEGATIVE_INFINITY;
    },
  };
}

/** A typer as the line names them. */
export interface TyperName {
  accountId: string;
  name: string;
  /** False when the name is only the account id's prefix: the Space knows no name for it. */
  known: boolean;
}

/**
 * The people the line names, in the order the backend gave (the most recent typer first): this
 * account and the accounts the reader blocks are left out, and every other typer is named as a
 * Space names its authors (`scopedAuthor`).
 */
export function shownTypers(
  accountIds: readonly string[],
  naming: ScopedAuthorNaming,
): TyperName[] {
  const blocked = scopedBlockedAuthors(naming.contacts);
  return accountIds
    .filter((accountId) => accountId !== naming.localAccountId && !blocked.has(accountId))
    .map((accountId) => {
      const author = scopedAuthor(accountId, naming);
      return { accountId, name: author.name, known: author.kind !== "id" };
    });
}

/**
 * `typers` with the names they had while they typed (pure over `remembered`, which it updates and
 * prunes to the people typing now). A member who leaves mid-sentence drops out of the Space's
 * names before the backend's next change takes them off the line; until then the line still
 * says who it was, not an account id's prefix.
 */
export function rememberTyperNames(
  typers: readonly TyperName[],
  remembered: Map<string, string>,
): TyperName[] {
  const current = new Set(typers.map((typer) => typer.accountId));
  for (const accountId of [...remembered.keys()]) {
    if (!current.has(accountId)) remembered.delete(accountId);
  }
  return typers.map((typer) => {
    if (typer.known) {
      remembered.set(typer.accountId, typer.name);
      return typer;
    }
    const name = remembered.get(typer.accountId);
    return name === undefined ? typer : { ...typer, name, known: true };
  });
}

/** The catalog's pieces of the line (`presence.typing`). */
export interface TypingWords {
  /** After a single name. */
  one: string;
  /** Between the first two of three names. */
  comma: string;
  /** Before the last of two or three names. */
  and: string;
  /** After two or three names. */
  two: string;
  /** The whole line for more than three typers, who are not named (P-PRESENCE-SCALE). */
  several: string;
}

/** One run of the line's text; a name is drawn bold. */
export interface TypingSegment {
  text: string;
  name: boolean;
}

/** The line for `typers` as text and names in order (pure); `null` when nobody types. */
export function typingSegments(
  typers: readonly TyperName[],
  words: TypingWords,
): TypingSegment[] | null {
  const [first, second, third, fourth] = typers;
  if (first === undefined) return null;
  if (second === undefined) {
    return [
      { text: first.name, name: true },
      { text: words.one, name: false },
    ];
  }
  if (third === undefined) {
    return [
      { text: first.name, name: true },
      { text: words.and, name: false },
      { text: second.name, name: true },
      { text: words.two, name: false },
    ];
  }
  if (fourth === undefined) {
    return [
      { text: first.name, name: true },
      { text: words.comma, name: false },
      { text: second.name, name: true },
      { text: words.and, name: false },
      { text: third.name, name: true },
      { text: words.two, name: false },
    ];
  }
  return [{ text: words.several, name: false }];
}
