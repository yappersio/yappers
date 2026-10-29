import { useEffect } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";
import { invoke } from "@tauri-apps/api/core";
import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";
import { scopedVoiceStore, useScopedVoiceStore } from "./scopedVoiceStore";
import { NO_VOICE_PRESENCE, parseVoicePresence, type VoicePresence } from "./voiceStageModel";

// ---------------------------------------------------------------------------
// This device's presence facts per Space (`scoped_space_presence`,
// backend-dto-contract "Presence"): its measured links to the members and
// who is online. Shared by the stage, the voice session and the voice panel,
// so all show the same round trips from one request. Held only while this
// device is in the channel (links exist only then); asked again when the
// channel's voice links change, and every 15 s (the contract's refresh for a
// live round trip) while the window is visible. One request per Space at a
// time: a change during a request asks once more when it lands; answers are
// kept per Space, so a request for another Space never drops this one's.

/** The contract's refresh period for a shown round-trip time. */
const PRESENCE_REFRESH_MS = 15_000;

const voicePresenceStore = createStore<{ bySpace: Readonly<Record<string, VoicePresence>> }>()(
  () => ({ bySpace: {} }),
);

/** The presence facts held for `spaceId` now (exported for its tests). */
export function voicePresenceOf(spaceId: string): VoicePresence {
  return voicePresenceStore.getState().bySpace[spaceId] ?? NO_VOICE_PRESENCE;
}

const presenceInFlight = new Map<string, { again: boolean }>();
const presenceHolders = new Map<string, number>();
scopedVoiceStore.subscribe((state, previous) => {
  if (state.activation === previous.activation) return;
  presenceInFlight.clear();
  voicePresenceStore.setState({ bySpace: {} });
});
let presenceTimer: ReturnType<typeof setInterval> | null = null;

/** Asks `spaceId`'s presence again (exported for its tests). */
export function refreshVoicePresence(spaceId: string): void {
  const running = presenceInFlight.get(spaceId);
  if (running !== undefined) {
    running.again = true;
    return;
  }
  const activation = scopedVoiceStore.getState().activation;
  const flight = { again: false };
  presenceInFlight.set(spaceId, flight);
  void (async () => {
    let presence: VoicePresence = NO_VOICE_PRESENCE;
    try {
      presence = parseVoicePresence(await invoke<unknown>("scoped_space_presence", { spaceId }));
    } catch {
      // No presence (an older backend, a refusal): no round trips, never a guess.
    }
    if (presenceInFlight.get(spaceId) !== flight ||
      scopedVoiceStore.getState().activation !== activation) return;
    presenceInFlight.delete(spaceId);
    if (presenceHolders.has(spaceId)) {
      voicePresenceStore.setState((state) => ({
        bySpace: { ...state.bySpace, [spaceId]: presence },
      }));
    }
    if (flight.again && presenceHolders.has(spaceId)) refreshVoicePresence(spaceId);
  })();
}

function refreshHeldPresence(): void {
  if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
  for (const spaceId of presenceHolders.keys()) refreshVoicePresence(spaceId);
}

function onPresenceVisibility(): void {
  if (document.visibilityState === "visible") refreshHeldPresence();
}

/** Holds `spaceId`'s presence until the returned release runs (exported for its tests). */
export function holdVoicePresence(spaceId: string): () => void {
  presenceHolders.set(spaceId, (presenceHolders.get(spaceId) ?? 0) + 1);
  if (presenceTimer === null) {
    presenceTimer = setInterval(refreshHeldPresence, PRESENCE_REFRESH_MS);
    if (typeof document !== "undefined") {
      document.addEventListener("visibilitychange", onPresenceVisibility);
    }
  }
  return () => {
    const count = (presenceHolders.get(spaceId) ?? 1) - 1;
    if (count > 0) {
      presenceHolders.set(spaceId, count);
      return;
    }
    presenceHolders.delete(spaceId);
    presenceInFlight.delete(spaceId);
    voicePresenceStore.setState((state) => {
      const { [spaceId]: _dropped, ...rest } = state.bySpace;
      return { bySpace: rest };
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

/** `spaceId`'s presence facts while `held` (this device is in its voice channel); nothing otherwise. */
export function useVoicePresence(spaceId: string, held: boolean, signature: string): VoicePresence {
  const activation = useScopedVoiceStore((state) => state.activation);
  useEffect(() => (held ? holdVoicePresence(spaceId) : undefined), [spaceId, held, activation]);
  useEffect(() => {
    if (held) refreshVoicePresence(spaceId);
  }, [spaceId, held, signature, activation]);
  return useStore(voicePresenceStore, (state) =>
    held ? (state.bySpace[spaceId] ?? NO_VOICE_PRESENCE) : NO_VOICE_PRESENCE,
  );
}
