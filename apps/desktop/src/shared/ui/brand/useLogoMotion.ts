import { useEffect, useReducer, useRef, type RefObject } from "react";
import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../theme/applyAppearance";
import { canonicalStore } from "../../../state/canonical/canonicalStore";
import { useDocumentMotionPause } from "../motion/useDocumentMotionPause";
import { INITIAL_LOGO_MOTION, LOGO_TYPING_SETTLE_MS, logoMotion } from "./logoMotionModel";
import { subscribeLogoVisual } from "./logoMotionSignals";

/** Events/timers/iteration boundaries only; CSS owns every animated frame. */
export function useLogoMotion(root: RefObject<SVGSVGElement | null>, mode: "brand" | "typing", typing: boolean) {
  const [state, dispatch] = useReducer(logoMotion, INITIAL_LOGO_MOTION);
  const reduced = useStore(appliedAppearanceStore, (s) => s.env.reducedMotion || s.effective.motion === "reduced");
  const hidden = useDocumentMotionPause();
  const account = useStore(canonicalStore, (s) => s.loadState.kind === "ready" && s.loadState.snapshot.account.state === "ready" ? s.loadState.snapshot.account.accountId : null);
  const quiet = useRef<number | null>(null);
  const live = useRef(false);
  const notifyEpoch = useRef(state.notifyEpoch);
  notifyEpoch.current = state.notifyEpoch;

  useEffect(() => { dispatch({ kind: "reduced", value: reduced }); }, [reduced]);
  useEffect(() => { dispatch({ kind: "hidden", value: hidden }); }, [hidden]);
  useEffect(() => {
    live.current = true;
    const element = root.current;
    element?.removeAttribute("data-logo-suspended");
    dispatch({ kind: "reset" });
    const unsubscribe = mode === "brand" ? subscribeLogoVisual((signal) => {
      if (signal.accountId !== account) return;
      if (signal.kind === "notification") { dispatch({ kind: "notify" }); return; }
      dispatch({ kind: "input" });
      if (quiet.current !== null) window.clearTimeout(quiet.current);
      quiet.current = window.setTimeout(() => { quiet.current = null; if (live.current) dispatch({ kind: "settle" }); }, LOGO_TYPING_SETTLE_MS);
    }) : () => undefined;
    return () => {
      live.current = false; unsubscribe();
      if (quiet.current !== null) window.clearTimeout(quiet.current);
      quiet.current = null;
      element?.setAttribute("data-logo-suspended", "");
    };
  }, [account, mode, root]);
  useEffect(() => { if (mode === "typing") dispatch({ kind: typing ? "input" : "settle" }); }, [mode, typing, account, reduced]);

  useEffect(() => {
    const element = root.current;
    if (element === null || !state.notifying || reduced) return;
    const epoch = state.notifyEpoch;
    let owned = true;
    const frame = requestAnimationFrame(() => {
      if (!owned || !live.current || notifyEpoch.current !== epoch) return;
      const animations = element.getAnimations({ subtree: true }).filter((animation) =>
        "animationName" in animation && typeof animation.animationName === "string" && animation.animationName.startsWith("hub-logo-notify"));
      // Restart the actual CSS animation objects without a forced geometry/style read.
      for (const animation of animations) {
        animation.currentTime = 0;
        // CSS resumes a hidden-window animation; WAAPI play must not bypass its pause.
        if (!document.hidden) animation.play();
      }
      if (animations.length === 0) { dispatch({ kind: "notify-finished", epoch }); return; }
      void Promise.all(animations.map((animation) => animation.finished)).then(() => {
        if (owned && live.current && notifyEpoch.current === epoch) dispatch({ kind: "notify-finished", epoch });
      }, () => undefined);
    });
    return () => { owned = false; cancelAnimationFrame(frame); };
  }, [root, state.notifyEpoch, state.notifying, reduced, account]);
  return { state, reduced, hidden, iteration: (name: string) => {
    if (name === "hub-logo-close-low" || name === "hub-logo-px-chomp") dispatch({ kind: "iteration" });
  } };
}
