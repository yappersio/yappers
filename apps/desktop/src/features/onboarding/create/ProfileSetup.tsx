import { CircleUserRound } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

import {
  commandErrorCode,
  updateProfile,
  type AppSnapshot,
} from "../../../bridge/backend";
import { useI18n } from "../../../i18n/I18nProvider";
import { HubCombobox } from "../../../shared/ui/primitive/HubCombobox";
import { HubField } from "../../../shared/ui/primitive/HubField";
import { canonicalStore } from "../../../state/canonical/canonicalStore";
import {
  analyzeProfileDraft,
  MAX_PROFILE_STATUS_GRAPHEMES,
} from "./profileDraft";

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
  const [displayName, setDisplayName] = useState("");
  const [about, setAbout] = useState("");
  const [status, setStatus] = useState("");
  const [pending, setPending] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const requestToken = useRef(0);
  const mounted = useRef(true);
  const analysis = useMemo(
    () => analyzeProfileDraft(displayName, about, status),
    [about, displayName, status],
  );
  const statusIsCustom =
    analysis.status.length > 0 &&
    !messages.onboarding.profileStatusTemplates.some(
      (template) => template === analysis.status,
    );
  const visibleErrorCode =
    errorCode ??
    (status.length > 0 &&
    (analysis.errorCode === "invalid_profile_status" ||
      analysis.errorCode === "profile_status_too_long")
      ? analysis.errorCode
      : null);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      requestToken.current += 1;
    };
  }, []);

  async function save(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!analysis.canSubmit) {
      setErrorCode(analysis.errorCode);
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
        canonical.snapshot.account.profile?.displayName ===
          analysis.displayName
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

  return (
    <form className="profile-setup" onSubmit={save} noValidate>
      <CircleUserRound aria-hidden="true" size={32} />
      <h1>{messages.onboarding.profileSetupTitle}</h1>
      <p className="security-note">
        {messages.onboarding.profileSetupOptional}
      </p>
      <div className="identity-preview" aria-live="polite">
        <strong>
          {displayName.trim() || messages.onboarding.profilePreviewName}
        </strong>
        {status.trim() && <span>{status.trim()}</span>}
        {about.trim() && <p>{about.trim()}</p>}
      </div>
      <HubField
        className="field"
        label={messages.onboarding.displayName}
      >
        <input
          value={displayName}
          onChange={(event) => {
            setDisplayName(event.target.value);
            setErrorCode(null);
          }}
          disabled={pending}
          maxLength={128}
          autoComplete="name"
          autoFocus
          aria-required="true"
          aria-invalid={visibleErrorCode === "invalid_display_name"}
          aria-describedby={
            visibleErrorCode === "invalid_display_name"
              ? "profile-form-error"
              : undefined
          }
        />
      </HubField>
      <HubField className="field" label={messages.onboarding.about}>
        <input
          value={about}
          onChange={(event) => {
            setAbout(event.target.value);
            setErrorCode(null);
          }}
          disabled={pending}
          maxLength={2048}
        />
      </HubField>
      <HubField
        className="field"
        label={messages.onboarding.profileStatus}
      >
        <HubCombobox
          value={status}
          onChange={(event) => {
            setStatus(event.target.value);
            setErrorCode(null);
          }}
          onValueChange={(value) => {
            setStatus(value);
            setErrorCode(null);
          }}
          disabled={pending}
          options={messages.onboarding.profileStatusTemplates}
          triggerLabel={messages.onboarding.profileStatusOptions}
          aria-invalid={
            visibleErrorCode === "invalid_profile_status" ||
            visibleErrorCode === "profile_status_too_long"
          }
          aria-describedby={
            statusIsCustom
              ? visibleErrorCode === "invalid_profile_status" ||
                visibleErrorCode === "profile_status_too_long"
                ? "profile-status-count profile-form-error"
                : "profile-status-count"
              : undefined
          }
        />
      </HubField>
      {statusIsCustom && (
        <p id="profile-status-count" className="field-hint">
          {messages.onboarding.profileStatusCount(
            analysis.statusGraphemes,
            MAX_PROFILE_STATUS_GRAPHEMES,
          )}
        </p>
      )}
      <p className="profile-privacy">
        {messages.onboarding.profilePrivacy}
      </p>
      {visibleErrorCode !== null && (
        <p id="profile-form-error" className="form-error">
          {messages.onboarding.error(visibleErrorCode)}
        </p>
      )}
      <div className="profile-actions">
        <button
          className="secondary-button"
          type="button"
          onClick={onSettled}
          disabled={pending}
        >
          {messages.onboarding.skipProfile}
        </button>
        <button
          className="primary-button"
          type="submit"
          disabled={pending}
        >
          {pending
            ? messages.onboarding.savingProfile
            : messages.onboarding.saveProfile}
        </button>
      </div>
    </form>
  );
}
