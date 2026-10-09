// Owns the appearance after first paint (design-system 2.4 step 3, 2.3, 2.11):
// the boot script already put the device's look on <html>; from here on this
// provider follows the platform (colour scheme under the deferral rules of
// design-system 10.12.3.1, reduced motion, reduced transparency, forced
// colours, display resolution), shows documents the store changes, runs the
// graphics safety check once per device after the first render has settled,
// announces committed switches through the app's live region, raises the
// save-failure toast, and holds its children until the active styles and layout
// kit are ready. Fonts retain their separate 300 ms first-paint allowance.

import { useEffect, useRef, useState, type ReactNode } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { appearanceStore, currentDocument, saveFailureIsNews } from "../../state/appearance/appearanceStore";
import { utilityStore } from "../../state/utility/utilityStore";
import { toast, type ToastId } from "../ui/overlay/toast";
import { announceMessage } from "../ui/primitive/liveAnnouncer";
import {
  MEDIA_QUERIES,
  appliedAppearanceStore,
  applyAppearanceToDocument,
  effectiveEqual,
  readAppearanceEnv,
  resolveEffective,
  type AppearanceEnv,
} from "./applyAppearance";
import { OS_FLIP_INPUT_EVENTS, decideOsFlip } from "./experiencePickerModel";
import {
  getAppearanceEnv,
  reapplyAppearance,
  registerSwitchGate,
  registerSwitchParticipant,
  setAppearanceEnv,
  setSwitchAnnouncer,
  setSwitchLoadFailure,
  subscribeSwitchGates,
  switchBlocked,
  switchForEnvironment,
  switchStatusStore,
} from "./experienceSwitch";
import { LOOKS, type LookId } from "./experiences";
import { browserSafetyHost, startGraphicsCheck } from "./featureSupport";
import { FONT_SAMPLE, loadPackEssentials, loadPackKits, packFonts } from "./packRegistry";
import { lookLabel } from "./useAppearance";

/** The first render waits at most this long for fonts (design-system 2.4 step 4). */
const FIRST_RENDER_FONT_WAIT_MS = 300;

function waitForFonts(look: LookId): Promise<void> {
  const loads = packFonts(LOOKS[look].experience).map((font) =>
    document.fonts.load(font, FONT_SAMPLE).then(
      () => undefined,
      () => undefined,
    ),
  );
  return new Promise((resolve) => {
    const timer = window.setTimeout(resolve, FIRST_RENDER_FONT_WAIT_MS);
    void Promise.all(loads).then(() => {
      window.clearTimeout(timer);
      resolve();
    });
  });
}

