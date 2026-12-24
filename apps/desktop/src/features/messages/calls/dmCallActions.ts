// DM call command orchestration: starting a call, accepting or declining a ring, hanging up,
// mute and deafen, and the read the owner runs on start and when the window comes back.
//
// One command runs at a time (`pending`): a second one while it runs is ignored, as the controls
// are disabled meanwhile. Starting and accepting go through the call arbiter, so a voice channel
// or another call that is in the way is ended first, after the shared confirm names it. A
// command's answer is the full call state, applied through the request-generation guard in
// `dmCallStore.ts`; a refusal is told in a toast. Nothing lands for an account that is no longer
// the active one.

import {
  dmCallAccept,
  dmCallAcceptPermission,
  dmCallDecline,
  dmCallHangUp,
  dmCallSetFlags,
  dmCallStart,
  dmCallState,
  type DmCallState,
  type DmCallOwner,
} from "../../../bridge/dmCallsBridge";
import { commandErrorCode } from "../../../bridge/scopedValidation";
import { callMediaRuntime } from "../../calls/callMediaRuntime";
import { callRequestKey } from "../../calls/activeCallOwner";
import { uiSound } from "../../../app/sounds/uiSounds";
import type { MessageCatalog } from "../../../i18n/types";
import { toast } from "../../../shared/ui/overlay/toast";
import { callArbiter } from "../../calls/callArbiterRuntime";
import type { CallArbiter, VoiceSide } from "../../calls/callArbiter";
import { callErrorMessage } from "../../calls/callErrors";
import {
  requestCallPermissions,
  type CallPermissionProbe,
} from "../../calls/callPermissions";
import { callMessages } from "../../../i18n/callMessages";
import { scopedSpaceQueryStore } from "../../scopedSpaces/scopedSpaceQueryStore";
import { voiceSideOf } from "../../scopedSpaces/scopedVoiceActions";
import { scopedVoiceToggledFlags } from "../../scopedSpaces/scopedVoiceModel";
import { scopedVoiceStore } from "../../scopedSpaces/scopedVoiceStore";

import { dmCallHasControls, dmCallNeedsPermission, dmCallStage } from "./dmCallModel";
import { nextDmCallGeneration, type DmCallCommand, type DmCallStore } from "./dmCallStore";
import { resolveDmCallOwner } from "./dmCallBinding";

/** What the actions reach beyond their store; the tests pass fakes. */
export interface DmCallActionDeps {
  arbiter: CallArbiter;
  voice: VoiceSide;
  messages(): MessageCatalog;
  /** A quiet notice (a toast). */
  notify(notice: { tone: "info" | "warning"; title: string }): void;
  /** The one OS permission step before a ring or an accept (#187). */
  permissions: CallPermissionProbe;
}

const productionDeps: DmCallActionDeps = {
  arbiter: callArbiter,
  voice: voiceSideOf(scopedVoiceStore, scopedSpaceQueryStore),
  messages: callMessages,
  notify: (notice) => void toast.show(notice),
  permissions: requestCallPermissions,
};

/**
 * Runs one state-returning command; `true` once its state landed. `call` answers `null` when
 * nothing happened (the person declined the question, the arbiter had nothing to do).
 */
async function runDmCallCommand(
  store: DmCallStore,
  deps: DmCallActionDeps,
  command: DmCallCommand,
  call: (current: () => boolean, owner: DmCallOwner) => Promise<DmCallState | null>,
): Promise<boolean> {
  const session = store.getState();
  if (session.pending !== null || session.accountId === null || !session.current()) return false;
  const accountId = session.accountId;
  const activation = session.activation;
  const current = () => store.getState().accountId === accountId && store.getState().activation === activation && session.current();
  session.begin(command);
  try {
    const owner = session.state.owner ?? await resolveDmCallOwner(store, current);
    if (owner === null || !current()) return false;
    if (!session.acceptsOwner(owner)) throw { code: "dm_call_state_changed" };
    store.getState().setPendingOwner(owner);
    const generation = nextDmCallGeneration();
    const state = await call(current, owner);
    if (!current()) return false;
    if (state?.owner != null && !session.acceptsOwner(state.owner)) { store.getState().finish(); return false; }
    if (state !== null) store.getState().applyState(generation, state);
    store.getState().finish();
    return state !== null && ((command !== "start" && command !== "accept") || state.call !== null);
  } catch (error) {
    if (!current()) return false;
    store.getState().finish();
    deps.notify({
      tone: "warning",
      title: callErrorMessage(deps.messages(), commandErrorCode(error)),
    });
    return false;
  }
}

