import { Check, RotateCcw } from "lucide-react";
import { BusyIcon } from "../../shared/ui/icons/HubIcons";
import { useEffect, useState, type FormEvent } from "react";

import {
  commandErrorCode,
  updateProfile,
  type AppSnapshot,
  type ProfileSnapshot,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField, HubFieldGroup } from "../../shared/ui/primitive/HubField";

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
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{
    tone: "success" | "warning" | "error";
    message: string;
    code: string | null;
  } | null>(null);
  const stale = currentRevision !== baseRevision;

  useEffect(() => {
    setBaseRevision(currentRevision);
    setDisplayName(profile?.displayName ?? "");
    setAbout(profile?.about ?? "");
    setStatus(profile?.status ?? "");
    setResult(null);
  }, [accountId]);

  function resetDraft() {
    setBaseRevision(currentRevision);
    setDisplayName(profile?.displayName ?? "");
    setAbout(profile?.about ?? "");
    setStatus(profile?.status ?? "");
    setResult(null);
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (busy || stale || displayName.trim() === "") return;
    setBusy(true);
    setResult(null);
    try {
      const snapshot = await updateProfile(displayName, about, status);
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
              : messages.profile.saveFailed,
          code,
        });
      }
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="settings-section" aria-labelledby="settings-profile-title">
      <header>
        <span className="settings-scope">{messages.settings.scopeAccount}</span>
        <h2 id="settings-profile-title">{messages.settings.profileTitle}</h2>
        <p>{messages.settings.profileDescription}</p>
      </header>
      <form className="settings-profile-form" onSubmit={submit}>
        <div className="settings-profile-preview" aria-label={messages.profile.editProfile}>
          <span aria-hidden="true">
            {(displayName.trim()[0] ?? "?").toLocaleUpperCase()}
          </span>
          <strong>{displayName.trim() || messages.common.unknownPeer}</strong>
          <p>{about.trim() || messages.settings.notSet}</p>
          <small>{status.trim() || messages.settings.notSet}</small>
        </div>
        <div>
          <HubFieldGroup>
            <HubField label={messages.profile.displayName}>
              <input
                autoComplete="name"
                value={displayName}
                onChange={(event) => setDisplayName(event.target.value)}
              />
            </HubField>
            <HubField label={messages.profile.about}>
              <textarea
                value={about}
                onChange={(event) => setAbout(event.target.value)}
              />
            </HubField>
            <HubField
              label={messages.profile.status}
              hint={messages.settings.statusNotPresence}
            >
              <input
                value={status}
                onChange={(event) => setStatus(event.target.value)}
              />
            </HubField>
          </HubFieldGroup>
          {stale && (
            <div className="settings-result settings-result-warning" role="alert">
              <span>{messages.settings.profileStale}</span>
              <HubButton
                type="button"
                variant="quiet"
                size="compact"
                onClick={resetDraft}
              >
                <RotateCcw aria-hidden="true" size={15} />
                {messages.settings.resetDraft}
              </HubButton>
            </div>
          )}
          {result !== null && (
            <div
              className={`settings-result settings-result-${result.tone}`}
              role={result.tone === "success" ? "status" : "alert"}
            >
              <span>{result.message}</span>
              {result.code !== null && (
                <code>{messages.feedback.diagnosticCode(result.code)}</code>
              )}
            </div>
          )}
          <HubButton
            type="submit"
            variant="primary"
            busy={busy}
            disabled={stale || displayName.trim() === ""}
          >
            {busy ? (
              <BusyIcon className="button-spinner" aria-hidden="true" size={17} />
            ) : (
              <Check aria-hidden="true" size={17} />
            )}
            {messages.common.save}
          </HubButton>
        </div>
      </form>
    </section>
  );
}
