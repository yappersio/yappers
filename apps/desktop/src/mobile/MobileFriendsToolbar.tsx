import { Clock3, EyeOff, Plus, Users } from "lucide-react";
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
  const collections = [["accepted", text.accepted], ["pending", text.pending], ["ignored", text.ignored]] as const;
  const icons = { accepted: Users, pending: Clock3, ignored: EyeOff };
  return <section className="mobile-friends-toolbar" aria-label={text.title}>
    {/* The search and Add person live in the shared tab bar (Telegram, WhatsApp); the collections stay on the page. */}
    <MobileTabHeader tab="people"
      search={{ value: query, onValueChange: onQueryChange, label: text.search, clearLabel: messages.ui.searchField.clear }}
      action={<HubIconButton label={text.addFriend} icon={<Plus size={24} />} data-focus-origin="add-person-trigger" onClick={onAdd} />} />
    <div className="mobile-friends-collections" role="tablist" aria-label={text.title}
      onKeyDown={event => {
        const index = collections.findIndex(([value]) => value === active);
        const next = event.key === "ArrowRight" ? (index + 1) % collections.length :
          event.key === "ArrowLeft" ? (index + collections.length - 1) % collections.length :
          event.key === "Home" ? 0 : event.key === "End" ? collections.length - 1 : -1;
        if (next < 0) return;
        event.preventDefault(); onSelect(collections[next]![0]);
        event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="tab"]')[next]?.focus();
      }}>{collections.map(([value, label]) => {
      const Icon = icons[value];
      return <button key={value} type="button" role="tab" id={`mobile-people-${value}`} aria-controls="mobile-people-collection"
        tabIndex={value === active ? 0 : -1} title={label} aria-label={value === "pending" && count > 0 ? `${label} (${count})` : label}
        aria-selected={value === active} onClick={() => onSelect(value)}>
        <Icon className="mobile-friends-filter-icon" size={22} aria-hidden="true" /><span>{label}</span>
        {value === "pending" && count > 0 && <small aria-hidden="true">{count}</small>}
      </button>;
    })}</div>
  </section>;
}
