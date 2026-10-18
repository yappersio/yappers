import { anatomyProps } from "../../../ui/anatomy";
// Open Sky's Space header (design-system 4.1 "Space header"; the mockup's
// `.space-head` and `.sync`): the name is the Space menu, its chevron beside
// it (from `menu`), the member and online counts and the syncing state the
// app can prove under it, and under the header the sync strip, where the
// Space's sync state reads and, after a failed load, Retry sits. The strip
// keeps its place and says only what is true: "Catching up..." with the
// refresh glyph while the Space refreshes, "Couldn't refresh" when that
// failed, and when all is well the one fact that is always true, "End-to-end
// encrypted" with the lock (THEME2: never an empty strip; the mockup's peer
// count and last sync are not known yet). The refresh text is one live
// region that stays mounted, so every change is announced; the calm line
// sits outside it. The header grid (the name, the member count,
// Invite) is the Space navigation's (styles/skins/spaces.css); the parts of
// this slot join it.

import { ChevronDown, Lock, RefreshCw, Waypoints } from "lucide-react";

import { SpaceHeaderIcon } from "../../../../features/scopedSpaces/SpaceHeaderIcon";
import { useI18n } from "../../../../i18n/I18nProvider";
import type { SpaceHeaderProps } from "../../../theme/decorSlots";
import { titleTextLang } from "../../../theme/userTextLang";
import { HubButton } from "../../../ui/primitive/HubButton";
import { HubMenu } from "../../../ui/primitive/HubMenu";

export function SpaceHeader({ space, status, facts, onRetry, menu }: SpaceHeaderProps) {
  const { localeTag, messages } = useI18n();
  const text = messages.experienceSky.header;
  const shellText = messages.shell.spaceHeader;
  const lang = titleTextLang(space.name);
  const format = new Intl.NumberFormat(localeTag);
  const Glyph = status === "refreshing" ? RefreshCw : status === "error" ? Waypoints : Lock;
  const calm = status !== "refreshing" && status !== "error";
  const online = facts?.online ?? null;
  const members = facts?.members ?? null;
  const syncing = facts?.syncing ?? null;
  const hasMenu = menu !== undefined && menu.items.length > 0;
  const title = (
    <>
      <SpaceHeaderIcon spaceId={space.id} />
      <h2 data-scope="space-header" data-part="name" data-type="space-title" data-truncate="" lang={lang} className="hub-has-scope hub-scope-space-header hub-has-part hub-part-name">
        {space.name}
      </h2>
      {hasMenu && <ChevronDown aria-hidden="true" size={16} data-scope="space-header" data-part="chevron" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-chevron" />}
    </>
  );
  return (
    <div data-scope="space-header" data-part="root" data-status={status} className="hub-has-scope hub-scope-space-header hub-has-part hub-part-root">
      {hasMenu && menu !== undefined ? (
        <HubMenu
          label={menu.label}
          items={menu.items}
          trigger={{
            kind: "custom",
            render: (props) => (
              <button {...anatomyProps("button", {
...(props),
"aria-label": menu.label,
"data-scope": "space-header",
"data-part": "title"
})}>
                {title}
              </button>
            ),
          }}
        />
      ) : (
        <div data-scope="space-header" data-part="title" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-title">
          {title}
        </div>
      )}
      <p data-scope="space-header" data-part="meta" data-type="meta" data-numeric="" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-meta">
        {syncing !== null && (
          <span data-scope="space-header" data-part="syncing" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-syncing">
            {shellText.syncing[syncing]}
          </span>
        )}
        {syncing !== null && (online !== null || members !== null) && (
          <span data-scope="space-header" data-part="sep" aria-hidden="true" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-sep">
            {"\u00b7"}
          </span>
        )}
        {online !== null && (
          <span data-scope="space-header" data-part="online" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-online">
            <span data-scope="space-header" data-part="online-dot" aria-hidden="true" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-online-dot" />
            {shellText.online(format.format(online))}
          </span>
        )}
        {online !== null && members !== null && (
          <span data-scope="space-header" data-part="sep" aria-hidden="true" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-sep">
            {"\u00b7"}
          </span>
        )}
        {members !== null && (
          <span data-scope="space-header" data-part="members" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-members">
            {shellText.members(members, format.format(members))}
          </span>
        )}
      </p>
      <div data-scope="space-header" data-part="sync" data-tone={status === "error" ? "danger" : "info"} className="hub-has-scope hub-scope-space-header hub-has-part hub-part-sync">
        <span data-scope="space-header" data-part="sync-glyph" aria-hidden="true" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-sync-glyph">
          <Glyph size={14} />
        </span>
        <p data-scope="space-header" data-part="status" data-type="meta" role="status" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-status">
          {status === "error" ? text.failed : status === "refreshing" ? text.refreshing : ""}
        </p>
        {calm && (
          <span data-scope="space-header" data-part="e2ee" data-type="meta" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-e2ee">
            {text.encrypted}
          </span>
        )}
        {status === "error" && onRetry !== undefined && (
          <HubButton variant="quiet" size="xs" onClick={onRetry}>
            {shellText.retry}
          </HubButton>
        )}
      </div>
    </div>
  );
}
