// The handoff host (design-system 5.3.7, 10.13.7): the end of onboarding
// into Home. The shell gate mounts it through P2A's `HandoffSlot` next to the
// product router once Continue on the finalization card is pressed; the
// product shell mounts in the same commit, under this host's cover. The
// cover repeats the onboarding stage (the active pack's `OnboardingStage`
// slot on the onboarding place) with the finalization card, below the
// strip, so nothing flashes. Once the shell's portal host and regions are
// up, the host travels with the pack's handoff director (`kind:
// "handoff"`): from the onboarding place, with the Continue button as its
// origin, to the Home place. The card leaves while phase A covers, the
// cover goes at the director's cover point (the travel's one navigation)
// and phase B brings the shell in; Open Sky's director plays the bundled
// video on its own. The existing hooks stay: `hub:onboarding-handoff`
// carries the phases `tokyo`, `playing`, `istanbul` and `fading` with
// `{ phase, at, mode }`, and `hub:visual-lifecycle` reports the disposal.

import { useEffect, useRef, useState } from "react";
import { useStore } from "zustand";

import type { HandoffProps } from "../../../app/shell/HandoffSlot";
import { afterFirstFrame, homePlace } from "../../../app/shell/spaceTravel";
import { useI18n } from "../../../i18n/I18nProvider";
import { appliedAppearanceStore } from "../../../shared/theme/applyAppearance";
import { portalEngine } from "../../../shared/ui/portal/portalEngine";
import { getPortalRegions, portalStore } from "../../../shared/ui/portal/portalStore";
import { useCanonicalStore } from "../../../state/canonical/canonicalStore";
import { onboardingPlace } from "../../../state/appearance/spaceArtStore";
import { FinalizationStatus, takeHandoffOrigin } from "../FinalizationStatus";
import { IdentityGlass, OnboardingStage } from "./OnboardingStage";

type HandoffPhase = "tokyo" | "playing" | "istanbul" | "fading";

/** How long the cover waits for the shell's portal host and regions before it lets go. */
const SHELL_WAIT_MS = 3_000;
const ARRIVAL_KEY = "handoff:home";

/** Resolves once the portal host and the shell's regions are registered, or false at the deadline. */
function shellReady(deadline: number): Promise<boolean> {
  return new Promise((resolve) => {
    const check = () => {
      if (portalStore.getState().host !== null && getPortalRegions() !== null) {
        resolve(true);
      } else if (performance.now() >= deadline) {
        resolve(false);
      } else {
        requestAnimationFrame(check);
      }
    };
    check();
  });
}

interface HandoffRun {
  done: Promise<void>;
}

/** The test switch that skips the handoff: `window.__HUB_TEST_ONBOARDING_HANDOFF__ = "skip"`. */
export function shouldSkipOnboardingHandoff(): boolean {
  return Reflect.get(window, "__HUB_TEST_ONBOARDING_HANDOFF__") === "skip";
}

export function HandoffHost({ onComplete }: HandoffProps) {
  const { messages } = useI18n();
  const reduced = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  const load = useCanonicalStore((state) => state.loadState);
  const [covered, setCovered] = useState(true);
  const [phase, setPhase] = useState<HandoffPhase>("tokyo");
  const run = useRef<HandoffRun | null>(null);
  const complete = useRef(onComplete);
  complete.current = onComplete;
  const labels = useRef({
    from: messages.onboarding.handoffFrom,
    to: messages.onboarding.handoffTo,
  });
  const mode = useRef<"normal" | "reduced">(reduced ? "reduced" : "normal");

  useEffect(() => {
    let live = true;
    // StrictMode's second mount keeps the running travel (the ref survives).
    run.current ??= (() => {
      const emit = (next: HandoffPhase) => {
        setPhase(next);
        window.dispatchEvent(
          new CustomEvent("hub:onboarding-handoff", {
            detail: { phase: next, at: performance.now(), mode: mode.current },
          }),
        );
      };
      emit("tokyo");
      const done = shellReady(performance.now() + SHELL_WAIT_MS).then(async (ready) => {
        const from = takeHandoffOrigin();
        if (!ready) {
          setCovered(false);
          return;
        }
        let last: HandoffPhase = "tokyo";
        const unsubscribe = portalStore.subscribe((state) => {
          if (state.arrivalKey !== ARRIVAL_KEY) return;
          const next =
            state.phase === "cover" ? "playing" : state.phase === "reveal" ? "fading" : null;
          if (next === null || next === last) return;
          last = next;
          emit(next);
        });
        try {
          await portalEngine.travel({
            kind: "handoff",
            from: {
              place: onboardingPlace(appliedAppearanceStore.getState().effective.look),
              label: labels.current.from,
              origin: from ?? undefined,
            },
            to: { place: homePlace(), label: labels.current.to },
            navigate: () => {
              setCovered(false);
              last = "istanbul";
              emit("istanbul");
              afterFirstFrame(() => portalEngine.arrive(ARRIVAL_KEY));
            },
            arrivalKey: ARRIVAL_KEY,
          });
        } finally {
          unsubscribe();
          setCovered(false);
        }
      });
      return { done };
    })();
    // A travel that failed lets go as one that ended: the shell is already under the cover.
    void run.current.done.finally(() => {
      if (live) complete.current();
    }).catch(() => undefined);
    return () => {
      live = false;
      window.dispatchEvent(
        new CustomEvent("hub:visual-lifecycle", {
          detail: { owner: "onboarding-handoff", state: "disposed" },
        }),
      );
    };
  }, []);

  if (!covered) return null;
  const snapshot = load.kind === "ready" ? load.snapshot : null;
  // Not inert: the cover takes the pointer, so nothing under it is pressed
  // before the portal's shield comes up; the card inside it is inert.
  return (
    <div
      data-scope="handoff"
      data-part="cover"
      data-phase={phase}
      data-mode={mode.current}
      aria-hidden="true"
      className="hub-has-scope hub-scope-handoff hub-has-part hub-part-cover"
    >
      <OnboardingStage role="handoff">
        <IdentityGlass role="handoff">
          {snapshot !== null ? <FinalizationStatus snapshot={snapshot} ghost /> : null}
        </IdentityGlass>
      </OnboardingStage>
    </div>
  );
}
