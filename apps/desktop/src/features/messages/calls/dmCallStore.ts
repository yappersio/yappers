// This device's DM voice call as the UI holds it (`docs/design/dm-calls.md`): the call state the
// backend last answered or announced, and the one command in flight. `dmCallActions.ts` is the
// only writer besides `useDmCallOwner.ts`, which activates it per account and feeds it the
// `dm-call-changed` events. Every response carrying a full state is stamped with a request
// generation before it is awaited and lands only when no newer one already has, so a slow
// command's answer never overwrites a newer event's (the same rule as `scopedVoiceStore.ts`).

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import type { DmCallState, DmCallOwner, DmCallInitiation } from "../../../bridge/dmCallsBridge";

import { dmVideoIntentStep, type DmVideoIntent } from "./dmVideoIntent";

import { IDLE_DM_CALL_STATE } from "./dmCallModel";

export type DmCallCommand = "start" | "accept" | "decline" | "hangUp" | "flags";

export interface DmCallSessionState {
  videoIntent: DmVideoIntent | null;
  takeVideoIntent(available: boolean | null): boolean;
  restoreVideoIntent(intent: DmVideoIntent | null): void;
  accountId: string | null;
  activation: number;
  current(): boolean;
  acceptsOwner(owner: DmCallOwner): boolean;
  /** The call and its media as the backend last said. */
  state: DmCallState;
  /** The newest generation whose state has landed. */
  appliedGeneration: number;
  /** The command in flight; the call controls wait while one runs. */
  pending: DmCallCommand | null;
  pendingOwner: DmCallOwner | null;
  initiated: DmCallInitiation | null;
  /**
   * A call this device is starting (#8): from the moment the start command goes out until its
   * answer lands, the conversation shows "Calling…" with Cancel. `cancelled`: Cancel was pressed,
   * so the call hangs up as soon as its answer names it.
   */
  outgoing: { peerAccountId: string; cancelled: boolean } | null;
  beginOutgoing(peerAccountId: string): void;
  cancelOutgoing(): void;
  endOutgoing(): void;
  setPendingOwner(owner: DmCallOwner): void;
  noteInitiated(receipt: DmCallInitiation): void;
  /** Whether the device was muted when it deafened, which undeafening restores. */
  mutedBeforeDeafen: boolean;
  /** Resets the session for `accountId` (`null`: no account), nothing in a call. */
  activateAccount(accountId: string | null, current?: () => boolean, acceptsOwner?: (owner: DmCallOwner) => boolean): void;
  applyState(generation: number, state: DmCallState): void;
  begin(command: DmCallCommand): void;
  finish(): void;
  setMutedBeforeDeafen(muted: boolean): void;
}

export type DmCallStore = StoreApi<DmCallSessionState>;

let dmCallGenerationCounter = 0;

/** One process-wide counter: generations only need to be unique and increasing. */
export function nextDmCallGeneration(): number {
  dmCallGenerationCounter += 1;
  return dmCallGenerationCounter;
}

export function createDmCallStore(): DmCallStore {
  let activation = 0;
  return createStore<DmCallSessionState>()((set, get) => ({
    videoIntent: null,
    restoreVideoIntent: (videoIntent) => set({ videoIntent }),
    takeVideoIntent: (available) => {
      const session = get();
      const next = dmVideoIntentStep(session.videoIntent, session.state.call, available,
        session.state.cameraOnAccept);
      set({ videoIntent: next.intent });
      return next.start;
    },
    accountId: null,
    activation: 0,
    current: () => false,
    acceptsOwner: () => false,
    state: IDLE_DM_CALL_STATE,
    appliedGeneration: 0,
    pending: null,
    pendingOwner: null,
    initiated: null,
    outgoing: null,
    mutedBeforeDeafen: false,
    activateAccount: (accountId, current = () => accountId !== null, acceptsOwner = (owner) => owner.accountId === accountId) =>
      set({
        accountId,
        activation: ++activation,
        current,
        acceptsOwner,
        state: IDLE_DM_CALL_STATE,
        videoIntent: null,
        appliedGeneration: 0,
        pending: null,
        pendingOwner: null,
        initiated: null,
        outgoing: null,
        mutedBeforeDeafen: false,
      }),
    applyState: (generation, state) =>
      set((current) =>
        generation > current.appliedGeneration ? {
          state,
          appliedGeneration: generation,
          videoIntent: dmVideoIntentStep(current.videoIntent, state.call, null,
            state.cameraOnAccept,
            current.outgoing?.cancelled === true || current.pending === "hangUp").intent,
        } : current,
      ),
    begin: (pending) => set((session) => ({
      pending, pendingOwner: null, initiated: null,
      videoIntent: dmVideoIntentStep(session.videoIntent, session.state.call, null,
        session.state.cameraOnAccept,
        pending === "hangUp" || pending === "decline").intent,
    })),
    setPendingOwner: (pendingOwner) => set({ pendingOwner }),
    noteInitiated: (initiated) => set({ initiated }),
    beginOutgoing: (peerAccountId) => set({ outgoing: { peerAccountId, cancelled: false } }),
    cancelOutgoing: () => set((current) => current.outgoing === null ? current : {
      outgoing: { ...current.outgoing, cancelled: true },
      videoIntent: dmVideoIntentStep(current.videoIntent, current.state.call, null,
        current.state.cameraOnAccept, true).intent,
    }),
    endOutgoing: () => set({ outgoing: null }),
    finish: () => set({ pending: null, pendingOwner: null }),
    setMutedBeforeDeafen: (mutedBeforeDeafen) => set({ mutedBeforeDeafen }),
  }));
}

export const dmCallStore = createDmCallStore();

export function useDmCallStore<Selected>(
  selector: (state: DmCallSessionState) => Selected,
): Selected {
  return useStore(dmCallStore, selector);
}
