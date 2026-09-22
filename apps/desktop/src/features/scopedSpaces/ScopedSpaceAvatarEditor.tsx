import { ImagePlus, Trash2 } from "lucide-react";
import { useState } from "react";

import type { ScopedSpaceAvatarSummary } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";

import { ScopedSpaceAvatar } from "./ScopedSpaceAvatar";
import {
  clearScopedSpaceAvatarAction,
  encodeScopedSpaceAvatar,
  setScopedSpaceAvatarAction,
} from "./scopedAvatarActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** The owner's Space avatar controls (ADR 0055 plan slice S7b2c, brief item 4, owner decision 22): a preview plus set-from-file and clear. Set/clear always re-run through the Space list's own generation-guarded fetch (`scopedAvatarActions.ts`), so the preview only ever shows what the backend confirmed. */
export function ScopedSpaceAvatarEditor({
  spaceId,
  spaceName,
  avatar,
}: {
  spaceId: string;
  spaceName: string;
  avatar: ScopedSpaceAvatarSummary | null;
}) {
  const { messages } = useI18n();
  const [pending, setPending] = useState(false);
  const [confirmingRemove, setConfirmingRemove] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);

  async function chooseAvatar(file: File | undefined) {
    if (file === undefined || pending) return;
    setConfirmingRemove(false);
    const encoding = encodeScopedSpaceAvatar(new Uint8Array(await file.arrayBuffer()), file.type);
    if (encoding.kind !== "valid") {
      setErrorCode(
        encoding.reason === "too_large"
          ? "scoped_avatar_too_large"
          : encoding.reason === "type"
            ? "scoped_avatar_invalid_type"
            : "scoped_avatar_empty",
      );
      return;
    }
    setPending(true);
    setErrorCode(null);
    const result = await setScopedSpaceAvatarAction(scopedSpaceQueryStore, spaceId, encoding.avatarBase64);
    setPending(false);
    if (!result.ok) setErrorCode(result.errorCode);
  }

  async function removeAvatar() {
    if (pending) return;
    if (!confirmingRemove) {
      setConfirmingRemove(true);
      setErrorCode(null);
      return;
    }
    setPending(true);
    setErrorCode(null);
    const result = await clearScopedSpaceAvatarAction(scopedSpaceQueryStore, spaceId);
    setPending(false);
    setConfirmingRemove(false);
    if (!result.ok) setErrorCode(result.errorCode);
  }

  return (
    <div className="scoped-space-avatar-editor">
      <ScopedSpaceAvatar spaceId={spaceId} name={spaceName} avatar={avatar} size="large" />
      <div className="scoped-space-avatar-actions">
        <label className="scoped-space-avatar-choose" aria-disabled={pending}>
          <ImagePlus aria-hidden="true" size={14} />
          {messages.scopedSpaces.setAvatar}
          <input
            type="file"
            accept="image/png,image/jpeg"
            disabled={pending}
            onChange={(event) => {
              const file = event.currentTarget.files?.[0];
              event.currentTarget.value = "";
              void chooseAvatar(file);
            }}
          />
        </label>
        {avatar !== null && (
          <HubButton
            type="button"
            variant="quiet"
            size="compact"
            busy={pending}
            onClick={() => void removeAvatar()}
          >
            <Trash2 aria-hidden="true" size={14} />
            {confirmingRemove
              ? messages.scopedSpaces.confirmRemoveAvatar
              : messages.scopedSpaces.removeAvatar}
          </HubButton>
        )}
      </div>
      {errorCode !== null && (
        <p className="scoped-space-avatar-error" role="alert">
          {messages.scopedSpaces.errorMessage(errorCode)}
        </p>
      )}
    </div>
  );
}
