// Mutation orchestration for categories and channel ordering (ADR 0055 plan
// slice S7b2c, brief item 5). Every action here calls exactly one bridge
// command and then re-runs `fetchScopedSpaceChannels` -- categories and
// channel placement both live in that one cached entry
// (`ScopedSpaceChannelsEntry`), the same "one authoritative refetch, no
// synthetic local write" rule `scopedSpaceActions.ts` already documents for
// its own channel/message actions.

import {
  scopedArchiveCategory,
  scopedCreateCategory,
  scopedMoveChannel,
  scopedMoveChannelAndSync,
  scopedRenameCategory,
} from "../../bridge/scopedCategoriesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { uiSound } from "../../app/sounds/uiSounds";

import type { ScopedChannelMoveNeighbors } from "./scopedChannelOrder";
import type { ScopedActionResult } from "./scopedSpaceActions";
import { fetchScopedSpaceChannels } from "./scopedSpaceQueries";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

export async function createScopedCategoryAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  name: string,
): Promise<{ ok: true; categoryId: string } | { ok: false; errorCode: string }> {
  try {
    const response = await scopedCreateCategory(spaceId, name);
    await fetchScopedSpaceChannels(store, spaceId);
    uiSound("created");
    return { ok: true, categoryId: response.categoryId };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export async function renameScopedCategoryAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  categoryId: string,
  name: string,
): Promise<ScopedActionResult> {
  try {
    await scopedRenameCategory(spaceId, categoryId, name);
    await fetchScopedSpaceChannels(store, spaceId);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export async function archiveScopedCategoryAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  categoryId: string,
): Promise<ScopedActionResult> {
  try {
    await scopedArchiveCategory(spaceId, categoryId);
    await fetchScopedSpaceChannels(store, spaceId);
    uiSound("deleted");
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

/** `categoryId` is the channel's destination bucket (`null` for uncategorised); `neighbors` names its new siblings there, computed by `scopedChannelOrder.ts` from that bucket's current order. */
export async function moveScopedChannelAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  categoryId: string | null,
  neighbors: ScopedChannelMoveNeighbors,
): Promise<ScopedActionResult> {
  try {
    await scopedMoveChannel(
      spaceId,
      channelId,
      categoryId,
      neighbors.afterChannelId,
      neighbors.beforeChannelId,
    );
    await fetchScopedSpaceChannels(store, spaceId);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

/** `moveScopedChannelAction` into a category, with the channel following that category's permissions in the same batch (needs `manage_roles`); `synced` is false when only the move was made. */
export async function moveAndSyncScopedChannelAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  categoryId: string,
  neighbors: ScopedChannelMoveNeighbors,
): Promise<{ ok: true; synced: boolean } | { ok: false; errorCode: string }> {
  try {
    const { synced } = await scopedMoveChannelAndSync(
      spaceId,
      channelId,
      categoryId,
      neighbors.afterChannelId,
      neighbors.beforeChannelId,
    );
    await fetchScopedSpaceChannels(store, spaceId);
    return { ok: true, synced };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}
