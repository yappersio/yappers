import { useEffect, useReducer, useRef, type RefObject } from "react";
import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../theme/applyAppearance";
import { canonicalStore } from "../../../state/canonical/canonicalStore";
import { ambientMode, registerAmbientLoop } from "../motion/ambientPolicy";
import { useDocumentMotionPause } from "../motion/useDocumentMotionPause";
import { INITIAL_LOGO_MOTION, LOGO_TYPING_SETTLE_MS, logoMotion } from "./logoMotionModel";
import { subscribeLogoVisual } from "./logoMotionSignals";

/** A blink: the lid closes and opens again. */
const BLINK_MS = 200;
/** The four stars' cycles and first offsets; each twinkles for 6% of its cycle. */
const TWINKLE_PERIODS_MS = [13_000, 17_000, 19_000, 23_000] as const;
const TWINKLE_OFFSETS_MS = [2_000, 7_000, 11_000, 4_000] as const;
const TWINKLE_SHARE = 0.06;
/** The rim's glint: 1.2 s of every 15 s. */
const GLINT_PERIOD_MS = 15_000;
const GLINT_MS = 1_200;
const GLINT_OFFSET_MS = 6_000;

/** Which idle beats a logo plays: every one blinks; Night's stars twinkle, Horizon's rim glints. */
export interface LogoIdle {
  /** 0 to 1, stable per logo, so two logos never beat together. */
  jitter: number;
  stars: boolean;
  glint: boolean;
}

/** Events/timers/iteration boundaries only; CSS owns every animated frame. */
export function useLogoMotion(
  root: RefObject<SVGSVGElement | null>, mode: "brand" | "typing", typing: boolean, idle: LogoIdle,
) {
  const [state, dispatch] = useReducer(logoMotion, INITIAL_LOGO_MOTION);
  const reduced = useStore(appliedAppearanceStore, (s) => s.env.reducedMotion || s.effective.motion === "reduced");
  const ambient = useStore(appliedAppearanceStore, (s) => s.effective.ambient);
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

  // Idle beats of the brand logo (blink, twinkle, glint), each a short one-off animation a timer starts through a
  // data attribute and removes when it has played: between beats the logo draws no frame. (An
  // endless CSS cycle restyled and laid out the SVG every frame for a blink every few seconds.) A
  // beat is an SVG animation the main thread draws, so the beats are an ambient decor loop: they
  // follow the ambient setting and stop wherever the policy pauses loops (hidden, unfocused, idle,
  // portals, scrolls, dock motion), starting their cycles afresh when it resumes them.
  const { jitter, stars, glint } = idle;
  const beats = mode === "brand" && ambientMode("decor", { ambient, reducedMotion: reduced }) === "run";
  useEffect(() => {
    const element = root.current;
    if (element === null || !beats) return;
    const start = () => {
      const timers = new Set<number>();
      const after = (ms: number, run: () => void) => {
        const timer = window.setTimeout(() => {
          timers.delete(timer);
          run();
        }, ms);
        timers.add(timer);
      };
      const names: string[] = [];
      const beat = (name: string, first: number, every: () => number, length: number) => {
        names.push(name);
        const play = () => {
          element.setAttribute(name, "");
          after(length, () => element.removeAttribute(name));
          after(every(), play);
        };
        after(first, play);
      };
      // Two blinks per 11.5-16 s cycle, 44% of it apart: the gaps fall in 5-9 s.
      const cycle = (11.5 + jitter * 4.5) * 1_000;
      let short = true;
      beat("data-blink", jitter * cycle, () => {
        short = !short;
        return cycle * (short ? 0.44 : 0.56);
      }, BLINK_MS);
      if (stars) {
        TWINKLE_PERIODS_MS.forEach((period, index) => {
          const first = (TWINKLE_OFFSETS_MS[index] + jitter * 23_000) % period;
          beat(`data-twinkle-${index + 1}`, first, () => period, period * TWINKLE_SHARE);
        });
      }
      if (glint) beat("data-glint", (GLINT_OFFSET_MS + jitter * GLINT_PERIOD_MS) % GLINT_PERIOD_MS, () => GLINT_PERIOD_MS, GLINT_MS);
      return () => {
        for (const timer of timers) window.clearTimeout(timer);
        for (const name of names) element.removeAttribute(name);
      };
    };
    let stop: (() => void) | null = null;
    const unregister = registerAmbientLoop({
      setPaused(paused) {
        if (paused) {
          stop?.();
          stop = null;
        } else {
          stop ??= start();
        }
      },
    });
    return () => {
      unregister();
      stop?.();
    };
  }, [beats, glint, jitter, root, stars]);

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
