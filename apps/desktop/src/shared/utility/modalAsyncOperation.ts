import {
  utilityStore,
  type ModalCloseResult,
  type ModalCloseReason,
  type ModalDismissBlockResult,
} from "../../state/utility/utilityStore";

export interface ModalAsyncOperation {
  complete(): ModalCloseResult;
  invalidate(): ModalCloseResult;
  release(): ModalDismissBlockResult;
}

export function beginModalAsyncOperation(
  sessionId: number,
): ModalAsyncOperation | null {
  const state = utilityStore.getState();
  if (
    state.modal.status !== "open" ||
    state.modal.sessionId !== sessionId ||
    state.modal.dismissBlocked
  ) {
    return null;
  }

  const lock = state.setModalDismissBlocked(sessionId, true);
  if (lock.status !== "updated") return null;

  let settled = false;

  function close(reason: Exclude<ModalCloseReason, "user">) {
    if (settled) return { status: "stale-or-absent" } as const;
    settled = true;
    return utilityStore.getState().closeModal(sessionId, reason);
  }

  return {
    complete: () => close("completed"),
    invalidate: () => close("invalid-target-or-system"),
    release: () => {
      if (settled) return { status: "stale-or-absent" };
      settled = true;
      return utilityStore
        .getState()
        .setModalDismissBlocked(sessionId, false);
    },
  };
}
