// Voice command orchestration (plan slice V9): every voice control the UI
// offers -- join (moving from another channel), leave, mute and deafen,
// device selection and its retry after a media error, push-to-talk on or
// off and its key, the AI noise suppression -- plus the reads the voice
// owner runs on start and on each `scoped-voice-changed` event. The
// sensitivity slider of the microphone test sends too often for one command
// at a time and has its own sender (`scopedVoiceSensitivity.ts`).
//
// One command runs at a time (`pending`): a second one while it runs is
// ignored, as the controls are disabled meanwhile. A command's answer is the
// full voice state, applied through the request-generation guard in
// `scopedVoiceStore.ts`; its typed refusal stays in the store for the panel
// to show until the next command. Nothing lands, and nothing native is
// called after a wait, for an activation that is no longer the store's (an
// account switch, even back to the same account). After a join, a leave or
// a flag change, the affected channels' cached participants are refreshed at
// once rather than waiting for the channel's own invalidation.

import {
  scopedVoiceDevices,
  scopedVoiceJoin,
  scopedVoiceLeave,
  scopedVoiceSelectDevices,
  scopedVoiceSetFlags,
  scopedVoiceSetNoiseSuppression,
  scopedVoiceSetSystemEcho,
  scopedVoiceSetPushToTalk,
  scopedVoiceSetTransmit,
  scopedVoiceSpeakers,
  scopedVoiceState,
  type ScopedVoiceState,
} from "../../bridge/scopedVoiceBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { callMediaRuntime } from "../calls/callMediaRuntime";
import { callRequestKey } from "../calls/activeCallOwner";
import {
  requestCallPermissions,
  type CallPermissionProbe,
} from "../calls/callPermissions";
import { uiSound } from "../../app/sounds/uiSounds";
import type { CallArbiter, VoiceSide } from "../calls/callArbiter";
import { callArbiter } from "../calls/callArbiterRuntime";

import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import {
  writeScopedVoiceShortcutPreference,
  type ScopedVoiceShortcutPreference,
} from "./scopedVoiceKeyBinding";
import { scopedVoiceToggledFlags } from "./scopedVoiceModel";
import { refreshCachedScopedVoiceParticipants } from "./scopedVoiceParticipantsQuery";
import {
  nextScopedVoiceGeneration,
  type ScopedVoiceCommand,
  type ScopedVoiceStore,
} from "./scopedVoiceStore";

/** Whether the activation the store has now is still the one in place when this was called. */
function currentActivation(store: ScopedVoiceStore): () => boolean {
  const activation = store.getState().activation;
  return () => store.getState().activation === activation;
}

/**
 * Runs one state-returning command; `true` once its state landed. `call` answers `null` when
 * nothing happened after all (a join the person declined the call arbiter's question about); it
 * gets the activation guard to check again before a native call that follows a wait. A command
 * whose activation ended leaves the store alone: the new activation has its own `pending`.
 */
async function runScopedVoiceCommand(
  store: ScopedVoiceStore,
  command: ScopedVoiceCommand,
  call: (current: () => boolean) => Promise<ScopedVoiceState | null>,
  joiningChannelId: string | null = null,
): Promise<boolean> {
  const session = store.getState();
  if (session.pending !== null || session.accountId === null) return false;
  const current = currentActivation(store);
  session.begin(command, joiningChannelId);
  const generation = nextScopedVoiceGeneration();
  try {
    const voice = await call(current);
    if (!current()) return false;
    if (voice !== null) store.getState().applyVoice(generation, voice);
    store.getState().finish(null);
    return voice !== null;
  } catch (error) {
    if (!current()) return false;
    store.getState().finish(commandErrorCode(error));
    return false;
  }
}

/**
 * Joins a voice channel, moving there from the one the device is in; nothing when it is already
 * there. A DM call in the way is ended first, after the shared confirm names it (the call arbiter,
 * `features/calls/callArbiter.ts`); the person declining leaves everything as it was. A join from
 * no voice channel asks for the microphone first, and for the camera too when joining with video
 * (#187): a refused microphone joins nothing, a refused camera joins a voice call and says so.
 */
