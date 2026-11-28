// A bot message's interaction state (docs/design/bot-accounts.md, "Interactions"): one press or
// choice in flight per message, its answer, and what the reader sees of it. Pure, so the row's
// component only renders it.

import type {
  BotCallCode,
  BotEmbed,
  BotEmbedColor,
  BotInteractionResponse,
  BotSelect,
} from "../../../bridge/scopedBotMessagesBridge";

/** A private answer from the bot, shown only to this reader and never stored. */
export interface BotEphemeralNote {
  id: number;
  text?: string;
  embeds: BotEmbed[];
}

export interface BotInteractionState {
  /** The custom id of the press or choice in flight, or null. */
  pending: string | null;
  /** The last failure, shown as one line under the components. */
  failure: BotCallCode | null;
  /** The bot's private answers, newest last. */
  ephemerals: BotEphemeralNote[];
  next: number;
}

/** The most private answers one message keeps on screen; the oldest goes first. */
export const MAX_EPHEMERALS = 3;

export const IDLE: BotInteractionState = { pending: null, failure: null, ephemerals: [], next: 1 };

/** The state with `customId` in flight, or null while another press waits. */
export function startPress(state: BotInteractionState, customId: string): BotInteractionState | null {
  if (state.pending !== null) return null;
  return { ...state, pending: customId, failure: null };
}

/** The state once the bot answered (or the call failed). */
export function finishPress(state: BotInteractionState, response: BotInteractionResponse): BotInteractionState {
  const settled = { ...state, pending: null };
  switch (response.kind) {
    case "ack":
      return { ...settled, failure: null };
    case "ephemeral":
      return {
        ...settled,
        failure: null,
        ephemerals: [
          ...settled.ephemerals,
          { id: settled.next, ...(response.text === undefined ? {} : { text: response.text }), embeds: response.embeds },
        ].slice(-MAX_EPHEMERALS),
        next: settled.next + 1,
      };
    case "failed":
      return { ...settled, failure: response.code };
  }
}

/** The state without the private answer `id`. */
export function dismissEphemeral(state: BotInteractionState, id: number): BotInteractionState {
  return { ...state, ephemerals: state.ephemerals.filter((note) => note.id !== id) };
}

/** Whether `chosen` is a choice the menu takes: `min` to `max` of its own distinct options. */
export function selectReady(select: BotSelect, chosen: readonly string[]): boolean {
  const unique = new Set(chosen);
  return (
    unique.size === chosen.length &&
    chosen.length >= Math.max(select.min, 1) &&
    chosen.length <= select.max &&
    chosen.every((value) => select.options.some((option) => option.value === value))
  );
}

/** The CSS colour of an embed's edge: an accent index the look maps, or the bot's RGB. */
export function embedEdge(color: BotEmbedColor | undefined): string | undefined {
  if (color === undefined) return undefined;
  if (color.kind === "rgb") return color.hex;
  const palette = [
    "var(--hub-accent-primary)",
    "var(--hub-state-info)",
    "var(--hub-state-success)",
    "var(--hub-state-warning)",
    "var(--hub-state-danger)",
    "var(--hub-accent-strong)",
    "var(--hub-state-pending)",
    "var(--hub-border-strong)",
  ];
  return palette[color.index] ?? palette[0];
}

/** Inline fields share a row three at a time; any other field takes a row of its own. */
export function fieldRows<T extends { inline: boolean }>(fields: readonly T[]): T[][] {
  const rows: T[][] = [];
  for (const field of fields) {
    const last = rows.at(-1);
    if (field.inline && last !== undefined && last.length < 3 && last.every((held) => held.inline)) {
      last.push(field);
    } else {
      rows.push([field]);
    }
  }
  return rows;
}
