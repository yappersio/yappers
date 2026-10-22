import { Ban, Clock3, EyeOff, Plus, Users } from "lucide-react";
import type { PeopleCollection } from "../features/people/peopleModel";
import { useI18n } from "../i18n/I18nProvider";
import { HubIconButton } from "../shared/ui/primitive/HubButton";
import { MobileTabHeader } from "./MobileTabHeader";
import "./MobileLanding.css";
import "./MobileFriends.css";

export function MobileFriendsToolbar({ active, count, query, onQueryChange, onSelect, onAdd }: {
  active: PeopleCollection; count: number; query: string;
  onQueryChange(value: string): void; onSelect(value: PeopleCollection): void; onAdd(): void;
}) {
  const { messages } = useI18n();
  const text = messages.people;
  const collections: readonly [PeopleCollection, string][] = [["accepted", text.accepted], ["pending", text.pending], ["ignored", text.ignored], ["blocked", text.blocked]];
  const icons = { accepted: Users, pending: Clock3, ignored: EyeOff, blocked: Ban };
  return <section className="mobile-friends-toolbar" aria-label={text.title}>
    {/* The search and Add person live in the shared tab bar (Telegram, WhatsApp); the collections stay on the page. */}
    <MobileTabHeader tab="people"
      search={{ value: query, onValueChange: onQueryChange, label: text.search, clearLabel: messages.ui.searchField.clear }}
      action={<HubIconButton label={text.addFriend} icon={<Plus size={24} />} data-focus-origin="add-person-trigger" onClick={onAdd} />} />
    <div className="mobile-friends-collections" aria-label={text.title}>{collections.map(([value, label]) => {
      const Icon = icons[value];
      return <button key={value} type="button" title={label} aria-label={label} aria-pressed={value === active} onClick={() => onSelect(value)}>
        <Icon className="mobile-friends-filter-icon" size={22} aria-hidden="true" /><span>{label}{value === "pending" && count > 0 ? ` (${count})` : ""}</span>
      </button>;
    })}</div>
  </section>;
}
