// Account backup (P-ACCOUNT-BACKUP) chores while an account is open; renders nothing.
// It keeps the settings documents the backend backs up without the webview: once at start,
// then after each change of their owners (debounced), and hourly for the stored ones no store
// announces. And when an import waits to be finished -- an import a restart cut short, or a file
// added during a restore whose search ended without installing it -- it says so once, with the
// way to Settings, Privacy. While a restore's backup search runs it says nothing: the search
// installs the file chosen during the restore itself (Mac QA 2026-12-04: the prompt read the
// status before that install finished and stayed up after it, asking for a second step the
// restore had already done). It looks again on every account change, and takes the prompt back
// once nothing waits.

import { useEffect } from "react";

import { restoreBackupSearch } from "../../bridge/backend";
import { listenForInvalidations } from "../../bridge/stateEvents";

import { productRouter } from "../../app/router/router";
import { buildSettingsRoute, productLocationState } from "../../app/router/routeDescriptors";
import { notificationLevelsStore } from "../../app/notifications/notificationLevels";
import { notificationPreferencesStore } from "../../app/notifications/notificationPreferences";
import { uiSoundPreferencesStore } from "../../app/sounds/uiSoundPreferences";
import { useI18n } from "../../i18n/I18nProvider";
import { toast, type ToastId } from "../../shared/ui/overlay/toast";
import { appearanceStore } from "../../state/appearance/appearanceStore";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { lockPreferencesStore } from "../lock/lockPreferences";
import { linkPolicyStore } from "../messageBody/linkPolicyStore";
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

  useEffect(() => {
    if (accountId === null) return;
    let timer: number | undefined;
    const persist = () => {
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
    if (accountId === null) return;
    let current = true;
    let shown: ToastId | null = null;
    const take = () => {
      if (shown !== null) toast.dismiss(shown);
      shown = null;
    };
    const look = async () => {
      const status = await loadAccountBackupStatus();
      if (!current) return;
      if (!status.importPending) {
        take();
        return;
      }
      const search = await restoreBackupSearch().catch(() => null);
      if (!current || shown !== null) return;
      if (search !== null && search.kind !== "none" && search.kind !== "ended") return;
      shown = toast.show({
        tone: "info",
        title: text.accountBackupFinishPrompt,
        duration: "persistent",
        dedupeKey: "account-backup-finish-import",
        action: {
          label: text.accountBackupFinishImport,
          onAction() {
            void productRouter.navigate(buildSettingsRoute("privacy"), { state: productLocationState(accountId) });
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
      if (event.full || event.scopes.some((scope) => scope.kind === "account")) check();
    }).then((stop) => {
      if (!current) { stop(); return; }
      unlisten = stop;
    }, () => undefined);
    return () => {
      current = false;
      unlisten?.();
      take();
    };
  }, [accountId, text]);

  return null;
}
