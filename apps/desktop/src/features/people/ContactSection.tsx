import { UserRound } from "lucide-react";
import type { ReactNode } from "react";

import type { ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";

export function ContactSection({
  state,
  title,
  icon,
  contacts,
  duplicateNameAccountIds,
  empty,
  showProfileDetails = true,
  collapsed = false,
}: {
  state: ContactSnapshot["state"];
  title: string;
  icon: ReactNode;
  contacts: ContactSnapshot[];
  duplicateNameAccountIds: Set<string>;
  empty?: string;
  showProfileDetails?: boolean;
  collapsed?: boolean;
}) {
  const heading = (
    <>
      {icon}
      <span>{title}</span>
      <span aria-label={`${contacts.length} ${title.toLocaleLowerCase("en-US")}`}>
        {contacts.length}
      </span>
    </>
  );
  const list = (
    <ContactList
      contacts={contacts}
      duplicateNameAccountIds={duplicateNameAccountIds}
      empty={empty}
      showProfileDetails={showProfileDetails}
    />
  );

  return (
    <section
      className="contact-section"
      data-contact-state={state}
      aria-label={collapsed ? title : undefined}
    >
      {collapsed ? (
        <details>
          <summary className="contact-section-heading">{heading}</summary>
          {list}
        </details>
      ) : (
        <>
          <h2 className="contact-section-heading">{heading}</h2>
          {list}
        </>
      )}
    </section>
  );
}

function ContactList({
  contacts,
  duplicateNameAccountIds,
  empty,
  showProfileDetails,
}: {
  contacts: ContactSnapshot[];
  duplicateNameAccountIds: Set<string>;
  empty?: string;
  showProfileDetails: boolean;
}) {
  const { messages } = useI18n();
  if (contacts.length === 0) {
    return <p className="empty-list">{empty}</p>;
  }
  return (
    <ul className="contact-list">
      {contacts.map((contact) => {
        const displayName =
          contact.profile?.displayName ?? shortId(contact.accountId);
        return (
          <li key={contact.accountId}>
            <div
              className="contact-avatar"
              data-avatar-source="neutral"
              aria-hidden="true"
            >
              <UserRound size={18} />
            </div>
            <div className="contact-copy">
              <span className="contact-name">
                <strong>{displayName}</strong>
                {duplicateNameAccountIds.has(contact.accountId) && (
                  <code>{shortId(contact.accountId)}</code>
                )}
              </span>
              <span>{messages.people.contactState(contact.state)}</span>
              {showProfileDetails &&
                contact.profile?.about !== null &&
                contact.profile?.about !== undefined && (
                  <span className="contact-about">
                    {contact.profile.about}
                  </span>
                )}
              {showProfileDetails &&
                contact.profile?.status !== null &&
                contact.profile?.status !== undefined && (
                  <span className="contact-profile-status">
                    {messages.people.profileStatus(contact.profile.status)}
                  </span>
                )}
            </div>
          </li>
        );
      })}
    </ul>
  );
}
