// Profile setup (design-system 10.13.6), offered only in the create
// session: a live preview card, Display name with its counter, About, the
// status combobox with its templates, the privacy note, Skip and Save.

import { useEffect, useMemo, useRef, useState, type FormEvent } from "react";

import { commandErrorCode, updateProfile, type AppSnapshot } from "../../../bridge/backend";
import { useI18n } from "../../../i18n/I18nProvider";
import { HubAvatar } from "../../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../../shared/ui/primitive/HubButton";
import { HubCombobox } from "../../../shared/ui/primitive/HubCombobox";
import { HubField } from "../../../shared/ui/primitive/HubField";
import { HubTextField } from "../../../shared/ui/primitive/HubTextField";
import { canonicalStore } from "../../../state/canonical/canonicalStore";
import { OnboardingCard } from "../OnboardingCard";
import { analyzeProfileDraft, MAX_PROFILE_STATUS_GRAPHEMES } from "./profileDraft";

/** The display name field's own limit (the input's `maxLength`). */
const DISPLAY_NAME_MAX = 128;
const ABOUT_MAX = 2048;

export function ProfileSetup({
  accountId,
  onSnapshot,
  onSettled,
}: {
  accountId: string;
  onSnapshot(snapshot: AppSnapshot): boolean;
  onSettled(): void;
}) {
  const { messages } = useI18n();
  const copy = messages.onboarding;
  const [displayName, setDisplayName] = useState("");
  const [about, setAbout] = useState("");
  const [status, setStatus] = useState("");
  const [statusDraft, setStatusDraft] = useState("");
  const [pending, setPending] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const requestToken = useRef(0);
  const mounted = useRef(true);
  const analysis = useMemo(
    () => analyzeProfileDraft(displayName, about, status),
    [about, displayName, status],
  );
  const draftAnalysis = useMemo(
    () => analyzeProfileDraft(displayName, about, statusDraft),
    [about, displayName, statusDraft],
  );
  const statusIsCustom =
    draftAnalysis.status.length > 0 &&
    !copy.profileStatusTemplates.some((template) => template === draftAnalysis.status);
  const statusSelectionPending = draftAnalysis.status !== analysis.status;
  const statusError =
    draftAnalysis.errorCode === "invalid_profile_status" ||
    draftAnalysis.errorCode === "profile_status_too_long";
  const visibleErrorCode =
    errorCode ?? (statusDraft.length > 0 && statusError ? draftAnalysis.errorCode : null);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      requestToken.current += 1;
    };
  }, []);

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (pending) return;
    if (statusError) {
      setErrorCode(draftAnalysis.errorCode);
      return;
    }
    if (statusSelectionPending) {
      setErrorCode("profile_status_uncommitted");
      return;
    }
    if (!analysis.canSubmit) {
      setErrorCode(analysis.errorCode);
      return;
    }

    const token = requestToken.current + 1;
    requestToken.current = token;
    setPending(true);
    setErrorCode(null);
    try {
      const snapshot = await updateProfile(analysis.displayName, analysis.about, analysis.status);
      if (!mounted.current || token !== requestToken.current) {
        return;
      }
      onSnapshot(snapshot);
      const canonical = canonicalStore.getState().loadState;
      if (
        canonical.kind === "ready" &&
        canonical.snapshot.account.state === "ready" &&
        canonical.snapshot.account.accountId === accountId &&
        canonical.snapshot.account.profile?.displayName === analysis.displayName
      ) {
        onSettled();
        return;
      }
      setErrorCode("profile_refresh_pending");
    } catch (error) {
      if (mounted.current && token === requestToken.current) {
        setErrorCode(commandErrorCode(error));
      }
    } finally {
      if (mounted.current && token === requestToken.current) {
        setPending(false);
      }
    }
  }

  const previewName = displayName.trim() || copy.profilePreviewName;
  const statusCount = copy.profileStatusCount(
    draftAnalysis.statusGraphemes,
    MAX_PROFILE_STATUS_GRAPHEMES,
  );
  const statusHint = statusSelectionPending
    ? `${statusCount} \u00b7 ${copy.profileStatusChooseCustom}`
    : statusCount;
  return (
    <OnboardingCard
      step="profile"
      path="create"
      title={copy.profileSetupTitle}
      lead={<p>{copy.profileSetupOptional}</p>}
      onSubmit={(event) => void save(event)}
      feedback={
        visibleErrorCode !== null ? (
          <p data-scope="onboarding" data-part="error" data-type="caption" role="alert">
            {copy.error(visibleErrorCode)}
          </p>
        ) : undefined
      }
      feedbackLines={2}
      actions={
        <>
          <HubButton disabled={pending} onClick={onSettled}>
            {copy.skipProfile}
          </HubButton>
          <HubButton
            type="submit"
            variant="primary"
            size="lg"
            busy={pending}
            disabled={!draftAnalysis.canSubmit || statusSelectionPending}
          >
            {copy.saveProfile}
          </HubButton>
        </>
      }
    >
      <div data-scope="onboarding" data-part="profile-preview" aria-live="polite">
        <HubAvatar seed={accountId} name={previewName} size="lg" standalone={false} />
        <div data-scope="onboarding" data-part="profile-preview-copy">
          <span data-scope="onboarding" data-part="profile-preview-name" data-type="author">
            {previewName}
          </span>
          {statusDraft.trim() ? (
            <span data-scope="onboarding" data-part="profile-preview-status" data-type="caption">
              {statusDraft.trim()}
            </span>
          ) : null}
          {about.trim() ? (
            <span data-scope="onboarding" data-part="profile-preview-about" data-type="caption">
              {about.trim()}
            </span>
          ) : null}
        </div>
      </div>
      <div data-scope="onboarding" data-part="profile-fields">
        <HubField
          label={copy.displayName}
          required
          counter={copy.displayNameCount(displayName.length, DISPLAY_NAME_MAX)}
        >
          <HubTextField
            value={displayName}
            onChange={(event) => {
              setDisplayName(event.target.value);
              setErrorCode(null);
            }}
            disabled={pending}
            maxLength={DISPLAY_NAME_MAX}
            autoComplete="name"
            autoFocus
            aria-invalid={visibleErrorCode === "invalid_display_name" ? true : undefined}
          />
        </HubField>
        <HubField label={copy.about}>
          <HubTextField
            value={about}
            onChange={(event) => {
              setAbout(event.target.value);
              setErrorCode(null);
            }}
            disabled={pending}
            maxLength={ABOUT_MAX}
          />
        </HubField>
        <HubField
          label={copy.profileStatus}
          description={statusIsCustom ? statusHint : undefined}
        >
          <HubCombobox
            value={status}
            onDraftChange={(value, reason) => {
              setStatusDraft(value);
              if (reason !== "restore") setErrorCode(null);
            }}
            onValueChange={(value) => {
              setStatus(value);
              setStatusDraft(value);
              setErrorCode(null);
            }}
            disabled={pending}
            options={copy.profileStatusTemplates}
            triggerLabel={copy.profileStatusOptions}
            suggestedLabel={copy.profileStatusSuggested}
            customLabel={copy.profileStatusCustom}
            clearValueLabel={copy.profileStatusClear}
            useCustomLabel={copy.profileStatusUseCustom}
            optionCountLabel={copy.profileStatusOptionCount}
            aria-invalid={statusDraft.length > 0 && statusError ? true : undefined}
          />
        </HubField>
      </div>
      <p data-scope="onboarding" data-part="note" data-type="caption">
        {copy.profilePrivacy}
      </p>
    </OnboardingCard>
  );
}
