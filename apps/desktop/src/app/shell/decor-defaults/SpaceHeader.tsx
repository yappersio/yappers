// Default Space header (design-system 2.7, 10.2): the top of the Spaces nav
// column -- the Space's code tile and name, and its refresh state. The place
// itself is drawn by a pack's header; the default shows the surface only.

import { useI18n } from "../../../i18n/I18nProvider";
import type { SpaceHeaderProps } from "../../../shared/theme/decorSlots";
import { userTextLang } from "../../../shared/theme/userTextLang";
import { HubSpinner } from "../../../shared/ui/primitive/HubSpinner";

export function SpaceHeader({ space, status }: SpaceHeaderProps) {
  const { messages } = useI18n();
  const lang = userTextLang(space.name);
  return (
    <div data-scope="space-header" data-part="root" data-status={status}>
      <span data-scope="space-header" data-part="code" data-type="badge" aria-hidden="true" lang={lang}>
        {space.code}
      </span>
      <h2 data-scope="space-header" data-part="name" data-type="space-title" data-truncate="" lang={lang}>
        {space.name}
      </h2>
      {status === "refreshing" && <HubSpinner size={16} label={messages.shell.switcher.refreshing} />}
    </div>
  );
}
