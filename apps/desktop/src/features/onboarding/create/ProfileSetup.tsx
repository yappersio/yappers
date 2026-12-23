// Profile setup (design-system 10.13.6), the last onboarding step of every
// ready account without a display name (decision, 2026-10-22: the name is
// required, so there is no Skip): a live preview card, Display name with its
// counter, About, the status combobox with its templates, the privacy note
// and Save, disabled until the name is valid. Each
// field has its placeholder and help; an error that belongs to a field
// replaces that field's help in its reserved line (the field is described by
// it and marked invalid; a failed Save announces it once, politely, and moves
// focus to the field). The privacy
// note is the card's footnote, in its reserved feedback lines, which an
// error of the save itself takes over.

import { useEffect, useMemo, useRef, useState, type FormEvent } from "react";

import { commandErrorCode, updateProfile, type AppSnapshot } from "../../../bridge/backend";
import { useI18n } from "../../../i18n/I18nProvider";
import type { EncodedPhoto } from "../../../shared/ui/photo/photoEncoding";
import { useObjectUrl } from "../../../shared/ui/photo/useObjectUrl";
import { HubAvatar } from "../../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../../shared/ui/primitive/HubButton";
import { HubCombobox } from "../../../shared/ui/primitive/HubCombobox";
import { HubField } from "../../../shared/ui/primitive/HubField";
import { HubTextField } from "../../../shared/ui/primitive/HubTextField";
import { announceMessage } from "../../../shared/ui/primitive/liveAnnouncer";
import { canonicalStore } from "../../../state/canonical/canonicalStore";
import { ProfilePhotoEditor } from "../../profile/ProfilePhotoEditor";
import type { ProfilePhotoChange } from "../../profile/profilePhoto";
import { OnboardingCard } from "../OnboardingCard";
import {
  analyzeProfileDraft,
  MAX_DISPLAY_NAME_BYTES,
  MAX_PROFILE_STATUS_GRAPHEMES,
  MAX_PROFILE_TEXT_BYTES,
} from "./profileDraft";

type ProfileField = "name" | "about" | "status";

/** The field an error code belongs to; the others are errors of the save itself. */
const FIELD_OF_ERROR: Readonly<Record<string, ProfileField>> = {
  invalid_display_name: "name",
  display_name_too_long: "name",
  profile_text_too_long: "about",
  invalid_profile_status: "status",
  profile_status_too_long: "status",
  profile_status_uncommitted: "status",
};

