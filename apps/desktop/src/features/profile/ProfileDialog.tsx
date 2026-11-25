import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { useState } from "react";
import { useStore } from "zustand";

import type { ProfileSnapshot } from "../../bridge/backend";
import {
  analyzeProfileDraft,
  MAX_PROFILE_STATUS_GRAPHEMES,
} from "../onboarding/create/profileDraft";
import { useI18n } from "../../i18n/I18nProvider";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { BackdropPicker } from "../../shared/ui/art/BackdropPicker";
import { HubFormDialog, type FormSubmitResult } from "../../shared/ui/overlay/HubFormDialog";
import { HubCombobox } from "../../shared/ui/primitive/HubCombobox";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextArea } from "../../shared/ui/primitive/HubTextArea";
import { useNetworkOffline } from "../../state/canonical/useNetworkOffline";
import { profileBannerImage, profileBannerPick } from "./profileBanner";
import type { ProfilePhotoChange } from "./profilePhoto";
import { ProfilePhotoEditor, type ProfilePhotoOutcome } from "./ProfilePhotoEditor";

/**
 * Edit profile (design-system 10.11, 10.12.2): the photo, display name, about, the status Combobox
 * with templates -- the same draft/commit control as Settings and onboarding (fixing F-04: a
 * custom status could be submitted half-typed, before the combobox committed it) -- and the
 * banner. As in Settings, the photo saves at once (`onChangePhoto`) and the rest with Save.
 */
export function ProfileDialog({
  accountId,
  profile,
  busy,
  error,
  onClose,
  onSubmit,
  onChangePhoto,
}: {
  accountId: string;
  profile: ProfileSnapshot | null;
  busy: boolean;
  error: string | null;
  errorCode: string | null;
  onClose(): void;
  /** `banner` is the draft banner key, `null` for none (`profileBanner.ts`). */
  onSubmit(displayName: string, about: string, status: string, banner: string | null): Promise<void>;
  onChangePhoto(change: ProfilePhotoChange): Promise<ProfilePhotoOutcome>;
}) {
  const { messages } = useI18n();
  const offline = useNetworkOffline();
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const [banner, setBanner] = useState<string | null>(profile?.banner ?? null);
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
    status !== (profile?.status ?? "") ||
    banner !== (profile?.banner ?? null);

  function pickBanner(picked: string) {
    setBanner(profileBannerPick(profile?.banner, picked, accountId, look));
  }

  async function submit(): Promise<FormSubmitResult> {
    if (statusSelectionPending) {
      return { ok: false, message: messages.people.error("profile_status_uncommitted") };
    }
    if (!draftAnalysis.canSubmit) {
      return { ok: false, message: messages.people.error(draftAnalysis.errorCode ?? "profile_update_failed") };
    }
    await onSubmit(analysis.displayName, analysis.about, analysis.status, banner);
    return undefined;
  }

  return (
    <HubFormDialog
      open
      onClose={onClose}
      title={messages.profile.editProfile}
      size="lg"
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
          </div>
        )
      }
    >
      <ProfilePhotoEditor
        accountId={accountId}
        name={displayName.trim() || messages.common.unknownPeer}
        hasPhoto={profile?.hasAvatar === true}
        blockedReason={null}
        offline={offline}
        hint={messages.photos.profileHint}
        onChange={onChangePhoto}
      />
      <HubField label={messages.profile.displayName}>
        <HubTextField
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
        description={messages.profile.statusHint}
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
      <BackdropPicker key={`${accountId}:${look}`} look={look}
        legend={messages.settings.profileBanner} value={profileBannerImage(accountId, banner, look)}
        onValueIntent={pickBanner} onValueChange={pickBanner}
      />
    </HubFormDialog>
  );
}
