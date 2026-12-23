import { useI18n } from "../i18n/I18nProvider";
import { toast } from "../shared/ui/overlay/toast";
import { ConfirmHost } from "../shared/ui/overlay/ConfirmHost";
import { ErrorState } from "./AppStates";
import { useLateSettingsReads } from "./startup/lateSettingsReads";
import { LockFrame } from "../features/lock/LockScreen";
import { unlockController } from "../features/lock/lockRuntime";
import {
  loadConnectionPrivacy,
  takePrivacyReadNotice,
  useConnectionPrivacy,
} from "../features/connectionPrivacy/connectionPrivacyStore";
import { useEffect, useLayoutEffect } from "react";

import {
  REVEAL_KIT_BOUND_MS,
  documentWindowColor,
  kitsOrBound,
  paintWindowBackground,
  revealWindow,
} from "../bridge/windowChromeBridge";
import { DeadhandOwner } from "../features/deadhand/DeadhandOwner";
import { linkPreviewsStore } from "../features/messageBody/linkPreviewsSettingsStore";
import { AccountBackupOwner } from "../features/settings/AccountBackupOwner";
import { AppLockOwner } from "../features/lock/AppLockOwner";
import { useAppLockCovers } from "../features/lock/appLockStore";
import { startAppIconSync } from "../shared/theme/appIconSync";
import { appliedAppearanceStore } from "../shared/theme/applyAppearance";
import { whenAppQuiet } from "../shared/ui/portal/appQuiet";
import { dragHasFiles } from "../shared/ui/composite/composerDropModel";
import { loadPackKits } from "../shared/theme/packRegistry";
import { useCanonicalStore } from "../state/canonical/canonicalStore";
import { ShellGate } from "./shell/ShellGate";
import { OpenIntentGateOwner } from "./open-intents/OpenIntentOwners";
import { NativeOpenIntentOwner } from "./open-intents/nativeOpenIntents";
import { StartupStoreNoticeOwner } from "./startup/StartupStoreNoticeOwner";
import { ToastHost } from "../shared/ui/overlay/ToastHost";
import { isMobileRuntime } from "../shared/platform/mobileRuntime";
import { UpdateOwner } from "../features/updates/UpdateOwner";
import { ReportOwner } from "../features/reporting/ReportOwner";
import { ForwardOwner } from "../features/forward/ForwardOwner";
import { SalvageOwner } from "../features/recovery/SalvageFlow";

/**
 * The window is created hidden (decision D1b, design-system 2.4 step
 * 5) and shown once the chosen experience is on screen, painted in the
 * look's window colour. First the active experience's kits load (the pack's
 * layout and decor replace the default before anyone sees it), waited for at
 * most `REVEAL_KIT_BOUND_MS`, so a slow or failed kit never holds the window.
 * Then the swapped frame commits and is presented: a visible document waits
 * two animation frames; a hidden one -- WebView2 may report the hidden
 * window so, and runs no animation frames then -- reveals on the next
 * macrotask (a `MessageChannel`, which hidden pages do not throttle as they
 * do timers). Either way it runs once. A Rust watchdog shows the window
 * anyway after 1500 ms.
 */
function useRevealWindow() {
  useLayoutEffect(() => {
    if (isMobileRuntime()) return;
    let done = false;
    let cancelPresent: () => void = () => undefined;
    const reveal = () => {
      if (done) return;
      done = true;
      void revealWindow(documentWindowColor(document));
    };
    const present = () => {
      if (done) return;
      if (document.visibilityState === "visible") {
        let second = 0;
        const first = requestAnimationFrame(() => {
          second = requestAnimationFrame(reveal);
        });
        cancelPresent = () => {
          cancelAnimationFrame(first);
          cancelAnimationFrame(second);
        };
        return;
      }
      const channel = new MessageChannel();
      channel.port1.onmessage = reveal;
      channel.port2.postMessage(null);
      cancelPresent = () => channel.port1.close();
    };
    const kits = loadPackKits(appliedAppearanceStore.getState().effective.experience);
    void kitsOrBound(kits, REVEAL_KIT_BOUND_MS).then(present);
    return () => {
      done = true;
      cancelPresent();
    };
  }, []);
}

