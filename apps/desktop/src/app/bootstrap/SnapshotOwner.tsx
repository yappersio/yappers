import { createInboxLifetimeGuard } from "../notifications/inboxLifetime";
import { discardInbox } from "../notifications/inboxStore";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { observeExpandedArt } from "../../state/appearance/expandedArtLifetime";
import { createContext, useContext, useEffect, useMemo, type PropsWithChildren } from "react";

import { createDesktopSnapshotCoordinator, type SnapshotCoordinator } from "./snapshotCoordinator";
import { createDesktopInvalidationCoordinator } from "./invalidationCoordinator";

const SnapshotCoordinatorContext = createContext<SnapshotCoordinator | null>(null);

export function SnapshotOwner({ children }: PropsWithChildren) {
  useEffect(observeExpandedArt, []);
  const coordinator = useMemo(() => {
    const snapshot = createDesktopSnapshotCoordinator();
    return createDesktopInvalidationCoordinator(snapshot);
  }, []);

  useEffect(() => {
    const observe = createInboxLifetimeGuard((account) => {
      void discardInbox(account).catch(() => {});
    });
    const check = () => {
      const load = canonicalStore.getState().loadState;
      if (load.kind !== "ready") return;
      const account = load.snapshot.account;
      observe(
        account.state === "ready" && !account.backupPending ? account : null,
        "accountId" in account ? (account.accountId ?? undefined) : undefined,
      );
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
