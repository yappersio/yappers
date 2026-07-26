import { Check } from "lucide-react";
import { BusyIcon, CloseIcon } from "../../shared/ui/icons/HubIcons";
import { useRef, useState, type FormEvent } from "react";

import type { ProfileSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { useModalKeyboard } from "../../shared/hooks/useModalKeyboard";
import { GlassSurface } from "../../shared/ui/material/Surfaces";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubField, HubFieldGroup } from "../../shared/ui/primitive/HubField";
import { HubPortal } from "../../shared/ui/primitive/HubPortal";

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
  const dialog = useRef<HTMLElement>(null);
  useModalKeyboard(dialog, onClose, busy);

  function submit(event: FormEvent) {
    event.preventDefault();
    if (displayName.trim() !== "" && !busy) {
      void onSubmit(displayName, about, status);
    }
  }

  return (
    <HubPortal>
      <div
        className="dialog-backdrop"
        role="presentation"
        onMouseDown={(event) => {
          if (event.target === event.currentTarget && !busy) onClose();
        }}
      >
        <GlassSurface
          as="section"
          surfaceRef={dialog}
          material="floating"
          className="friend-dialog profile-dialog"
          role="dialog"
          aria-modal="true"
          aria-labelledby="profile-title"
          tabIndex={-1}
        >
          <div className="dialog-title-row">
            <h2 id="profile-title">{messages.profile.editProfile}</h2>
            <HubIconButton
              size="compact"
              type="button"
              onClick={onClose}
              label={messages.common.close}
              disabled={busy}
            >
              <CloseIcon aria-hidden="true" size={18} />
            </HubIconButton>
          </div>
          <form onSubmit={submit}>
            <HubFieldGroup>
              <HubField label={messages.profile.displayName}>
                <input
                  data-hub-initial-focus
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
              <HubField label={messages.profile.status}>
                <input
                  value={status}
                  onChange={(event) => setStatus(event.target.value)}
                />
              </HubField>
            </HubFieldGroup>
            {error !== null && (
              <div className="form-error" role="alert">
                <p>{error}</p>
                {errorCode !== null && (
                  <code>{messages.feedback.diagnosticCode(errorCode)}</code>
                )}
              </div>
            )}
            <HubButton
              variant="primary"
              type="submit"
              busy={busy}
              disabled={displayName.trim() === ""}
            >
              {busy ? (
                <BusyIcon className="button-spinner" aria-hidden="true" size={17} />
              ) : (
                <Check aria-hidden="true" size={17} />
              )}
              {messages.common.save}
            </HubButton>
          </form>
        </GlassSurface>
      </div>
    </HubPortal>
  );
}
