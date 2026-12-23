// The question the import screen asks before it is left (the last UI step; decision 2026-09-29: every
// action that loses data asks first). Leaving erases the recovery words typed there, as Clear does,
// and Clear asks first, so Back asks the same way once there are words (pure).

import type { MessageCatalog } from "../../../i18n/types";
import type { ConfirmRequest } from "../../../shared/ui/overlay/confirmQueue";

export function leaveImportRequest(copy: MessageCatalog["onboarding"]): ConfirmRequest {
  return {
    title: copy.leaveImportConfirmTitle,
    description: copy.leaveImportConfirmBody,
    confirmLabel: copy.leaveImportConfirmAction,
  };
}