export async function joinScopedVoiceChannel(
  store: ScopedVoiceStore,
  queryStore: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  arbiter: CallArbiter = callArbiter,
  join: () => Promise<ScopedVoiceState> =
    () => scopedVoiceJoin(spaceId, channelId),
  video = false,
  permissions: CallPermissionProbe = requestCallPermissions,
): Promise<void> {
  const previous = store.getState().voice?.channel ?? null;
  if (previous?.spaceId === spaceId && previous.channelId === channelId) {
    if (video && !previous.video) callMediaRuntime.cameraOn();
    return;
  }
  let joinedVideo = video;
  const joined = await runScopedVoiceCommand(
    store,
    "join",
    async (current) => {
      const result = await arbiter.run(
        { kind: "joinVoice", spaceId, channelId },
        voiceSideOf(store, queryStore),
        async () => {
          if (!current()) return null;
          // A move between channels keeps the open devices: the grant already stands.
          if (previous === null) {
            const permission = await permissions({
              video,
              onStep: (step) => { if (current()) store.getState().setAllow(step); },
              current,
            });
            if (!current()) return null;
            store.getState().setAllow(null);
            if (!permission.microphone) return null;
            joinedVideo = video && permission.camera;
          }
          return current() ? join() : null;
        },
        current,
      );
      return result.status === "done" ? result.value : null;
    },
    channelId,
  );
  if (!joined) return;
  const channel = store.getState().voice?.channel;
  if (joinedVideo && channel?.spaceId === spaceId && channel.channelId === channelId) {
    store.setState({ cameraJoinId: channel.joinId });
    callMediaRuntime.requestCamera(callRequestKey(store.getState().accountId, channel));
  }
  uiSound("callJoin");
  refreshCachedScopedVoiceParticipants(queryStore, spaceId, channelId);
  if (previous !== null) {
    refreshCachedScopedVoiceParticipants(queryStore, previous.spaceId, previous.channelId);
  }
}

export async function leaveScopedVoiceChannel(
  store: ScopedVoiceStore,
  queryStore: ScopedSpaceQueryStore,
): Promise<void> {
  const previous = store.getState().voice?.channel ?? null;
  const left = await runScopedVoiceCommand(store, "leave", () => scopedVoiceLeave());
  if (left && previous !== null) {
    uiSound("callLeave");
    refreshCachedScopedVoiceParticipants(queryStore, previous.spaceId, previous.channelId);
  }
}

/** The voice session as the call arbiter reaches it (`features/calls/callArbiter.ts`). */
export function voiceSideOf(store: ScopedVoiceStore, queryStore: ScopedSpaceQueryStore): VoiceSide {
  return {
    read: () => store.getState().voice,
    busy: () => store.getState().pending !== null,
    subscribe: (listener) => store.subscribe(() => listener()),
    async leave() {
      await leaveScopedVoiceChannel(store, queryStore);
      return store.getState().voice?.channel == null;
    },
  };
}

/** Toggles mute or deafen the way `scopedVoiceToggledFlags` describes; nothing outside a voice channel. */
export async function toggleScopedVoiceFlag(
  store: ScopedVoiceStore,
  queryStore: ScopedSpaceQueryStore,
  control: "mute" | "deafen",
): Promise<void> {
  const session = store.getState();
  const channel = session.voice?.channel ?? null;
  if (channel === null || session.pending !== null) return;
  const next = scopedVoiceToggledFlags(control, channel, session.mutedBeforeDeafen);
  if (control === "deafen" && !channel.deafened) session.setMutedBeforeDeafen(channel.muted);
  const changed = await runScopedVoiceCommand(store, "flags", () =>
    scopedVoiceSetFlags(next.muted, next.deafened),
  );
  if (!changed) return;
  const on = control === "mute" ? next.muted : next.deafened;
  uiSound(on ? "toggleOn" : "toggleOff");
  refreshCachedScopedVoiceParticipants(queryStore, channel.spaceId, channel.channelId);
}

