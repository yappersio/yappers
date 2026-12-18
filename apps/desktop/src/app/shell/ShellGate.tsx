import { MobileModeChoice } from "../../features/groups/MobileModeChoice";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { adoptOnboardingMode, readChatPreferences, useChatPreferences, setChatMode } from "../../features/groups/chatPreferences";
import { RefreshCw } from "lucide-react";
import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { RouterProvider } from "react-router/dom";

import { commandErrorCode, retryStartupOpen, type AppSnapshot } from "../../bridge/backend";
import { FinalizationStatus } from "../../features/onboarding/FinalizationStatus";
import {
  applyChosenPairingDeviceName,
  clearPairingDeviceName,
} from "../../features/onboarding/pairingDeviceName";
import { toast } from "../../shared/ui/overlay/toast";
import { HandoffCompleteContext } from "./HandoffCompleteContext";
import { PreProductFrame } from "../../features/onboarding/PreProductFrame";
import { HandoffHost, shouldSkipOnboardingHandoff } from "../../features/onboarding/visual/HandoffHost";
import {
  IdentityGlass,
  OnboardingStage,
} from "../../features/onboarding/visual/OnboardingStage";
import {
  deriveOnboardingStage,
  isUninitializedOnboardingStage,
  startsOnboardingJourney,
} from "../../features/onboarding/model/deriveStage";
import { useI18n } from "../../i18n/I18nProvider";
import { ConfirmHost } from "../../shared/ui/overlay/ConfirmHost";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubLoading } from "../../shared/ui/primitive/HubLoading";
import type { LoadState } from "../../state/canonical/canonicalStore";
import { useHomePlace } from "../../state/appearance/spaceArtStore";
import { useDecor } from "../../shared/theme/decorSlots";
import { AppContent } from "../AppStates";
import { useSnapshotCoordinator } from "../bootstrap/SnapshotOwner";
import { activateProductAccount, productRouter } from "../router/router";
import { HandoffSlot, registerHandoff } from "./HandoffSlot";
import { RefusedNavigationOwner } from "./RefusedNavigationOwner";
import { PreProductChrome, WindowChromeStrip, registerPreProductChrome } from "./WindowChromeStrip";

// P10's pre-product strip and handoff fill P2A's slots before the gate renders anything (every
// pre-product frame shows the strip; the onboarding flows themselves load on demand).
registerPreProductChrome(PreProductFrame);
registerHandoff(HandoffHost);

/**
 * The onboarding flows, a chunk only a new or restoring device loads. While it loads (a few ms from
 * the app's own files) the look's stage and its empty identity glass show, as the startup state
 * shows nothing for its first 300 ms.
 */
const OnboardingRoute = lazy(() => import("../../features/onboarding/OnboardingRoute").then((module) => ({
  default: module.OnboardingRoute,
})));

interface ShellGateProps {
  state: LoadState;
  onSnapshot(snapshot: AppSnapshot): boolean;
}

export function ShellGate({
  state,
  onSnapshot,
}: ShellGateProps) {
  const { messages } = useI18n();
  const coordinator = useSnapshotCoordinator();
  // True from the first onboarding stage until its finalization card is confirmed (or skipped).
  // The product gate remounts whenever the account's stage leaves "product" and comes back; it plays
  // the finalization and the handoff only for a journey still open, and an account that reached the
  // product (`settledAccounts`) opens none again (0.0.1 test #117).
  const onboardingJourneyActive = useRef(false);
  const settledAccounts = useRef(new Set<string>());
  const stage = deriveOnboardingStage(state, {
    entrySubstep: "entry",
    backupSessionAccountId: null,
  });
  const settleOnboardingJourney = useCallback((accountId: string) => {
    onboardingJourneyActive.current = false;
    settledAccounts.current.add(accountId);
  }, []);

  useEffect(() => {
    if (state.kind === "ready" && startsOnboardingJourney(stage, settledAccounts.current)) {
      onboardingJourneyActive.current = true;
    }
  }, [stage, state.kind]);

  const pairingActive = useRef(false);
  const applyingDeviceName = useRef(false);
  useEffect(() => {
    if (state.kind !== "ready") return;
    if (isPairingStage(stage)) {
      pairingActive.current = true;
      return;
    }
    if (!pairingActive.current) return;
    if (stage.kind === "entry" || stage.kind === "import") {
      pairingActive.current = false;
      clearPairingDeviceName();
      return;
    }
    if (
      stage.kind !== "profile_required" &&
      stage.kind !== "product" &&
      stage.kind !== "backup_resume" &&
      stage.kind !== "backup_reveal"
    ) return;
    if (applyingDeviceName.current) return;
    pairingActive.current = false;
    applyingDeviceName.current = true;
    void applyChosenPairingDeviceName()
      .then((snapshot) => {
        if (snapshot !== null) onSnapshot(snapshot);
      })
      .catch((error: unknown) => {
        toast.show({
          tone: "danger",
          title: messages.onboarding.error(commandErrorCode(error)),
          dedupeKey: "device-name",
        });
      })
      .finally(() => {
        applyingDeviceName.current = false;
      });
  }, [messages, onSnapshot, stage, state]);

  if (
    state.kind === "ready" &&
    (isUninitializedOnboardingStage(stage) ||
      stage.kind === "backup_resume" ||
      stage.kind === "profile_required")
  ) {
    const identityRole =
      stage.kind === "profile_required" ? "profile" : stage.kind;
    return (
      <GateFrame refreshDisabled identityRole={identityRole}>
        <Suspense fallback={<HubLoading size="panel" label={messages.common.loading} />}>
          <OnboardingRoute state={state} onSnapshot={onSnapshot} />
        </Suspense>
      </GateFrame>
    );
  }

  if (stage.kind === "product" && state.kind === "ready") {
    return (
      <ProductRouterGate
        key={stage.accountId}
        accountId={stage.accountId}
        snapshot={state.snapshot}
        playHandoff={onboardingJourneyActive.current}
        onJourneySettled={settleOnboardingJourney}
      />
    );
  }

  return (
    <GateFrame
      refreshDisabled={state.kind !== "ready"}
      identityRole={stage.kind}
    >
      <AppContent
        state={state}
        onboardingStage={stage}
        // A failed open is opened again first; its new failure, if any, is what the snapshot reads.
        onRetry={() =>
          void retryStartupOpen()
            .catch(() => undefined)
            .then(() => coordinator.retryStartup())
        }
        onRefresh={() => coordinator.refresh()}
      />
    </GateFrame>
  );
}

