// Open Sky's Space header (design-system 4.1 "Space header"; the mockup's
// `.space-head` and `.sync`): the Space's name in Monda 19 at the top of the
// cream nav sheet, and under the header the sync strip, where the Space's
// sync state reads. The strip keeps its place and says only what is true:
// "Catching up..." with the refresh glyph while the Space refreshes,
// "Couldn't refresh" when that failed, nothing when all is well (the peer
// count and last sync the mockup writes there are not known yet). Its text
// is one live region that stays mounted, so every change is announced. The
// header grid (the name, its menu chevron, the member count, Invite) is the
// Space navigation's (styles/skins/spaces.css); the parts of this slot join
// it.

import { RefreshCw, Waypoints } from "lucide-react";

import { useI18n } from "../../../../i18n/I18nProvider";
import type { SpaceHeaderProps } from "../../../theme/decorSlots";
import { userTextLang } from "../../../theme/userTextLang";

export function SpaceHeader({ space, status }: SpaceHeaderProps) {
  const { messages } = useI18n();
  const text = messages.experienceSky.header;
  const lang = userTextLang(space.name);
  const Glyph = status === "refreshing" ? RefreshCw : Waypoints;
  return (
    <div data-scope="space-header" data-part="root" data-status={status}>
      <h2 data-scope="space-header" data-part="name" data-type="space-title" data-truncate="" lang={lang}>
        {space.name}
      </h2>
      <div data-scope="space-header" data-part="sync" data-tone={status === "error" ? "danger" : "info"}>
        <span data-scope="space-header" data-part="sync-glyph" aria-hidden="true">
          <Glyph size={14} />
        </span>
        <p data-scope="space-header" data-part="status" data-type="meta" role="status">
          {status === "error" ? text.failed : status === "refreshing" ? text.refreshing : ""}
        </p>
      </div>
    </div>
  );
}
