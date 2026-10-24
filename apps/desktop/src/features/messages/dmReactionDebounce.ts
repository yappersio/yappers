import type { ScopedReaction } from "../../bridge/scopedMessageDto";

/** #51: how long a DM reaction toggle waits before it is sent. */
export const DM_REACTION_DEBOUNCE_MS = 2_000;

/** One emoji's toggles in the debounce window: the local reaction before them and after the last. */
export interface PendingReaction {
  readonly initial: boolean;
  readonly latest: boolean;
}

/** The chips with each pending toggle applied on top of the archived ones. */
export function applyPendingReactions(
  actual: readonly ScopedReaction[],
  pending: ReadonlyMap<string, PendingReaction>,
): readonly ScopedReaction[] {
  if (pending.size === 0) return actual;
  let chips = [...actual];
  for (const [emoji, { latest }] of pending) {
    const existing = chips.find((chip) => chip.emoji === emoji);
    if ((existing?.reactedByMe ?? false) === latest) continue;
    const count = (existing?.count ?? 0) + (latest ? 1 : -1);
    if (count <= 0) {
      chips = chips.filter((chip) => chip.emoji !== emoji);
    } else if (existing === undefined) {
      chips.push({ emoji, count, reactedByMe: latest });
    } else {
      chips = chips.map((chip) => chip.emoji === emoji ? { emoji, count, reactedByMe: latest } : chip);
    }
  }
  return chips;
}

/** The toggles that end somewhere other than where they began: the only ones sent. */
export function changedReactions(pending: ReadonlyMap<string, PendingReaction>): [string, boolean][] {
  return [...pending].filter(([, toggle]) => toggle.latest !== toggle.initial)
    .map(([emoji, toggle]) => [emoji, toggle.latest]);
}

/** What sending one window's toggles came to. */
export interface SentReactions {
  /** At least one toggle waits in the outbox. */
  readonly queued: boolean;
  /** The first toggle that failed, if any; the others were still sent. */
  readonly error: unknown;
  readonly failed: boolean;
}

/**
 * G2-01: sends every toggle of a window, one after another, whatever happens to the row meanwhile
 * (leaving the chat unmounts it) and whether an earlier one failed. Only the outcome's display
 * belongs to the row.
 */
export async function sendReactionToggles(
  toggles: readonly (readonly [string, boolean])[],
  send: (emoji: string, present: boolean) => Promise<{ readonly outboxPending: boolean }>,
): Promise<SentReactions> {
  let queued = false, failed = false, error: unknown = undefined;
  for (const [emoji, present] of toggles) {
    try {
      if ((await send(emoji, present)).outboxPending) queued = true;
    } catch (cause) {
      if (!failed) error = cause;
      failed = true;
    }
  }
  return { queued, error, failed };
}
