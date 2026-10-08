import { UserPlus } from "lucide-react";
import type { PeopleCollection } from "../features/people/peopleModel";
import { useI18n } from "../i18n/I18nProvider";
import { HubButton } from "../shared/ui/primitive/HubButton";
import { HubSearchField } from "../shared/ui/primitive/HubSearchField";
import "./MobileLanding.css";
import "./MobileFriends.css";

export function MobileFriendsToolbar({ active, count, disabled, query, onQueryChange, onSelect, onAdd }: {
  active: PeopleCollection; count: number; disabled: boolean; query: string;
  onQueryChange(value: string): void; onSelect(value: PeopleCollection): void; onAdd(): void;
}) {
  const { messages } = useI18n();
  const text = messages.people;
  const collections: readonly [PeopleCollection, string][] = [["accepted", text.accepted], ["pending", text.pending], ["ignored", text.ignored], ["blocked", text.blocked]];
  return <section className="mobile-friends-toolbar" aria-label={text.title}>
    <div className="mobile-friends-actions">
      <HubButton variant="primary" icon={<UserPlus size={20} />} disabled={disabled} data-focus-origin="add-person-trigger" onClick={onAdd}>{text.addFriend}</HubButton>
      <HubSearchField value={query} onValueChange={onQueryChange} label={text.search} placeholder={text.search} clearLabel={messages.ui.searchField.clear} />
    </div>
    <div className="mobile-friends-collections" aria-label={text.title}>{collections.map(([value, label]) =>
      <button key={value} type="button" title={label} aria-pressed={value === active} onClick={() => onSelect(value)}>{label}{value === "pending" && count > 0 ? ` (${count})` : ""}</button>)}</div>
  </section>;
}
