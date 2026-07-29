import {
  createContext,
  useContext,
  useEffect,
  useMemo,
  type PropsWithChildren,
} from "react";

import {
  createDesktopSnapshotCoordinator,
  type SnapshotCoordinator,
} from "./snapshotCoordinator";
import { createDesktopInvalidationCoordinator } from "./invalidationCoordinator";

const SnapshotCoordinatorContext = createContext<SnapshotCoordinator | null>(
  null,
);

export function SnapshotOwner({ children }: PropsWithChildren) {
  const coordinator = useMemo(() => {
    const snapshot = createDesktopSnapshotCoordinator();
    return createDesktopInvalidationCoordinator(snapshot);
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
