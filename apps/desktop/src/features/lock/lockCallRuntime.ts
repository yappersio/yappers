// The lock screen's calls on the real app (test round 1, T30): the DM call store and the voice store
// read into `lockedCalls`, and the four things a locked app lets a person do to a call without a
// password -- decline a ring, mute, hang up -- plus answering one once the password unlocked the
// app; and whether this device is live (issue #133), for the idle lock and the lock by hand. The
// only module of the lock that knows the call and share stores.

import { useMemo } from "react";

import { toggleActiveCallFlag } from "../calls/callShortcuts";
import { acceptDmCall, declineDmCall, hangUpDmCall } from "../messages/calls/dmCallActions";
import { dmCallStore, useDmCallStore } from "../messages/calls/dmCallStore";
import { leaveScopedVoiceChannel } from "../scopedSpaces/scopedVoiceActions";
import { scopedSpaceQueryStore } from "../scopedSpaces/scopedSpaceQueryStore";
import { scopedVoiceStore, useScopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";
import { screenShareStore } from "../screenShare/screenShareStore";
import { cameraOn, cameraPublisher, screenPublisher, subscribePublishers } from "../screenShare/publishers";
import { mediaRegistry } from "../screenShare/watchController";
import {
  createAnswerAfterUnlock,
  liveOnDevice,
  lockedCalls,
  type LiveOnDevice,
  type LockedCalls,
} from "./lockedCalls";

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

/** Whether this device is in a call or sends its screen or camera now. */
export function liveNow(): LiveOnDevice {
  return liveOnDevice(
    scopedVoiceStore.getState().voice,
    dmCallStore.getState().state,
    cameraOn() ? cameraPublisher.getState() : screenPublisher.getState(),
    screenShareStore.getState().state.live.length > 0,
  );
}

/** Calls `listener` whenever anything `liveNow` reads may have changed; returns the stop. */
export function subscribeLive(listener: () => void): () => void {
  const stops = [
    scopedVoiceStore.subscribe(listener),
    dmCallStore.subscribe(listener),
    subscribePublishers(listener),
    screenShareStore.subscribe(listener),
  ];
  return () => stops.forEach((stop) => stop());
}

/** Ends this device's share (screen, Go Live or camera) and every subscription, as Stop does. */
export async function endOwnStream(): Promise<void> {
  await mediaRegistry.stopAll();
  await screenPublisher.stop();
  await cameraPublisher.stop();
}
