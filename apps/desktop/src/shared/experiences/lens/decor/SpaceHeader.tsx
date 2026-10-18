import { anatomyProps } from "../../../ui/anatomy";
// Aperture's Space identity (design-system 4.3; the mockup's `.spacehead`):
// under the lens row, the Space's name in Display 20/28 is the Space menu
// (`.spacehead__name`, its chevron beside it, from `menu`); under it the
// meta line says what the app can prove (`.spacehead__meta`): the syncing
// state of a Space not here yet, the member count, a dot, and "N here" with
// the live green dot once the Space's presence is known. Then the refresh
// state: a quiet "Refreshing" while the channel list refreshes, "Couldn't
// refresh" with Retry after a failed load, in one live region that stays
// mounted. Invite is the Space navigation's (P3's header grid); the parts of
// this slot join that grid (styles/skins/shell-lens.css).

import { ChevronDown } from "lucide-react";
import type { ReactElement } from "react";

import { SpaceHeaderIcon } from "../../../../features/scopedSpaces/SpaceHeaderIcon";
import { useI18n } from "../../../../i18n/I18nProvider";
import type { SpaceHeaderProps } from "../../../theme/decorSlots";
import { titleTextLang } from "../../../theme/userTextLang";
import { HubButton } from "../../../ui/primitive/HubButton";
import { HubMenu } from "../../../ui/primitive/HubMenu";

export function SpaceHeader({ space, status, facts, onRetry, menu }: SpaceHeaderProps) {
  const { localeTag, messages } = useI18n();
  const text = messages.experienceLens.header;
  const shellText = messages.shell.spaceHeader;
  const lang = titleTextLang(space.name);
  const format = new Intl.NumberFormat(localeTag);
  const syncing = facts?.syncing ?? null;
  const members = facts?.members ?? null;
  const online = facts?.online ?? null;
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
  const known: ReactElement[] = [];
  if (syncing !== null) {
    known.push(
      <span key="syncing" data-scope="space-header" data-part="syncing" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-syncing">
        {shellText.syncing[syncing]}
      </span>,
    );
  }
  if (members !== null) {
    known.push(
      <span key="members" data-scope="space-header" data-part="members" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-members">
        {shellText.members(members, format.format(members))}
      </span>,
    );
  }
  if (online !== null) {
    known.push(
      <span key="here" data-scope="space-header" data-part="here" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-here">
        <i data-scope="space-header" data-part="here-dot" aria-hidden="true" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-here-dot" />
        {text.here(format.format(online))}
      </span>,
    );
  }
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
      {known.length > 0 && (
        <p data-scope="space-header" data-part="meta" data-type="meta" data-numeric="" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-meta">
          {known.flatMap((fact, index) =>
            index === 0 ? [fact] : [<i key={`sep-${index}`} data-scope="space-header" data-part="sep" aria-hidden="true" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-sep" />, fact],
          )}
        </p>
      )}
      <p data-scope="space-header" data-part="status" data-type="meta" data-state={status} role="status" className="hub-has-scope hub-scope-space-header hub-has-part hub-part-status">
        {status === "refreshing" ? text.refreshing : status === "error" ? text.failed : ""}
        {status === "error" && onRetry !== undefined && (
          <HubButton variant="quiet" size="xs" onClick={onRetry}>
            {shellText.retry}
          </HubButton>
        )}
      </p>
    </div>
  );
}
