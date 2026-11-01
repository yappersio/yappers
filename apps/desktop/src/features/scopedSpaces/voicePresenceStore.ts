import { useEffect } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";
import { scopedSpacePresence } from "../../bridge/scopedPresenceBridge";
import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";
import { scopedVoiceStore, useScopedVoiceStore } from "./scopedVoiceStore";
import { NO_VOICE_PRESENCE, voicePresenceFrom, type VoicePresence } from "./voiceStageModel";

// Shared stage/panel leases coalesce reads. Release and account activation invalidate
// old flights so a rejoin cannot publish an earlier connection's facts. Each read asks
// presence for the call's own people, so it grows with the call, never with the Space.

/** The contract's refresh period for a shown round-trip time. */
const PRESENCE_REFRESH_MS = 15_000;

/** One voice channel's key in the store. */
function callKey(spaceId: string, channelId: string): string {
  return `${spaceId}\n${channelId}`;
}

const voicePresenceStore = createStore<{ byCall: Readonly<Record<string, VoicePresence>> }>()(
  () => ({ byCall: {} }),
);

/** The presence facts held for the voice channel now (exported for its tests). */
export function voicePresenceOf(spaceId: string, channelId: string): VoicePresence {
  return voicePresenceStore.getState().byCall[callKey(spaceId, channelId)] ?? NO_VOICE_PRESENCE;
}

const presenceInFlight = new Map<string, { again: boolean }>();
const presenceHolders = new Map<string, { spaceId: string; channelId: string; count: number }>();
scopedVoiceStore.subscribe((state, previous) => {
  if (state.activation === previous.activation) return;
  presenceInFlight.clear();
  voicePresenceStore.setState({ byCall: {} });
});
let presenceTimer: ReturnType<typeof setInterval> | null = null;

/** Asks the voice channel's presence again (exported for its tests). */
export function refreshVoicePresence(spaceId: string, channelId: string): void {
  const key = callKey(spaceId, channelId);
  const running = presenceInFlight.get(key);
  if (running !== undefined) {
    running.again = true;
    return;
  }
  const flight = { again: false };
  presenceInFlight.set(key, flight);
  void (async () => {
    let presence: VoicePresence = NO_VOICE_PRESENCE;
    try {
      presence = voicePresenceFrom(await scopedSpacePresence(spaceId, channelId));
    } catch {
      // No presence (a refusal, a malformed answer): no round trips, never a guess.
    }
    if (presenceInFlight.get(key) !== flight) return;
    presenceInFlight.delete(key);
    if (presenceHolders.has(key)) {
      voicePresenceStore.setState((state) => ({ byCall: { ...state.byCall, [key]: presence } }));
    }
    if (flight.again && presenceHolders.has(key)) refreshVoicePresence(spaceId, channelId);
  })();
}

function refreshHeldPresence(): void {
  if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
  for (const { spaceId, channelId } of presenceHolders.values()) {
    refreshVoicePresence(spaceId, channelId);
  }
}

function onPresenceVisibility(): void {
  if (document.visibilityState === "visible") refreshHeldPresence();
}

/** Holds the voice channel's presence until the returned release runs (exported for its tests). */
export function holdVoicePresence(spaceId: string, channelId: string): () => void {
  const key = callKey(spaceId, channelId);
  const holder = presenceHolders.get(key) ?? { spaceId, channelId, count: 0 };
  holder.count += 1;
  presenceHolders.set(key, holder);
  if (presenceTimer === null) {
    presenceTimer = setInterval(refreshHeldPresence, PRESENCE_REFRESH_MS);
    if (typeof document !== "undefined") {
      document.addEventListener("visibilitychange", onPresenceVisibility);
    }
  }
  let released = false;
  return () => {
    if (released) return;
    released = true;
    holder.count -= 1;
    if (holder.count > 0) return;
    presenceHolders.delete(key);
    presenceInFlight.delete(key);
    voicePresenceStore.setState((state) => {
      const { [key]: _dropped, ...rest } = state.byCall;
      return { byCall: rest };
    });
    if (presenceHolders.size === 0 && presenceTimer !== null) {
      clearInterval(presenceTimer);
      presenceTimer = null;
      if (typeof document !== "undefined") {
        document.removeEventListener("visibilitychange", onPresenceVisibility);
      }
    }
  };
}

/** A string that changes whenever a participant's voice link changes, for the presence refresh. */
export function voiceLinkSignature(participants: readonly ScopedVoiceParticipant[]): string {
  return participants
    .map((participant) =>
      participant.link === null
        ? `${participant.accountId}:-`
        : `${participant.accountId}:${participant.link.state}:${
            participant.link.state === "connected" ? participant.link.path : ""
          }`,
    )
    .join(",");
}

/**
 * The voice channel's presence while another surface holds it (the voice panel does in every
 * call): it adds no holder and asks nothing, so it reads one lease's facts.
 */
export function useHeldVoicePresence(spaceId: string, channelId: string): VoicePresence {
  return useStore(
    voicePresenceStore,
    (state) => state.byCall[callKey(spaceId, channelId)] ?? NO_VOICE_PRESENCE,
  );
}

/** The voice channel's presence facts while `held` (this device is in it), else none. */
export function useVoicePresence(
  spaceId: string,
  channelId: string,
  held: boolean,
  signature: string,
): VoicePresence {
  const activation = useScopedVoiceStore((state) => state.activation);
  useEffect(
    () => (held ? holdVoicePresence(spaceId, channelId) : undefined),
    [spaceId, channelId, held],
  );
  useEffect(() => {
    if (held) refreshVoicePresence(spaceId, channelId);
  }, [spaceId, channelId, held, signature, activation]);
  return useStore(voicePresenceStore, (state) =>
    held ? (state.byCall[callKey(spaceId, channelId)] ?? NO_VOICE_PRESENCE) : NO_VOICE_PRESENCE,
  );
}
