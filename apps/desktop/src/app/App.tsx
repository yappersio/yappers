import { useCallback, useEffect, useRef, useState } from "react";

import {
  commandErrorCode,
  confirmAccountBackup,
  resumeAccountBackup,
  type AppSnapshot,
  type AccountBackupResponse,
} from "../bridge/backend";
import { retainsAccountSecret } from "../features/recovery/secretLifecycle";
import { useCanonicalStore } from "../state/canonical/canonicalStore";
import { ShellGate } from "./shell/ShellGate";

export function App() {
  const state = useCanonicalStore((store) => store.loadState);
  const acceptSnapshot = useCanonicalStore((store) => store.acceptSnapshot);
  const [backupWords, setBackupWords] = useState<string | null>(null);
  const [backupSessionAccountId, setBackupSessionAccountId] = useState<
    string | null
  >(null);
  const [backupResumeError, setBackupResumeError] = useState<string | null>(null);
  const [backupResumeLoading, setBackupResumeLoading] = useState(false);
  const backupResumeAccount = useRef<string | null>(null);
  const backupRequestToken = useRef(0);

  function accountCreated(response: AccountBackupResponse) {
    backupRequestToken.current += 1;
    acceptSnapshot(response.snapshot);
    setBackupResumeError(null);
    setBackupSessionAccountId(
      response.snapshot.account.state === "uninitialized"
        ? null
        : response.snapshot.account.accountId,
    );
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
      setBackupSessionAccountId(accountId);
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

  useEffect(() => {
    if (
      backupWords !== null &&
      !retainsAccountSecret(
        backupSessionAccountId,
        pendingBackupAccount,
      )
    ) {
      backupRequestToken.current += 1;
      setBackupWords(null);
      setBackupResumeError(null);
      backupResumeAccount.current = null;
      setBackupSessionAccountId(null);
    }
  }, [backupSessionAccountId, backupWords, pendingBackupAccount]);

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
    setBackupSessionAccountId(null);
    setBackupResumeError(null);
    backupResumeAccount.current = null;
  }

  return (
    <ShellGate
      state={state}
      backupWords={backupWords}
      backupSessionAccountId={backupSessionAccountId}
      backupResumeLoading={backupResumeLoading}
      backupResumeError={backupResumeError}
      onRetryBackup={(accountId) => void resumeBackup(accountId)}
      onCompleteBackup={completeBackup}
      onCreated={accountCreated}
      onImported={acceptSnapshot}
    />
  );
}
