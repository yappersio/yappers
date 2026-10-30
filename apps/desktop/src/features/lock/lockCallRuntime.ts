// The lock screen's calls on the real app (test round 1, T30): the DM call store and the voice store
// read into `lockedCalls`, and the four things a locked app lets a person do to a call without a
// password -- decline a ring, mute, hang up -- plus answering one once the password unlocked the
// app. The only module of the lock that knows the call stores.

import { useMemo } from "react";

import { toggleActiveCallFlag } from "../calls/callShortcuts";
import { acceptDmCall, declineDmCall, hangUpDmCall } from "../messages/calls/dmCallActions";
import { dmCallStore, useDmCallStore } from "../messages/calls/dmCallStore";
import { leaveScopedVoiceChannel } from "../scopedSpaces/scopedVoiceActions";
import { scopedSpaceQueryStore } from "../scopedSpaces/scopedSpaceQueryStore";
import { scopedVoiceStore, useScopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";
import { createAnswerAfterUnlock, lockedCalls, type LockedCalls } from "./lockedCalls";

/** The ring the person pressed Accept on while locked; the owner answers it once unlocked. */
export const answerAfterUnlock = createAnswerAfterUnlock();

/** The calls as the lock screen shows them, following both stores. */
export function useLockedCalls(): LockedCalls {
  const dm = useDmCallStore((state) => state.state);
  const voice = useScopedVoiceStore((state) => state.voice);
  return useMemo(() => lockedCalls(voice, dm), [voice, dm]);
}

/** Declines the ring; nothing about it needs the password. */
export function declineLockedRing(callId: string): void {
  void declineDmCall(dmCallStore, callId);
}

export function muteHeldCall(): void {
  toggleActiveCallFlag("mute");
}

/** Leaves the voice channel, or hangs up the DM call, whichever this device is in. */
export function hangUpHeldCall(): void {
  if (scopedVoiceStore.getState().voice?.channel != null) {
    void leaveScopedVoiceChannel(scopedVoiceStore, scopedSpaceQueryStore);
    return;
  }
  void hangUpDmCall(dmCallStore);
}

/** Answers the ring once the app is unlocked; a ring that ended meanwhile is told, not answered. */
export function answerRingNow(callId: string, video: boolean): void {
  void acceptDmCall(dmCallStore, callId, video);
}
