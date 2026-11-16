// This device's DM voice call as the UI holds it (`docs/design/dm-calls.md`): the call state the
// backend last answered or announced, and the one command in flight. `dmCallActions.ts` is the
// only writer besides `useDmCallOwner.ts`, which activates it per account and feeds it the
// `dm-call-changed` events. Every response carrying a full state is stamped with a request
// generation before it is awaited and lands only when no newer one already has, so a slow
// command's answer never overwrites a newer event's (the same rule as `scopedVoiceStore.ts`).

import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import type { DmCallState, DmCallOwner, DmCallInitiation } from "../../../bridge/dmCallsBridge";
import type { CallPermissionStep } from "../../calls/callPermissions";

import { IDLE_DM_CALL_STATE } from "./dmCallModel";

export type DmCallCommand = "start" | "accept" | "permission" | "decline" | "hangUp" | "flags";

export interface DmCallSessionState {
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
  /**
   * The OS permission the call start or accept is asking for now (#187): the stage and the
   * incoming card say "Allow microphone" or "Allow camera" meanwhile, never a silent wait.
   */
  allow: CallPermissionStep | null;
  beginOutgoing(peerAccountId: string): void;
  cancelOutgoing(): void;
  endOutgoing(): void;
  setAllow(allow: CallPermissionStep | null): void;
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
  return createStore<DmCallSessionState>()((set) => ({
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
    allow: null,
    mutedBeforeDeafen: false,
    activateAccount: (accountId, current = () => accountId !== null, acceptsOwner = (owner) => owner.accountId === accountId) =>
      set({
        accountId,
        activation: ++activation,
        current,
        acceptsOwner,
        state: IDLE_DM_CALL_STATE,
        appliedGeneration: 0,
        pending: null,
        pendingOwner: null,
        initiated: null,
        outgoing: null,
        allow: null,
        mutedBeforeDeafen: false,
      }),
    applyState: (generation, state) =>
      set((current) =>
        generation > current.appliedGeneration ? {
          state,
          appliedGeneration: generation,
        } : current,
      ),
    begin: (pending) => set({ pending, pendingOwner: null, initiated: null }),
    setPendingOwner: (pendingOwner) => set({ pendingOwner }),
    noteInitiated: (initiated) => set({ initiated }),
    beginOutgoing: (peerAccountId) => set({ outgoing: { peerAccountId, cancelled: false } }),
    cancelOutgoing: () => set((current) => current.outgoing === null ? current : {
      outgoing: { ...current.outgoing, cancelled: true },
    }),
    endOutgoing: () => set({ outgoing: null }),
    setAllow: (allow) => set({ allow }),
    finish: () => set({ pending: null, pendingOwner: null, allow: null }),
    setMutedBeforeDeafen: (mutedBeforeDeafen) => set({ mutedBeforeDeafen }),
  }));
}

export const dmCallStore = createDmCallStore();

export function useDmCallStore<Selected>(
  selector: (state: DmCallSessionState) => Selected,
): Selected {
  return useStore(dmCallStore, selector);
}
