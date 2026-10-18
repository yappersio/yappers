// Default Space header (design-system 2.7, 10.2): the top of the Spaces nav
// column -- the Space's code tile and name, its refresh state (with a retry
// after a failed load), its syncing state and the member and online counts
// the app can prove, and the Space menu. The place itself is drawn by a
// pack's header; the default shows the surface only.

import { ChevronDown } from "lucide-react";

import { useI18n } from "../../../i18n/I18nProvider";
import type { SpaceHeaderProps } from "../../../shared/theme/decorSlots";
import { titleTextLang } from "../../../shared/theme/userTextLang";
import { HubButton } from "../../../shared/ui/primitive/HubButton";
import { HubMenu } from "../../../shared/ui/primitive/HubMenu";
import { HubSpinner } from "../../../shared/ui/primitive/HubSpinner";

export function SpaceHeader({ space, status, facts, onRetry, menu }: SpaceHeaderProps) {
  const { localeTag, messages } = useI18n();
  const text = messages.shell.spaceHeader;
  const lang = titleTextLang(space.name);
  const format = new Intl.NumberFormat(localeTag);
  const counts: string[] = [];
  if (facts?.syncing != null) counts.push(text.syncing[facts.syncing]);
  if (facts?.members != null) counts.push(text.members(facts.members, format.format(facts.members)));
  if (facts?.online != null) counts.push(text.online(format.format(facts.online)));
  return (
    <div data-scope="space-header" data-part="root" data-status={status}
      className="hub-has-scope hub-scope-space-header hub-has-part hub-part-root"
    >
      <span data-scope="space-header" data-part="code" data-type="badge" aria-hidden="true" lang={lang}
        className="hub-has-scope hub-scope-space-header hub-has-part hub-part-code"
      >
        {space.code}
      </span>
      <h2 data-scope="space-header" data-part="name" data-type="space-title" data-truncate="" lang={lang}
        className="hub-has-scope hub-scope-space-header hub-has-part hub-part-name"
      >
        {space.name}
      </h2>
      {status === "refreshing" && <HubSpinner size={16} label={messages.shell.switcher.refreshing} />}
      {status === "error" && onRetry !== undefined && (
        <HubButton variant="quiet" size="sm" onClick={onRetry}>
          {text.retry}
        </HubButton>
      )}
      {menu !== undefined && menu.items.length > 0 && (
        <HubMenu
          label={menu.label}
          items={menu.items}
          trigger={{ kind: "icon", icon: <ChevronDown aria-hidden="true" size={18} /> }}
        />
      )}
      {counts.length > 0 && (
        <p data-scope="space-header" data-part="facts" data-type="meta" data-numeric=""
          className="hub-has-scope hub-scope-space-header hub-has-part hub-part-facts"
        >
          {counts.join(" \u00b7 ")}
        </p>
      )}
    </div>
  );
}
