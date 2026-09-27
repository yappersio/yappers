import { Check, RotateCcw } from "lucide-react";
import { useEffect, useState, type FormEvent } from "react";

import {
  commandErrorCode,
  updateProfile,
  type AppSnapshot,
  type ProfileSnapshot,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCombobox } from "../../shared/ui/primitive/HubCombobox";
import { HubField, HubFieldGroup } from "../../shared/ui/primitive/HubField";
import {
  analyzeProfileDraft,
  MAX_PROFILE_STATUS_GRAPHEMES,
} from "../onboarding/create/profileDraft";
import { SettingsGroup, SettingsPage, SettingsResult } from "./SettingsPage";

export function SettingsProfileSection({
  accountId,
  profile,
  onSnapshot,
  onRefresh,
}: {
  accountId: string;
  profile: ProfileSnapshot | null;
  onSnapshot(snapshot: AppSnapshot): void;
  onRefresh(): Promise<void>;
}) {
  const { messages } = useI18n();
  const currentRevision = profile?.revision ?? 0;
  const [baseRevision, setBaseRevision] = useState(currentRevision);
  const [displayName, setDisplayName] = useState(profile?.displayName ?? "");
  const [about, setAbout] = useState(profile?.about ?? "");
  const [status, setStatus] = useState(profile?.status ?? "");
  const [statusDraft, setStatusDraft] = useState(profile?.status ?? "");
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{
    tone: "success" | "warning" | "error";
    message: string;
    code: string | null;
  } | null>(null);
  const stale = currentRevision !== baseRevision;
  const analysis = analyzeProfileDraft(displayName, about, status);
  const draftAnalysis = analyzeProfileDraft(displayName, about, statusDraft);
  const statusSelectionPending = draftAnalysis.status !== analysis.status;
  const statusIsCustom =
    draftAnalysis.status.length > 0 &&
    !messages.onboarding.profileStatusTemplates.some(
      (template) => template === draftAnalysis.status,
    );
  const fieldErrorCode =
    result?.tone === "error" && result.code !== null
      ? result.code
      : draftAnalysis.errorCode;
  const displayNameError =
    fieldErrorCode === "invalid_display_name" ||
    fieldErrorCode === "display_name_too_long"
      ? messages.onboarding.error(fieldErrorCode)
      : null;
  const aboutError =
    fieldErrorCode === "profile_text_too_long"
      ? messages.onboarding.error(fieldErrorCode)
      : null;
  const statusError =
    statusSelectionPending
      ? messages.onboarding.error("profile_status_uncommitted")
      : fieldErrorCode === "invalid_profile_status" ||
          fieldErrorCode === "profile_status_too_long"
        ? messages.onboarding.error(fieldErrorCode)
        : null;

  useEffect(() => {
    setBaseRevision(currentRevision);
    setDisplayName(profile?.displayName ?? "");
    setAbout(profile?.about ?? "");
    setStatus(profile?.status ?? "");
    setStatusDraft(profile?.status ?? "");
    setResult(null);
  }, [accountId]);

  function resetDraft() {
    setBaseRevision(currentRevision);
    setDisplayName(profile?.displayName ?? "");
    setAbout(profile?.about ?? "");
    setStatus(profile?.status ?? "");
    setStatusDraft(profile?.status ?? "");
    setResult(null);
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (busy || stale) return;
    if (!draftAnalysis.canSubmit || statusSelectionPending) {
      setResult({
        tone: "error",
        message: messages.onboarding.error(
          statusSelectionPending
            ? "profile_status_uncommitted"
            : (draftAnalysis.errorCode ?? "invalid_display_name"),
        ),
        code: null,
      });
      return;
    }
    setBusy(true);
    setResult(null);
    try {
      const snapshot = await updateProfile(
        analysis.displayName,
        analysis.about,
        analysis.status,
      );
      onSnapshot(snapshot);
      setBaseRevision(
        snapshot.account.state === "ready"
          ? snapshot.account.profile?.revision ?? currentRevision
          : currentRevision,
      );
      setResult({
        tone: "success",
        message: messages.settings.profileSaved,
        code: null,
      });
    } catch (error) {
      const code = commandErrorCode(error);
      if (code === "profile_refresh_pending") {
        try {
          await onRefresh();
          setResult({
            tone: "warning",
            message: messages.settings.profileRefreshPending,
            code,
          });
        } catch {
          setResult({
            tone: "warning",
            message: messages.settings.profileRefreshFailed,
            code,
          });
        }
      } else {
        setResult({
          tone: "error",
          message:
            code === "invalid_display_name" ||
            code === "display_name_too_long" ||
            code === "profile_text_too_long"
              ? messages.profile.invalid
              : messages.profile.saveFailed(code),
          code,
        });
      }
    } finally {
      setBusy(false);
    }
  }

  return (
    <SettingsPage
      titleId="settings-profile-title"
      scope={messages.settings.scopeAccount}
      title={messages.settings.profileTitle}
      description={messages.settings.profileDescription}
    >
      <form data-scope="settings-profile" data-part="form" onSubmit={submit}>
        <div data-scope="settings-profile" data-part="layout">
          <div data-scope="settings-profile" data-part="preview" aria-label={messages.profile.editProfile}>
            <HubAvatar
              seed={accountId}
              name={displayName.trim() || messages.common.unknownPeer}
              size="2xl"
            />
            <strong data-type="body">{displayName.trim() || messages.common.unknownPeer}</strong>
            <p data-scope="settings-profile" data-part="preview-about" data-type="caption">
              {about.trim() || messages.settings.notSet}
            </p>
            <small data-scope="settings-profile" data-part="preview-status" data-type="caption">
              {statusDraft.trim() || messages.settings.notSet}
            </small>
          </div>
          <SettingsGroup>
            <HubFieldGroup>
              <HubField label={messages.profile.displayName} error={displayNameError}>
                <input
                  autoComplete="name"
                  value={displayName}
                  onChange={(event) => setDisplayName(event.target.value)}
                />
              </HubField>
              <HubField label={messages.profile.about} error={aboutError}>
                <textarea value={about} onChange={(event) => setAbout(event.target.value)} />
              </HubField>
              <HubField
                label={messages.profile.status}
                hint={messages.settings.statusNotPresence}
                error={statusError}
              >
                <HubCombobox
                  value={status}
                  onDraftChange={(value, reason) => {
                    setStatusDraft(value);
                    if (reason !== "restore") setResult(null);
                  }}
                  onValueChange={(value) => {
                    setStatus(value);
                    setStatusDraft(value);
                    setResult(null);
                  }}
                  options={messages.onboarding.profileStatusTemplates}
                  triggerLabel={messages.onboarding.profileStatusOptions}
                  suggestedLabel={messages.onboarding.profileStatusSuggested}
                  customLabel={messages.onboarding.profileStatusCustom}
                  clearValueLabel={messages.onboarding.profileStatusClear}
                  useCustomLabel={messages.onboarding.profileStatusUseCustom}
                  optionCountLabel={messages.onboarding.profileStatusOptionCount}
                  aria-invalid={
                    draftAnalysis.errorCode === "invalid_profile_status" ||
                    draftAnalysis.errorCode === "profile_status_too_long"
                  }
                />
              </HubField>
              {statusIsCustom && (
                <p data-scope="settings-profile" data-part="status-count" data-type="caption">
                  {messages.onboarding.profileStatusCount(
                    draftAnalysis.statusGraphemes,
                    MAX_PROFILE_STATUS_GRAPHEMES,
                  )}
                  {statusSelectionPending &&
                    ` · ${messages.onboarding.profileStatusChooseCustom}`}
                </p>
              )}
            </HubFieldGroup>
          </SettingsGroup>
        </div>
        {stale && (
          <SettingsResult tone="warning">
            <span>{messages.settings.profileStale}</span>
            <HubButton type="button" variant="quiet" size="compact" onClick={resetDraft}>
              <RotateCcw aria-hidden="true" size={15} />
              {messages.settings.resetDraft}
            </HubButton>
          </SettingsResult>
        )}
        {result !== null && (
          <SettingsResult tone={result.tone}>
            <span>{result.message}</span>
            {result.code !== null && <code>{messages.feedback.diagnosticCode(result.code)}</code>}
          </SettingsResult>
        )}
        <footer data-scope="settings-page" data-part="actions">
          <HubButton
            type="submit"
            variant="primary"
            busy={busy}
            disabled={stale || !draftAnalysis.canSubmit || statusSelectionPending}
            icon={<Check aria-hidden="true" size={16} />}
          >
            {messages.common.save}
          </HubButton>
        </footer>
      </form>
    </SettingsPage>
  );
}
