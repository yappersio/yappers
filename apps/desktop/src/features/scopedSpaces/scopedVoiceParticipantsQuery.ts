// Fetch action for one voice channel's participants (plan slice V9): every
// participant device with its mute and deafen flags and this device's voice
// link to it, cached beside the other scoped queries so the channel's
// `spaceChannel` invalidation (`scopedSpaceInvalidation.ts`) and a full
// refresh keep it current. Same shape as `scopedSpaceQueries.ts`'s own
// fetches: a request generation captured first, an in-flight marker written
// synchronously, and the result written only while nothing newer claimed the
// key.

import { commandErrorCode } from "../../bridge/scopedValidation";
import { scopedVoiceParticipants } from "../../bridge/scopedVoiceBridge";

import {
  isLatestGeneration,
  nextRequestGeneration,
  scopedVoiceParticipantsKey,
} from "./scopedSpaceQueryRuntime";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

export async function fetchScopedVoiceParticipants(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
): Promise<void> {
  const key = scopedVoiceParticipantsKey(spaceId, channelId);
  const generation = nextRequestGeneration();
  const current = store.getState().entries[key];
  const participants = current?.kind === "voiceParticipants" ? current.participants : [];
  store.getState().replace(key, {
    kind: "voiceParticipants",
    spaceId,
    channelId,
    status: current?.kind === "voiceParticipants" ? "refreshing" : "loading",
    participants,
    requestGeneration: generation,
    errorCode: null,
  });
  try {
    const response = await scopedVoiceParticipants(spaceId, channelId);
    if (!isLatestGeneration(store, key, generation)) return;
    store.getState().replace(key, {
      kind: "voiceParticipants",
      spaceId,
      channelId,
      status: "ready",
      participants: response.participants,
      requestGeneration: generation,
      errorCode: null,
    });
  } catch (error) {
    if (!isLatestGeneration(store, key, generation)) return;
    store.getState().replace(key, {
      kind: "voiceParticipants",
      spaceId,
      channelId,
      status: "error",
      participants,
      requestGeneration: generation,
      errorCode: commandErrorCode(error),
    });
  }
}

/** Refetches one voice channel's participants only when they are already cached: nothing shows a channel nobody fetched. */
export function refreshCachedScopedVoiceParticipants(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
): void {
  if (store.getState().entries[scopedVoiceParticipantsKey(spaceId, channelId)] === undefined) return;
  void fetchScopedVoiceParticipants(store, spaceId, channelId);
}