export function AppearanceProvider({ children }: { children: ReactNode }) {
  const { messages } = useI18n();
  const [ready, setReady] = useState(false);
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const messagesRef = useRef(messages);
  messagesRef.current = messages;

  useEffect(() => {
    let active = true;
    setFailed(false);
    const load = async () => {
      while (active) {
        const look = appliedAppearanceStore.getState().effective.look;
        await loadPackEssentials(LOOKS[look].experience);
        await waitForFonts(look);
        if (look !== appliedAppearanceStore.getState().effective.look) continue;
        if (active) setReady(true);
        return;
      }
    };
    void load().catch(() => { if (active) setFailed(true); });
    return () => {
      active = false;
    };
  }, [attempt]);

  // The graphics safety check (design-system 2.11): once per device, after the first render.
  useEffect(() => {
    if (!ready || !appearanceStore.getState().firstRun) return;
    return startGraphicsCheck(browserSafetyHost(window), (needsTuning) => {
      if (needsTuning) appearanceStore.getState().autoTune({ material: "tinted", ambient: "low" });
    });
  }, [ready]);

  useEffect(() => {
    const cleanups: Array<() => void> = [];
    const media = (query: string, listener: () => void) => {
      const list = window.matchMedia(query);
      list.addEventListener("change", listener);
      cleanups.push(() => list.removeEventListener("change", listener));
    };

    setAppearanceEnv(readAppearanceEnv(window));
    // Boot may seed classes before the assets arrive; children remain gated above.
    applyAppearanceToDocument(currentDocument(appearanceStore.getState()), getAppearanceEnv());

    // Documents changed through the store's own actions (switches write theirs already applied).
    cleanups.push(
      appearanceStore.subscribe((state, previous) => {
        const next = currentDocument(state);
        if (next === currentDocument(previous)) return;
        const target = resolveEffective(next, getAppearanceEnv());
        if (effectiveEqual(target, appliedAppearanceStore.getState().effective)) return;
        void reapplyAppearance();
      }),
    );

    // Today's utility layer: a modal holds switches; floating layers close for one.
    cleanups.push(
      registerSwitchGate({
        blocked: () => utilityStore.getState().modal.status === "open",
        subscribe: (listener) => utilityStore.subscribe(listener),
      }),
      registerSwitchParticipant({
        freeze: () => {
          utilityStore.getState().closeFloating();
        },
      }),
    );

    // Each commit is its own news: two commits of the same look inside the
    // announcer's one-second window are both read.
    let announcements = 0;
    setSwitchAnnouncer((look) => {
      const copy = messagesRef.current.appearance;
      announcements += 1;
      announceMessage(copy.applied(lookLabel(copy, look)), { dedupeKey: `appearance-applied-${announcements}` });
    });
    cleanups.push(() => setSwitchAnnouncer(null));
    let loadFailureToast: ToastId | null = null;
    setSwitchLoadFailure(() => {
      loadFailureToast = toast.show({ tone: "danger", title: messagesRef.current.appearance.loadFailed,
        description: messagesRef.current.appearance.loadFailedDetail,
        dedupeKey: "appearance-load-failed", owner: "appearance" });
    });
    cleanups.push(() => setSwitchLoadFailure(null));
    cleanups.push(appliedAppearanceStore.subscribe((state, previous) => {
      if (loadFailureToast === null || effectiveEqual(state.effective, previous.effective)) return;
      toast.dismiss(loadFailureToast);
      loadFailureToast = null;
    }));

    // A write that failed (design-system 2.3): the document stays in use in
    // memory. One user commit may write twice in the same task (the picker's
    // Keep commits the preview on screen, then `pick()` stamps it), so the
    // failures of one task raise one toast.
    let toastQueued = false;
    let mounted = true;
    cleanups.push(() => {
      mounted = false;
    });
    cleanups.push(
      appearanceStore.subscribe((state, previous) => {
        if (toastQueued || !saveFailureIsNews(previous, state)) return;
        toastQueued = true;
        queueMicrotask(() => {
          toastQueued = false;
          if (!mounted) return;
          toast.show({
            tone: "warning",
            title: messagesRef.current.appearance.saveFailed,
            dedupeKey: "appearance-save-failed",
            owner: "appearance",
          });
        });
      }),
    );

    // Reduced motion, reduced transparency and forced colours apply at once
    // (after any switch in flight, which reads the new environment itself).
    const refreshEnvironment = () => {
      const live = readAppearanceEnv(window);
      setAppearanceEnv({ ...live, prefersDark: getAppearanceEnv().prefersDark });
      void reapplyAppearance();
    };
    media(MEDIA_QUERIES.reducedMotion, refreshEnvironment);
    media(MEDIA_QUERIES.reducedTransparency, refreshEnvironment);
    media(MEDIA_QUERIES.forcedColors, refreshEnvironment);

    // Display resolution: re-armed at every change (another display, Windows scaling).
    let resolution: MediaQueryList | null = null;
    const watchResolution = () => {
      resolution?.removeEventListener("change", onResolution);
      resolution = window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
      resolution.addEventListener("change", onResolution);
    };
    const onResolution = () => {
      watchResolution();
      refreshEnvironment();
    };
    watchResolution();
    cleanups.push(() => resolution?.removeEventListener("change", onResolution));

    // Windows light and dark (design-system 10.12.3.1 rule 6).
    let lastInputAt = performance.now();
    const onInput = () => {
      lastInputAt = performance.now();
    };
    for (const type of OS_FLIP_INPUT_EVENTS) {
      window.addEventListener(type, onInput, { capture: true, passive: true });
      cleanups.push(() => window.removeEventListener(type, onInput, { capture: true }));
    }
    let pendingDark: boolean | null = null;
    // When Windows reported `pendingDark`, and the last automatic flip (the mode it left).
    let reportedAt = 0;
    let lastFlip: { at: number; fromDark: boolean } | null = null;
    let waitCleanup: (() => void) | null = null;
    const clearWait = () => {
      waitCleanup?.();
      waitCleanup = null;
    };
    const handleFlip = () => {
      clearWait();
      if (pendingDark === null) return;
      const env: AppearanceEnv = { ...getAppearanceEnv(), prefersDark: pendingDark };
      const applied = appliedAppearanceStore.getState().effective;
      const target = resolveEffective(currentDocument(appearanceStore.getState()), env);
      if (target.look === applied.look) {
        pendingDark = null;
        setAppearanceEnv(env);
        return;
      }
      const decision = decideOsFlip({
        hidden: document.visibilityState === "hidden",
        modalOpen: switchBlocked(),
        transitionRunning: switchStatusStore.getState().phase !== "idle",
        changesExperience: target.experience !== applied.experience,
        now: performance.now(),
        lastInputAt,
        reportedAt,
        lastFlip: lastFlip === null ? null : { at: lastFlip.at, reverts: pendingDark === lastFlip.fromDark },
      });
      switch (decision.kind) {
        case "instant":
        case "switch":
          // Hidden: the switch applies without a transition by itself.
          lastFlip = { at: performance.now(), fromDark: getAppearanceEnv().prefersDark };
          pendingDark = null;
          void switchForEnvironment(env);
          return;
        case "waitForGates": {
          const offGates = subscribeSwitchGates(handleFlip);
          const offStatus = switchStatusStore.subscribe(handleFlip);
          const onVisibility = () => handleFlip();
          document.addEventListener("visibilitychange", onVisibility);
          waitCleanup = () => {
            offGates();
            offStatus();
            document.removeEventListener("visibilitychange", onVisibility);
          };
          return;
        }
        case "waitForIdle":
        case "hold": {
          const timer = window.setTimeout(handleFlip, decision.ms);
          const onVisibility = () => handleFlip();
          document.addEventListener("visibilitychange", onVisibility);
          waitCleanup = () => {
            window.clearTimeout(timer);
            document.removeEventListener("visibilitychange", onVisibility);
          };
          return;
        }
      }
    };
    media(MEDIA_QUERIES.dark, () => {
      pendingDark = window.matchMedia(MEDIA_QUERIES.dark).matches;
      reportedAt = performance.now();
      handleFlip();
    });
    cleanups.push(clearWait);

    // The active pack's kits load right after first paint, at idle priority.
    const idle = window.requestIdleCallback(() => {
      void loadPackKits(appliedAppearanceStore.getState().effective.experience).catch(() => undefined);
    });
    cleanups.push(() => window.cancelIdleCallback(idle));

    return () => cleanups.forEach((cleanup) => cleanup());
  }, []);

  if (ready) return children;
  return (
    <main data-appearance-loading="" style={{ minHeight: "100dvh", display: "grid", placeItems: "center",
      padding: "24px", boxSizing: "border-box", color: "CanvasText", background: "Canvas",
      fontFamily: "Segoe UI, sans-serif" }}>
      <section aria-live="polite" style={{ maxWidth: "32rem" }}>
        <h1>{failed ? messages.appearance.loadFailed : messages.appearance.loading}</h1>
        {failed && (
          <>
            <p>{messages.appearance.loadFailedDetail}</p>
            <div style={{ display: "flex", gap: "12px", flexWrap: "wrap" }}>
              <button type="button" onClick={() => setAttempt((value) => value + 1)}
                style={{ padding: "8px 12px", border: "1px solid ButtonBorder", borderRadius: "4px",
                  background: "ButtonFace", color: "ButtonText", font: "inherit", outline: "revert" }}>
                {messages.common.retry}
              </button>
              <button type="button" onClick={() => window.location.reload()}
                style={{ padding: "8px 12px", border: "1px solid ButtonBorder", borderRadius: "4px",
                  background: "ButtonFace", color: "ButtonText", font: "inherit", outline: "revert" }}>
                {messages.appearance.reload}
              </button>
            </div>
          </>
        )}
      </section>
    </main>
  );
}
