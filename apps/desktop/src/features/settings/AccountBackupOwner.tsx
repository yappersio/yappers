// Account backup (P-ACCOUNT-BACKUP) chores while an account is open; renders nothing.
// It keeps the settings documents the backend backs up without the webview: once at start,
// then after each change of their owners (debounced), and hourly for the stored ones no store
// announces. And when an import waits to be finished -- an import a restart cut short, or a file
// added during a restore whose search ended without installing it -- it says so once, with the
// way to Settings, Privacy. The search owns active restore decisions. Settings can resume
// an install deferred after the copy was installed, including one with incomplete message history.

import { useEffect } from "react";
import { useStore } from "zustand";

import { listenForInvalidations } from "../../bridge/stateEvents";

import { productRouter } from "../../app/router/router";
import { buildSettingsRoute, productLocationState } from "../../app/router/routeDescriptors";
import { notificationLevelsStore } from "../../app/notifications/notificationLevels";
import { notificationPreferencesStore } from "../../app/notifications/notificationPreferences";
import { uiSoundPreferencesStore } from "../../app/sounds/uiSoundPreferences";
import { useI18n } from "../../i18n/I18nProvider";
import { toast, type ToastId } from "../../shared/ui/overlay/toast";
import { appearanceStore } from "../../state/appearance/appearanceStore";
import { canonicalStore, useCanonicalStore } from "../../state/canonical/canonicalStore";
import { lockPreferencesStore } from "../lock/lockPreferences";
import { linkPolicyStore } from "../messageBody/linkPolicyStore";
import { restoreAskStore } from "../restore/restoreAskStore";
import { restoreDisposition, restoreReadGuard, searchOpen } from "../restore/restoreModel";
import { loadAccountBackupStatus, persistBackupPreferences } from "./accountStateExport";

const PERSIST_DEBOUNCE_MS = 5_000;
const PERSIST_INTERVAL_MS = 60 * 60 * 1000;

export function AccountBackupOwner() {
  const { messages, preference } = useI18n();
  const text = messages.settings;
  const accountId = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.accountId
      : null,
  );
  const ownsImport = useStore(restoreAskStore, (state) => {
    if (state.accountId !== accountId || state.status === null) return true;
    if (state.status.kind === "installed") {
      const { key } = state.status;
      return key !== null && restoreDisposition(key) === null;
    }
    return searchOpen(state.status);
  });
  const isCurrentAccount = () => {
    const { loadState } = canonicalStore.getState();
    return loadState.kind === "ready" && loadState.snapshot.account.state === "ready" &&
      loadState.snapshot.account.accountId === accountId;
  };

  useEffect(() => {
    if (accountId === null) return;
    let timer: number | undefined;
    const persist = () => {
      if (!isCurrentAccount()) return;
      // A capture that cannot be read now (a store that failed to save) waits for the next one.
      persistBackupPreferences(accountId, preference).catch(() => {});
    };
    const schedule = () => {
      window.clearTimeout(timer);
      timer = window.setTimeout(persist, PERSIST_DEBOUNCE_MS);
    };
    const stores = [appearanceStore, notificationPreferencesStore, notificationLevelsStore,
      uiSoundPreferencesStore, lockPreferencesStore, linkPolicyStore];
    const unsubscribe = stores.map((store) => store.subscribe(schedule));
    const hourly = window.setInterval(persist, PERSIST_INTERVAL_MS);
    schedule();
    return () => {
      window.clearTimeout(timer);
      window.clearInterval(hourly);
      for (const stop of unsubscribe) stop();
    };
  }, [accountId, preference]);

  useEffect(() => {
    if (accountId === null || ownsImport) return;
    let current = true;
    const reads = restoreReadGuard(() => current && isCurrentAccount());
    let shown: ToastId | null = null;
    const take = () => {
      if (shown !== null) toast.dismiss(shown);
      shown = null;
    };
    const look = async () => {
      const latest = reads.read();
      const status = await loadAccountBackupStatus();
      if (!latest()) return;
      if (!status.importPending) {
        take();
        return;
      }
      if (shown !== null) return;
      shown = toast.show({
        tone: "info",
        title: text.accountBackupFinishPrompt,
        duration: "persistent",
        dedupeKey: "account-backup-finish-import",
        action: {
          label: text.accountBackupFinishImport,
          onAction() {
            if (current && isCurrentAccount()) {
              void productRouter.navigate(buildSettingsRoute("privacy"), { state: productLocationState(accountId) });
            }
          },
        },
      });
    };
    // One look at a time; a change during one is looked at after it.
    let running: Promise<void> | null = null;
    let again = false;
    const check = () => {
      if (running !== null) {
        again = true;
        return;
      }
      running = look().catch(() => {}).finally(() => {
        running = null;
        if (again && current) {
          again = false;
          check();
        }
      });
    };
    check();
    let unlisten: (() => void) | null = null;
    void listenForInvalidations((event) => {
      if (event.accountId !== null && event.accountId !== accountId) return;
      if (event.full || event.scopes.some((scope) => scope.kind === "account")) {
        reads.supersede();
        check();
      }
    }).then((stop) => {
      if (!current) { stop(); return; }
      unlisten = stop;
    }, () => undefined);
    return () => {
      current = false;
      unlisten?.();
      take();
    };
  }, [accountId, ownsImport, text]);

  return null;
}
