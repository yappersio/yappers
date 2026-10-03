import { useState } from "react";

import type { ProfileSnapshot } from "../../bridge/backend";
import {
  analyzeProfileDraft,
  MAX_PROFILE_STATUS_GRAPHEMES,
} from "../onboarding/create/profileDraft";
import { useI18n } from "../../i18n/I18nProvider";
import { HubFormDialog, type FormSubmitResult } from "../../shared/ui/overlay/HubFormDialog";
import { HubCombobox } from "../../shared/ui/primitive/HubCombobox";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextArea } from "../../shared/ui/primitive/HubTextArea";

/**
 * Edit profile (design-system 10.11, 10.12.2): display name, about, and the
 * status Combobox with templates -- the same draft/commit control as
 * Settings and onboarding (fixing F-04: a custom status could be submitted
 * half-typed, before the combobox committed it).
 */
export function ProfileDialog({
  profile,
  busy,
  error,
  errorCode,
  onClose,
  onSubmit,
}: {
  profile: ProfileSnapshot | null;
  busy: boolean;
  error: string | null;
  errorCode: string | null;
  onClose(): void;
  onSubmit(displayName: string, about: string, status: string): Promise<void>;
}) {
  const { messages } = useI18n();
  const [displayName, setDisplayName] = useState(profile?.displayName ?? "");
  const [about, setAbout] = useState(profile?.about ?? "");
  const [status, setStatus] = useState(profile?.status ?? "");
  const [statusDraft, setStatusDraft] = useState(profile?.status ?? "");
  const analysis = analyzeProfileDraft(displayName, about, status);
  const draftAnalysis = analyzeProfileDraft(displayName, about, statusDraft);
  const statusSelectionPending = draftAnalysis.status !== analysis.status;
  const statusIsCustom =
    draftAnalysis.status.length > 0 &&
    !messages.onboarding.profileStatusTemplates.some((template) => template === draftAnalysis.status);
  const statusErrorCode =
    draftAnalysis.errorCode === "invalid_profile_status" || draftAnalysis.errorCode === "profile_status_too_long"
      ? draftAnalysis.errorCode
      : null;
  const dirty =
    displayName !== (profile?.displayName ?? "") ||
    about !== (profile?.about ?? "") ||
    status !== (profile?.status ?? "");

  async function submit(): Promise<FormSubmitResult> {
    if (statusSelectionPending) {
      return { ok: false, message: messages.people.error("profile_status_uncommitted") };
    }
    if (!draftAnalysis.canSubmit) {
      return { ok: false, message: messages.people.error(draftAnalysis.errorCode ?? "profile_update_failed") };
    }
    await onSubmit(analysis.displayName, analysis.about, analysis.status);
    return undefined;
  }

  return (
    <HubFormDialog
      open
      onClose={onClose}
      title={messages.profile.editProfile}
      size="md"
      dirty={dirty}
      busy={busy}
      submitLabel={messages.common.save}
      submitDisabled={!draftAnalysis.canSubmit || statusSelectionPending}
      onSubmit={submit}
      feedback={
        error === null ? null : (
          <div data-scope="dialog" data-part="feedback-notice" role="alert"
            className="hub-has-scope hub-scope-dialog hub-has-part hub-part-feedback-notice"
          >
            <p>{error}</p>
            {errorCode !== null && <code>{messages.feedback.diagnosticCode(errorCode)}</code>}
          </div>
        )
      }
    >
      <HubField label={messages.profile.displayName}>
        <input
          data-hub-initial-focus
          autoComplete="name"
          value={displayName}
          onChange={(event) => setDisplayName(event.target.value)}
        />
      </HubField>
      <HubField label={messages.profile.about}>
        <HubTextArea value={about} onChange={(event) => setAbout(event.target.value)} />
      </HubField>
      <HubField
        label={messages.profile.status}
        hint={messages.profile.statusHint}
        error={statusErrorCode === null ? null : messages.people.error(statusErrorCode)}
        counter={
          statusIsCustom
            ? messages.onboarding.profileStatusCount(draftAnalysis.statusGraphemes, MAX_PROFILE_STATUS_GRAPHEMES)
            : undefined
        }
      >
        <HubCombobox
          value={status}
          onDraftChange={(value) => setStatusDraft(value)}
          onValueChange={(value) => {
            setStatus(value);
            setStatusDraft(value);
          }}
          options={messages.onboarding.profileStatusTemplates}
          triggerLabel={messages.onboarding.profileStatusOptions}
          suggestedLabel={messages.onboarding.profileStatusSuggested}
          customLabel={messages.onboarding.profileStatusCustom}
          clearValueLabel={messages.onboarding.profileStatusClear}
          useCustomLabel={messages.onboarding.profileStatusUseCustom}
          optionCountLabel={messages.onboarding.profileStatusOptionCount}
          aria-invalid={statusErrorCode !== null}
        />
      </HubField>
    </HubFormDialog>
  );
}
