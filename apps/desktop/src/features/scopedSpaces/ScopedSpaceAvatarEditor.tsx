import { ImagePlus, Trash2 } from "lucide-react";
import { useRef, useState } from "react";

import type { ScopedSpaceAvatarSummary } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { isIosRuntime } from "../../shared/platform/iosRuntime";
import { pickIosPhoto } from "../../shared/platform/iosPhotoPicker";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { PHOTO_ACCEPT, PhotoCropDialog, type PhotoApplyResult } from "../../shared/ui/photo/PhotoCropDialog";
import type { EncodedPhoto } from "../../shared/ui/photo/photoEncoding";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubMenu } from "../../shared/ui/primitive/HubMenu";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubFileTrigger } from "../../shared/ui/primitive/HubFileTrigger";
import { useNetworkOffline } from "../../state/canonical/useNetworkOffline";

import { ScopedSpaceAvatar } from "./ScopedSpaceAvatar";
import {
  clearScopedSpaceAvatarAction,
  encodeScopedSpaceAvatar,
  setScopedSpaceAvatarAction,
} from "./scopedAvatarActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { applySpaceIcon, spaceIconRefusal } from "./spaceIconApply";
import { spaceIconSpec } from "./spaceIconPhoto";
import { currentAvatarOperationId, useSpaceImage } from "./spaceImages";

/**
 * The Space icon (design-system 10.5, ADR 0055 plan slice S7b2c, owner decision 22; test round 1,
 * T9): a large preview, Set icon -- any picture, opened in the crop dialog and cropped square,
 * written as a PNG or JPEG (the only types the backend takes) -- and Remove behind a confirmation.
 * Shown to whoever holds `manage_space` (the owner and the Admins), which is who the backend lets
 * set it. Set and remove re-run through the Space list's own generation-guarded fetch
 * (`scopedAvatarActions.ts`), so the preview only ever shows what the backend confirmed.
 *
 * The icon can change under the reader: another member with the permission sets one while the
 * crop dialog is open. The dialog then says so, and applying asks first whether to replace the
 * new icon, checking again when that is accepted. Losing the permission or the Space meanwhile
 * refuses the save with its own message.
 */