/** Every applied look change repaints the native window, so resize and maximise gaps match it. */
/** The first icon sync runs in the layout phase, before the reveal effect schedules a show. */
function useAppIcon() {
  useLayoutEffect(() => startAppIconSync(), []);
}

function useWindowBackground() {
  useEffect(() => {
    if (isMobileRuntime()) return;
    let painted = "";
    let pending = false;
    let disposed = false;
    const paint = () => {
      pending = false;
      if (disposed) return;
      const color = documentWindowColor(document);
      const key = `${color.red},${color.green},${color.blue}`;
      if (key === painted) return;
      painted = key;
      void paintWindowBackground(color);
    };
    const unsubscribe = appliedAppearanceStore.subscribe(() => {
      // Reading the computed window colour forces style. An experience switch
      // changes every token and already runs on a capture budget, so wait for
      // it to settle and paint the native chrome from the final document once.
      if (pending) return;
      pending = true;
      void whenAppQuiet().then(paint);
    });
    return () => {
      disposed = true;
      unsubscribe();
    };
  }, []);
}

export function App() {
  const { messages } = useI18n();
  const { settings: privacy } = useConnectionPrivacy();
  useEffect(() => {
    if (takePrivacyReadNotice()) {
      toast.show({ tone: "warning", title: messages.connectionPrivacy.readFailed });
    }
  }, [privacy, messages]);
  const state = useCanonicalStore((store) => store.loadState);
  const acceptSnapshot = useCanonicalStore((store) => store.acceptSnapshot);
  const locked = useAppLockCovers();
  useEffect(() => { void loadConnectionPrivacy(); }, []);
  useLateSettingsReads(state.kind === "ready" && state.snapshot.account.state === "ready"
    ? state.snapshot.account.accountId : null);
  useEffect(() => { void linkPreviewsStore.getState().load(); }, []);
  // The main window leaves Tauri's native file drop off so HTML5 drops reach the page. A file
  // dropped where no composer takes it (a locked chat, a read-only channel, the lock screen)
  // must still not become a navigation; a real file input keeps its own drop.
  useEffect(() => {
    const guard = (event: DragEvent) => {
      if (event.dataTransfer === null || !dragHasFiles(event.dataTransfer)) return;
      if (event.target instanceof HTMLInputElement && event.target.type === "file") return;
      event.preventDefault();
    };
    window.addEventListener("dragover", guard);
    window.addEventListener("drop", guard);
    return () => {
      window.removeEventListener("dragover", guard);
      window.removeEventListener("drop", guard);
    };
  }, []);
  useAppIcon();
  useRevealWindow();
  useWindowBackground();

  // Nothing of the app mounts before the app lock is known and, at a start with an app password,
  // before it is entered; a lock while running hides the mounted app (test round 1, T30). The
  // open intents are the exception: they render nothing, and a link that arrives meanwhile is
  // held by the gate until the app is unlocked.
  return (
    <>
      <OpenIntentGateOwner state={state} locked={locked} />
      <NativeOpenIntentOwner />
      <DeadhandOwner />
      <AppLockOwner unreadable={
        <>
          <LockFrame><ErrorState code="store_corrupt" onRetry={() => unlockController.clearProblem()} /></LockFrame>
          <ConfirmHost />
          <ToastHost />
        </>
      }>
        <StartupStoreNoticeOwner />
        <AccountBackupOwner />
        <ReportOwner />
        <ForwardOwner />
        <SalvageOwner />
        <ShellGate state={state} onSnapshot={acceptSnapshot} />
        <ToastHost />
        <UpdateOwner ready={state.kind === "ready"} />
      </AppLockOwner>
    </>
  );
}
