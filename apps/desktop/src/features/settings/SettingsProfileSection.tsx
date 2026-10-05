import { Check, RotateCcw } from "lucide-react";
import { useEffect, useState, type FormEvent } from "react";
import { useStore } from "zustand";

import {
  commandErrorCode,
  updateProfile,
  type AppSnapshot,
  type ProfileSnapshot,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { BackdropPicker } from "../../shared/ui/art/BackdropPicker";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCombobox } from "../../shared/ui/primitive/HubCombobox";
import { HubField, HubFieldGroup } from "../../shared/ui/primitive/HubField";
import { useNetworkOffline } from "../../state/canonical/useNetworkOffline";
import {
  analyzeProfileDraft,
  MAX_PROFILE_STATUS_GRAPHEMES,
} from "../onboarding/create/profileDraft";
import { profileBannerChange, profileBannerPickerValue } from "../profile/profileBanner";
import { ProfilePhotoEditor, type ProfilePhotoOutcome } from "../profile/ProfilePhotoEditor";
import { ProfileSummary } from "../profile/ProfileSummary";
import {
  avatarChangeOf,
  photoChangeBlock,
  planProfilePhotoSave,
  type ProfilePhotoChange,
} from "../profile/profilePhoto";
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
  const offline = useNetworkOffline();
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const currentRevision = profile?.revision ?? 0;
  const [baseRevision, setBaseRevision] = useState(currentRevision);
  const [displayName, setDisplayName] = useState(profile?.displayName ?? "");
  const [about, setAbout] = useState(profile?.about ?? "");
  const [status, setStatus] = useState(profile?.status ?? "");
  const [statusDraft, setStatusDraft] = useState(profile?.status ?? "");
  const [banner, setBanner] = useState(profileBannerPickerValue(profile?.banner));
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
    setBanner(profileBannerPickerValue(profile?.banner));
    setResult(null);
  }, [accountId]);

  function resetDraft() {
    setBaseRevision(currentRevision);
    setDisplayName(profile?.displayName ?? "");
    setAbout(profile?.about ?? "");
    setStatus(profile?.status ?? "");
    setStatusDraft(profile?.status ?? "");
    setBanner(profileBannerPickerValue(profile?.banner));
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
        { kind: "keep" },
        profileBannerChange(profile?.banner, banner),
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

  /**
   * Saves the profile photo at once, apart from the form's text (test round 1, T9): the text sent
   * with it is the saved profile's, so a half-typed draft is never published by a photo change.
   * A profile that does not exist yet (onboarding was skipped) is created from the draft, which
   * must then be valid. The state is read again here, when the change is accepted: a save under
   * way or a profile that changed elsewhere refuses it.
   */
  async function changePhoto(change: ProfilePhotoChange): Promise<ProfilePhotoOutcome> {
    const block = photoChangeBlock({ busy, stale });
    if (block !== null) {
      return { ok: false, message: block === "busy" ? messages.photos.profileBusy : messages.photos.profileChangedElsewhere };
    }
    const plan = planProfilePhotoSave(profile, draftAnalysis);
    if (plan.kind === "refuse") return { ok: false, message: messages.onboarding.error(plan.code) };
    setBusy(true);
    try {
      const { displayName: name, about: aboutText, status: statusText } = plan.text;
      const snapshot = await updateProfile(name, aboutText, statusText, avatarChangeOf(change));
      onSnapshot(snapshot);
      if (snapshot.account.state === "ready" && snapshot.account.profile !== null) {
        setBaseRevision(snapshot.account.profile.revision);
      }
      return { ok: true };
    } catch (error) {
      const code = commandErrorCode(error);
      if (code === "profile_refresh_pending") {
        // The photo is saved; only this view has not caught up.
        try {
          await onRefresh();
        } catch {
          return { ok: false, message: messages.photos.saveError(code) };
        }
        return { ok: true };
      }
      return { ok: false, message: messages.photos.saveError(code) };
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
      <form data-scope="settings-profile" data-part="form" onSubmit={submit}
        className="hub-has-scope hub-scope-settings-profile hub-has-part hub-part-form"
      >
        <div data-scope="settings-profile" data-part="layout"
          className="hub-has-scope hub-scope-settings-profile hub-has-part hub-part-layout"
        >
          <div data-scope="settings-profile" data-part="preview" aria-label={messages.profile.editProfile}
            className="hub-has-scope hub-scope-settings-profile hub-has-part hub-part-preview"
          >
            <section data-scope="person-card" data-part="root"
              className="hub-has-scope hub-scope-person-card hub-has-part hub-part-root"
            >
              <ProfileSummary
                scope="person-card"
                accountId={accountId}
                name={displayName.trim() || messages.common.unknownPeer}
                status={statusDraft}
                about={about}
                aboutLabel={messages.people.aboutLabel}
                banner={banner}
              />
            </section>
          </div>
          <SettingsGroup>
            <HubFieldGroup>
              <ProfilePhotoEditor
                accountId={accountId}
                name={displayName.trim() || messages.common.unknownPeer}
                hasPhoto={profile?.hasAvatar === true}
                blockedReason={stale ? messages.photos.profileChangedElsewhere : null}
                offline={offline}
                hint={messages.photos.profileHint}
                onChange={changePhoto}
              />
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
                <p data-scope="settings-profile" data-part="status-count" data-type="caption"
                  className={
                    "hub-has-scope " +
                    "hub-scope-settings-profile " +
                    "hub-has-part " +
                    "hub-part-status-count"
                  }
                >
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
        <SettingsGroup>
          <BackdropPicker key={`${accountId}:${look}`} seed={accountId} look={look}
            legend={messages.settings.profileBanner} value={banner}
            onValueIntent={setBanner} onValueChange={setBanner}
          />
        </SettingsGroup>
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
        <footer data-scope="settings-page" data-part="actions"
          className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-actions"
        >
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
