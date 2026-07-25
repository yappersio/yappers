import {
  Ban,
  Check,
  EyeOff,
  MessageCircle,
  UserRound,
} from "lucide-react";
import { motion } from "motion/react";
import type { ReactNode } from "react";

import type { ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import type {
  RelationshipAction,
  RelationshipMutationSession,
} from "./peopleSessionStore";
import { useMessagesContactPointerSource } from "../../app/targets/useMessagesContactPointerSource";
import { BusyIcon } from "../../shared/ui/icons/HubIcons";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { hubMotionTransitions } from "../../shared/ui/motion/motionConfig";
import { HubRow } from "../../shared/ui/primitive/HubRow";

const MotionHubRow = motion.create(HubRow);

export function ContactSection({
  state,
  title,
  icon,
  contacts,
  duplicateNameAccountIds,
  empty,
  showProfileDetails = true,
  collapsed = false,
  relationship,
  highlightedContactId,
  onHighlightChange,
  messageOwnerAccountId,
  onAction,
  onMessage,
  searchResult = false,
}: {
  state: ContactSnapshot["state"];
  title: string;
  icon: ReactNode;
  contacts: ContactSnapshot[];
  duplicateNameAccountIds: Set<string>;
  empty?: string;
  showProfileDetails?: boolean;
  collapsed?: boolean;
  relationship: RelationshipMutationSession;
  highlightedContactId: string | null;
  onHighlightChange(accountId: string | null): void;
  messageOwnerAccountId?: string;
  onAction(contact: ContactSnapshot, action: RelationshipAction): void;
  onMessage?(contact: ContactSnapshot): void;
  searchResult?: boolean;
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
      relationship={relationship}
      highlightedContactId={highlightedContactId}
      onHighlightChange={onHighlightChange}
      messageOwnerAccountId={messageOwnerAccountId}
      onAction={onAction}
      onMessage={onMessage}
      searchResult={searchResult}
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
  relationship,
  highlightedContactId,
  onHighlightChange,
  messageOwnerAccountId,
  onAction,
  onMessage,
  searchResult,
}: {
  contacts: ContactSnapshot[];
  duplicateNameAccountIds: Set<string>;
  empty?: string;
  showProfileDetails: boolean;
  relationship: RelationshipMutationSession;
  highlightedContactId: string | null;
  onHighlightChange(accountId: string | null): void;
  messageOwnerAccountId?: string;
  onAction(contact: ContactSnapshot, action: RelationshipAction): void;
  onMessage?(contact: ContactSnapshot): void;
  searchResult: boolean;
}) {
  const { messages } = useI18n();
  if (contacts.length === 0) {
    return (
      <HubEmptyState
        className="empty-list"
        description={empty ?? ""}
        role="status"
      />
    );
  }
  return (
    <ul className="contact-list">
      {contacts.map((contact) => {
        const displayName =
          contact.profile?.displayName ?? shortId(contact.accountId);
        const busy =
          relationship.contactAccountId === contact.accountId &&
          (relationship.phase === "pending" ||
            relationship.phase === "awaiting_canonical");
        return (
          <MotionHubRow
            as="li"
            key={contact.accountId}
            className="contact-row"
            layout
            layoutId={`people-contact-${contact.accountId}`}
            initial={false}
            transition={hubMotionTransitions.utility}
            aria-busy={busy || undefined}
            data-contact-account-id={contact.accountId}
            data-people-search-result={searchResult ? "" : undefined}
            tabIndex={searchResult ? 0 : undefined}
            onKeyDown={(event) => {
              if (
                event.target === event.currentTarget &&
                event.key === "Enter" &&
                contact.state === "accepted" &&
                onMessage !== undefined
              ) {
                event.preventDefault();
                onMessage(contact);
              }
            }}
            onPointerEnter={() => onHighlightChange(contact.accountId)}
            onPointerLeave={(event) => {
              if (!event.currentTarget.contains(document.activeElement)) {
                onHighlightChange(null);
              }
            }}
            onFocusCapture={() => onHighlightChange(contact.accountId)}
            onBlurCapture={(event) => {
              if (
                !(event.relatedTarget instanceof Node) ||
                !event.currentTarget.contains(event.relatedTarget)
              ) {
                onHighlightChange(null);
              }
            }}
          >
            {highlightedContactId === contact.accountId && (
              <motion.span
                className="connection-row-highlight"
                layoutId="people-row-highlight"
                transition={hubMotionTransitions.control}
                aria-hidden="true"
              />
            )}
            <HubAvatar
              className="contact-avatar connection-mark"
              label={displayName}
              fallback={displayName}
              icon={<UserRound size={18} />}
              aria-hidden="true"
              data-avatar-source="neutral"
              data-connection-kind="person"
            />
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
            <div className="contact-actions">
              {contact.state === "accepted" && onMessage !== undefined && (
                <ContactMessageAction
                  contact={contact}
                  displayName={displayName}
                  disabled={busy}
                  ownerAccountId={messageOwnerAccountId}
                  onMessage={onMessage}
                />
              )}
              {contact.canAccept && contact.requestId !== null && (
                <button
                  className="contact-action"
                  type="button"
                  onClick={() => onAction(contact, "accept")}
                  aria-label={messages.people.acceptPerson(displayName)}
                  title={messages.people.accept}
                  disabled={busy}
                >
                  {busy && relationship.action === "accept" ? (
                    <BusyIcon
                      className="button-spinner"
                      aria-hidden="true"
                      size={16}
                    />
                  ) : (
                    <Check aria-hidden="true" size={16} />
                  )}
                </button>
              )}
              {contact.canIgnore && contact.requestId !== null && (
                <button
                  className="contact-action"
                  type="button"
                  onClick={() => onAction(contact, "ignore")}
                  aria-label={messages.people.ignorePerson(displayName)}
                  title={messages.people.ignore}
                  disabled={busy}
                >
                  {busy && relationship.action === "ignore" ? (
                    <BusyIcon
                      className="button-spinner"
                      aria-hidden="true"
                      size={16}
                    />
                  ) : (
                    <EyeOff aria-hidden="true" size={16} />
                  )}
                </button>
              )}
              {contact.canBlock && (
                <button
                  className="contact-action danger"
                  type="button"
                  onClick={() => onAction(contact, "block")}
                  aria-label={messages.people.blockPerson(displayName)}
                  title={messages.people.block}
                  disabled={busy}
                >
                  {busy && relationship.action === "block" ? (
                    <BusyIcon
                      className="button-spinner"
                      aria-hidden="true"
                      size={16}
                    />
                  ) : (
                    <Ban aria-hidden="true" size={16} />
                  )}
                </button>
              )}
            </div>
          </MotionHubRow>
        );
      })}
    </ul>
  );
}

function ContactMessageAction({
  contact,
  displayName,
  disabled,
  ownerAccountId,
  onMessage,
}: {
  contact: ContactSnapshot;
  displayName: string;
  disabled: boolean;
  ownerAccountId?: string;
  onMessage(contact: ContactSnapshot): void;
}) {
  const { messages } = useI18n();
  const pointerSource = useMessagesContactPointerSource(
    ownerAccountId ?? "",
    contact.accountId,
    () => onMessage(contact),
  );
  return (
    <button
      className="contact-action"
      type="button"
      {...(ownerAccountId === undefined ? {} : pointerSource)}
      onClick={
        ownerAccountId === undefined
          ? () => onMessage(contact)
          : pointerSource.onClick
      }
      aria-label={messages.people.messagePerson(displayName)}
      title={messages.people.message}
      disabled={disabled}
    >
      <MessageCircle aria-hidden="true" size={16} />
    </button>
  );
}
