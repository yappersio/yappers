// The lock layer's screens (test round 1, T30). The lock screen is the look's own art like a
// screensaver's: the active pack's onboarding stage (the same place, ambient loops and window strip
// the look shows before an account exists, which are each concept's own language) with one card
// on it in the look's own dialect, whose head is a large clock and date. Text never sits on the art
// itself (design-system 4.1.1). Before the status is known, or when it cannot be read, the layer
// is an opaque cover, so a slow start never shows the app.
//
// The layer renders in a root of its own above every layer root (`lockDom.ts`), and nothing of the
// app shows beneath it.

import { RefreshCw, Palette } from "lucide-react";
import { Component, useState, type ReactNode } from "react";
import { useStore } from "zustand";

import { OnboardingStage as DefaultOnboardingStage } from "../../app/shell/decor-defaults/OnboardingStage";
import { PreProductChrome } from "../../app/shell/WindowChromeStrip";
import { useI18n } from "../../i18n/I18nProvider";
import { registerDefaultDecor, useDecor } from "../../shared/theme/decorSlots";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubLoading } from "../../shared/ui/primitive/HubLoading";
import { onboardingPlace } from "../../state/appearance/spaceArtStore";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { PanicPrompt } from "../deadhand/PanicPrompt";
import { usePanicOpen } from "../deadhand/panicStore";
import { OnboardingCard } from "../onboarding/OnboardingCard";
import { OnboardingStage as PreProductRoot } from "../onboarding/visual/OnboardingStage";
import type { AppLockPhase } from "./appLockStore";
import { LockPrompt } from "./LockPrompt";
import { nextLockBackground, readLockBackground, writeLockBackground } from "./lockBackground";
import { refreshAppLockStatus } from "./lockRuntime";

// The only way back into the app must show whatever else has loaded: the stage's default is
// registered by the shell's module, so the lock registers the same one itself rather than count on
// the shell having been imported (without it a missing stage would render no card at all).
registerDefaultDecor("OnboardingStage", DefaultOnboardingStage);

/**
 * The pre-product frame (strip, then the pack's stage) around the lock's content. `plain` draws
 * the default stage instead of the pack's. `chooser` adds the backdrop picker (#155): the look's
 * art, black, or the look's flat colour, remembered on this device.
 */
export function LockFrame({ children, plain = false, chooser = false }: {
  children: ReactNode;
  plain?: boolean;
  chooser?: boolean;
}) {
  const Themed = useDecor("OnboardingStage");
  const Stage = plain ? DefaultOnboardingStage : Themed;
  const { messages } = useI18n();
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const [background, setBackground] = useState(() => readLockBackground());
  function cycleBackground(): void {
    const next = nextLockBackground(background);
    setBackground(next);
    writeLockBackground(next);
  }
  return (
    <PreProductRoot role="lock">
      <main className="shell onboarding-shell-frame" data-lock-background={background}>
        <PreProductChrome />
        {background !== "art" && (
          <div data-scope="lock" data-part="background-fill" data-fill={background} aria-hidden="true"
            className="hub-has-scope hub-scope-lock hub-has-part hub-part-background-fill"
          />
        )}
        <section className="content">
          <Stage step="lock" place={onboardingPlace(look)}>
            {children}
          </Stage>
        </section>
        {chooser && (
          <button type="button" data-scope="lock" data-part="background"
            aria-label={messages.lock.backgroundChange}
            onClick={cycleBackground}
            className="hub-has-scope hub-scope-lock hub-has-part hub-part-background"
          >
            <Palette aria-hidden="true" size={20} />
          </button>
        )}
      </main>
    </PreProductRoot>
  );
}

/** An opaque loading surface until the lock is known; no app data or controls mount beneath it. */
export function LockCover() {
  const { messages } = useI18n();
  const Stage = useDecor("OnboardingStage");
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const place = onboardingPlace(look);
  const loading = <HubLoading size="screen" label={messages.common.loading} announce={false} />;
  return <div data-scope="lock" data-part="cover" role="status" aria-busy="true"
    aria-label={messages.common.loading}
    className="hub-has-scope hub-scope-lock hub-has-part hub-part-cover"
  >
    <LockBoundary fallback={<PreProductRoot role="lock"><DefaultOnboardingStage step="startup_loading" place={place}>{loading}</DefaultOnboardingStage></PreProductRoot>}>
      <PreProductRoot role="lock"><Stage step="startup_loading" place={place}>{loading}</Stage></PreProductRoot>
    </LockBoundary>
  </div>;
}

/** The status could not be read: nothing of the app shows, and reading it again is offered. */
function LockUnreadable() {
  const { messages } = useI18n();
  const [retrying, setRetrying] = useState(false);
  return (
    <LockFrame>
      <OnboardingCard
        title={messages.lock.unreadableTitle}
        lead={<p>{messages.lock.unreadableLead}</p>}
        feedbackLines={0}
        actions={
          <HubButton
            variant="primary"
            size="lg"
            state={Boolean(retrying) ? "busy" : "idle"}
            icon={<RefreshCw aria-hidden="true" size={18} />}
            onClick={() => {
              setRetrying(true);
              refreshAppLockStatus();
              window.setTimeout(() => setRetrying(false), 1200);
            }}
          >
            {messages.common.retry}
          </HubButton>
        }
      />
    </LockFrame>
  );
}

/**
 * A look's art that fails to render must never leave the window without a way to unlock it: the
 * screen then draws again on the default stage.
 */
export class LockBoundary extends Component<
  { fallback: ReactNode; children: ReactNode },
  { failed: boolean }
> {
  state = { failed: false };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  render() {
    return this.state.failed ? this.props.fallback : this.props.children;
  }
}

/** A prompt in the lock frame, drawn again on the default stage if the look's art fails. */
function Framed({ children, chooser = false }: { children: ReactNode; chooser?: boolean }) {
  return (
    <LockBoundary fallback={<LockFrame plain chooser={chooser}>{children}</LockFrame>}>
      <LockFrame chooser={chooser}>{children}</LockFrame>
    </LockBoundary>
  );
}

/**
 * What the lock layer shows for a phase; the `open` phase shows nothing. The panic prompt (test
 * round 1, T44) comes before every phase: the shortcut opens it whatever the app or its lock shows,
 * in the same frame, so the look's stage stays as it is.
 */
export function LockScreen({ phase }: { phase: AppLockPhase }) {
  const panic = usePanicOpen();
  if (panic) {
    return (
      <Framed>
        <div data-scope="panic" data-part="root"
          className="hub-has-scope hub-scope-panic hub-has-part hub-part-root"
        >
          <PanicPrompt />
        </div>
      </Framed>
    );
  }
  if (phase === "open") return null;
  if (phase === "unknown") return <LockCover />;
  if (phase === "failed") return <LockUnreadable />;
  return (
    <Framed chooser>
      <div data-scope="lock" data-part="root" data-kind={phase}
        className="hub-has-scope hub-scope-lock hub-has-part hub-part-root"
      >
        <LockPrompt kind={phase} />
      </div>
    </Framed>
  );
}
