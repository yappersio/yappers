import { Check, RotateCcw } from "lucide-react";
import { RecoveryWordsRow } from "./RecoveryWordsRow";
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
import { HubCopyField } from "../../shared/ui/primitive/HubCopyField";
import { HubField, HubFieldGroup } from "../../shared/ui/primitive/HubField";
import { HubTermTip } from "../../shared/ui/primitive/HubInfoTip";
import { HubTextArea } from "../../shared/ui/primitive/HubTextArea";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { useNetworkOffline } from "../../state/canonical/useNetworkOffline";
import {
  analyzeProfileDraft,
  MAX_DISPLAY_NAME_BYTES,
  MAX_PROFILE_STATUS_GRAPHEMES,
  MAX_PROFILE_TEXT_BYTES,
} from "../onboarding/create/profileDraft";
import { profileBannerChange, profileBannerImage, profileBannerPick } from "../profile/profileBanner";
import { ProfilePhotoEditor, type ProfilePhotoOutcome } from "../profile/ProfilePhotoEditor";
import { ProfileSummary } from "../profile/ProfileSummary";
import {
  avatarChangeOf,
  photoChangeBlock,
  planProfilePhotoSave,
  type ProfilePhotoChange,
} from "../profile/profilePhoto";
import { SettingsGroup, SettingsPage, SettingsResult, SettingsRow, SettingsSaveBar } from "./SettingsPage";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { MobileProfileFields, MobileProfileHeader } from "../../mobile/MobileProfileHeader";

