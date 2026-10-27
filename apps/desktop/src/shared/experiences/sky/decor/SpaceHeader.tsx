import { anatomyProps } from "../../../ui/anatomy";
// Open Sky's Space header: the menu title, member and online facts, and a
// sync strip only while refreshing or after a failure, with Retry.

import { ChevronDown, RefreshCw, Waypoints } from "lucide-react";

import { SpaceHeaderIcon } from "../../../../features/scopedSpaces/SpaceHeaderIcon";
import { useI18n } from "../../../../i18n/I18nProvider";
import type { SpaceHeaderProps } from "../../../theme/decorSlots";
import { HubButton } from "../../../ui/primitive/HubButton";
import { HubMenu } from "../../../ui/primitive/HubMenu";

export function SpaceHeader({ space, status, facts, onRetry, menu }: SpaceHeaderProps) {
  const { localeTag, messages } = useI18n();
  const text = messages.experienceSky.header;
  const shellText = messages.shell.spaceHeader;
  const format = new Intl.NumberFormat(localeTag);
  const Glyph = status === "refreshing" ? RefreshCw : Waypoints;
  const online = facts?.online ?? null;
  const members = facts?.members ?? null;
  const syncing = facts?.syncing ?? null;
  const hasMenu = menu !== undefined && menu.items.length > 0;
  const title = (
    <>
      <SpaceHeaderIcon spaceId={space.id} />
      <h2 data-scope="space-header" data-part="name" data-type="space-title" data-truncate="" data-user-text="" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-name">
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
      {(status === "refreshing" || status === "error") && (
        <div data-scope="space-header" data-part="sync" data-tone={status === "error" ? "danger" : "info"} className="hub-has-scope hub-scope-space-header hub-has-part hub-part-sync">
          <span data-scope="space-header" data-part="sync-glyph" aria-hidden="true" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-sync-glyph">
            <Glyph size={14} />
          </span>
          <p data-scope="space-header" data-part="status" data-type="meta" role="status" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-status">
            {status === "error" ? text.failed : status === "refreshing" ? text.refreshing : ""}
          </p>
          {status === "error" && onRetry !== undefined && (
            <HubButton variant="quiet" size="xs" onClick={onRetry}>
              {shellText.retry}
            </HubButton>
          )}
        </div>
      )}
    </div>
  );
}
