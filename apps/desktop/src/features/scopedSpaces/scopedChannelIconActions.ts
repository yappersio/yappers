// Setting or clearing a channel's icon (test round 1, T19), from the channel's
// settings. One bridge command, then the already-tested channel list refetch,
// `scopedRoleActions.ts`'s own "call the bridge, then refetch" rule: nothing
// here writes a row by hand and the icon shows as changed only once the backend
// confirmed it and the list came back.

import { scopedUpdateChannel } from "../../bridge/scopedSpacesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";

import type { ScopedActionResult } from "./scopedSpaceActions";
import { fetchScopedSpaceChannels } from "./scopedSpaceQueries";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/**
 * Whether a choice of `next` is a save to start: none while another save runs (a second click on a
 * pick would race the first), and none for the icon the channel already has.
 */
export function channelIconSaveNeeded(
  saving: { icon: string | null } | null,
  next: string | null,
  current: string | null,
): boolean {
  return saving === null && next !== current;
}

/** Gives channel `channelId` the library icon `icon`, or clears its icon for `null`; needs `manage_channels`. */
export async function setScopedChannelIconAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  icon: string | null,
): Promise<ScopedActionResult> {
  try {
    await scopedUpdateChannel(spaceId, channelId, { icon });
    await fetchScopedSpaceChannels(store, spaceId);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}