/** The saved snapshot ends the step: once it names the account, onboarding moves on by itself. */
export function ProfileSetup({
  accountId,
  onSnapshot,
}: {
  accountId: string;
  onSnapshot(snapshot: AppSnapshot): boolean;
}) {
  const { messages } = useI18n();
  const copy = messages.onboarding;
  const [displayName, setDisplayName] = useState("");
  const [about, setAbout] = useState("");
  const [status, setStatus] = useState("");
  const [statusDraft, setStatusDraft] = useState("");
  // The optional photo, kept until the profile is saved: there is no profile to save it to yet.
  const [photo, setPhoto] = useState<EncodedPhoto | null>(null);
  const photoBlob = useMemo(
    () => (photo === null ? null : new Blob([photo.bytes], { type: photo.mediaType })),
    [photo],
  );
  const photoUrl = useObjectUrl(photoBlob);
  const [pending, setPending] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const requestToken = useRef(0);
  const mounted = useRef(true);
  const nameField = useRef<HTMLInputElement>(null);
  const aboutField = useRef<HTMLInputElement>(null);
  const statusField = useRef<HTMLInputElement>(null);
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
  // A name or About past its limit says so as it is typed, as an overlong status does.
  const tooLong =
    draftAnalysis.errorCode === "display_name_too_long" ||
    draftAnalysis.errorCode === "profile_text_too_long";
  const visibleErrorCode =
    errorCode ??
    (tooLong || (statusDraft.length > 0 && statusError) ? draftAnalysis.errorCode : null);
  const errorField =
    visibleErrorCode === null ? null : (FIELD_OF_ERROR[visibleErrorCode] ?? null);
  const fieldError = (field: ProfileField) =>
    errorField === field && visibleErrorCode !== null ? copy.error(visibleErrorCode) : null;

  /** Shows a field's error, announces it once and takes the user to that field. */
  function failField(code: string | null) {
    setErrorCode(code);
    if (code === null) return;
    announceMessage(copy.error(code));
    const field = FIELD_OF_ERROR[code];
    const target = field === "name" ? nameField : field === "about" ? aboutField : statusField;
    if (field !== undefined) target.current?.focus();
  }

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
      failField(draftAnalysis.errorCode);
      return;
    }
    if (statusSelectionPending) {
      failField("profile_status_uncommitted");
      return;
    }
    if (!analysis.canSubmit) {
      failField(analysis.errorCode);
      return;
    }

    const token = requestToken.current + 1;
    requestToken.current = token;
    setPending(true);
    setErrorCode(null);
    try {
      const snapshot = await updateProfile(
        analysis.displayName,
        analysis.about,
        analysis.status,
        photo === null ? { kind: "keep" } : { kind: "set", bytes: photo.bytes },
      );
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

  /** The photo is only kept here; it is saved with the profile. */
  async function changePhoto(change: ProfilePhotoChange) {
    setPhoto(change.kind === "set" ? change.photo : null);
    setErrorCode(null);
    return { ok: true } as const;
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
      lead={<p>{copy.profileSetupLead}</p>}
      onSubmit={(event) => void save(event)}
      feedback={
        visibleErrorCode !== null && errorField === null ? (
          <p data-scope="onboarding" data-part="error" data-type="caption" role="alert"
            className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-error"
          >
            {visibleErrorCode.startsWith("profile_avatar_")
              ? messages.photos.saveError(visibleErrorCode)
              : copy.error(visibleErrorCode)}
          </p>
        ) : (
          <p data-scope="onboarding" data-part="note" data-type="caption"
            className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-note"
          >
            {copy.profilePrivacy}
          </p>
        )
      }
      feedbackLines={2}
      actions={
        <HubButton
          type="submit"
          variant="primary"
          size="lg"
          state={Boolean(pending) ? "busy" : "idle"}
          disabled={!draftAnalysis.canSubmit || statusSelectionPending}
        >
          {copy.saveProfile}
        </HubButton>
      }
    >
      <div data-scope="onboarding" data-part="profile-head"
        className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-profile-head"
      >
        <div data-scope="onboarding" data-part="profile-preview" aria-live="polite"
          className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-profile-preview"
        >
          <HubAvatar seed={accountId} name={previewName} size="lg" image={photoUrl} standalone={false} />
          <div data-scope="onboarding" data-part="profile-preview-copy"
            className={
              "hub-has-scope " +
              "hub-scope-onboarding " +
              "hub-has-part " +
              "hub-part-profile-preview-copy"
            }
          >
            <span data-scope="onboarding" data-part="profile-preview-name" data-type="author"
              data-user-text=""
              className={
                "hub-has-scope " +
                "hub-scope-onboarding " +
                "hub-has-part " +
                "hub-part-profile-preview-name"
              }
            >
              {previewName}
            </span>
            {statusDraft.trim() ? (
              <span data-scope="onboarding" data-part="profile-preview-status" data-type="caption"
                data-user-text=""
                className={
                  "hub-has-scope " +
                  "hub-scope-onboarding " +
                  "hub-has-part " +
                  "hub-part-profile-preview-status"
                }
              >
                {statusDraft.trim()}
              </span>
            ) : null}
            {about.trim() ? (
              <span data-scope="onboarding" data-part="profile-preview-about" data-type="caption"
                data-user-text=""
                className={
                  "hub-has-scope " +
                  "hub-scope-onboarding " +
                  "hub-has-part " +
                  "hub-part-profile-preview-about"
                }
              >
                {about.trim()}
              </span>
            ) : null}
          </div>
        </div>
        <ProfilePhotoEditor
          accountId={accountId}
          name={previewName}
          hasPhoto={photo !== null}
          blockedReason={pending ? messages.photos.profileBusy : null}
          deferred
          hint={messages.photos.profileOptionalHint}
          onChange={changePhoto}
        />
      </div>
      <div data-scope="onboarding" data-part="profile-fields"
        className="hub-has-scope hub-scope-onboarding hub-has-part hub-part-profile-fields"
      >
        <HubField
          label={copy.displayName}
          description={
            draftAnalysis.displayName === "" ? copy.displayNameRequired : copy.displayNameHelp
          }
          error={fieldError("name")}
          required
          counter={copy.displayNameCount(draftAnalysis.displayNameBytes, MAX_DISPLAY_NAME_BYTES)}
        >
          <HubTextField
            ref={nameField}
            size="lg"
            value={displayName}
            placeholder={copy.displayNamePlaceholder}
            onChange={(event) => {
              setDisplayName(event.target.value);
              setErrorCode(null);
            }}
            disabled={pending}
            maxLength={MAX_DISPLAY_NAME_BYTES}
            autoComplete="name"
            autoFocus
          />
        </HubField>
        <HubField label={copy.about} description={copy.aboutHelp} error={fieldError("about")}>
          <HubTextField
            ref={aboutField}
            size="lg"
            value={about}
            placeholder={copy.aboutPlaceholder}
            onChange={(event) => {
              setAbout(event.target.value);
              setErrorCode(null);
            }}
            disabled={pending}
            maxLength={MAX_PROFILE_TEXT_BYTES}
          />
        </HubField>
        <HubField
          label={copy.profileStatus}
          description={statusIsCustom ? statusHint : copy.profileStatusHelp}
          error={fieldError("status")}
        >
          <HubCombobox
            ref={statusField}
            value={status}
            placeholder={copy.profileStatusPlaceholder}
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
          />
        </HubField>
      </div>
    </OnboardingCard>
  );
}
