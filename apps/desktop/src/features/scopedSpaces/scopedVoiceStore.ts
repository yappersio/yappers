// This device's Space voice session as the UI shows it (plan slice V9): the
// local voice state the backend last answered, who speaks in its channel,
// the audio devices, the one voice command in flight and its typed refusal,
// and push-to-talk's key and global-shortcut standing. Channel participants
// are not here: they are per-channel query data in `scopedSpaceQueryStore`
// (`scopedVoiceParticipantsQuery.ts`), refreshed by invalidation.
//
// `scopedVoiceActions.ts` is the only writer besides
// `useScopedVoiceOwner.ts`, which activates it per account and feeds it the
// voice events. Every response carrying a full voice state is stamped with a
// request generation before it is awaited, and lands only when no newer one
// already has, so a slow command's answer never overwrites a newer event's.
// Every activation also gets its own `activation` number: an answer lands
// only while the activation it began under is still the store's, so a
// command of account A cannot finish one of a later activation of A after a
// switch to B and back (A, B, A).

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import type {
  ScopedVoiceCallNotice,
  ScopedVoiceDevicesResponse,
  ScopedVoiceSpeakers,
  ScopedVoiceState,
} from "../../bridge/scopedVoiceBridge";
import type { CallPermissionStep } from "../calls/callPermissions";

import {
  DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE,
  type ScopedVoiceShortcutPreference,
} from "./scopedVoiceKeyBinding";
import type { ScopedVoiceGlobalShortcutStatus } from "./scopedVoicePushToTalk";

export type ScopedVoiceCommand =
  | "join"
  | "leave"
  | "flags"
  | "devices"
  | "pushToTalk"
  | "noiseSuppression"
  | "systemEcho";

export type ScopedVoiceDevicesStatus = "idle" | "loading" | "ready" | "error";

export const NO_SCOPED_VOICE_SPEAKERS: ScopedVoiceSpeakers = {
  spaceId: null,
  channelId: null,
  speakers: [],
};

export interface ScopedVoiceSessionState {
  accountId: string | null;
  /** Increases with every `activateAccount`, even for the same account again. */
  activation: number;
  cameraJoinId: string | null;
  /** `null` until the first read answers. */
  voice: ScopedVoiceState | null;
  /** The newest generation whose voice state has landed. */
  appliedGeneration: number;
  speakers: ScopedVoiceSpeakers;
  devices: ScopedVoiceDevicesResponse | null;
  devicesStatus: ScopedVoiceDevicesStatus;
  devicesErrorCode: string | null;
  /** The command in flight; the voice controls wait while one runs. */
  pending: ScopedVoiceCommand | null;
  /** The channel a join is moving to while it runs. */
  joiningChannelId: string | null;
  /** The OS permission the join is asking for now (#187), while it asks. */
  allow: CallPermissionStep | null;
  /** The last command's typed refusal, until the next command starts. */
  errorCode: string | null;
  /** The refusal of the last join, a new object for each, until the next command starts. */
  failedJoin: { readonly errorCode: string } | null;
  /** Whether the device was muted when it deafened, which undeafening restores. */
  mutedBeforeDeafen: boolean;
  shortcut: ScopedVoiceShortcutPreference;
  globalShortcutStatus: ScopedVoiceGlobalShortcutStatus;
  /** Resets the session for `accountId`, keeping the machine's shortcut preference. */
  activateAccount(accountId: string, shortcut: ScopedVoiceShortcutPreference): void;
  applyVoice(generation: number, voice: ScopedVoiceState): void;
  setSpeakers(speakers: ScopedVoiceSpeakers): void;
  setDevices(
    status: ScopedVoiceDevicesStatus,
    devices: ScopedVoiceDevicesResponse | null,
    errorCode: string | null,
  ): void;
  begin(command: ScopedVoiceCommand, joiningChannelId?: string | null): void;
  setAllow(allow: CallPermissionStep | null): void;
  finish(errorCode: string | null): void;
  setMutedBeforeDeafen(muted: boolean): void;
  setShortcut(shortcut: ScopedVoiceShortcutPreference): void;
  setGlobalShortcutStatus(status: ScopedVoiceGlobalShortcutStatus): void;
}

