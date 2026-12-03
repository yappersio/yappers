// Mutation orchestration for the Space banner and the channel cover: the bridge command, then the
// list the summary lives on (the Space list for a banner, the Space's channel list for a cover),
// so a cover shows as changed only once the backend confirmed it and the list came back; its new
// operation id then reloads the image behind the old one (`coverImages.ts`).

import {
  scopedClearChannelCover,
  scopedClearSpaceBanner,
  scopedSetChannelCover,
  scopedSetSpaceBanner,
  type ScopedCoverWrite,
} from "../../bridge/scopedCoverBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";

import type { ScopedActionResult } from "./scopedSpaceActions";
import { fetchScopedSpaceChannels, fetchScopedSpaceList } from "./scopedSpaceQueries";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

export async function setScopedSpaceBannerAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  write: ScopedCoverWrite,
): Promise<ScopedActionResult> {
  try {
    await scopedSetSpaceBanner(spaceId, write);
    await fetchScopedSpaceList(store);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export async function clearScopedSpaceBannerAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
): Promise<ScopedActionResult> {
  try {
    await scopedClearSpaceBanner(spaceId);
    await fetchScopedSpaceList(store);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export async function setScopedChannelCoverAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  write: ScopedCoverWrite,
): Promise<ScopedActionResult> {
  try {
    await scopedSetChannelCover(spaceId, channelId, write);
    await fetchScopedSpaceChannels(store, spaceId);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export async function clearScopedChannelCoverAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
): Promise<ScopedActionResult> {
  try {
    await scopedClearChannelCover(spaceId, channelId);
    await fetchScopedSpaceChannels(store, spaceId);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}
