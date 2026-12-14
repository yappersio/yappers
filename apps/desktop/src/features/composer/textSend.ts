// A text message leaving a composer (finding #63, 2026-12-14). Both chat composers (`ScopedComposer`,
// `MessageComposer`) send text through `sentDrafts.send`:
//
// - The sent text leaves the field and the kept draft at Enter, before the message is kept on this
//   device (FE-02). Clearing only once it was kept, and only if the field still held exactly it,
//   left it in place whenever a key landed during a slow keep: the next Enter sent it again with the
//   new words after it. Words typed onto the sent text before the clear stay, without it.
// - A keep that fails gives the text back: into the field, ahead of anything typed since, or into
//   the kept draft of a conversation left meanwhile. FE-02 holds: a message is never lost.
// - While the send is being kept, and for `SENT_ECHO_MS` after, the sent text cannot come back
//   whole: not by a jump of the field (an IME's composition end or a keyboard re-committing after
//   the clear) and not from a stale kept draft read when the composer mounts again. Typing the
//   same words again key by key is never caught.
// - One text send per conversation at a time: another waits (answers "busy"), it never doubles.

import { holdsSentDraft } from "./sentDraft";

/** How long after a send's keep the sent text is still taken for an echo. */
export const SENT_ECHO_MS = 2_000;

/** The field or the kept draft, changed only from its current value. */
export interface DraftSlot {
  update(change: (current: string) => string): void;
}

export interface TextSendFlow {
  /** The conversation (one send at a time, one echo guard). */
  key: string;
  submitted: string;
  field: DraftSlot;
  kept: DraftSlot;
  /** The composer that sent is still the one on screen for `key`. */
  isCurrent(): boolean;
  /** Keeps the message on this device and queues it (FE-02); rejects when it could not be kept. */
  keep(): Promise<unknown>;
  now(): number;
}

/** What stays once `submitted` went: words typed after it, never it (pure). */
export function afterSent(submitted: string, current: string): string {
  if (holdsSentDraft(submitted, current)) return "";
  const sent = submitted.trim();
  const held = current.trimStart();
  if (sent.length > 0 && held.startsWith(sent)) return held.slice(sent.length).trimStart();
  return current;
}

/** The field or draft after a send that failed: the text first, anything typed since after it (pure). */
export function restoreUnsent(submitted: string, current: string): string {
  if (current.trim().length === 0) return submitted;
  if (current.trimStart().startsWith(submitted.trim())) return current;
  return `${submitted}\n${current}`;
}

export interface SentDrafts {
  /** Sends `flow.submitted`; rejects with the keep's error once the text is given back. */
  send(flow: TextSendFlow): Promise<"sent" | "busy">;
  /** The field's next value from a change (`previous` is what it showed). */
  input(key: string, previous: string, next: string, now?: number): string;
  /** A kept draft read as a composer mounts. */
  restore(key: string, kept: string, now?: number): string;
  sending(key: string): boolean;
}

interface Sent {
  text: string;
  /** Echoes are dropped until then; infinite while the keep is pending. */
  until: number;
}

export function createSentDrafts(clock: () => number = () => Date.now()): SentDrafts {
  const flying = new Set<string>();
  const recent = new Map<string, Sent>();

  function echo(key: string, now: number): Sent | null {
    const sent = recent.get(key);
    if (sent === undefined) return null;
    if (now < sent.until) return sent;
    recent.delete(key);
    return null;
  }

  return {
    async send(flow) {
      if (flying.has(flow.key)) return "busy";
      flying.add(flow.key);
      const sent: Sent = { text: flow.submitted, until: Number.POSITIVE_INFINITY };
      recent.set(flow.key, sent);
      flow.field.update((current) => afterSent(flow.submitted, current));
      flow.kept.update((current) => afterSent(flow.submitted, current));
      try {
        await flow.keep();
      } catch (error) {
        if (recent.get(flow.key) === sent) recent.delete(flow.key);
        (flow.isCurrent() ? flow.field : flow.kept).update((current) => restoreUnsent(flow.submitted, current));
        throw error;
      } finally {
        flying.delete(flow.key);
      }
      sent.until = flow.now() + SENT_ECHO_MS;
      return "sent";
    },
    input(key, previous, next, now = clock()) {
      const sent = echo(key, now);
      // A key or two is typing; the sent text arriving at once is its echo.
      if (sent === null || next.length <= previous.length + 1) return next;
      return afterSent(sent.text, next);
    },
    restore(key, kept, now = clock()) {
      const sent = echo(key, now);
      return sent !== null && holdsSentDraft(sent.text, kept) ? "" : kept;
    },
    sending: (key) => flying.has(key),
  };
}

/** The app's guard, shared by every composer so a remount finds the same sends. */
export const sentDrafts = createSentDrafts();
