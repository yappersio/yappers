import { create } from "zustand";

import { GIPHY_ENABLED } from "./giphyConfig";

/** The three tabs a picker can show, in order. */
export const EXPRESSION_TABS = ["gif", "sticker", "emoji"] as const;
export type ExpressionTab = (typeof EXPRESSION_TABS)[number];

/** The tabs this build shows: no GIF tab while GIPHY is hidden. */
export function visibleExpressionTabs(giphyEnabled = GIPHY_ENABLED): readonly ExpressionTab[] {
  return giphyEnabled ? EXPRESSION_TABS : EXPRESSION_TABS.filter((tab) => tab !== "gif");
}

/** The tab a picker shows for `tab`: GIFs fall to Stickers while GIPHY is hidden. */
export function shownExpressionTab(tab: ExpressionTab, giphyEnabled = GIPHY_ENABLED): ExpressionTab {
  return tab === "gif" && !giphyEnabled ? "sticker" : tab;
}

/**
 * Session-only expression state: the last tab a picker showed, whether the
 * privacy dialog was accepted for this app run, and the received GIFs the
 * reader chose to reveal. Nothing here is kept in browser or account storage
 * or synced; a restart returns every field to its first value.
 */
export interface ExpressionSessionState {
  lastTab: ExpressionTab;
  pickerConfirmed: boolean;
  autoShowReceived: boolean;
  revealed: ReadonlySet<string>;
  setLastTab(tab: ExpressionTab): void;
  confirmPicker(): void;
  setAutoShowReceived(autoShow: boolean): void;
  reveal(messageId: string): void;
  reset(): void;
}

export const useExpressionSession = create<ExpressionSessionState>((set) => ({
  lastTab: "emoji",
  pickerConfirmed: false,
  autoShowReceived: false,
  revealed: new Set(),
  setLastTab: (lastTab) => set({ lastTab }),
  confirmPicker: () => set({ pickerConfirmed: true }),
  setAutoShowReceived: (autoShowReceived) => set({ autoShowReceived }),
  reveal: (messageId) =>
    set((state) => ({ revealed: new Set([...state.revealed, messageId]) })),
  reset: () =>
    set({
      lastTab: "emoji",
      pickerConfirmed: false,
      autoShowReceived: false,
      revealed: new Set(),
    }),
}));

/** Whether a GIF may load at all: a missing or failed setting is private (fail closed). */
export function giphyAllowed(
  settings: { connectionPrivacy?: string; readFailed?: boolean } | null | undefined,
): boolean {
  return settings !== null && settings !== undefined && settings.readFailed !== true
    && settings.connectionPrivacy === "standard";
}

/** Whether activating the GIF tab must ask first. Fail closed: a missing setting asks too. */
export function needsGifPrivacy(
  settings: { connectionPrivacy?: string; readFailed?: boolean } | null | undefined,
  confirmed: boolean,
): boolean {
  return !giphyAllowed(settings) && !confirmed;
}
