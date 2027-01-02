// Where a Yapp's standard `webxdc.sendToChat` draft waits for its composer
// (2026-11-24). The host stages a file as the conversation's attachment
// selection and emits one event; the DM or channel composer drains the event
// into its own draft and tray. Nothing here sends: the reader still presses
// Send.

import {
  webxdcDraftKey,
  type WebxdcDraftEvent,
  type WebxdcDraftTarget,
} from "../../bridge/webxdcBridge";

/** More than a reader could act on before the next app draft arrives. */
const MAX_PENDING = 8;

const pending = new Map<string, WebxdcDraftEvent[]>();
const listeners = new Set<() => void>();

function notify(): void {
  for (const listener of [...listeners]) listener();
}

export function receiveWebxdcDraft(draft: WebxdcDraftEvent): void {
  const key = webxdcDraftKey(draft.target);
  const queue = pending.get(key) ?? [];
  queue.push(draft);
  while (queue.length > MAX_PENDING) queue.shift();
  pending.set(key, queue);
  notify();
}

/** The oldest draft waiting for this conversation, without taking it. */
export function peekWebxdcDraft(target: WebxdcDraftTarget): WebxdcDraftEvent | null {
  return pending.get(webxdcDraftKey(target))?.[0] ?? null;
}

/** Takes the oldest draft for this conversation, if any. */
export function drainWebxdcDraft(target: WebxdcDraftTarget): WebxdcDraftEvent | null {
  const key = webxdcDraftKey(target);
  const queue = pending.get(key);
  if (queue === undefined || queue.length === 0) return null;
  const draft = queue.shift()!;
  if (queue.length === 0) pending.delete(key);
  return draft;
}

/** Drops every waiting draft, so an account swap never shows the last account's. */
export function clearWebxdcDrafts(): void {
  pending.clear();
}

/** Drops the drafts waiting for a locked chat: the DM with a peer, or any channel of a group. */
export function forgetWebxdcDrafts(peers: ReadonlySet<string>, rooms: ReadonlySet<string>): void {
  for (const [key, queue] of pending) {
    const target = queue[0]?.target;
    if (target !== undefined && (target.kind === "dm" ? peers.has(target.peerAccountId) : rooms.has(target.spaceId))) {
      pending.delete(key);
    }
  }
}

export function subscribeWebxdcDrafts(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** A composer holds at most this much Yapp-supplied draft text in all (one app draft's bound). */
export const MAX_WEBXDC_DRAFT_TEXT = 16_000;

/**
 * The app's text after what the reader already typed, as one draft. A draft that would take the
 * composer past `MAX_WEBXDC_DRAFT_TEXT` is dropped whole: a looping Yapp cannot bury the reader's
 * own text, and what the reader typed is never cut.
 */
export function mergeWebxdcDraftText(current: string, added: string): string {
  if (added.length === 0) return current;
  if (current.length === 0) return added.length > MAX_WEBXDC_DRAFT_TEXT ? current : neutralLead(added);
  if (current.length + 1 + added.length > MAX_WEBXDC_DRAFT_TEXT) return current;
  return `${current}\n${added}`;
}

/**
 * An app's text that opens a message never opens it as a slash command: a bot host parses a
 * message starting with "/" as a typed command with the sender's standing, and blank lines hide
 * where the text starts. Leading blank space goes and a "/" gets a zero-width space before it.
 */
function neutralLead(text: string): string {
  const trimmed = text.trimStart();
  if (trimmed.length === 0) return text;
  return trimmed.startsWith("/") ? `​${trimmed}` : text;
}
