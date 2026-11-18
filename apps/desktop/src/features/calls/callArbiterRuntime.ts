// The call arbiter on the real app (`callArbiter.ts`): the DM call store as its DM side, the
// share controller as its share side, the shared confirm for its questions, the toast deck for its
// notices, and the names the questions use. The only module that knows the concrete singletons;
// the actions of both call paths (`dmCallActions.ts`, `scopedVoiceActions.ts`) run their intents
// through `callArbiter`.

import { dmCallHangUp } from "../../bridge/dmCallsBridge";
import { toast } from "../../shared/ui/overlay/toast";
import { requestConfirm } from "../../shared/ui/overlay/useConfirm";
import { peerNameOf } from "../messages/calls/dmCallPeer";
import { dmCallStore, nextDmCallGeneration } from "../messages/calls/dmCallStore";
import { resolveDmCallOwner } from "../messages/calls/dmCallBinding";
import { cameraPublisher, publishing, screenPublisher, subscribePublishers } from "../screenShare/publishers";
import { scopedChannelsKey } from "../scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "../scopedSpaces/scopedSpaceQueryStore";

import { createCallArbiter, type CallNames, type DmSide, type ShareSide } from "./callArbiter";
import { callMessages } from "../../i18n/callMessages";

/** The DM call as the arbiter reaches it: hanging up bypasses the store's command in flight. */
const dmSide: DmSide = {
  read: () => dmCallStore.getState().state,
  subscribe: (listener) => dmCallStore.subscribe(() => listener()),
  async hangUp(callId) {
    const session = dmCallStore.getState();
    const current = () => session.current() && dmCallStore.getState().activation === session.activation;
    if (!current() || session.state.call?.callId !== callId) return;
    const owner = await resolveDmCallOwner(dmCallStore, current);
    if (owner === null || !current() || dmCallStore.getState().state.call?.callId !== callId) return;
    const generation = nextDmCallGeneration();
    const state = await dmCallHangUp(callId, owner);
    if (current() && (state.owner === null || session.acceptsOwner(state.owner))) {
      dmCallStore.getState().applyState(generation, state);
    }
  },
};

/** This device's screen share as the arbiter reaches it. */
export const shareSide: ShareSide = {
  sharing: () => {
    const phase = screenPublisher.getState().phase;
    return phase === "starting" || phase === "live" ? true : publishing();
  },
  picking: () => screenPublisher.getState().phase === "picking",
  subscribe: subscribePublishers,
  stop: async () => {
    await screenPublisher.stop();
    await cameraPublisher.stop();
  },
};

/** A voice channel's name from the Space's cached channel list, `null` while it is not cached. */
export function voiceChannelNameOf(spaceId: string, channelId: string): string | null {
  const entry = scopedSpaceQueryStore.getState().entries[scopedChannelsKey(spaceId)];
  if (entry?.kind !== "channels") return null;
  return entry.channels.find((channel) => channel.channelId === channelId)?.name ?? null;
}

const names: CallNames = { peer: peerNameOf, channel: voiceChannelNameOf };

export const callArbiter = createCallArbiter({
  dm: dmSide,
  share: shareSide,
  names,
  messages: callMessages,
  confirm: requestConfirm,
  notify: (notice) => void toast.show(notice),
});
