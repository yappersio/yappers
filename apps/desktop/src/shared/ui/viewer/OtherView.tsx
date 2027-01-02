import { Download } from "lucide-react";

import { useI18n } from "../../../i18n/I18nProvider";
import type { FileIcon } from "../../files/fileKind";
import { HubButton } from "../primitive/HubButton";
import { FileTypeIcon } from "./FileTypeIcon";

export interface OtherViewProps {
  fileName: string;
  icon: FileIcon;
  /** The formatted size ("184.2 KB"). */
  size: string;
  /** Why there is no preview, or what went wrong. */
  message: string;
  tone: "neutral" | "danger";
  safetyWarning?: string;
  /** Save is offered (not while the file is off this device, nor where nothing can save it). */
  canSave: boolean;
  saving: boolean;
  onSave?(): void;
  /** Reading the preview failed in a way another try may fix. */
  onRetry?(): void;
  /** The file's own transfer actions, while it is not on this device. */
  transfer?: Pick<ViewerTransfer, "download" | "cancel">;
}

/** A file that is not on this device yet: how it stands, and what the reader may do about it. */
export interface ViewerTransfer {
  message: string;
  tone: "neutral" | "danger";
  /** Downloads the file, or tries again. */
  download?: { label: string; onPress(): void };
  /** Stops the download, or the wait for a device that has the file. */
  cancel?: { label: string; onPress(): void };
}

/**
 * What the viewer shows for a file it cannot preview, or could not read: the
 * type glyph, the name, the kind and size, the reason, and Save (with Try
 * again after a failed read).
 */
export function OtherView({
  fileName,
  icon,
  size,
  message,
  tone,
  safetyWarning,
  canSave,
  saving,
  onSave,
  onRetry,
  transfer,
}: OtherViewProps) {
  const { messages } = useI18n();
  const text = messages.viewer;
  return (
    <div data-scope="viewer-other" data-part="root" data-tone={tone}
      className="hub-has-scope hub-scope-viewer-other hub-has-part hub-part-root"
    >
      <span data-scope="viewer-other" data-part="icon" aria-hidden="true"
        className="hub-has-scope hub-scope-viewer-other hub-has-part hub-part-icon"
      >
        <FileTypeIcon icon={icon} />
      </span>
      <span data-scope="viewer-other" data-part="name" data-type="body" dir="auto" data-selectable=""
        className="hub-has-scope hub-scope-viewer-other hub-has-part hub-part-name"
      >
        {fileName}
      </span>
      <span data-scope="viewer-other" data-part="meta" data-type="meta" data-numeric=""
        className="hub-has-scope hub-scope-viewer-other hub-has-part hub-part-meta"
      >
        {text.meta(text.kinds[icon], size)}
      </span>
      <p
        data-scope="viewer-other"
        data-part="message"
        data-type="caption"
        role={tone === "danger" ? "alert" : undefined}
        className="hub-has-scope hub-scope-viewer-other hub-has-part hub-part-message"
      >
        {message}
      </p>
      {safetyWarning !== undefined && <p data-scope="viewer-other" data-part="trust" data-tone={tone} data-type="caption"
        className="hub-has-scope hub-scope-viewer-other hub-has-part hub-part-trust"
      >{safetyWarning}</p>}
      <span data-scope="viewer-other" data-part="actions"
        className="hub-has-scope hub-scope-viewer-other hub-has-part hub-part-actions"
      >
        {canSave && (
          <HubButton
            variant="primary"
            icon={<Download aria-hidden="true" />}
            state={saving ? "busy" : "idle"}
            busyLabel={text.saving}
            onClick={onSave}
          >
            {text.save}
          </HubButton>
        )}
        {onRetry !== undefined && (
          <HubButton variant="secondary" onClick={onRetry}>
            {text.retry}
          </HubButton>
        )}
        {transfer?.cancel !== undefined && (
          <HubButton variant="secondary" onClick={transfer.cancel.onPress}>{transfer.cancel.label}</HubButton>
        )}
        {transfer?.download !== undefined && (
          <HubButton variant="primary" icon={<Download aria-hidden="true" />} onClick={transfer.download.onPress}>
            {transfer.download.label}
          </HubButton>
        )}
      </span>
    </div>
  );
}