export async function loadScopedVoiceDevices(store: ScopedVoiceStore): Promise<void> {
  const session = store.getState();
  // Share a pending read within an activation; a new activation resets this status.
  if (session.accountId === null || session.devicesStatus === "loading") return;
  const current = currentActivation(store);
  store.getState().setDevices("loading", null, null);
  try {
    const devices = await scopedVoiceDevices();
    if (!current()) return;
    store.getState().setDevices("ready", devices, null);
  } catch (error) {
    if (!current()) return;
    store.getState().setDevices("error", null, commandErrorCode(error));
  }
}

/** Selects the devices, `null` following the system default; in a voice channel they open at once. */
export async function selectScopedVoiceDevices(
  store: ScopedVoiceStore,
  inputDeviceId: string | null,
  outputDeviceId: string | null,
): Promise<void> {
  const selected = await runScopedVoiceCommand(store, "devices", () =>
    scopedVoiceSelectDevices(inputDeviceId, outputDeviceId),
  );
  const devices = store.getState().devices;
  if (!selected || devices === null) return;
  store.getState().setDevices(
    "ready",
    { ...devices, selectedInputDeviceId: inputDeviceId, selectedOutputDeviceId: outputDeviceId },
    null,
  );
}

/** Opens the selected devices once more after a media error: selecting them again retries. */
export async function retryScopedVoiceMedia(store: ScopedVoiceStore): Promise<void> {
  const voice = store.getState().voice;
  if (voice === null) return;
  await selectScopedVoiceDevices(store, voice.inputDeviceId, voice.outputDeviceId);
}

export async function setScopedVoicePushToTalk(
  store: ScopedVoiceStore,
  enabled: boolean,
): Promise<void> {
  const changed = await runScopedVoiceCommand(store, "pushToTalk", () =>
    scopedVoiceSetPushToTalk(enabled),
  );
  if (changed) uiSound(enabled ? "toggleOn" : "toggleOff");
}

/** Turns the AI noise suppression on or off: a running call follows at once, and it is kept. */
export async function setScopedVoiceNoiseSuppression(
  store: ScopedVoiceStore,
  enabled: boolean,
): Promise<void> {
  await runScopedVoiceCommand(store, "noiseSuppression", () =>
    scopedVoiceSetNoiseSuppression(enabled),
  );
}

/** Lets the echo canceller hear the whole system's sound or not; a running call follows at once. */
export async function setScopedVoiceSystemEcho(
  store: ScopedVoiceStore,
  enabled: boolean,
): Promise<void> {
  await runScopedVoiceCommand(store, "systemEcho", () => scopedVoiceSetSystemEcho(enabled));
}

/** Keeps the push-to-talk key and global choice for this session and persists them for this machine. */
export function setScopedVoiceShortcut(
  store: ScopedVoiceStore,
  shortcut: ScopedVoiceShortcutPreference,
  write: (shortcut: ScopedVoiceShortcutPreference) => void = writeScopedVoiceShortcutPreference,
): void {
  store.getState().setShortcut(shortcut);
  write(shortcut);
}

/** Holds or closes the push-to-talk gate; local and fire-and-forget, a refusal changes nothing to show. */
export function sendScopedVoiceTransmit(held: boolean): void {
  void scopedVoiceSetTransmit(held).catch(() => {});
}

/** Reads the local voice state again, as a `scoped-voice-changed` `state` event asks. */
export async function refreshScopedVoiceState(store: ScopedVoiceStore): Promise<void> {
  const current = currentActivation(store);
  const generation = nextScopedVoiceGeneration();
  try {
    const voice = await scopedVoiceState();
    if (!current()) return;
    store.getState().applyVoice(generation, voice);
  } catch {
    // The state stays as last read; the next change event reads it again.
  }
}

/** The speaking set as it stands now, before the first `scoped-voice-speaking` event. */
export async function refreshScopedVoiceSpeakers(store: ScopedVoiceStore): Promise<void> {
  const current = currentActivation(store);
  try {
    const speakers = await scopedVoiceSpeakers();
    if (!current()) return;
    store.getState().setSpeakers(speakers);
  } catch {
    // Nobody is shown speaking until the next speaking event.
  }
}
