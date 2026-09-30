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
  dmCallDecline,
  dmCallHangUp,
  dmCallSetFlags,
  dmCallStart,
  dmCallState,
  type DmCallState,
} from "../../../bridge/dmCallsBridge";
import { commandErrorCode } from "../../../bridge/scopedValidation";
import { uiSound } from "../../../app/sounds/uiSounds";
import type { MessageCatalog } from "../../../i18n/types";
import { toast } from "../../../shared/ui/overlay/toast";
import { callArbiter } from "../../calls/callArbiterRuntime";
import type { CallArbiter, VoiceSide } from "../../calls/callArbiter";
import { callErrorMessage } from "../../calls/callErrors";
import { callMessages } from "../../calls/callMessages";
import { scopedSpaceQueryStore } from "../../scopedSpaces/scopedSpaceQueryStore";
import { voiceSideOf } from "../../scopedSpaces/scopedVoiceActions";
import { scopedVoiceToggledFlags } from "../../scopedSpaces/scopedVoiceModel";
import { scopedVoiceStore } from "../../scopedSpaces/scopedVoiceStore";

import { dmCallHasControls } from "./dmCallModel";
import { nextDmCallGeneration, type DmCallCommand, type DmCallStore } from "./dmCallStore";

/** What the actions reach beyond their store; the tests pass fakes. */
export interface DmCallActionDeps {
  arbiter: CallArbiter;
  voice: VoiceSide;
  messages(): MessageCatalog;
  /** A quiet notice (a toast). */
  notify(notice: { tone: "info" | "warning"; title: string }): void;
}

const productionDeps: DmCallActionDeps = {
  arbiter: callArbiter,
  voice: voiceSideOf(scopedVoiceStore, scopedSpaceQueryStore),
  messages: callMessages,
  notify: (notice) => void toast.show(notice),
};

/**
 * Runs one state-returning command; `true` once its state landed. `call` answers `null` when
 * nothing happened (the person declined the question, the arbiter had nothing to do).
 */
async function runDmCallCommand(
  store: DmCallStore,
  deps: DmCallActionDeps,
  command: DmCallCommand,
  call: () => Promise<DmCallState | null>,
): Promise<boolean> {
  const session = store.getState();
  if (session.pending !== null || session.accountId === null) return false;
  const accountId = session.accountId;
  session.begin(command);
  const generation = nextDmCallGeneration();
  try {
    const state = await call();
    if (store.getState().accountId !== accountId) return false;
    if (state !== null) store.getState().applyState(generation, state);
    store.getState().finish();
    return state !== null;
  } catch (error) {
    if (store.getState().accountId !== accountId) return false;
    store.getState().finish();
    deps.notify({
      tone: "warning",
      title: callErrorMessage(deps.messages(), commandErrorCode(error)),
    });
    return false;
  }
}

/** Calls a friend. A voice channel or another call in the way is ended first, after asking. */
export async function startDmCall(
  store: DmCallStore,
  peerAccountId: string,
  deps: DmCallActionDeps = productionDeps,
): Promise<void> {
  const started = await runDmCallCommand(store, deps, "start", async () => {
    const result = await deps.arbiter.run(
      { kind: "startDm", peerAccountId },
      deps.voice,
      () => dmCallStart(peerAccountId),
    );
    return result.status === "done" ? result.value : null;
  });
  if (started) uiSound("callJoin");
}

/** Accepts the ring that shows; a voice channel this device is in is left first. */
export async function acceptDmCall(
  store: DmCallStore,
  callId: string,
  deps: DmCallActionDeps = productionDeps,
): Promise<void> {
  const accepted = await runDmCallCommand(store, deps, "accept", async () => {
    const result = await deps.arbiter.run({ kind: "acceptDm", callId }, deps.voice, () =>
      dmCallAccept(callId),
    );
    return result.status === "done" ? result.value : null;
  });
  if (accepted) uiSound("callJoin");
}

export async function declineDmCall(
  store: DmCallStore,
  callId: string,
  deps: DmCallActionDeps = productionDeps,
): Promise<void> {
  await runDmCallCommand(store, deps, "decline", () => dmCallDecline(callId));
}

/** Hangs up the current call, whatever its phase: a ring is declined, a ringing-out call ends. */
export async function hangUpDmCall(
  store: DmCallStore,
  deps: DmCallActionDeps = productionDeps,
): Promise<void> {
  if (await runDmCallCommand(store, deps, "hangUp", dmCallHangUp)) uiSound("callLeave");
}

/** Toggles mute or deafen as `scopedVoiceToggledFlags` says; nothing before a call has media. */
export async function toggleDmCallFlag(
  store: DmCallStore,
  control: "mute" | "deafen",
  deps: DmCallActionDeps = productionDeps,
): Promise<void> {
  const session = store.getState();
  if (session.pending !== null || !dmCallHasControls(session.state)) return;
  const current = { muted: session.state.muted, deafened: session.state.deafened };
  const next = scopedVoiceToggledFlags(control, current, session.mutedBeforeDeafen);
  if (control === "deafen" && !current.deafened) session.setMutedBeforeDeafen(current.muted);
  const changed = await runDmCallCommand(store, deps, "flags", () =>
    dmCallSetFlags(next.muted, next.deafened),
  );
  if (!changed) return;
  const on = control === "mute" ? next.muted : next.deafened;
  uiSound(on ? "toggleOn" : "toggleOff");
}

/** Reads the call state again, as the owner does on start and when the window comes back. */
export async function refreshDmCallState(store: DmCallStore): Promise<void> {
  const accountId = store.getState().accountId;
  const generation = nextDmCallGeneration();
  try {
    const state = await dmCallState();
    if (store.getState().accountId !== accountId) return;
    store.getState().applyState(generation, state);
  } catch {
    // The state stays as last read; the next change event reads it again.
  }
}
