// Plays a pack's switch accent inside a picker card (design-system 2.6,
// 10.12.3.1 rule 2), before the whole app switches. A pack authors one accent
// to the 560 ms budget of design-system 2.10; this host time-compresses it to
// CARD_ACCENT_MS inside a card. Its animations are created paused and started
// here with one start time taken in the first frame, so the clock starts at
// the first presented frame. Only a new `playKey` plays: a preview look that
// changes, or motion settings that change, never replay it. The host reports
// when the accent started and its end, or null when nothing plays (no accent
// services before P1D, reduced motion), so the picker can schedule the switch
// after it.

import { useEffect, useRef } from "react";
import { useStore } from "zustand";

import { appliedAppearanceStore } from "./applyAppearance";
import { CARD_ACCENT_MS } from "./experiencePickerModel";
import { getSwitchAccentServices } from "./experienceSwitch";
import { LOOKS, type LookId } from "./experiences";
import { loadPackKits } from "./packRegistry";

export interface CardAccentReport {
  /** Document timeline time of the accent's first frame. */
  startedAt: number;
  /** Settles when every accent animation has ended. */
  finished: Promise<void>;
}

export interface SwitchAccentHostProps {
  look: LookId;
  /** Bumped to play the accent once more. */
  playKey: number;
  /** Called once per play, with that play's key: the accent's start and end, or null when nothing plays. */
  onAccent?(report: CardAccentReport | null, playKey: number): void;
}

/** Stretches the animations' playback so the latest one ends by CARD_ACCENT_MS. */
function compress(animations: Animation[]): void {
  const end = Math.max(
    0,
    ...animations.map((animation) => Number(animation.effect?.getComputedTiming().endTime ?? 0)),
  );
  if (end <= CARD_ACCENT_MS) return;
  const rate = end / CARD_ACCENT_MS;
  for (const animation of animations) animation.playbackRate = rate;
}

export function SwitchAccentHost({ look, playKey, onAccent }: SwitchAccentHostProps) {
  const rootRef = useRef<HTMLDivElement>(null);
  const reduced = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  const latest = useRef({ look, reduced, onAccent });
  latest.current = { look, reduced, onAccent };
  const playedKey = useRef(0);
  const stopCurrent = useRef<() => void>(() => undefined);

  useEffect(() => {
    if (playKey <= playedKey.current) return;
    playedKey.current = playKey;
    const root = rootRef.current;
    const services = getSwitchAccentServices();
    const { look: playLook, reduced: playReduced, onAccent } = latest.current;
    const report = (value: CardAccentReport | null) => onAccent?.(value, playKey);
    stopCurrent.current();
    if (root === null || services === null || playReduced) {
      report(null);
      return;
    }
    let stopped = false;
    let frame = 0;
    let disposeOnce: () => void = () => undefined;
    stopCurrent.current = () => {
      stopped = true;
      window.cancelAnimationFrame(frame);
      disposeOnce();
    };
    void loadPackKits(LOOKS[playLook].experience)
      .then(async (kits) => {
        if (stopped) return;
        const { width, height } = root.getBoundingClientRect();
        const created = await kits.portals.switchAccent({
          root,
          origin: null,
          look: playLook,
          viewport: { w: width, h: height, dpr: window.devicePixelRatio },
          worker: services.worker,
          textures: services.textures,
        });
        let disposed = false;
        disposeOnce = () => {
          if (disposed) return;
          disposed = true;
          created.dispose();
        };
        if (stopped) {
          disposeOnce();
          report(null);
          return;
        }
        root.append(created.element);
        const animations = created.play();
        compress(animations);
        frame = window.requestAnimationFrame(() => {
          const start = document.timeline.currentTime;
          for (const animation of animations) animation.startTime = start;
          const finished = Promise.all(animations.map((animation) => animation.finished)).then(
            () => disposeOnce(),
            () => disposeOnce(),
          );
          report({ startedAt: Number(start ?? performance.now()), finished });
        });
      })
      .catch(() => report(null));
  }, [playKey]);

  // Reduced motion only stops an accent that is playing; unmounting stops it too.
  useEffect(() => {
    if (reduced) stopCurrent.current();
  }, [reduced]);
  useEffect(() => () => stopCurrent.current(), []);

  return <div ref={rootRef} aria-hidden="true" data-scope="experience-picker" data-part="accent"
    className="hub-has-scope hub-scope-experience-picker hub-has-part hub-part-accent"
  />;
}
