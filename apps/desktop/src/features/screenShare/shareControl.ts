// The sharer's side of remote control (`controlStore.ts`): the share's control requests and
// controller go to the store, the capture target tells the host which monitor maps the controller's
// points, and the overlay host shows the glow and the Stop pill. One screen share runs at a time.

import {
  prepareControl,
  showControlOverlay,
  type ControlState,
  type OverlayTarget,
  type SharerHandlers,
} from "../../bridge/screenShareBridge";

import { controls } from "./controlStore";

export interface ShareControl {
  /** The handlers a screen share's channel adds; `target` says what the capture shares. */
  handlers(
    target: () => OverlayTarget,
  ): Pick<SharerHandlers, "onControls" | "onControlEnded" | "onControlBlocked">;
  /** The capture changed source or size: the host remaps control, or ends it. */
  retarget(): void;
  /** The share ended, whichever way: requests, the controller and the overlay go. */
  end(): void;
}

let sharedTarget: OverlayTarget | null = null;

/** The capture the current share makes, for the control overlay host. */
export function currentShareControlTarget(): OverlayTarget | null {
  return sharedTarget;
}

export function createShareControl(): ShareControl {
  let epoch = 0;
  let target: OverlayTarget | null = null;
  let targetOf: (() => OverlayTarget) | null = null;

  const prepare = () => {
    if (targetOf === null) return;
    target = targetOf();
    sharedTarget = target;
    // The host maps control points to the captured monitor; a window share refuses control and
    // a changed monitor ends the grant on the host side.
    void prepareControl(target).catch(() => undefined);
  };

  return {
    handlers(nextTarget) {
      epoch += 1;
      const mine = epoch;
      targetOf = nextTarget;
      prepare();
      return {
        onControls: (state: ControlState) => {
          if (mine !== epoch) return;
          controls.sharerControls(state);
        },
        onControlEnded: (reason) => {
          if (mine !== epoch) return;
          controls.ended(reason, Date.now());
        },
        onControlBlocked: (reason) => {
          if (mine !== epoch) return;
          controls.blocked(reason, Date.now());
        },
      };
    },
    retarget() {
      prepare();
    },
    end() {
      epoch += 1;
      controls.sharerEnded();
      if (target !== null) {
        void showControlOverlay(target, false, "", false, "#ffffff", "Stop", "").catch(() => undefined);
      }
      target = null;
      targetOf = null;
      sharedTarget = null;
    },
  };
}

/** The app's one screen share's control. */
export const screenShareControl: ShareControl = createShareControl();
