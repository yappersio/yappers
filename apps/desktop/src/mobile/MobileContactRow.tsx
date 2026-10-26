import { Check, MessageCircle, MoreHorizontal } from "lucide-react";
import type { ContactSnapshot } from "../bridge/backend";
import { AccountIdentityLine } from "../shared/ui/identity/AccountIdentity";
import { useI18n } from "../i18n/I18nProvider";
import { HubAvatar } from "../shared/ui/primitive/HubAvatar";
import { HubButton, HubIconButton } from "../shared/ui/primitive/HubButton";
import { HubMenu, type HubMenuItem } from "../shared/ui/primitive/HubMenu";
import { HubSpinner } from "../shared/ui/primitive/HubSpinner";
import { useMobilePersonName } from "./mobilePeopleCopy";
import "./MobilePeople.css";

/** Leaf presentation only; selection, canonical mutations and virtualization stay with People. */
export function MobileContactRow({ contact, name, status, presence, busy, actions, onActivate, onMessage, onAccept, onUnblock }: {
  contact: ContactSnapshot; name: string; status: string | null; presence: "online" | "offline" | null;
  busy: boolean; actions: readonly HubMenuItem[]; onActivate(): void; onMessage?(): void; onAccept?(): void; onUnblock?(): void;
}) {
  const { messages } = useI18n();
  const shownName = useMobilePersonName(name, contact.accountId);
  const menu = actions.filter(action => !(action.id === "unblock" && onUnblock));
  return <>
    <HubAvatar seed={contact.accountId} name={shownName} size="lg" standalone={false} presence={presence} />
    <button className="mobile-contact-copy mobile-list-copy" type="button" onClick={onActivate}>
      <strong className="mobile-list-name" data-user-text="" dir="auto">{shownName}</strong>
      {contact.state !== "blocked" && <small className="mobile-list-secondary" dir="auto">{contact.state === "pending"
        ? <AccountIdentityLine accountId={contact.accountId} claimedName={contact.profile?.displayName ?? null} />
        : status ?? messages.people.contactState(contact.state)}</small>}
    </button>
    <span className="mobile-contact-actions mobile-list-tail">
      {onMessage && <HubIconButton label={messages.people.messagePerson(shownName)} icon={<MessageCircle size={20} />} onClick={onMessage} disabled={busy} />}
      {onAccept && <HubIconButton label={messages.people.acceptPerson(shownName)} icon={busy ? <HubSpinner size={20} /> : <Check size={20} />} onClick={onAccept} disabled={busy} />}
      {onUnblock && <HubButton className="mobile-contact-unblock" variant="quiet" size="sm" aria-label={messages.people.unblockPerson(shownName)} onClick={onUnblock} disabled={busy}>{messages.people.unblock}</HubButton>}
      {menu.length > 0 && <HubMenu label={messages.people.moreActions(shownName)} items={[...menu]}
        trigger={{ kind: "custom", render: props => <button {...props} type="button" className="mobile-contact-menu"
          aria-label={messages.people.moreActions(shownName)} data-focus-origin="people-row-actions-trigger" data-focus-target={`person:${contact.accountId}`}>
          <MoreHorizontal size={20} aria-hidden="true" />
        </button> }} />}
    </span>
  </>;
}
