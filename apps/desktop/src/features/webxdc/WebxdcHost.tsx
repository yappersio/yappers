// The mini app host for one account (note 33, S4): the runner pane, App info and Add app, and the
// exits the UI sees. Locking the app or the app's chat removes the running view at once (not a
// hide: Start is needed again after unlock), and so does a phone app going to the background
// (the host has already hidden and closed its native view); an account swap clears everything of
// the last account (the host has closed its view before the swap). Mounted once in the account's
// shell.

import { useEffect } from "react";

import { listenWebxdcDraft } from "../../bridge/webxdcBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { chatLockHiddenFor, chatLockStore } from "../chatLock/chatLockStore";
import { panicStore } from "../deadhand/panicStore";
import { appLockCovers, appLockStore } from "../lock/appLockStore";
import { WebxdcAddDialog } from "./WebxdcAddDialog";
import { WebxdcLinkAddDialog } from "./WebxdcLinkAddDialog";
import { WebxdcGateHost } from "./WebxdcGateHost";
import { WebxdcInfoDialog } from "./WebxdcInfoDialog";
import { MobileYappBubbles } from "./MobileYappBubbles";
import { WebxdcRunnerPane } from "./WebxdcRunnerPane";
import { clearWebxdcDrafts, receiveWebxdcDraft } from "./webxdcDraft";
import { closeWebxdcRunner } from "./webxdcRunner";
import { activateWebxdcAccount, startWebxdcUpdateSync, useWebxdcStore, webxdcChatLockKey, webxdcStore } from "./webxdcStore";
import { startYappThemeSync } from "./webxdcTheme";

function closeCoveredSessions(all: boolean) {
  const { runner, minimized } = webxdcStore.getState();
  const hidden = (chat: Parameters<typeof webxdcChatLockKey>[0]) =>
    all || chatLockHiddenFor(chatLockStore.getState(), webxdcChatLockKey(chat));
  const kept = minimized.filter((app) => !hidden(app.chat));
  if (kept.length !== minimized.length) webxdcStore.setState({ minimized: kept });
  if (runner && hidden(runner.chat)) void closeWebxdcRunner();
}

export function WebxdcHost({ accountId, profileName }: { accountId: string; profileName: string | null }) {
  const { messages } = useI18n();
  const selfName = profileName !== null && profileName.trim().length > 0 ? profileName : messages.messages.authorYou;
  const runner = useWebxdcStore((state) => state.runner);
  const minimized = useWebxdcStore((state) => state.minimized);

  // The look themed Yapps use (`webxdcTheme.ts`), kept current while the account's shell runs.
  useEffect(() => startYappThemeSync(), []);
  // A Yapp update (authored here or synced from another device) moves its card's summary.
  useEffect(() => startWebxdcUpdateSync(), []);

  useEffect(() => {
    clearWebxdcDrafts();
    activateWebxdcAccount(accountId);
    return () => activateWebxdcAccount(null);
  }, [accountId]);

  // Standard `sendToChat`: the host stages the draft, this page puts it in the
  // conversation's composer. One listener for the account's whole shell.
  useEffect(() => {
    let stop: (() => void) | undefined;
    let live = true;
    void listenWebxdcDraft(receiveWebxdcDraft)
      .then((unlisten) => {
        if (live) stop = unlisten;
        else unlisten();
      })
      .catch(() => undefined);
    return () => {
      live = false;
      stop?.();
    };
  }, []);

  useEffect(() => {
    const closeIfLocked = () => {
      closeCoveredSessions(appLockCovers(appLockStore.getState()) || panicStore.getState().open);
    };
    const stopApp = appLockStore.subscribe(closeIfLocked);
    const stopChat = chatLockStore.subscribe(closeIfLocked);
    const stopRunner = webxdcStore.subscribe(closeIfLocked);
    const stopPanic = panicStore.subscribe(closeIfLocked);
    return () => {
      stopApp();
      stopChat();
      stopRunner();
      stopPanic();
    };
  }, []);

  useEffect(() => {
    if (!isMobileRuntime()) return undefined;
    const closeIfHidden = () => {
      if (document.visibilityState === "hidden") closeCoveredSessions(true);
    };
    document.addEventListener("visibilitychange", closeIfHidden);
    return () => document.removeEventListener("visibilitychange", closeIfHidden);
  }, []);

  // Stable sibling keys keep the native view, playback and bridge listeners alive on minimize.
  const sessions = runner ? [...minimized, runner] : minimized;
  return (
    <>
      {sessions.map((app) => (
        <WebxdcRunnerPane key={app.instance.instance} runner={app} accountId={accountId}
          minimized={app !== runner} senderName={app.instance.createdBy === accountId ? selfName : app.senderName} />
      ))}
      {isMobileRuntime() && <MobileYappBubbles runners={minimized} covered={runner !== null} />}
      <WebxdcGateHost />
      <WebxdcInfoDialog accountId={accountId} selfName={selfName} />
      <WebxdcAddDialog />
      <WebxdcLinkAddDialog />
    </>
  );
}
