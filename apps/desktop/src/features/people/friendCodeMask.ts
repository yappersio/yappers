// Whether this device's friend code is masked (T65, review R3-01 and R3-06): a friend code is for
// handing out on purpose, so nothing draws it while this device shares its screen. The share
// counts from its local start -- the picker opening, which the share controller knows at once --
// until it has stopped, and also whenever the backend says this device is live, so a share the
// controller lost track of, or a `live` event that trails the first frames, still masks it. Both
// sources fail closed: either one alone masks.

import { useSyncExternalStore } from "react";
import { useStore } from "zustand";

import { screenShareStore } from "../screenShare/screenShareStore";
import { shareController } from "../screenShare/shareController";

const localShareRuns = () => shareController.getState().phase !== "idle";

/** The mask now, for a check outside render (before and after a copy). */
export function friendCodeMasked(): boolean {
  return localShareRuns() || screenShareStore.getState().state.live !== null;
}

/** The mask, re-rendering as either source changes. */
export function useFriendCodeMasked(): boolean {
  const local = useSyncExternalStore(shareController.subscribe, localShareRuns, localShareRuns);
  const live = useStore(screenShareStore, (state) => state.state.live !== null);
  return local || live;
}