export type ScopedVoiceStore = StoreApi<ScopedVoiceSessionState>;

/** The refusals of a large call with no room for this device (P-VOICE-FORWARDERS). */
export const SCOPED_VOICE_CALL_FULL_CODES: readonly string[] = [
  "scoped_voice_call_full",
  "scoped_voice_call_full_capacity",
  "scoped_voice_call_needs_update",
];

/** The refusal a large call's notice stands for when the call left this device for being full. */
function callFullCode(notice: ScopedVoiceCallNotice | null): string | null {
  switch (notice) {
    case "full":
      return "scoped_voice_call_full";
    case "full_capacity":
      return "scoped_voice_call_full_capacity";
    case "needs_update":
      return "scoped_voice_call_needs_update";
    default:
      return null;
  }
}

let voiceGenerationCounter = 0;

/** One process-wide counter: generations only need to be unique and increasing. */
export function nextScopedVoiceGeneration(): number {
  voiceGenerationCounter += 1;
  return voiceGenerationCounter;
}

export function createScopedVoiceStore(): ScopedVoiceStore {
  let activation = 0;
  return createStore<ScopedVoiceSessionState>()((set) => ({
    accountId: null,
    activation: 0,
    cameraJoinId: null,
    voice: null,
    appliedGeneration: 0,
    speakers: NO_SCOPED_VOICE_SPEAKERS,
    devices: null,
    devicesStatus: "idle",
    devicesErrorCode: null,
    pending: null,
    joiningChannelId: null,
    allow: null,
    errorCode: null,
    failedJoin: null,
    mutedBeforeDeafen: false,
    shortcut: DEFAULT_SCOPED_VOICE_SHORTCUT_PREFERENCE,
    globalShortcutStatus: "inactive",
    activateAccount: (accountId, shortcut) =>
      set({
        accountId,
        activation: ++activation,
        cameraJoinId: null,
        voice: null,
        appliedGeneration: 0,
        speakers: NO_SCOPED_VOICE_SPEAKERS,
        devices: null,
        devicesStatus: "idle",
        devicesErrorCode: null,
        pending: null,
        joiningChannelId: null,
        allow: null,
        errorCode: null,
        failedJoin: null,
        mutedBeforeDeafen: false,
        shortcut,
        globalShortcutStatus: "inactive",
      }),
    applyVoice: (generation, voice) =>
      set((state) => {
        if (generation <= state.appliedGeneration) return state;
        // A large call that left this device for being full shows as a refused join.
        const leftFull =
          state.voice?.channel != null && voice.channel === null
            ? callFullCode(voice.call.notice)
            : null;
        return leftFull === null
          ? { voice, appliedGeneration: generation }
          : { voice, appliedGeneration: generation, errorCode: leftFull };
      }),
    setSpeakers: (speakers) => set({ speakers }),
    setDevices: (devicesStatus, devices, devicesErrorCode) =>
      set((state) => ({
        devicesStatus,
        devices: devices ?? state.devices,
        devicesErrorCode,
      })),
    begin: (pending, joiningChannelId = null) =>
      set({ pending, joiningChannelId, allow: null, errorCode: null, failedJoin: null }),
    setAllow: (allow) => set({ allow }),
    finish: (errorCode) =>
      set((state) => ({
        pending: null,
        joiningChannelId: null,
        allow: null,
        errorCode,
        failedJoin: state.pending === "join" && errorCode !== null ? { errorCode } : null,
      })),
    setMutedBeforeDeafen: (mutedBeforeDeafen) => set({ mutedBeforeDeafen }),
    setShortcut: (shortcut) => set({ shortcut }),
    setGlobalShortcutStatus: (globalShortcutStatus) => set({ globalShortcutStatus }),
  }));
}

export const scopedVoiceStore = createScopedVoiceStore();

export function useScopedVoiceStore<Selected>(
  selector: (state: ScopedVoiceSessionState) => Selected,
): Selected {
  return useStore(scopedVoiceStore, selector);
}
