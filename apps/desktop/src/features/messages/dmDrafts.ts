import { plainDraft } from "../composer/composerDraft";
import { textSends, type KeptDraft } from "../composer/textSend";

/** Shared text and version: a completion from an old composer cannot clear a reopened draft. */
export const dmDrafts = new Map<string, { value: string; generation: number; revision: number }>();
let generation = 0;

/** The conversation key a DM's sends and draft revisions go by (`composer/textSend.ts`). */
export function dmSendKey(key: string): string {
  return `dm:${key}`;
}

/** The DM's draft revision now, for a write that is current by construction. */
export function dmDraftRevision(key: string): number {
  return textSends.current(dmSendKey(key));
}

/** The kept draft of `key` as a composer opening it reads it; one written before a send is not (#63). */
export function dmDraft(key: string): string {
  return textSends.restore(dmSendKey(key), dmDrafts.get(key)).text;
}

/**
 * Keeps the draft of `key`; a write made under a revision older than the chat's is ignored (#63).
 * Without one, the write is the chat's current revision (a value merged into the latest draft).
 */
export function keepDmDraft(key: string, value: string, revision: number = dmDraftRevision(key)): void {
  if (!textSends.accepts(dmSendKey(key), revision)) return;
  dmDrafts.delete(key);
  dmDrafts.set(key, { value, generation: ++generation, revision });
  if (dmDrafts.size > 100) dmDrafts.delete(dmDrafts.keys().next().value!);
}

/** The kept draft as a send reads and writes it (a DM's draft has no references). */
export function dmKeptDraft(key: string): KeptDraft {
  return {
    read: () => plainDraft(dmDraft(key)),
    write: (draft, revision) => {
      if (draft.text.length === 0) {
        if (textSends.accepts(dmSendKey(key), revision)) dmDrafts.delete(key);
        return;
      }
      keepDmDraft(key, draft.text, revision);
    },
  };
}

export function clearDmDraft(key: string, submittedGeneration: number | undefined): boolean {
  if (dmDrafts.get(key)?.generation !== submittedGeneration) return false;
  dmDrafts.delete(key);
  return true;
}
/** Drops the kept draft of `key` whatever its version (the text it held was just sent). */
export function discardDmDraft(key: string): void {
  dmDrafts.delete(key);
}