function isPairingStage(stage: ReturnType<typeof deriveOnboardingStage>): boolean {
  return isUninitializedOnboardingStage(stage) && stage.kind !== "entry" && stage.kind !== "import";
}

function ProductRouterGate({
  accountId,
  snapshot,
  playHandoff,
  onJourneySettled,
}: {
  accountId: string;
  snapshot: AppSnapshot;
  playHandoff: boolean;
  onJourneySettled(accountId: string): void;
}) {
  const { messages } = useI18n();
  const World = useDecor("WorldBackdrop");
  const homePlace = useHomePlace();
  const chatPreferences = useChatPreferences(accountId);
  const [activeAccountId, setActiveAccountId] = useState<string | null>(null);
  const skipHandoff = shouldSkipOnboardingHandoff();
  const [handoffComplete, setHandoffComplete] = useState(
    () => !playHandoff || skipHandoff,
  );
  const [finalizationConfirmed, setFinalizationConfirmed] = useState(
    () => !playHandoff || skipHandoff,
  );

  useEffect(() => {
    let current = true;
    setActiveAccountId(null);
    if (isMobileRuntime()) { adoptOnboardingMode(accountId); if(readChatPreferences(accountId).mode===null)return; }
    void activateProductAccount(accountId).then(() => {
      if (current) setActiveAccountId(accountId);
    });
    return () => {
      current = false;
    };
  }, [accountId, chatPreferences.mode === null]);

  // Without a journey to end (a start of an existing account) or with the handoff skipped (which
  // skips the finalization card too), the account has reached the product with this mount.
  useEffect(() => {
    if (!playHandoff || skipHandoff) onJourneySettled(accountId);
  }, []);

  const confirmFinalization = useCallback(() => {
    setFinalizationConfirmed(true);
    onJourneySettled(accountId);
  }, [accountId, onJourneySettled]);

  const completeHandoff = useCallback(() => {
    setHandoffComplete(true);
    window.setTimeout(() => {
      document
        .querySelector<HTMLElement>("[data-route-focus-fallback]")
        ?.focus({ preventScroll: true });
    }, 0);
  }, [onJourneySettled]);

  if (isMobileRuntime() && chatPreferences.mode === null) {
    return <GateFrame refreshDisabled identityRole="chat-mode"><MobileModeChoice onContinue={mode => setChatMode(accountId, mode)} /></GateFrame>;
  }

  if (playHandoff && !finalizationConfirmed) {
    return (
      <GateFrame refreshDisabled identityRole="finalization">
        <FinalizationStatus
          snapshot={snapshot}
          onContinue={confirmFinalization}
          continueDisabled={activeAccountId !== accountId}
        />
      </GateFrame>
    );
  }

  if (activeAccountId !== accountId) {
    return (
      <main className="shell hub-has-scope hub-scope-shell hub-has-part hub-part-activating" data-scope="shell" data-part="activating">
        <World place={homePlace} route="home" handleRef={() => undefined} />
        <WindowChromeStrip />
        <section className="content" aria-live="polite">
          <HubLoading
            size="screen"
            label={messages.common.loading}
            step={messages.accounts.status.preparing}
          />
        </section>
      </main>
    );
  }

  return (
    <HandoffCompleteContext.Provider value={handoffComplete}>
      <RouterProvider router={productRouter} />
      <RefusedNavigationOwner accountId={accountId} />
      {!handoffComplete && <HandoffSlot onComplete={completeHandoff} />}
    </HandoffCompleteContext.Provider>
  );
}

/**
 * The frame of every screen before the product shell: onboarding, the startup states and the
 * finalization card. It has no Utility Layer yet, so it hosts the one confirmation queue itself
 * (Clear words, Back with words typed and Remove photo ask from here); the product shell's own
 * host takes over once the router mounts, and the two are never mounted together.
 */
export function GateFrame({
  children,
  refreshDisabled = false,
  identityRole,
}: {
  children: ReactNode;
  refreshDisabled?: boolean;
  identityRole: string;
}) {
  const { messages } = useI18n();
  const coordinator = useSnapshotCoordinator();
  return (
    <OnboardingStage role={identityRole}>
      <main className="shell onboarding-shell-frame">
        {/* Refresh shows only where it can act; never a permanently disabled icon. */}
        <PreProductChrome
          actions={
            refreshDisabled ? undefined : (
              <HubIconButton
                size="sm"
                label={messages.app.refreshStatus}
                icon={<RefreshCw aria-hidden="true" size={18} />}
                onClick={() => void coordinator.refresh()}
              />
            )
          }
        />
        <section className="content" aria-live="polite">
          <IdentityGlass role={identityRole}>{children}</IdentityGlass>
        </section>
      </main>
      <ConfirmHost />
    </OnboardingStage>
  );
}
