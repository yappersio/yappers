import { ConnectionPrivacyStep } from "../connectionPrivacy/ConnectionPrivacyStep";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { MobileModeChoice } from "../groups/MobileModeChoice";
import { chooseOnboardingMode } from "../groups/chatPreferences";
// The onboarding route inside the shell gate's pre-product frame
// (design-system 10.13): "Pick your experience" first on every onboarding
// start, then Entry, create (through the optional password step of test
// round 1, T30) and backup (with its resume after a restart), import,
// pairing and the create session's profile setup. The picker step
// is local UI state; everything else follows the backend's onboarding
// stage. This module also registers P10's pre-product strip and handoff
// host into P2A's slots (the gate imports it before it renders anything).

import { useCallback, useEffect, useRef, useState } from "react";

import { registerHandoff } from "../../app/shell/HandoffSlot";
import { registerPreProductChrome } from "../../app/shell/WindowChromeStrip";
import {
  commandErrorCode,
  confirmAccountBackup,
  createAccount,
  resumeAccountBackup,
  type AppSnapshot,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { canonicalStore, type LoadState } from "../../state/canonical/canonicalStore";
import { BackupFlow } from "./create/BackupFlow";
import { PasswordStep } from "./create/PasswordStep";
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
import { ExperienceStep } from "./ExperienceStep";
import { deriveOnboardingStage, isUninitializedOnboardingStage } from "./model/deriveStage";
import { Onboarding } from "./Onboarding";
import { OnboardingCard } from "./OnboardingCard";
import { PreProductFrame } from "./PreProductFrame";
import { HandoffHost } from "./visual/HandoffHost";

registerPreProductChrome(PreProductFrame);
registerHandoff(HandoffHost);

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
  const copy = messages.onboarding;
  const [experiencePicked, setExperiencePicked] = useState(false);
  const [privacyPicked, setPrivacyPicked] = useState(false);
  const [modePicked, setModePicked] = useState(false);
  /** Create was chosen and the password step is up; the account is made when it is answered. */
  const [passwordStep, setPasswordStep] = useState(false);
  const [entrySubstep, setEntrySubstep] = useState<"entry" | "import">("entry");
  const [backupSession, setBackupSession] = useState<BackupSecretSession | null>(null);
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

  const replaceBackupSession = useCallback((next: BackupSecretSession | null) => {
    clearBackupSession(backupSessionRef.current);
    backupSessionRef.current = next;
    setBackupSession(next);
  }, []);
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
    if (backupSession !== null && !retainsBackupSession(backupSession, state)) {
      requestToken.current += 1;
      replaceBackupSession(null);
    }
  }, [backupSession, replaceBackupSession, state]);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      requestToken.current += 1;
      resumeAttemptAccount.current = null;
      clearBackupSession(backupSessionRef.current);
      backupSessionRef.current = null;
      onProfileSessionActiveChange(false);
    };
  }, [onProfileSessionActiveChange]);

  /** Creates the account, its device keys sealed with `password` (`null`: the OS keystore alone). */
  async function createBackup(password: string | null): Promise<string | null> {
    const token = requestToken.current + 1;
    requestToken.current = token;
    setResumeErrorCode(null);
    replaceBackupSession(null);
    try {
      const response = await createAccount(password ?? undefined);
      return installResponse(response, token, "create");
    } catch (error) {
      return token === requestToken.current ? commandErrorCode(error) : null;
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
        canonicalState.kind === "ready" ? canonicalState.snapshot.account : null;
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

      if (canonicalState.kind === "ready" && canonicalState.snapshot.revision > snapshot.revision) {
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
      return mounted.current && token === requestToken.current ? commandErrorCode(error) : null;
    }
  }

  if (stage.kind === "backup_reveal" && backupSession !== null) {
    return (
      <BackupFlow
        words={backupSession.words}
        verificationPositions={backupSession.verificationPositions}
        onComplete={completeBackup}
      />
    );
  }

  if (stage.kind === "backup_resume") {
    const failure = resumeLoading ? null : resumeErrorCode;
    return (
      <OnboardingCard
        step="backup"
        path="create"
        title={failure !== null ? copy.backupResumeFailed : copy.backupTitle}
        status
        feedback={
          failure !== null ? (
            <HubCallout
              tone="danger"
              title={copy.error(failure)}
              actions={
                <HubButton onClick={() => void resumeBackup(stage.accountId)}>
                  {messages.common.retry}
                </HubButton>
              }
            >
            </HubCallout>
          ) : undefined
        }
        feedbackLines={3}
      >
        {failure !== null ? null : (
          <p data-scope="onboarding" data-part="progress-line" data-type="body"
            className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-progress-line"
          >
            <HubSpinner size={20} />
            {copy.backupOpening}
          </p>
        )}
      </OnboardingCard>
    );
  }

  if (stage.kind === "product" && profileAccountId === stage.accountId) {
    return (
      <ProfileSetup
        accountId={stage.accountId}
        onSnapshot={onSnapshot}
        onSettled={settleProfile}
      />
    );
  }

  if (isUninitializedOnboardingStage(stage)) {
    // Every onboarding start opens on the picker; a pairing session already
    // under way (a restart mid-pairing) is not a start and keeps its state.
    if (!experiencePicked && stage.kind === "entry") {
      return <ExperienceStep onContinue={() => setExperiencePicked(true)} />;
    }
    if (!privacyPicked && stage.kind === "entry") {
      return <ConnectionPrivacyStep onContinue={() => setPrivacyPicked(true)} onBack={() => setExperiencePicked(false)} />;
    }
    if (isMobileRuntime() && !modePicked && stage.kind === "entry") {
      return <MobileModeChoice onContinue={mode => { chooseOnboardingMode(mode); setModePicked(true); }} />;
    }
    if (passwordStep && stage.kind === "entry") {
      return (
        <PasswordStep
          path="create"
          onSubmit={async (password) => {
            const code = await createBackup(password);
            if (code === null) setPasswordStep(false);
            return code;
          }}
          onBack={() => setPasswordStep(false)}
        />
      );
    }
    return (
      <Onboarding
        stage={stage}
        onCreate={() => setPasswordStep(true)}
        onImported={onSnapshot}
        onSelectImport={() => setEntrySubstep("import")}
        onReturnToEntry={() => setEntrySubstep("entry")}
        onReturnToExperience={() => { setExperiencePicked(false); setPrivacyPicked(false); }}
      />
    );
  }

  return null;
}
