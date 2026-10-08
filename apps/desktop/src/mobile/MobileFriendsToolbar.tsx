import { UserPlus } from "lucide-react";
import { useState } from "react";
import { FriendCodeCard } from "../features/people/FriendCodeCard";
import type { PeopleCollection } from "../features/people/PeopleList";
import { useI18n } from "../i18n/I18nProvider";
import { HubButton } from "../shared/ui/primitive/HubButton";
import { HubDisclosure } from "../shared/ui/primitive/HubDisclosure";
import { HubSearchField } from "../shared/ui/primitive/HubSearchField";
import "./MobileLanding.css";

export function MobileFriendsToolbar({ accountId, active, count, disabled, query, onQueryChange, onSelect, onAdd }: {
  accountId: string;
  active: PeopleCollection; count: number; disabled: boolean; query: string;
  onQueryChange(value: string): void; onSelect(value: PeopleCollection): void; onAdd(): void;
}) {
  const { messages } = useI18n();
  const text = messages.people;
  const [codeOpen, setCodeOpen] = useState(false);
  const collections: readonly [PeopleCollection, string][] = [["accepted", text.accepted], ["pending", text.pending], ["ignored", text.ignored], ["blocked", text.blocked]];
  return <section className="mobile-friends-toolbar" aria-label={text.title}>
    <HubButton variant="primary" icon={<UserPlus size={20} />} disabled={disabled} data-focus-origin="add-person-trigger" onClick={onAdd}>{text.addFriend}</HubButton>
    <HubDisclosure open={codeOpen} onOpenChange={setCodeOpen} trigger={messages.shortCodes.friendCodeTitle}>
      <FriendCodeCard accountId={accountId} compact showTitle={false} />
    </HubDisclosure>
    <div className="mobile-friends-collections" aria-label={text.title}>{collections.map(([value, label]) =>
      <button key={value} type="button" aria-pressed={value === active} onClick={() => onSelect(value)}>{label}{value === "pending" && count > 0 ? ` (${count})` : ""}</button>)}</div>
    <HubSearchField value={query} onValueChange={onQueryChange} label={text.search} placeholder={text.search} clearLabel={messages.ui.searchField.clear} />
  </section>;
}
