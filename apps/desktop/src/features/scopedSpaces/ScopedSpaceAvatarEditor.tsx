import { ImagePlus, Trash2 } from "lucide-react";
import { useState } from "react";

import type { ScopedSpaceAvatarSummary } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubFileTrigger } from "../../shared/ui/primitive/HubFileTrigger";

import { ScopedSpaceAvatar } from "./ScopedSpaceAvatar";
import {
  clearScopedSpaceAvatarAction,
  encodeScopedSpaceAvatar,
  setScopedSpaceAvatarAction,
} from "./scopedAvatarActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/**
 * The owner's Space avatar (design-system 10.5, ADR 0055 plan slice S7b2c,
 * owner decision 22): a large preview, Set avatar (a PNG or JPEG file; busy
 * while it uploads), Remove behind a confirmation, and the error line in the
 * editor's reserved message area. Set and remove re-run through the Space
 * list's own generation-guarded fetch (`scopedAvatarActions.ts`), so the
 * preview only ever shows what the backend confirmed.
 */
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
  const text = messages.scopedSpaces;
  const admin = messages.spaceAdmin;
  const confirm = useConfirm();
  const [pending, setPending] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);

  async function chooseAvatar(file: File | undefined) {
    if (file === undefined || pending) return;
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

  function removeAvatar() {
    if (pending) return;
    setErrorCode(null);
    void confirm({
      title: admin.removeAvatarTitle,
      description: admin.removeAvatarDetail,
      confirmLabel: text.removeAvatar,
      tone: "danger",
      action: async () => {
        const result = await clearScopedSpaceAvatarAction(scopedSpaceQueryStore, spaceId);
        return result.ok ? { ok: true } : { ok: false, message: text.errorMessage(result.errorCode) };
      },
    });
  }

  return (
    <div data-scope="space-avatar-editor" data-part="root" aria-busy={pending || undefined}>
      <ScopedSpaceAvatar spaceId={spaceId} name={spaceName} avatar={avatar} size="large" />
      <div data-scope="space-avatar-editor" data-part="body">
        <b data-scope="space-avatar-editor" data-part="label">
          {text.spaceAvatarLabel(spaceName)}
        </b>
        <div data-scope="space-avatar-editor" data-part="actions">
          <HubFileTrigger
            label={text.setAvatar}
            icon={<ImagePlus aria-hidden="true" size={14} />}
            size="sm"
            accept="image/png,image/jpeg"
            busy={pending}
            onFiles={(files) => void chooseAvatar(files[0])}
          />
          {avatar !== null && (
            <HubButton type="button" variant="quiet" size="sm" disabled={pending} onClick={removeAvatar}>
              <Trash2 aria-hidden="true" size={14} />
              {text.removeAvatar}
            </HubButton>
          )}
        </div>
        <p
          data-scope="space-avatar-editor"
          data-part="message"
          role={errorCode !== null ? "alert" : undefined}
        >
          {errorCode !== null ? text.errorMessage(errorCode) : admin.avatarHint}
        </p>
      </div>
    </div>
  );
}
