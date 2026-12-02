import { FileArchive, Link2, Plus, Store } from "lucide-react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubButton } from "../../shared/ui/primitive/HubButton";

/**
 * The sticker picker's "+ Add your pack" tile: one small step into the two
 * existing personal-pack flows. Add sticker creates a pack when needed and
 * saves the picture into it; Import pack from file reads a pack zip (the
 * sticker pack maker's file) and Import pack from link keeps the linked pack
 * as it is. Nothing new is stored here.
 */
export function AddPackDialog({
  open,
  onClose,
  onAddSticker,
  onImport,
  onBrowsePacks,
  portal,
}: {
  open: boolean;
  onClose(): void;
  onAddSticker(): void;
  onImport(from: "link" | "file"): void;
  /** Opens the signed catalog, when this build has one to offer. */
  onBrowsePacks?: () => void;
  /** `false` renders it in place (tests). */
  portal?: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.expressions;
  return (
    <HubDialog
      open={open}
      portal={portal}
      onClose={onClose}
      title={text.sticker.addPack}
      closeLabel={messages.common.close}
      size="sm"
      footer={
        <HubButton type="button" variant="secondary" onClick={onClose}>
          {messages.common.close}
        </HubButton>
      }
    >
      <div className="hub-sticker-add-pack">
        <p className="hub-sticker-import-note">{text.sticker.addPackHint}</p>
        <HubButton
          type="button"
          variant="primary"
          icon={<Plus aria-hidden="true" size={16} />}
          onClick={onAddSticker}
        >
          {text.sticker.add}
        </HubButton>
        <HubButton
          type="button"
          variant="secondary"
          icon={<FileArchive aria-hidden="true" size={16} />}
          onClick={() => onImport("file")}
        >
          {text.importFile.open}
        </HubButton>
        <HubButton
          type="button"
          variant="secondary"
          icon={<Link2 aria-hidden="true" size={16} />}
          onClick={() => onImport("link")}
        >
          {text.importLink.open}
        </HubButton>
        {onBrowsePacks !== undefined && (
          <HubButton
            type="button"
            variant="ghost"
            icon={<Store aria-hidden="true" size={16} />}
            onClick={onBrowsePacks}
          >
            {text.catalog.browse}
          </HubButton>
        )}
      </div>
    </HubDialog>
  );
}