export function ScopedSpaceAvatarEditor({
  spaceId,
  spaceName,
  avatar,
  layout = "stack",
}: {
  spaceId: string;
  spaceName: string;
  avatar: ScopedSpaceAvatarSummary | null;
  /** `row` (a phone, #46): the preview with the name left, one "Change icon" menu (Set, Remove) right. */
  layout?: "stack" | "row" | "hero";
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const admin = messages.spaceAdmin;
  const photos = messages.photos;
  const confirm = useConfirm();
  const offline = useNetworkOffline();
  const image = useSpaceImage(spaceId, avatar);
  const [file, setFile] = useState<File | null>(null);
  const [cropOpen, setCropOpen] = useState(false);
  const [removing, setRemoving] = useState(false);
  /** The icon the dialog opened over: an operation id, or null for none. */
  const openedOver = useRef<string | null>(null);
  const picker = useRef<HTMLInputElement | null>(null);

  function pick(files: FileList) {
    const picked = files[0];
    if (picked === undefined || removing) return;
    openedOver.current = currentAvatarOperationId(spaceId);
    setFile(picked);
    setCropOpen(true);
  }

  const errorLine = (code: string) =>
    spaceIconRefusal(code, { other: text.errorMessage });

  async function save(photo: EncodedPhoto): Promise<PhotoApplyResult> {
    const encoding = encodeScopedSpaceAvatar(photo.bytes, photo.mediaType);
    if (encoding.kind !== "valid") {
      return { ok: false, message: text.errorMessage(`scoped_avatar_${encoding.reason === "type" ? "invalid_type" : encoding.reason}`) };
    }
    const result = await setScopedSpaceAvatarAction(scopedSpaceQueryStore, spaceId, encoding.avatarBase64);
    if (!result.ok) return { ok: false, message: errorLine(result.errorCode) };
    toast.show({ tone: "positive", title: photos.spaceSaved, dedupeKey: `space-icon:${spaceId}`, owner: "space-settings" });
    return { ok: true };
  }

  function apply(photo: EncodedPhoto): Promise<PhotoApplyResult> {
    return applySpaceIcon(
      {
        openedOver: openedOver.current,
        current: () => currentAvatarOperationId(spaceId),
        save,
        // Someone set another icon while the dialog was open: ask before replacing theirs.
        askReplace: async (action) =>
          (
            await confirm({
              title: photos.spaceReplaceTitle,
              description: photos.spaceReplaceDetail,
              confirmLabel: photos.spaceReplaceConfirm,
              tone: "danger",
              action,
            })
          ).status === "confirmed",
        changedAgain: photos.spaceChangedNotice,
      },
      photo,
    );
  }

  async function removeAvatar() {
    if (removing || cropOpen) return;
    setRemoving(true);
    try {
      await confirm({
        title: admin.removeAvatarTitle,
        description: admin.removeAvatarDetail,
        confirmLabel: text.removeAvatar,
        tone: "danger",
        action: async () => {
          const result = await clearScopedSpaceAvatarAction(scopedSpaceQueryStore, spaceId);
          if (!result.ok) return { ok: false, message: errorLine(result.errorCode) };
          toast.show({ tone: "positive", title: photos.spaceRemoved, dedupeKey: `space-icon:${spaceId}`, owner: "space-settings" });
          return { ok: true };
        },
      });
    } finally {
      setRemoving(false);
    }
  }

  const changedMeanwhile = cropOpen && (avatar?.operationId ?? null) !== openedOver.current;
  const waiting = avatar !== null && image.url === null;
  const message =
    waiting && image.status === "failed"
      ? photos.spaceFailed
      : waiting && image.status === "loading"
        ? photos.spaceLoading
        : offline
          ? `${photos.spaceHint} ${photos.spaceOffline}`
          : photos.spaceHint;

  const crop = (
    <PhotoCropDialog
      open={cropOpen}
      file={file}
      title={photos.spaceCropTitle}
      applyLabel={photos.spaceUse}
      spec={spaceIconSpec}
      notice={
        changedMeanwhile ? (
          <HubCallout tone="warning" title={photos.spaceReplaceTitle}>
            {photos.spaceChangedNotice}
          </HubCallout>
        ) : undefined
      }
      onApply={apply}
      onFileChange={setFile}
      onClose={() => setCropOpen(false)}
    />
  );

  const changeMenu = (
    <>
      <input ref={picker} type="file" accept={PHOTO_ACCEPT} hidden tabIndex={-1}
        onChange={(event) => { if (event.currentTarget.files !== null) pick(event.currentTarget.files); event.currentTarget.value = ""; }} />
      <HubMenu
        label={text.changeAvatar}
        items={[
          { id: "set", label: text.setAvatar, icon: <ImagePlus aria-hidden="true" size={18} />, disabled: removing, onSelect: () => {
            if (!isIosRuntime()) { picker.current?.click(); return; }
            void pickIosPhoto().then((files) => { if (files) pick(files); }, () => {
              toast.show({ tone: "danger", title: photos.readError("unreadable"), owner: "space-settings" });
            });
          } },
          ...(avatar === null ? [] : [{ id: "remove", label: text.removeAvatar, icon: <Trash2 aria-hidden="true" size={18} />,
            tone: "danger" as const, disabled: removing, onSelect: () => void removeAvatar() }]),
        ]}
        trigger={{ kind: "icon", size: layout === "hero" ? "sm" : undefined,
          icon: <ImagePlus aria-hidden="true" size={layout === "hero" ? 16 : 20} /> }}
      />
    </>
  );

  // The Space's hero: the large icon with one small change menu on its corner (Set, Remove); a
  // line only when something is worth saying (loading, failed, offline).
  if (layout === "hero") {
    return (
      <div data-scope="space-avatar-editor" data-part="root" data-layout="hero" aria-busy={removing || undefined}
        className="hub-has-scope hub-scope-space-avatar-editor hub-has-part hub-part-root"
      >
        <span data-scope="space-avatar-editor" data-part="hero"
          className="hub-has-scope hub-scope-space-avatar-editor hub-has-part hub-part-hero"
        >
          <ScopedSpaceAvatar spaceId={spaceId} name={spaceName} avatar={avatar} size="3xl" />
          <span data-scope="space-avatar-editor" data-part="change"
            className="hub-has-scope hub-scope-space-avatar-editor hub-has-part hub-part-change"
          >
            {changeMenu}
          </span>
        </span>
        {message !== photos.spaceHint && (
          <p data-scope="space-avatar-editor" data-part="message" role="status"
            className="hub-has-scope hub-scope-space-avatar-editor hub-has-part hub-part-message"
          >
            {message}
          </p>
        )}
        {crop}
      </div>
    );
  }

  if (layout === "row") {
    return (
      <div data-scope="space-avatar-editor" data-part="root" data-layout="row" aria-busy={removing || undefined}
        className="hub-has-scope hub-scope-space-avatar-editor hub-has-part hub-part-root"
      >
        <ScopedSpaceAvatar spaceId={spaceId} name={spaceName} avatar={avatar} size="2xl" />
        <div data-scope="space-avatar-editor" data-part="body"
          className="hub-has-scope hub-scope-space-avatar-editor hub-has-part hub-part-body"
        >
          <b data-scope="space-avatar-editor" data-part="label" dir="auto"
            className="hub-has-scope hub-scope-space-avatar-editor hub-has-part hub-part-label"
          >
            {spaceName}
          </b>
          {/* Only a state worth saying; the generic hint would be a caption over a self-evident row. */}
          {message !== photos.spaceHint && (
            <p data-scope="space-avatar-editor" data-part="message" role="status"
              className="hub-has-scope hub-scope-space-avatar-editor hub-has-part hub-part-message"
            >
              {message}
            </p>
          )}
        </div>
        {changeMenu}
        {crop}
      </div>
    );
  }

  return (
    <div data-scope="space-avatar-editor" data-part="root" aria-busy={removing || undefined}
      className="hub-has-scope hub-scope-space-avatar-editor hub-has-part hub-part-root"
    >
      <ScopedSpaceAvatar spaceId={spaceId} name={spaceName} avatar={avatar} size="2xl" />
      <div data-scope="space-avatar-editor" data-part="body"
        className="hub-has-scope hub-scope-space-avatar-editor hub-has-part hub-part-body"
      >
        <b data-scope="space-avatar-editor" data-part="label"
          className="hub-has-scope hub-scope-space-avatar-editor hub-has-part hub-part-label"
        >
          {text.spaceAvatarLabel(spaceName)}
        </b>
        <div data-scope="space-avatar-editor" data-part="actions"
          className="hub-has-scope hub-scope-space-avatar-editor hub-has-part hub-part-actions"
        >
          <HubFileTrigger
            label={text.setAvatar}
            icon={<ImagePlus aria-hidden="true" size={14} />}
            size="sm"
            accept={PHOTO_ACCEPT}
            busy={removing}
            onFiles={pick}
          />
          {avatar !== null && (
            <HubButton type="button" variant="ghost" size="sm" disabled={removing} onClick={() => void removeAvatar()}>
              <Trash2 aria-hidden="true" size={14} />
              {text.removeAvatar}
            </HubButton>
          )}
        </div>
        <p data-scope="space-avatar-editor" data-part="message" role="status"
          className="hub-has-scope hub-scope-space-avatar-editor hub-has-part hub-part-message"
        >
          {message}
        </p>
      </div>
      {crop}
    </div>
  );
}
