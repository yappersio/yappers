import { ImagePlus, Trash2 } from "lucide-react";

import { useI18n } from "../../i18n/I18nProvider";
import { PHOTO_ACCEPT } from "../../shared/ui/photo/PhotoCropDialog";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import type { HubFieldControlProps } from "../../shared/ui/primitive/HubField";
import { HubFileTrigger } from "../../shared/ui/primitive/HubFileTrigger";

/**
 * The new Space's optional icon (plan slice F): a preview tile, the same file
 * button the Space settings' icon editor uses (any picture, which the owner
 * opens in the crop dialog), and Remove once an icon is chosen. It is a
 * `HubField`'s control: the field names it, describes it and shows its error
 * line. The picture is only picked and previewed here; the Space's avatar is
 * set after the Space exists.
 */
export function ScopedSpaceIconPicker({
  previewUrl,
  disabled = false,
  onPick,
  onRemove,
  id,
  "aria-labelledby": labelledBy,
  "aria-describedby": describedBy,
}: HubFieldControlProps & {
  /** The chosen (cropped) icon's `blob:` URL, or `null` while none is chosen. */
  previewUrl: string | null;
  disabled?: boolean;
  onPick(file: File): void;
  onRemove(): void;
}) {
  const { messages } = useI18n();
  const form = messages.createForms;
  return (
    <div
      id={id}
      role="group"
      aria-labelledby={labelledBy}
      aria-describedby={describedBy}
      data-scope="create-form"
      data-part="icon"
      className="hub-has-scope hub-scope-create-form hub-has-part hub-part-icon"
    >
      <span data-scope="create-form" data-part="icon-preview" aria-hidden="true"
        className="hub-has-scope hub-scope-create-form hub-has-part hub-part-icon-preview"
      >
        {previewUrl === null ? <ImagePlus size={20} /> : <img src={previewUrl} alt="" />}
      </span>
      <HubFileTrigger
        label={previewUrl === null ? form.iconChoose : form.iconChange}
        icon={<ImagePlus aria-hidden="true" size={14} />}
        size="sm"
        accept={PHOTO_ACCEPT}
        disabled={disabled}
        onFiles={(files) => {
          const file = files[0];
          if (file !== undefined) onPick(file);
        }}
      />
      {previewUrl !== null && (
        <HubButton type="button" variant="quiet" size="sm" disabled={disabled} onClick={onRemove}>
          <Trash2 aria-hidden="true" size={14} />
          {form.iconRemove}
        </HubButton>
      )}
    </div>
  );
}
