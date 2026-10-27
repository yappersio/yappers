import { useEffect, useRef } from "react";
import { activityQueryAdapter } from "./ActivityQueryAdapter";

const readers = new Set<symbol>();
/** Sidebar and diagnostics navigation share the existing bounded recent query owner. */
export function useRecentActivityLease(revision: number) {
  const identity = useRef(Symbol());
  useEffect(() => {
    const reader = identity.current;
    readers.add(reader);
    void activityQueryAdapter.openRecent(revision);
    return () => {
      readers.delete(reader);
      if (readers.size === 0) activityQueryAdapter.closeRecent();
    };
  }, [revision]);
}
