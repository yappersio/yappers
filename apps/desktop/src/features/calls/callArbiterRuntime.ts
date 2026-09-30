// The call arbiter on the real app (`callArbiter.ts`): the DM call store as its DM side, the
// shared confirm for its questions, the toast deck for its notices, and the names the questions
// use. The only module that knows the concrete singletons; the actions of both call paths
// (`dmCallActions.ts`, `scopedVoiceActions.ts`) run their intents through `callArbiter`.

import { dmCallHangUp } from "../../bridge/dmCallsBridge";
import { toast } from "../../shared/ui/overlay/toast";
import { requestConfirm } from "../../shared/ui/overlay/useConfirm";
import { peerNameOf } from "../messages/calls/dmCallPeer";
import { dmCallStore, nextDmCallGeneration } from "../messages/calls/dmCallStore";
import { scopedChannelsKey } from "../scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "../scopedSpaces/scopedSpaceQueryStore";

import { createCallArbiter, type CallNames, type DmSide } from "./callArbiter";
import { callMessages } from "./callMessages";

/** The DM call as the arbiter reaches it: hanging up bypasses the store's command in flight. */
const dmSide: DmSide = {
  read: () => dmCallStore.getState().state,
  subscribe: (listener) => dmCallStore.subscribe(() => listener()),
  async hangUp() {
    const accountId = dmCallStore.getState().accountId;
    const generation = nextDmCallGeneration();
    const state = await dmCallHangUp();
    if (dmCallStore.getState().accountId === accountId) {
      dmCallStore.getState().applyState(generation, state);
    }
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
  names,
  messages: callMessages,
  confirm: requestConfirm,
  notify: (notice) => void toast.show(notice),
});
