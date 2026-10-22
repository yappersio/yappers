// The pre-product frame (design-system 10.13, 10.14), in the two parts the
// shell gate composes around its screens: `OnboardingStage` is the frame's
// root (the 40 px strip, then the stage), and `IdentityGlass` is the stage
// itself -- the active pack's `OnboardingStage` slot, which draws the
// onboarding place full-bleed under the strip and frames the card. `role`
// names the screen (an onboarding stage kind, "profile", "finalization" or
// "handoff"); skins key per-screen rules on it.

import { useCallback, useRef, useState, type ReactNode, type RefObject } from "react";
import { createPortal } from "react-dom";
import { useStore } from "zustand";

import { captureHostState, moveHost, restoreHostState, type HostState } from "../../../app/shell/hostMove";
import { useDecor } from "../../../shared/theme/decorSlots";
import { onboardingPlace } from "../../../state/appearance/spaceArtStore";
import { appliedAppearanceStore } from "../../../shared/theme/applyAppearance";
import { syncAnatomy, anatomyProps } from "../../../shared/ui/anatomy";

export function OnboardingStage({ children, role }: { children: ReactNode; role: string }) {
  return (
    <div {...anatomyProps("div", {
        "data-scope": "pre-product",
        "data-part": "root",
        "data-role": role,
      })} >
      {children}
    </div>
  );
}

/**
 * The stage (the active pack's `OnboardingStage` slot) around the screen,
 * which stays mounted when a look switch swaps the stage (`KeptThrough`).
 */
export function IdentityGlass({ children, role }: { children: ReactNode; role: string }) {
  const Stage = useDecor("OnboardingStage");
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  return (
    <KeptThrough
      part="screen"
      frame={(mount) => (
        <Stage step={role} place={onboardingPlace(look)}>
          {mount}
        </Stage>
      )}
    >
      {children}
    </KeptThrough>
  );
}

const parkedState = new WeakMap<HTMLElement, HostState>();

/**
 * Renders `children` once, into a host element that moves into whatever
 * `frame` draws around it. Picking a card in "Pick your experience" previews
 * that look on the whole stage, which swaps every pack decor wrapper (the
 * stage, the card's `Frame`) for another component; what they wrap must not
 * remount with them (the picker would lose its choice and roll the preview
 * back; design-system 9.3: content never remounts). Between two frames the
 * host waits in a hidden park, keeping its focus and scroll offsets. Without
 * a document (server rendering in tests) it renders in place.
 */
export function KeptThrough({
  part,
  frame,
  children,
}: {
  /** The host's `data-part` (scope `pre-product`). */
  part: string;
  frame(mount: ReactNode): ReactNode;
  children: ReactNode;
}) {
  const [host] = useState(() => {
    if (typeof document === "undefined") return null;
    const element = document.createElement("div");
    element.dataset.scope = "pre-product";
    element.dataset.part = part;
    syncAnatomy(element);
    element.style.display = "contents";
    return element;
  });
  const park = useRef<HTMLDivElement>(null);
  if (host === null) return frame(children);
  return (
    <>
      {frame(<HostMount host={host} park={park} />)}
      <div ref={park} {...anatomyProps("div", {
        "data-scope": "pre-product",
        "data-part": "park",
        "hidden": true,
      })} />
      {createPortal(children, host)}
    </>
  );
}

/** The host's place inside one frame: adopts the host, and parks it on leaving. */
function HostMount({ host, park }: { host: HTMLElement; park: RefObject<HTMLDivElement | null> }) {
  const adopt = useCallback(
    (element: HTMLDivElement | null) => {
      if (element === null) return undefined;
      if (host.parentElement !== element) {
        const saved = parkedState.get(host);
        parkedState.delete(host);
        moveHost(element, host);
        if (saved !== undefined) restoreHostState(saved);
      }
      return () => {
        const holder = park.current;
        if (holder === null || !holder.isConnected || !host.isConnected) return;
        parkedState.set(host, captureHostState(host));
        moveHost(holder, host);
      };
    },
    [host, park],
  );
  return <div ref={adopt} {...anatomyProps("div", {
        "data-scope": "pre-product",
        "data-part": "mount",
        "style": { display: "contents" },
      })} />;
}
