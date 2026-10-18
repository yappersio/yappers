// The profile photo control (test round 1, T9), for Settings > Profile and the optional onboarding
// step: the photo (or initials), Choose or Change photo, Remove, and one status line. A picked
// picture opens the crop dialog (`PhotoCropDialog`); what it prepares goes to the owner's
// `onChange`, which decides what a change means -- Settings saves it at once, onboarding keeps it
// (`deferred`) for the profile it is about to create. Deferred, the control is only the buttons,
// which sit beside the onboarding step's own preview card (where the photo shows), with the status
// spoken rather than shown, so the step keeps its room for the fields. Removing a saved photo asks
// first.

import { ImagePlus, Trash2 } from "lucide-react";
import { useRef, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { PHOTO_ACCEPT, PhotoCropDialog } from "../../shared/ui/photo/PhotoCropDialog";
import type { EncodedPhoto } from "../../shared/ui/photo/photoEncoding";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubFileTrigger } from "../../shared/ui/primitive/HubFileTrigger";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";
import { PROFILE_PHOTO_SPEC, type ProfilePhotoChange } from "./profilePhoto";

/** What the owner did with a change: it worked, or why it did not, in the reader's words. */
export type ProfilePhotoOutcome = { ok: true } | { ok: false; message: string };

interface StatusLine {
  tone: "neutral" | "danger";
  text: string;
}

export function ProfilePhotoEditor({
  accountId,
  name,
  hasPhoto,
  blockedReason = null,
  offline = false,
  deferred = false,
  compact = false,
  hint,
  onChange,
}: {
  accountId: string;
  /** The name the avatar's initials come from. */
  name: string;
  /** Whether there is a photo to remove: the saved one, or the one about to be saved. */
  hasPhoto: boolean;
  /** Why the photo cannot change now (the profile changed elsewhere, a save is running); shown in the status line. */
  blockedReason?: string | null;
  /** This device has no network: the status line says the change reaches others later. */
  offline?: boolean;
  /**
   * The photo is only kept for now, to be saved with a profile that does not exist yet: a change
   * says so, removing needs no question (nothing saved is lost), and no avatar is drawn here.
   */
  deferred?: boolean;
  /** Mobile settings places the one avatar in its header; keep these same photo actions inline. */
  compact?: boolean;
  /** The status line while nothing has happened. */
  hint: string;
  onChange(change: ProfilePhotoChange): Promise<ProfilePhotoOutcome>;
}) {
  const { messages, locale } = useI18n();
  const text = messages.photos;
  const confirm = useConfirm();
  const [file, setFile] = useState<File | null>(null);
  const [cropOpen, setCropOpen] = useState(false);
  const [status, setStatus] = useState<StatusLine | null>(null);
  const removing = useRef(false);
  const blocked = blockedReason !== null;

  function pick(files: FileList) {
    const picked = files[0];
    if (picked === undefined || blocked) return;
    setStatus(null);
    setFile(picked);
    setCropOpen(true);
  }

  // A success is a toast, never a new line under the photo (#23). Onboarding (deferred) saves nothing yet:
  // its "ready" note stays in the hidden live region.
  function succeeded(message: string) {
    setStatus(deferred ? { tone: "neutral", text: message } : null);
    if (!deferred) toast.show({ tone: "positive", title: message, dedupeKey: "profile-photo", owner: "profile" });
  }

  async function apply(photo: EncodedPhoto) {
    const outcome = await onChange({ kind: "set", photo });
    if (outcome.ok) succeeded(deferred ? text.profileReady : text.profileSaved);
    return outcome;
  }

  async function requestRemove() {
    if (removing.current || blocked) return;
    removing.current = true;
    try {
      if (deferred) {
        const outcome = await onChange({ kind: "remove" });
        if (outcome.ok) succeeded(text.profileRemoved);
        else setStatus({ tone: "danger", text: outcome.message });
        return;
      }
      await confirm({
        title: text.profileRemoveTitle,
        description: text.profileRemoveDetail,
        confirmLabel: text.profileRemoveConfirm,
        tone: "danger",
        action: async () => {
          const outcome = await onChange({ kind: "remove" });
          if (!outcome.ok) return outcome;
          succeeded(text.profileRemoved);
          return { ok: true };
        },
      });
    } finally {
      removing.current = false;
    }
  }

  const line: StatusLine =
    blockedReason !== null
      ? { tone: "neutral", text: blockedReason }
      : (status ?? { tone: "neutral", text: offline ? `${hint} ${text.profileOffline}` : hint });

  const actions = (
    <div data-scope="profile-photo" data-part="actions"
      className="hub-has-scope hub-scope-profile-photo hub-has-part hub-part-actions"
    >
      <HubFileTrigger
        label={compact ? (locale === "tr" ? "Değiştir" : "Change") : hasPhoto ? text.change : text.choose}
        icon={<ImagePlus aria-hidden="true" size={14} />}
        size="sm"
        accept={PHOTO_ACCEPT}
        disabled={blocked}
        onFiles={pick}
      />
      {hasPhoto && (
        <HubButton type="button" variant="quiet" size="sm" disabled={blocked} onClick={() => void requestRemove()}>
          <Trash2 aria-hidden="true" size={14} />
          {compact ? (locale === "tr" ? "Kaldır" : "Remove") : text.remove}
        </HubButton>
      )}
    </div>
  );
  const dialog = (
    <PhotoCropDialog
      open={cropOpen}
      file={file}
      title={text.profileCropTitle}
      applyLabel={text.profileUse}
      spec={PROFILE_PHOTO_SPEC}
      onApply={apply}
      onFileChange={setFile}
      onClose={() => setCropOpen(false)}
    />
  );

  if (deferred || compact) {
    return (
      <div data-scope="profile-photo" data-part="root" data-layout="inline" role="group" aria-label={text.profileLabel}
        className="hub-has-scope hub-scope-profile-photo hub-has-part hub-part-root"
      >
        {actions}
        {deferred ? <HubVisuallyHidden>
          <span role={line.tone === "danger" ? "alert" : "status"}>{line.text}</span>
        </HubVisuallyHidden> : (status !== null || blocked || offline) && <p
          className="hub-scope-profile-photo hub-part-message" role={line.tone === "danger" ? "alert" : "status"}>{line.text}</p>}
        {dialog}
      </div>
    );
  }
  return (
    <div data-scope="profile-photo" data-part="root"
      className="hub-has-scope hub-scope-profile-photo hub-has-part hub-part-root"
    >
      <HubAvatar seed={accountId} name={name} size="3xl" />
      <div data-scope="profile-photo" data-part="body"
        className="hub-has-scope hub-scope-profile-photo hub-has-part hub-part-body"
      >
        <b data-scope="profile-photo" data-part="label"
          className="hub-has-scope hub-scope-profile-photo hub-has-part hub-part-label"
        >
          {text.profileLabel}
        </b>
        {actions}
        <p
          data-scope="profile-photo"
          data-part="message"
          data-tone={line.tone === "danger" ? "danger" : undefined}
          role={line.tone === "danger" ? "alert" : "status"}
          className="hub-has-scope hub-scope-profile-photo hub-has-part hub-part-message"
        >
          {line.text}
        </p>
      </div>
      {dialog}
    </div>
  );
}