/** How a start is refused when the friend's own ring took the one call place first. */
const CROSSED_REFUSALS: ReadonlySet<string> = new Set(["already_in_call", "dm_call_state_changed"]);

/** The call `peerAccountId` rings this device with, unanswered here; else `null`. */
function ringFrom(state: DmCallState, peerAccountId: string): string | null {
  const { call } = state;
  return call !== null && call.peerAccountId === peerAccountId && dmCallStage(call) === "incoming"
    ? call.callId : null;
}

/**
 * Calls a friend. A voice channel or another call in the way is ended first, after asking. Two
 * people who call each other at once both want the same call: the friend's ring that got here
 * first is answered instead of refused.
 */
export async function startDmCall(
  store: DmCallStore,
  peerAccountId: string,
  video: boolean,
  deps: DmCallActionDeps = productionDeps,
): Promise<void> {
  let initiated: string | null = null;
  let cancelled = false;
  /** This person wants the call and may speak in it: a ring from the friend is that call. */
  let wanted = false;
  const started = await runDmCallCommand(store, deps, "start", async (current, owner) => {
    const result = await deps.arbiter.run(
      { kind: "startDm", peerAccountId },
      deps.voice,
      async () => {
        if (!current()) return null;
        // The arbiter has said yes (a voice channel or another call is out of the way): from here
        // the conversation shows the permission being asked, then "Calling…" with Cancel until
        // the answer lands (#8). The friend rings only after the system grant (#187).
        store.getState().beginOutgoing(peerAccountId);
        const live = () => current() && store.getState().outgoing?.cancelled !== true;
        const permission = await deps.permissions({
          video,
          onStep: (step) => { if (current()) store.getState().setAllow(step); },
          current: live,
        });
        if (!current()) return null;
        store.getState().setAllow(null);
        if (!permission.microphone || !live()) return null;
        wanted = true;
        let response: Awaited<ReturnType<typeof dmCallStart>>;
        try {
          response = await dmCallStart(peerAccountId, owner, video && permission.camera);
        } catch (error) {
          if (!CROSSED_REFUSALS.has(commandErrorCode(error))) throw error;
          const crossed = await dmCallState().catch(() => null);
          if (!current() || crossed === null || ringFrom(crossed, peerAccountId) === null) throw error;
          return crossed;
        }
        if (!current()) return null;
        initiated = response.initiation.callId;
        store.getState().noteInitiated(response.initiation);
        return response.state;
      },
      current,
    );
    if (result.status === "noop") wanted = true;
    return result.status === "done" ? result.value : null;
  }).finally(() => {
    cancelled = store.getState().outgoing?.cancelled === true;
    store.getState().endOutgoing();
  });
  const ring = ringFrom(store.getState().state, peerAccountId);
  if (ring !== null) {
    if (wanted && !cancelled) await acceptDmCall(store, ring, video, deps);
    return;
  }
  const call = store.getState().state.call;
  if (!started || call?.callId !== initiated || call?.direction !== "outgoing") return;
  // Cancel pressed while the start was on its way: the call it made ends at once.
  if (cancelled) await hangUpDmCall(store, deps);
  else uiSound("callJoin");
}

/** Cancel on the "Calling…" view before the start's answer landed (#8); see `startDmCall`. */
export function cancelStartingDmCall(store: DmCallStore): void {
  store.getState().cancelOutgoing();
}

/** Accepts the ring that shows; a voice channel this device is in is left first. */
export async function acceptDmCall(
  store: DmCallStore,
  callId: string,
  video: boolean,
  deps: DmCallActionDeps = productionDeps,
): Promise<void> {
  const accepted = await runDmCallCommand(store, deps, "accept", async (current, owner) => {
    const result = await deps.arbiter.run(
      { kind: "acceptDm", callId },
      deps.voice,
      async () => {
        if (!current()) return null;
        // The system grant comes before this device joins the call's media (#187); the card says
        // "Allow microphone" or "Allow camera" while it waits.
        const permission = await deps.permissions({
          video,
          onStep: (step) => { if (current()) store.getState().setAllow(step); },
          current,
        });
        if (!current()) return null;
        store.getState().setAllow(null);
        if (!permission.microphone) return null;
        return dmCallAccept(callId, owner, video && permission.camera);
      },
      current,
    );
    return result.status === "done" ? result.value : null;
  });
  if (accepted && store.getState().state.call?.callId === callId) {
    uiSound("callJoin");
    if (video && store.getState().state.cameraOnAccept) {
      callMediaRuntime.requestCamera(callRequestKey(store.getState().accountId, { callId }));
    }
  }
}

