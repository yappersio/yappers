import { useI18n } from "../../i18n/I18nProvider";
import { HubPromptDialog } from "../../shared/ui/overlay/HubPromptDialog";

import { CATEGORY_NAME_MAX_BYTES } from "./ScopedCategoryManagerDialog";
import { createScopedCategoryAction } from "./scopedCategoryActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/**
 * Create category (test round 1, T29b), asked for from the channel list's
 * right-click menu and the Space menu, for an account that holds
 * `manage_channels`: one field, the name. It closes only once the backend
 * confirms; a refusal (the permission was taken, the name was refused) shows
 * in the field's own line and keeps what was typed.
 */
export function ScopedCreateCategoryPrompt({
  spaceId,
  open,
  onClose,
}: {
  spaceId: string;
  open: boolean;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const manage = messages.spaceManage;
  return (
    <HubPromptDialog
      open={open}
      onClose={onClose}
      title={manage.createCategoryTitle}
      fieldLabel={text.newCategoryNameLabel}
      value=""
      maxBytes={CATEGORY_NAME_MAX_BYTES}
      submitLabel={text.create}
      validate={(value) => (value.trim().length === 0 ? text.categoryNameRequired : null)}
      onSubmit={async (value) => {
        const result = await createScopedCategoryAction(scopedSpaceQueryStore, spaceId, value.trim());
        if (!result.ok) return { ok: false, message: manage.errorMessage(result.errorCode) };
        onClose();
        return { ok: true };
      }}
    />
  );
}
