import { ConnectionPrivacyStep } from "../connectionPrivacy/ConnectionPrivacyStep";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { MobileModeChoice } from "../groups/MobileModeChoice";
import { chooseOnboardingMode } from "../groups/chatPreferences";
import type { ChatMode } from "../groups/chatModel";
import { PermissionsStep } from "./PermissionsStep";
import { clearOnboardingProgress, readOnboardingProgress, saveOnboardingProgress } from "./model/onboardingProgress";
// The onboarding route inside the shell gate's pre-product frame
// (design-system 10.13): "Pick your experience" first on every onboarding
// start, then Entry, create (through the optional password step of test
// round 1, T30) and backup (with its resume after a restart), import,
// pairing, and the profile setup every ready account without a display name
// goes through, however it arrived (decision, 2026-10-22). The steps before
// Entry (the picker, the connection, a phone's chat mode and permissions)
// are local UI state, kept across a restart shortly after their last answer
// (`onboardingProgress`); everything else follows the backend's onboarding
// stage.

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
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { currentSlot } from "../../shared/storage/scopedStorage";
import { canonicalStore, type LoadState } from "../../state/canonical/canonicalStore";
import { accountLabel, leaveAddedAccount } from "../accounts/accountActions";
import { loadAccounts, useAccounts } from "../accounts/accountsStore";
import { addedAccountReturn } from "./model/addedAccountReturn";
import { BackupFlow } from "./create/BackupFlow";
import { PasswordStep } from "./create/PasswordStep";
import { ProfileSetup } from "./create/ProfileSetup";
import {
  backupCompletionSettled,
  canInstallBackupSession,
  clearBackupSession,
  retainsBackupSession,
  takeBackupSession,
  type BackupSecretSession,
} from "./create/backupSession";
import { ExperienceStep } from "./ExperienceStep";
import { deriveOnboardingStage, isUninitializedOnboardingStage } from "./model/deriveStage";
import { Onboarding } from "./Onboarding";
import { OnboardingCard } from "./OnboardingCard";

type ReadyLoadState = Extract<LoadState, { kind: "ready" }>;

export function OnboardingRoute({
  state,
  onSnapshot,
}: {
  state: ReadyLoadState;
  onSnapshot(snapshot: AppSnapshot): boolean;
}) {
  const { locale, messages } = useI18n();
  const copy = messages.onboarding;
  const accounts = useAccounts();
  const accountText = messages.accounts;
  useEffect(() => {
    void loadAccounts();
  }, []);
  const returnSlot = currentSlot();
  const returnEntry = returnSlot === null
    ? null
    : addedAccountReturn(accounts.entries ?? [], returnSlot);
  const returnLabel = returnEntry === null ? null : accountLabel(returnEntry, accountText);
  // A restart in the middle (a phone's permission changed in Settings) resumes where it was.
  const [resumed] = useState(() => {
    const progress = readOnboardingProgress();
    if (progress.mode !== null) chooseOnboardingMode(progress.mode);
    return progress;
  });
  const [experiencePicked, setExperiencePicked] = useState(resumed.experience);
  const [privacyPicked, setPrivacyPicked] = useState(resumed.privacy);
  const [pickedMode, setPickedMode] = useState<ChatMode | null>(resumed.mode);
  const [permissionsAnswered, setPermissionsAnswered] = useState(resumed.permissions);
  /** Create was chosen and the password step is up; the account is made when it is answered. */
  const [passwordStep, setPasswordStep] = useState(false);
  const [entrySubstep, setEntrySubstep] = useState<"entry" | "import">("entry");
  const [backupSession, setBackupSession] = useState<BackupSecretSession | null>(null);
  const [resumeLoading, setResumeLoading] = useState(false);
  const [resumeErrorCode, setResumeErrorCode] = useState<string | null>(null);
  const backupSessionRef = useRef<BackupSecretSession | null>(null);
  const requestToken = useRef(0);
  const mounted = useRef(true);
  const resumeAttemptAccount = useRef<string | null>(null);
  const stage = deriveOnboardingStage(state, {
    entrySubstep,
    backupSessionAccountId: backupSession?.accountId ?? null,
  });
  const uninitialized = isUninitializedOnboardingStage(stage);
  useEffect(() => {
    if (!uninitialized) {
      clearOnboardingProgress();
      return;
    }
    saveOnboardingProgress({
      experience: experiencePicked,
      privacy: privacyPicked,
      mode: pickedMode,
      permissions: permissionsAnswered,
    });
  }, [uninitialized, experiencePicked, privacyPicked, pickedMode, permissionsAnswered]);

  const replaceBackupSession = useCallback((next: BackupSecretSession | null) => {
    clearBackupSession(backupSessionRef.current);
    backupSessionRef.current = next;
    setBackupSession(next);
  }, []);
  const installResponse = useCallback(
    (response: Awaited<ReturnType<typeof createAccount>>, token: number) => {
      const result = takeBackupSession(response);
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
        const code = installResponse(response, token);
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
    };
  }, []);

  /** Creates the account, its device keys sealed with `password` (`null`: the OS keystore alone). */
  async function createBackup(password: string | null): Promise<string | null> {
    const token = requestToken.current + 1;
    requestToken.current = token;
    setResumeErrorCode(null);
    replaceBackupSession(null);
    try {
      const response = await createAccount(password ?? undefined);
      return installResponse(response, token);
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
    const token = requestToken.current + 1;
    requestToken.current = token;
    try {
      const snapshot = await confirmAccountBackup(verificationWords);
      if (!mounted.current || token !== requestToken.current) {
        replaceBackupSession(null);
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
        return null;
      }

      if (canonicalState.kind === "ready" && canonicalState.snapshot.revision > snapshot.revision) {
        replaceBackupSession(null);
        return null;
      }
      return "backup_not_pending";
    } catch (error) {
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

  if (stage.kind === "profile_required") {
    return <ProfileSetup accountId={stage.accountId} onSnapshot={onSnapshot} />;
  }

  if (isUninitializedOnboardingStage(stage)) {
    // Every onboarding start opens on the picker; a pairing session already
    // under way (a restart mid-pairing) is not a start and keeps its state,
    // nor is a restart shortly after a step was answered.
    if (!experiencePicked && stage.kind === "entry") {
      return (
        <ExperienceStep
          onContinue={() => setExperiencePicked(true)}
          back={returnEntry === null || returnLabel === null ? undefined : {
            label: accountText.onboarding.back(returnLabel),
            onBack: () => {
              const slot = currentSlot();
              if (slot !== null) void leaveAddedAccount(slot, returnEntry.slot, returnLabel, locale);
            },
          }}
        />
      );
    }
    if (!privacyPicked && stage.kind === "entry") {
      return <ConnectionPrivacyStep onContinue={() => setPrivacyPicked(true)} onBack={() => setExperiencePicked(false)} />;
    }
    if (isMobileRuntime() && pickedMode === null && stage.kind === "entry") {
      return <MobileModeChoice onContinue={mode => { chooseOnboardingMode(mode); setPickedMode(mode); }} />;
    }
    if (isMobileRuntime() && !permissionsAnswered && stage.kind === "entry") {
      return <PermissionsStep onContinue={() => setPermissionsAnswered(true)} onBack={() => setPickedMode(null)} />;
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
