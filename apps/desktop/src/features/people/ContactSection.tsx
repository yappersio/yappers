import { LoaderCircle, UserRound } from "lucide-react";
import type { MouseEvent, ReactNode } from "react";

import type { ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";

export function ContactSection({
  title,
  icon,
  contacts,
  empty,
  actions,
}: {
  title: string;
  icon: ReactNode;
  contacts: ContactSnapshot[];
  empty?: string;
  actions?(contact: ContactSnapshot): ReactNode;
}) {
  const { messages } = useI18n();
  return (
    <section className="contact-section">
      <h2>
        {icon}
        {title}
        <span>{contacts.length}</span>
      </h2>
      {contacts.length === 0 ? (
        <p className="empty-list">{empty}</p>
      ) : (
        <ul className="contact-list">
          {contacts.map((contact) => (
            <li key={contact.accountId}>
              <div className="contact-avatar" aria-hidden="true">
                <UserRound size={18} />
              </div>
              <div className="contact-copy">
                <strong>{contact.profile?.displayName ?? shortId(contact.accountId)}</strong>
                <span>{messages.people.contactState(contact.state)}</span>
              </div>
              {actions?.(contact)}
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

export function ContactAction({
  label,
  busy = false,
  disabled = false,
  danger = false,
  onClick,
  children,
}: {
  label: string;
  busy?: boolean;
  disabled?: boolean;
  danger?: boolean;
  onClick(event: MouseEvent<HTMLButtonElement>): void;
  children: ReactNode;
}) {
  return (
    <button
      className={`contact-action${danger ? " danger" : ""}`}
      type="button"
      onClick={onClick}
      aria-label={label}
      title={label}
      disabled={disabled}
    >
      {busy ? (
        <LoaderCircle className="button-spinner" aria-hidden="true" size={17} />
      ) : (
        children
      )}
    </button>
  );
}
