import { discardInbox } from "../notifications/inboxStore";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { createContext, useContext, useEffect, useMemo, type PropsWithChildren } from "react";

import { createDesktopSnapshotCoordinator, type SnapshotCoordinator } from "./snapshotCoordinator";
import { createDesktopInvalidationCoordinator } from "./invalidationCoordinator";

const SnapshotCoordinatorContext = createContext<SnapshotCoordinator | null>(null);

export function SnapshotOwner({ children }: PropsWithChildren) {
  const coordinator = useMemo(() => {
    const snapshot = createDesktopSnapshotCoordinator();
    return createDesktopInvalidationCoordinator(snapshot);
  }, []);

  useEffect(() => {
    let previous: { accountId: string; deviceId: string; deviceGeneration: number } | null = null;
    const check = () => {
      const load = canonicalStore.getState().loadState;
      if (load.kind !== "ready") return;
      const account = load.snapshot.account;
      const next = account.state === "ready" && !account.backupPending ? account : null;
      if (
        previous &&
        (!next ||
          previous.accountId !== next.accountId ||
          previous.deviceId !== next.deviceId ||
          previous.deviceGeneration !== next.deviceGeneration)
      ) {
        void discardInbox(previous.accountId).catch(() => {});
      }
      if (!next && !previous) {
        void discardInbox(
          "accountId" in account ? (account.accountId ?? undefined) : undefined,
        ).catch(() => {});
      }
      previous = next;
    };
    check();
    return canonicalStore.subscribe(check);
  }, []);

  useEffect(() => {
    void coordinator.start();
    return () => coordinator.stop();
  }, [coordinator]);

  return (
    <SnapshotCoordinatorContext.Provider value={coordinator}>
      {children}
    </SnapshotCoordinatorContext.Provider>
  );
}

export function useSnapshotCoordinator(): SnapshotCoordinator {
  const coordinator = useContext(SnapshotCoordinatorContext);
  if (coordinator === null) {
    throw new Error("SnapshotOwner is missing");
  }
  return coordinator;
}
