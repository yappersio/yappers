import { AlertIcon } from "../../shared/ui/icons/HubIcons";
import { useCallback, useEffect, useRef, useState } from "react";

import {
  commandErrorCode,
  confirmAccountBackup,
  createAccount,
  resumeAccountBackup,
  type AppSnapshot,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import {
  canonicalStore,
  type LoadState,
} from "../../state/canonical/canonicalStore";
import { Onboarding } from "./Onboarding";
import { BackupFlow } from "./create/BackupFlow";
import { ProfileSetup } from "./create/ProfileSetup";
import {
  backupCompletionSettled,
  canInstallBackupSession,
  clearBackupSession,
  offersCreateSessionProfile,
  retainsBackupSession,
  takeBackupSession,
  type BackupSecretSession,
} from "./create/backupSession";
import {
  deriveOnboardingStage,
  isUninitializedOnboardingStage,
} from "./model/deriveStage";

type ReadyLoadState = Extract<LoadState, { kind: "ready" }>;

export function OnboardingRoute({
  state,
  onSnapshot,
  onProfileSessionActiveChange,
}: {
  state: ReadyLoadState;
  onSnapshot(snapshot: AppSnapshot): boolean;
  onProfileSessionActiveChange(active: boolean): void;
}) {
  const { messages } = useI18n();
  const [entrySubstep, setEntrySubstep] = useState<"entry" | "import">(
    "entry",
  );
  const [backupSession, setBackupSession] =
    useState<BackupSecretSession | null>(null);
  const [resumeLoading, setResumeLoading] = useState(false);
  const [resumeErrorCode, setResumeErrorCode] = useState<string | null>(null);
  const [profileAccountId, setProfileAccountId] = useState<string | null>(null);
  const backupSessionRef = useRef<BackupSecretSession | null>(null);
  const requestToken = useRef(0);
  const mounted = useRef(true);
  const resumeAttemptAccount = useRef<string | null>(null);
  const stage = deriveOnboardingStage(state, {
    entrySubstep,
    backupSessionAccountId: backupSession?.accountId ?? null,
  });

  const replaceBackupSession = useCallback(
    (next: BackupSecretSession | null) => {
      clearBackupSession(backupSessionRef.current);
      backupSessionRef.current = next;
      setBackupSession(next);
    },
    [],
  );
  const settleProfile = useCallback(() => {
    setProfileAccountId(null);
    onProfileSessionActiveChange(false);
  }, [onProfileSessionActiveChange]);

  const installResponse = useCallback(
    (
      response: Awaited<ReturnType<typeof createAccount>>,
      token: number,
      origin: BackupSecretSession["origin"],
    ) => {
      const result = takeBackupSession(response, origin);
      onSnapshot(response.snapshot);
      if (result.kind === "invalid") {
        return result.code;
      }

      const canonicalState = canonicalStore.getState().loadState;
      if (
        !canInstallBackupSession(
          result.session,
          canonicalState,
          token,
          requestToken.current,
          mounted.current,
        )
      ) {
        clearBackupSession(result.session);
        return null;
      }

      replaceBackupSession(result.session);
      setResumeErrorCode(null);
      return null;
    },
    [onSnapshot, replaceBackupSession],
  );

  const resumeBackup = useCallback(
    async (accountId: string) => {
      const token = requestToken.current + 1;
      requestToken.current = token;
      setResumeLoading(true);
      setResumeErrorCode(null);
      try {
        const response = await resumeAccountBackup();
        const responseAccount = response.snapshot.account;
        if (
          responseAccount.state !== "ready" ||
          responseAccount.accountId !== accountId ||
          !responseAccount.backupPending
        ) {
          response.backupWords = "";
          onSnapshot(response.snapshot);
          if (mounted.current && token === requestToken.current) {
            setResumeErrorCode("backup_response_invalid");
          }
          return;
        }
        const code = installResponse(response, token, "resume");
        if (code !== null && mounted.current && token === requestToken.current) {
          setResumeErrorCode(code);
        }
      } catch (error) {
        if (mounted.current && token === requestToken.current) {
          setResumeErrorCode(commandErrorCode(error));
        }
      } finally {
        if (mounted.current && token === requestToken.current) {
          setResumeLoading(false);
        }
      }
    },
    [installResponse, onSnapshot],
  );

  useEffect(() => {
    if (stage.kind !== "backup_resume") {
      return;
    }
    if (resumeAttemptAccount.current === stage.accountId) {
      return;
    }
    resumeAttemptAccount.current = stage.accountId;
    void resumeBackup(stage.accountId);
  }, [resumeBackup, stage]);

  useEffect(() => {
    if (
      backupSession !== null &&
      !retainsBackupSession(backupSession, state)
    ) {
      requestToken.current += 1;
      replaceBackupSession(null);
    }
  }, [backupSession, replaceBackupSession, state]);

  useEffect(
    () => {
      mounted.current = true;
      return () => {
        mounted.current = false;
        requestToken.current += 1;
        resumeAttemptAccount.current = null;
        clearBackupSession(backupSessionRef.current);
        backupSessionRef.current = null;
        onProfileSessionActiveChange(false);
      };
    },
    [onProfileSessionActiveChange],
  );

  async function createBackup(): Promise<string | null> {
    const token = requestToken.current + 1;
    requestToken.current = token;
    setResumeErrorCode(null);
    replaceBackupSession(null);
    try {
      const response = await createAccount();
      return installResponse(response, token, "create");
    } catch (error) {
      return token === requestToken.current
        ? commandErrorCode(error)
        : null;
    }
  }

  async function completeBackup(
    verificationWords: [string, string, string],
  ): Promise<string | null> {
    const session = backupSessionRef.current;
    if (session === null) {
      return "backup_response_invalid";
    }
    const offerProfile = offersCreateSessionProfile(session);
    if (offerProfile) {
      onProfileSessionActiveChange(true);
    }
    const token = requestToken.current + 1;
    requestToken.current = token;
    try {
      const snapshot = await confirmAccountBackup(verificationWords);
      if (!mounted.current || token !== requestToken.current) {
        replaceBackupSession(null);
        onProfileSessionActiveChange(false);
        return null;
      }
      onSnapshot(snapshot);
      const canonicalState = canonicalStore.getState().loadState;
      const canonicalAccount =
        canonicalState.kind === "ready"
          ? canonicalState.snapshot.account
          : null;
      if (
        backupCompletionSettled(snapshot) &&
        canonicalAccount?.state === "ready" &&
        canonicalAccount.accountId === session.accountId &&
        !canonicalAccount.backupPending
      ) {
        replaceBackupSession(null);
        if (offerProfile) {
          setProfileAccountId(session.accountId);
        } else {
          onProfileSessionActiveChange(false);
        }
        return null;
      }

      if (
        canonicalState.kind === "ready" &&
        canonicalState.snapshot.revision > snapshot.revision
      ) {
        replaceBackupSession(null);
        onProfileSessionActiveChange(false);
        return null;
      }
      onProfileSessionActiveChange(false);
      return "backup_not_pending";
    } catch (error) {
      if (offerProfile) {
        onProfileSessionActiveChange(false);
      }
      return mounted.current && token === requestToken.current
        ? commandErrorCode(error)
        : null;
    }
  }

  if (stage.kind === "backup_reveal" && backupSession !== null) {
    return (
      <div className="workspace onboarding-workspace">
        <BackupFlow
          words={backupSession.words}
          verificationPositions={backupSession.verificationPositions}
          onComplete={completeBackup}
        />
      </div>
    );
  }

  if (stage.kind === "backup_resume") {
    return (
      <div className="status-panel">
        {resumeLoading || resumeErrorCode === null ? (
          <>
            <span className="spinner" aria-hidden="true" />
            <p>{messages.app.backupOpening}</p>
          </>
        ) : (
          <>
            <AlertIcon aria-hidden="true" size={28} />
            <h1>{messages.app.backupOpenFailed}</h1>
            <p>{messages.onboarding.error(resumeErrorCode)}</p>
            <p className="diagnostic-code">
              {messages.app.diagnosticCode(resumeErrorCode)}
            </p>
            <HubButton
              type="button"
              onClick={() => void resumeBackup(stage.accountId)}
            >
              {messages.common.retry}
            </HubButton>
          </>
        )}
      </div>
    );
  }

  if (
    stage.kind === "product" &&
    profileAccountId === stage.accountId
  ) {
    return (
      <ProfileSetup
        accountId={stage.accountId}
        onSnapshot={onSnapshot}
        onSettled={settleProfile}
      />
    );
  }

  if (isUninitializedOnboardingStage(stage)) {
    return (
      <Onboarding
        stage={stage}
        onCreate={createBackup}
        onImported={onSnapshot}
        onSelectImport={() => setEntrySubstep("import")}
        onReturnToEntry={() => setEntrySubstep("entry")}
      />
    );
  }

  return null;
}
