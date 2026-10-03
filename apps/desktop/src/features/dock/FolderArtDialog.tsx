import { ImagePlus } from "lucide-react";
import { useEffect, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { IconPicker } from "../../shared/ui/iconPicker/IconPicker";
import { HubFormDialog } from "../../shared/ui/overlay/HubFormDialog";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { PHOTO_ACCEPT, PhotoCropDialog } from "../../shared/ui/photo/PhotoCropDialog";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubFileTrigger } from "../../shared/ui/primitive/HubFileTrigger";
import { uiLayoutStore, useUiLayoutStore } from "../../state/layout/uiLayoutStore";
import { spaceIconSpec } from "../scopedSpaces/spaceIconPhoto";
import { FolderArtGlyph } from "./FolderArt";
import { folderArtForAccount, folderArtStore, type FolderArt } from "./folderArtStore";

export function FolderArtDialog({ accountId, folderId, onClose }: {
  accountId: string; folderId: string; onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.dock;
  const confirm = useConfirm();
  const folder = useUiLayoutStore((state) => state.accountId === accountId && state.hydration === "ready" &&
    state.document?.accountId === accountId ? state.document.dock.folders[folderId] : undefined);
  const initial = folderArtForAccount(folderArtStore.getState(), accountId, folderId);
  const [iconId, setIconId] = useState(initial?.kind === "icon" ? initial.iconId : null);
  const [file, setFile] = useState<File | null>(null);
  useEffect(() => { if (folder === undefined) onClose(); }, [folder, onClose]);
  if (folder === undefined) return null;
  function current() {
    const state = uiLayoutStore.getState();
    return state.accountId === accountId && state.hydration === "ready" && state.document?.accountId === accountId &&
      state.document.dock.folders[folderId] !== undefined;
  }
  function save(art: FolderArt | null) {
    return current() && folderArtStore.getState().set(accountId, folderId, art);
  }
  return (
    <>
      <HubFormDialog open={file === null} onClose={onClose} title={text.folderArtTitle(folder.label)}
        description={text.folderArtLocal} size="lg" submitLabel={text.folderUseIcon} submitDisabled={iconId === null}
        dirty={iconId !== (initial?.kind === "icon" ? initial.iconId : null)}
        onSubmit={() => {
          if (iconId === null || !save({ kind: "icon", iconId })) return { ok: false, message: text.folderArtFailed };
          onClose();
          return { ok: true };
        }}>
        <div data-scope="folder-art-editor" data-part="photo"
          className="hub-has-scope hub-scope-folder-art-editor hub-has-part hub-part-photo"
        >
          <span data-scope="folder-art-editor" data-part="preview"
            className="hub-has-scope hub-scope-folder-art-editor hub-has-part hub-part-preview"
          >
            <FolderArtGlyph accountId={accountId} folderId={folderId} size={28} />
          </span>
          <HubFileTrigger label={text.folderChoosePhoto} icon={<ImagePlus aria-hidden="true" size={16} />}
            accept={PHOTO_ACCEPT} onFiles={(files) => { if (files[0] !== undefined) setFile(files[0]); }} />
          {initial !== undefined && (
            <HubButton variant="quiet" size="sm" onClick={() => void confirm({
              title: text.folderResetArt, description: text.folderResetArtDetail, confirmLabel: text.folderResetArt,
              tone: "danger", target: { key: `${accountId}:${folderId}`, isCurrent: current },
              action: async () => save(null) ? { ok: true } : { ok: false, message: text.folderArtFailed },
            }).then((result) => { if (result.status === "confirmed") onClose(); })}>
              {text.folderResetArt}
            </HubButton>
          )}
        </div>
        <IconPicker value={iconId} onValueChange={setIconId} allowNone={false} />
      </HubFormDialog>
      <PhotoCropDialog open={file !== null} file={file} onFileChange={setFile} title={text.folderArtTitle(folder.label)}
        description={text.folderArtLocal} spec={spaceIconSpec} applyLabel={text.folderUsePhoto} onClose={() => setFile(null)}
        onApply={async (photo) => {
          let raw = "";
          for (const byte of photo.bytes) raw += String.fromCharCode(byte);
          const art: FolderArt = { kind: "photo", url: `data:${photo.mediaType};base64,${btoa(raw)}` };
          if (!save(art)) return { ok: false, message: text.folderArtFailed };
          onClose();
          return { ok: true };
        }} />
    </>
  );
}