/**
 * Asks for the OS permission a call answered on a native surface (the lock screen, CallKit)
 * still needs (#187), then opens its devices on a grant or leaves it connected and muted on a
 * refusal, where the card says why with Open settings. Does nothing for another call or a step
 * already answered.
 */
export async function resolveNativeCallPermission(
  store: DmCallStore,
  deps: DmCallActionDeps = productionDeps,
): Promise<void> {
  const due = store.getState();
  const call = due.state.call;
  if (call === null || !dmCallNeedsPermission(due.state) || due.pending !== null ||
    !due.current() || due.accountId === null || due.state.owner === null) return;
  const accountId = due.accountId;
  const activation = due.activation;
  const callId = call.callId;
  const video = call.video && due.state.cameraOnAccept;
  const live = () => store.getState().accountId === accountId &&
    store.getState().activation === activation &&
    store.getState().state.call?.callId === callId;
  await runDmCallCommand(store, deps, "permission", async (current, owner) => {
    // The system grant comes before this device opens the call's devices (#187); the card says
    // "Allow microphone" or "Allow camera" while it waits.
    const permission = await deps.permissions({
      video,
      onStep: (step) => { if (current()) store.getState().setAllow(step); },
      current: () => current() && live(),
    });
    if (!current() || !live()) return null;
    store.getState().setAllow(null);
    return dmCallAcceptPermission(callId, owner, permission.microphone,
      video && permission.camera);
  });
  const state = store.getState().state;
  if (!state.permissionPending && state.call?.callId === callId && state.cameraOnAccept) {
    callMediaRuntime.requestCamera(callRequestKey(store.getState().accountId, { callId }));
  }
}

export async function declineDmCall(
  store: DmCallStore,
  callId: string,
  deps: DmCallActionDeps = productionDeps,
): Promise<void> {
  await runDmCallCommand(store, deps, "decline", (current, owner) => current() ? dmCallDecline(callId, owner) : Promise.resolve(null));
}

/** Hangs up the current call, whatever its phase: a ring is declined, a ringing-out call ends. */
export async function hangUpDmCall(
  store: DmCallStore,
  deps: DmCallActionDeps = productionDeps,
): Promise<void> {
  const callId = store.getState().state.call?.callId;
  if (callId === undefined) return;
  if (await runDmCallCommand(store, deps, "hangUp", (current, owner) => current() ? dmCallHangUp(callId, owner) : Promise.resolve(null))) uiSound("callLeave");
}

/** Toggles mute or deafen as `scopedVoiceToggledFlags` says; nothing before a call has media. */
export async function toggleDmCallFlag(
  store: DmCallStore,
  control: "mute" | "deafen",
  deps: DmCallActionDeps = productionDeps,
): Promise<void> {
  const session = store.getState();
  if (session.pending !== null || !session.current() || !dmCallHasControls(session.state)) return;
  const current = { muted: session.state.muted, deafened: session.state.deafened };
  const next = scopedVoiceToggledFlags(control, current, session.mutedBeforeDeafen);
  if (control === "deafen" && !current.deafened) session.setMutedBeforeDeafen(current.muted);
  const callId = session.state.call!.callId;
  const changed = await runDmCallCommand(store, deps, "flags", (current, owner) =>
    current() ? dmCallSetFlags(callId, next.muted, next.deafened, owner) : Promise.resolve(null),
  );
  if (!changed) return;
  const on = control === "mute" ? next.muted : next.deafened;
  uiSound(on ? "toggleOn" : "toggleOff");
}

/** Reads the call state again, as the owner does on start and when the window comes back. */
export async function refreshDmCallState(store: DmCallStore): Promise<void> {
  const session = store.getState();
  if (!session.current()) return;
  const generation = nextDmCallGeneration();
  try {
    const state = await dmCallState();
    if (store.getState().activation !== session.activation || !session.current()) return;
    if (state.owner !== null && !session.acceptsOwner(state.owner)) return;
    store.getState().applyState(generation, state);
  } catch {
    // The state stays as last read; the next change event reads it again.
  }
}
