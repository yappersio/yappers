// Horizon's Space header (design-system 4.4 "Space header"; the mockup's
// `.sb-head`): the name in Display 20, a place line in Fira caps with the
// Space's code and id prefix ("IST" and "7F3A9C21", a middle dot between),
// whatever its backdrop (a Space whose backdrop is an artwork is not in
// Istanbul), and the meta line: the online dot and count and the member count
// when the app knows them, and at its end the shield and "E2EE" (a Space's
// channels are end-to-end encrypted; assistive technology gets the whole
// phrase). The refresh state shows in the place line only while it is true.
// The Space menu ends the name's row; the screen's own actions and member
// count sit beside the header (the skin places them).

import { ChevronDown, RefreshCw, ShieldCheck } from "lucide-react";

import { SpaceHeaderIcon } from "../../../../features/scopedSpaces/SpaceHeaderIcon";
import { useI18n } from "../../../../i18n/I18nProvider";
import type { SpaceHeaderProps } from "../../../theme/decorSlots";
import { titleTextLang } from "../../../theme/userTextLang";
import { HubButton } from "../../../ui/primitive/HubButton";
import { HubMenu } from "../../../ui/primitive/HubMenu";
import { HubVisuallyHidden } from "../../../ui/primitive/HubVisuallyHidden";

/** The id prefix the place line shows (the mockup's coordinates' room). */
const ID_PREFIX = 8;

export function SpaceHeader({ space, status, facts, onRetry, menu }: SpaceHeaderProps) {
  const { localeTag, messages } = useI18n();
  const text = messages.experienceHorizon;
  const shellText = messages.shell.spaceHeader;
  const lang = titleTextLang(space.name);
  const format = new Intl.NumberFormat(localeTag);
  const online = facts?.online ?? null;
  const members = facts?.members ?? null;
  const syncing = facts?.syncing ?? null;
  return (
    <div data-scope="space-header" data-part="root" data-status={status}
      className="hub-has-scope hub-scope-space-header hub-has-part hub-part-root"
    >
      <div data-scope="space-header" data-part="row"
        className="hub-has-scope hub-scope-space-header hub-has-part hub-part-row"
      >
        <SpaceHeaderIcon spaceId={space.id} />
        <h2 data-scope="space-header" data-part="name" data-type="space-title" data-truncate="" lang={lang}
          className="hub-has-scope hub-scope-space-header hub-has-part hub-part-name"
        >
          {space.name}
        </h2>
        {menu !== undefined && menu.items.length > 0 && (
          <HubMenu
            label={menu.label}
            items={menu.items}
            trigger={{ kind: "icon", icon: <ChevronDown aria-hidden="true" size={17} /> }}
          />
        )}
      </div>
      <p data-scope="space-header" data-part="place" data-numeric=""
        className="hub-has-scope hub-scope-space-header hub-has-part hub-part-place"
      >
        <span lang={lang}>{space.code}</span>
        <span data-part="sep" aria-hidden="true"
          className="hub-has-part hub-part-sep"
        >
          {" \u00b7 "}
        </span>
        <span>{space.id.slice(0, ID_PREFIX).toUpperCase()}</span>
        {(status === "refreshing" || status === "error") && (
          <span data-scope="space-header" data-part="state" data-state={status} role="status"
            className="hub-has-scope hub-scope-space-header hub-has-part hub-part-state"
          >
            <RefreshCw size={10} aria-hidden="true" />
            {status === "refreshing" ? text.header.refreshing : text.header.failed}
          </span>
        )}
      </p>
      <div data-scope="space-header" data-part="meta"
        className="hub-has-scope hub-scope-space-header hub-has-part hub-part-meta"
      >
        {syncing !== null && (
          <span data-scope="space-header" data-part="syncing"
            className="hub-has-scope hub-scope-space-header hub-has-part hub-part-syncing"
          >
            {shellText.syncing[syncing]}
          </span>
        )}
        {online !== null && (
          <span data-scope="space-header" data-part="online"
            className="hub-has-scope hub-scope-space-header hub-has-part hub-part-online"
          >
            <span data-scope="space-header" data-part="dot" aria-hidden="true"
              className="hub-has-scope hub-scope-space-header hub-has-part hub-part-dot"
            />
            {shellText.online(format.format(online))}
          </span>
        )}
        {online !== null && members !== null && (
          <span data-scope="space-header" data-part="sep" aria-hidden="true"
            className="hub-has-scope hub-scope-space-header hub-has-part hub-part-sep"
          >
            {"\u00b7"}
          </span>
        )}
        {members !== null && (
          <span data-scope="space-header" data-part="members"
            className="hub-has-scope hub-scope-space-header hub-has-part hub-part-members"
          >
            {shellText.members(members, format.format(members))}
          </span>
        )}
        {status === "error" && onRetry !== undefined && (
          <HubButton variant="quiet" size="xs" onClick={onRetry}>
            {shellText.retry}
          </HubButton>
        )}
        <span data-scope="space-header" data-part="e2ee"
          className="hub-has-scope hub-scope-space-header hub-has-part hub-part-e2ee"
        >
          <ShieldCheck size={13} aria-hidden="true" />
          <span aria-hidden="true">{text.encryption.short}</span>
          <HubVisuallyHidden>{text.encryption.full}</HubVisuallyHidden>
        </span>
      </div>
    </div>
  );
}
