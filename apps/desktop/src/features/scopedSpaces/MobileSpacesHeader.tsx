import { ArrowDownUp, Link2, Plus } from "lucide-react";
import { useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { MobileTabHeader } from "../../mobile/MobileTabHeader";
import { useMobileCopy } from "../../mobile/mobileCopy";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubMenu } from "../../shared/ui/primitive/HubMenu";

import type { ScopedDashboardSort } from "./scopedSpacesDashboardModel";

export const SPACE_SORTS: readonly ScopedDashboardSort[] = ["activity", "name", "unread", "dock"];

export interface MobileSpacesHeaderProps {
  query: string;
  onQueryChange(value: string): void;
  sort: ScopedDashboardSort;
  onSortChange(sort: ScopedDashboardSort): void;
  onCreate(): void;
  onJoin(): void;
  /** No Space yet: "+" wears the look's accent, where a new person starts (0.0.1 test #116). */
  empty?: boolean;
}

/**
 * The phone's Spaces tab tools in the shared app bar: search, sort and "+" (Create, Join). The same
 * bar with or without Spaces (0.0.1 mobile m9: a fresh account must still reach Create and Join).
 */
export function MobileSpacesHeader({ query, onQueryChange, sort, onSortChange, onCreate, onJoin, empty = false }: MobileSpacesHeaderProps) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const mobileCopy = useMobileCopy();
  const sortLabels = { activity: text.dashboardSortActivity, name: text.dashboardSortName,
    unread: text.dashboardSortUnread, dock: text.dashboardSortDock };
  return <MobileTabHeader tab="spaces" search={{ value: query, onValueChange: onQueryChange, label: mobileCopy.searchSpaces,
    clearLabel: messages.ui.searchField.clear }} action={<>
    <HubMenu label={text.dashboardSort} items={[{ kind: "radio-group", id: "space-sort", label: text.dashboardSort, labelHidden: true, value: sort,
      items: SPACE_SORTS.map(value => ({ value, label: sortLabels[value] })),
      onValueChange: value => { if (SPACE_SORTS.includes(value as ScopedDashboardSort)) onSortChange(value as ScopedDashboardSort); },
    }]} trigger={{ kind: "custom", render: props => <HubIconButton {...props} label={text.dashboardSort}
      icon={<ArrowDownUp size={22} />} data-mobile-action="space-sort" /> }} />
    <HubMenu label={mobileCopy.spaceActions} items={[
      { id: "create", label: text.createSpace, icon: <Plus size={22} />, onSelect: onCreate },
      { id: "join", label: text.joinWithLinkTitle, icon: <Link2 size={22} />, onSelect: onJoin },
    ]} trigger={{ kind: "custom", render: props => <HubIconButton {...props} label={mobileCopy.spaceActions}
      icon={<Plus size={24} />} data-mobile-action="space-actions" data-empty={empty ? "" : undefined} /> }} />
  </>} />;
}

/** The bar over an empty Spaces list: the same tools, with nothing yet to search or sort. */
export function EmptyMobileSpacesHeader({ onCreate, onJoin }: { onCreate(): void; onJoin(): void }) {
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<ScopedDashboardSort>("activity");
  return <MobileSpacesHeader query={query} onQueryChange={setQuery} sort={sort} onSortChange={setSort}
    onCreate={onCreate} onJoin={onJoin} empty />;
}
