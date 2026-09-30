import { useSyncExternalStore } from "react";

import { canonicalStore } from "./canonicalStore";
import { selectNetworkOffline } from "./selectors";

/**
 * Whether this device's network is down or stopped (`selectNetworkOffline`). Read from the store's
 * current state on the server render too (zustand's own hook reads its initial state there), so a
 * markup test sees the snapshot the app holds.
 */
export function useNetworkOffline(): boolean {
  const read = () => selectNetworkOffline(canonicalStore.getState());
  return useSyncExternalStore(canonicalStore.subscribe, read, read);
}
