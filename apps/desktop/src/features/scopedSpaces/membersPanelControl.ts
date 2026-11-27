// The one control for a Space channel's context column (owner report 2026-11-23): a text
// channel's room header has a people icon, so it owns the column there; the shell's title-bar
// toggle leaves its slot empty. Every other page, and a voice or app channel, keeps the title-bar
// toggle as before.

import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";

/** Whether the room header on screen owns the context column's control. */
export function channelHeaderOwnsContextToggle(
  channelType: ScopedChannelSummary["channelType"] | null,
): boolean {
  return channelType === "text" || channelType === "forum";
}
