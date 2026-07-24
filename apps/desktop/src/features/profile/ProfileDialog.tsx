import { Check, LoaderCircle, X } from "lucide-react";
import { useRef, useState, type FormEvent } from "react";

import type { ProfileSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { useModalKeyboard } from "../../shared/hooks/useModalKeyboard";

export function ProfileDialog({
  profile,
  busy,
  error,
  onClose,
  onSubmit,
}: {
  profile: ProfileSnapshot | null;
  busy: boolean;
  error: string | null;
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
    <div
      className="dialog-backdrop"
      role="presentation"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget && !busy) onClose();
      }}
    >
      <section
        ref={dialog}
        className="friend-dialog profile-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="profile-title"
      >
        <div className="dialog-title-row">
          <h2 id="profile-title">{messages.profile.editProfile}</h2>
          <button
            className="icon-button compact-icon-button"
            type="button"
            onClick={onClose}
            aria-label={messages.common.close}
            title={messages.common.close}
            disabled={busy}
          >
            <X aria-hidden="true" size={18} />
          </button>
        </div>
        <form onSubmit={submit}>
          <label className="field">
            <span>{messages.profile.displayName}</span>
            <input
              autoFocus
              autoComplete="name"
              value={displayName}
              onChange={(event) => setDisplayName(event.target.value)}
            />
          </label>
          <label className="field">
            <span>{messages.profile.about}</span>
            <textarea value={about} onChange={(event) => setAbout(event.target.value)} />
          </label>
          <label className="field">
            <span>{messages.profile.status}</span>
            <input value={status} onChange={(event) => setStatus(event.target.value)} />
          </label>
          {error !== null && <p className="form-error">{error}</p>}
          <button
            className="primary-button"
            type="submit"
            disabled={busy || displayName.trim() === ""}
          >
            {busy ? (
              <LoaderCircle className="button-spinner" aria-hidden="true" size={17} />
            ) : (
              <Check aria-hidden="true" size={17} />
            )}
            {messages.common.save}
          </button>
        </form>
      </section>
    </div>
  );
}