/** The refusals a field shows as its own error; the save's result line then says nothing more. */
const FIELD_ERROR_CODES: ReadonlySet<string> = new Set([
  "invalid_display_name",
  "display_name_too_long",
  "profile_text_too_long",
  "invalid_profile_status",
  "profile_status_too_long",
]);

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
  const mobile = isMobileRuntime();
  const FieldsGroup = mobile ? MobileProfileFields : SettingsGroup;
  const copy = messages.onboarding;
  const offline = useNetworkOffline();
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const currentRevision = profile?.revision ?? 0;
  const [baseRevision, setBaseRevision] = useState(currentRevision);
  const [displayName, setDisplayName] = useState(profile?.displayName ?? "");
  const [about, setAbout] = useState(profile?.about ?? "");
  const [status, setStatus] = useState(profile?.status ?? "");
  const [statusDraft, setStatusDraft] = useState(profile?.status ?? "");
  const [banner, setBanner] = useState<string | null>(profile?.banner ?? null);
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
  const dirty =
    draftAnalysis.displayName !== (profile?.displayName ?? "") ||
    draftAnalysis.about !== (profile?.about ?? "") ||
    draftAnalysis.status !== (profile?.status ?? "") ||
    profileBannerChange(profile?.banner, banner).kind !== "keep";
  const canSave = dirty && !stale && draftAnalysis.canSubmit && !statusSelectionPending;
  const statusIsCustom =
    draftAnalysis.status.length > 0 &&
    !copy.profileStatusTemplates.some(
      (template) => template === draftAnalysis.status,
    );
  const fieldErrorCode =
    result?.tone === "error" && result.code !== null
      ? result.code
      : draftAnalysis.errorCode;
  const displayNameError =
    fieldErrorCode === "invalid_display_name" ||
    fieldErrorCode === "display_name_too_long"
      ? copy.error(fieldErrorCode)
      : null;
  const aboutError =
    fieldErrorCode === "profile_text_too_long"
      ? copy.error(fieldErrorCode)
      : null;
  const statusError =
    statusSelectionPending
      ? copy.error("profile_status_uncommitted")
      : fieldErrorCode === "invalid_profile_status" ||
          fieldErrorCode === "profile_status_too_long"
        ? copy.error(fieldErrorCode)
        : null;
  const statusCount = copy.profileStatusCount(
    draftAnalysis.statusGraphemes,
    MAX_PROFILE_STATUS_GRAPHEMES,
  );
  const statusHelp = !statusIsCustom
    ? messages.settings.statusNotPresence
    : statusSelectionPending
      ? `${statusCount} \u00b7 ${copy.profileStatusChooseCustom}`
      : statusCount;

  useEffect(() => {
    setBaseRevision(currentRevision);
    setDisplayName(profile?.displayName ?? "");
    setAbout(profile?.about ?? "");
    setStatus(profile?.status ?? "");
    setStatusDraft(profile?.status ?? "");
    setBanner(profile?.banner ?? null);
    setResult(null);
  }, [accountId]);

  function pickBanner(picked: string) {
    setBanner(profileBannerPick(profile?.banner, picked, accountId, look));
  }

  function resetDraft() {
    setBaseRevision(currentRevision);
    setDisplayName(profile?.displayName ?? "");
    setAbout(profile?.about ?? "");
    setStatus(profile?.status ?? "");
    setStatusDraft(profile?.status ?? "");
    setBanner(profile?.banner ?? null);
    setResult(null);
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    // A refused draft already shows its field's error; Save is disabled for it.
    if (busy || !canSave) return;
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
      // The save bar shows it as a toast (#23).
      setResult({
        tone: "success",
        message: offline ? `${messages.settings.profileSaved} ${messages.settings.profileSavedOffline}` : messages.settings.profileSaved,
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
    if (plan.kind === "refuse") return { ok: false, message: copy.error(plan.code) };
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

  const photoEditor = <ProfilePhotoEditor
    accountId={accountId} name={displayName.trim() || messages.common.unknownPeer}
    hasPhoto={profile?.hasAvatar === true} blockedReason={stale ? messages.photos.profileChangedElsewhere : null}
    offline={offline} hint={messages.photos.profileHint} onChange={changePhoto} compact={mobile}
  />;
  return (
    <SettingsPage
      titleId="settings-profile-title"
      title={messages.settings.profileTitle}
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
            {mobile ? <MobileProfileHeader accountId={accountId}
              name={displayName.trim() || messages.common.unknownPeer} banner={banner} label={messages.profile.editProfile}
              about={about} status={statusDraft} aboutLabel={messages.people.aboutLabel}>
              {photoEditor}
            </MobileProfileHeader> : <section data-scope="person-card" data-part="root"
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
                backupBuddies={false}
              />
            </section>}
          </div>
          <FieldsGroup>
            <HubFieldGroup>
              {!mobile && photoEditor}
              <HubField
                layout="row"
                label={messages.profile.displayName}
                description={copy.displayNameHelp}
                error={displayNameError}
                counter={copy.displayNameCount(
                  draftAnalysis.displayNameBytes,
                  MAX_DISPLAY_NAME_BYTES,
                )}
              >
                <HubTextField
                  autoComplete="name"
                  value={displayName}
                  placeholder={copy.displayNamePlaceholder}
                  maxLength={MAX_DISPLAY_NAME_BYTES}
                  onChange={(event) => {
                    setDisplayName(event.target.value);
                    setResult(null);
                  }}
                />
              </HubField>
              <HubField
                layout="row"
                label={messages.profile.about}
                error={aboutError}
                counter={copy.displayNameCount(draftAnalysis.aboutBytes, MAX_PROFILE_TEXT_BYTES)}
              >
                <HubTextArea
                  value={about}
                  placeholder={copy.aboutPlaceholder}
                  rowsMin={3}
                  maxLength={MAX_PROFILE_TEXT_BYTES}
                  onChange={(event) => {
                    setAbout(event.target.value);
                    setResult(null);
                  }}
                />
              </HubField>
              <HubField layout="row" label={messages.profile.status} description={statusHelp} error={statusError}>
                <HubCombobox
                  value={status}
                  placeholder={copy.profileStatusPlaceholder}
                  onDraftChange={(value, reason) => {
                    setStatusDraft(value);
                    if (reason !== "restore") setResult(null);
                  }}
                  onValueChange={(value) => {
                    setStatus(value);
                    setStatusDraft(value);
                    setResult(null);
                  }}
                  options={copy.profileStatusTemplates}
                  triggerLabel={copy.profileStatusOptions}
                  suggestedLabel={copy.profileStatusSuggested}
                  customLabel={copy.profileStatusCustom}
                  clearValueLabel={copy.profileStatusClear}
                  useCustomLabel={copy.profileStatusUseCustom}
                  optionCountLabel={copy.profileStatusOptionCount}
                  aria-invalid={
                    draftAnalysis.errorCode === "invalid_profile_status" ||
                    draftAnalysis.errorCode === "profile_status_too_long"
                  }
                />
              </HubField>
            </HubFieldGroup>
          </FieldsGroup>
        </div>
        <SettingsGroup>
          <SettingsRow wide label={messages.settings.profileAccountId} info={<HubTermTip term="accountId" />}>
            <HubCopyField value={accountId} label={messages.settings.profileAccountId}
              copyLabel={messages.settings.profileAccountIdCopy} copiedLabel={messages.settings.profileAccountIdCopied}
              failedLabel={messages.settings.profileAccountIdCopyFailed} />
          </SettingsRow>
          <RecoveryWordsRow key={accountId} accountId={accountId} />
        </SettingsGroup>
        <SettingsGroup>
          <BackdropPicker key={`${accountId}:${look}`} look={look}
            legend={messages.settings.profileBanner}
            value={profileBannerImage(accountId, banner, look)}
            onValueIntent={pickBanner} onValueChange={pickBanner}
          />
        </SettingsGroup>
        {stale && (
          <SettingsResult tone="warning">
            <span>{messages.settings.profileStale}</span>
            <HubButton type="button" variant="ghost" size="sm" onClick={resetDraft}>
              <RotateCcw aria-hidden="true" size={15} />
              {messages.settings.resetDraft}
            </HubButton>
          </SettingsResult>
        )}
        <SettingsSaveBar
          dirty={dirty}
          canSave={canSave}
          busy={busy}
          label={messages.common.save}
          icon={<Check aria-hidden="true" size={16} />}
          onDiscard={resetDraft}
          feedback={result !== null &&
            !(result.code !== null && FIELD_ERROR_CODES.has(result.code)) ? {
              id: result.code ?? result.tone,
              tone: result.tone,
              message: result.message,
            } : null}
        />
      </form>
    </SettingsPage>
  );
}
