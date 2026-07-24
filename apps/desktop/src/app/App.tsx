import { useCallback, useEffect, useRef, useState } from "react";
import { RefreshCw } from "lucide-react";

import {
  commandErrorCode,
  confirmAccountBackup,
  getAppSnapshot,
  resumeAccountBackup,
  type AppSnapshot,
  type AccountBackupResponse,
} from "../bridge/backend";
import { BackupFlow } from "../features/onboarding/BackupFlow";
import { useI18n } from "../i18n/I18nProvider";
import { useCanonicalStore } from "../state/canonicalStore";
import { listenForStateChanges, needsSnapshot } from "../bridge/stateEvents";
import { AppContent, BackupResumeState } from "./AppStates";
import { ProductShell } from "./ProductShell";

export function App() {
  const { messages } = useI18n();
  const state = useCanonicalStore((store) => store.loadState);
  const acceptSnapshot = useCanonicalStore((store) => store.acceptSnapshot);
  const setLoading = useCanonicalStore((store) => store.setLoading);
  const setError = useCanonicalStore((store) => store.setError);
  const [backupWords, setBackupWords] = useState<string | null>(null);
  const [backupResumeError, setBackupResumeError] = useState<string | null>(null);
  const [backupResumeLoading, setBackupResumeLoading] = useState(false);
  const backupResumeAccount = useRef<string | null>(null);
  const backupRequestToken = useRef(0);

  const refresh = useCallback(async () => {
    if (useCanonicalStore.getState().loadState.kind !== "ready") {
      setLoading();
    }
    try {
      acceptSnapshot(await getAppSnapshot());
    } catch (error) {
      if (useCanonicalStore.getState().loadState.kind === "ready") {
        throw error;
      }
      setError(commandErrorCode(error));
    }
  }, [acceptSnapshot, setError, setLoading]);

  useEffect(() => {
    let disposed = false;
    let stopListening: (() => void) | undefined;

    void listenForStateChanges((eventRevision) => {
      if (!needsSnapshot(useCanonicalStore.getState().revision, eventRevision)) {
        return;
      }
      void getAppSnapshot()
        .then((snapshot) => {
          if (!disposed && snapshot.revision >= eventRevision) {
            acceptSnapshot(snapshot);
          }
        })
        .catch(() => undefined);
    })
      .then((unlisten) => {
        if (disposed) {
          unlisten();
          return;
        }
        stopListening = unlisten;
        void refresh();
      })
      .catch(() => {
        if (!disposed) {
          void refresh();
        }
      });

    return () => {
      disposed = true;
      stopListening?.();
    };
  }, [acceptSnapshot, refresh]);

  function accountCreated(response: AccountBackupResponse) {
    backupRequestToken.current += 1;
    acceptSnapshot(response.snapshot);
    setBackupResumeError(null);
    setBackupWords(response.backupWords);
  }

  const pendingBackupAccount =
    state.kind === "ready" &&
    state.snapshot.account.state !== "uninitialized" &&
    state.snapshot.account.backupPending
      ? state.snapshot.account.accountId
      : null;

  const resumeBackup = useCallback(async (accountId: string) => {
    const requestToken = backupRequestToken.current + 1;
    backupRequestToken.current = requestToken;
    setBackupResumeLoading(true);
    setBackupResumeError(null);
    try {
      const response = await resumeAccountBackup();
      const responseAccount = response.snapshot.account;
      if (
        requestToken !== backupRequestToken.current ||
        responseAccount.state === "uninitialized" ||
        responseAccount.accountId !== accountId ||
        !responseAccount.backupPending
      ) {
        response.backupWords = "";
        return;
      }
      acceptSnapshot(response.snapshot);
      setBackupWords(response.backupWords);
    } catch (error) {
      if (requestToken === backupRequestToken.current) {
        setBackupResumeError(commandErrorCode(error));
      }
    } finally {
      if (requestToken === backupRequestToken.current) {
        setBackupResumeLoading(false);
      }
    }
  }, [acceptSnapshot]);

  useEffect(() => {
    if (
      pendingBackupAccount === null ||
      backupWords !== null ||
      backupResumeAccount.current === pendingBackupAccount
    ) {
      return;
    }
    backupResumeAccount.current = pendingBackupAccount;
    void resumeBackup(pendingBackupAccount);
  }, [backupWords, pendingBackupAccount, resumeBackup]);

  useEffect(
    () => () => {
      backupRequestToken.current += 1;
    },
    [],
  );

  async function completeBackup(verificationWords: string[]) {
    backupRequestToken.current += 1;
    const snapshot = await confirmAccountBackup(verificationWords);
    acceptSnapshot(snapshot);
    setBackupWords(null);
    setBackupResumeError(null);
    backupResumeAccount.current = null;
  }

  const readySnapshot =
    backupWords === null &&
    pendingBackupAccount === null &&
    state.kind === "ready" &&
    state.snapshot.account.state === "ready"
      ? state.snapshot
      : null;

  if (readySnapshot !== null && readySnapshot.account.state === "ready") {
    return (
      <main className="shell product-root">
        <ProductShell
          revision={readySnapshot.revision}
          backend={readySnapshot.backend}
          account={readySnapshot.account}
          onRefresh={refresh}
          onSnapshot={acceptSnapshot}
        />
      </main>
    );
  }

  return (
    <main className="shell">
      <header className="topbar">
        <strong className="brand">{messages.common.appName}</strong>
        <div className="topbar-actions">
          <button
            className="icon-button"
            type="button"
            onClick={() => void refresh()}
            aria-label={messages.app.refreshStatus}
            title={messages.app.refreshStatus}
            disabled={
              state.kind === "loading" || backupWords !== null || pendingBackupAccount !== null
            }
          >
            <RefreshCw aria-hidden="true" size={18} />
          </button>
        </div>
      </header>

      <section className="content" aria-live="polite">
        {backupWords !== null ? (
          <div className="workspace onboarding-workspace">
            <BackupFlow words={backupWords} onComplete={completeBackup} />
          </div>
        ) : pendingBackupAccount !== null ? (
          <BackupResumeState
            loading={backupResumeLoading || backupResumeError === null}
            onRetry={() => void resumeBackup(pendingBackupAccount)}
          />
        ) : (
          <AppContent
            state={state}
            onCreated={accountCreated}
            onImported={acceptSnapshot}
          />
        )}
      </section>
    </main>
  );
}
