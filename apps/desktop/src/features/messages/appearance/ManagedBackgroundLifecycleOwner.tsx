import { useEffect } from "react";

import {
  uiLayoutStore,
  type UiLayoutState,
} from "../../../state/layout/uiLayoutStore";
import { managedBackgroundLifecycle } from "./managedBackgroundLifecycle";

type ObservedLayoutState = Pick<
  UiLayoutState,
  "accountId" | "document" | "hydration"
>;

interface CleanupScheduler {
  scheduleCleanup(accountId: string): Promise<unknown>;
}

interface ObservedLayoutStore {
  getState(): ObservedLayoutState;
  subscribe(
    listener: (
      current: ObservedLayoutState,
      previous: ObservedLayoutState,
    ) => void,
  ): () => void;
}

export function observeSettledManagedBackgroundLayouts(
  store: ObservedLayoutStore,
  scheduler: CleanupScheduler,
): () => void {
  const observe = (
    current: ObservedLayoutState,
    previous: ObservedLayoutState | null,
  ) => {
    if (
      current.hydration !== "ready" ||
      current.accountId === null ||
      current.document?.accountId !== current.accountId ||
      (previous !== null &&
        previous.accountId === current.accountId &&
        previous.hydration === current.hydration &&
        previous.document === current.document)
    ) {
      return;
    }
    void scheduler.scheduleCleanup(current.accountId);
  };
  observe(store.getState(), null);
  return store.subscribe((current, previous) => observe(current, previous));
}

export function ManagedBackgroundLifecycleOwner() {
  useEffect(
    () =>
      observeSettledManagedBackgroundLayouts(
        uiLayoutStore,
        managedBackgroundLifecycle,
      ),
    [],
  );
  return null;
}
