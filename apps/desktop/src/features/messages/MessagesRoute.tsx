import { MessageCircle, UserRound } from "lucide-react";
import { useEffect, useRef } from "react";
import { Navigate, Link, useParams } from "react-router";

import {
  buildConversationRoute,
  productLocationState,
  productRoutePaths,
} from "../../app/router/routeDescriptors";
import type { AppSnapshot, ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import { ConversationPanel } from "./ConversationPanel";
import { conversationEligibility } from "./messagesModel";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";

export function MessagesRoute({
  accountId,
  contacts,
  canonicalRevision,
  onSnapshot,
}: {
  accountId: string;
  contacts: ContactSnapshot[];
  canonicalRevision: number;
  onSnapshot(snapshot: AppSnapshot): void;
}) {
  const { messages } = useI18n();
  const { peerAccountId } = useParams<{ peerAccountId?: string }>();
  const eligibility = conversationEligibility(contacts, peerAccountId);
  const headingRef = useRef<HTMLHeadingElement>(null);
  const openInspector = useUtilityStore((state) => state.openInspector);

  useEffect(() => {
    headingRef.current?.focus({ preventScroll: true });
  }, [peerAccountId]);

  if (eligibility.kind === "ineligible") {
    return (
      <Navigate
        to={productRoutePaths.people}
        replace
        state={productLocationState(accountId)}
      />
    );
  }

  if (eligibility.kind === "selection") {
    return (
      <section
        className="messages-route messages-selection"
        aria-labelledby="messages-heading"
      >
        <header className="messages-route-header">
          <div>
            <span>{messages.messages.classicTitle}</span>
            <h1 id="messages-heading" ref={headingRef} tabIndex={-1}>
              {messages.messages.choosePerson}
            </h1>
            <p>{messages.messages.choosePersonDetail}</p>
          </div>
        </header>
        {eligibility.accepted.length === 0 ? (
          <p className="messages-empty">{messages.messages.noAcceptedPeople}</p>
        ) : (
          <ul className="messages-contact-list">
            {eligibility.accepted.map((contact) => {
              const name =
                contact.profile?.displayName ?? shortId(contact.accountId);
              return (
                <li key={contact.accountId}>
                  <Link
                    to={buildConversationRoute(contact.accountId)}
                    state={productLocationState(accountId)}
                    aria-label={messages.messages.openConversation(name)}
                  >
                    <UserRound aria-hidden="true" size={18} />
                    <span>{name}</span>
                    <MessageCircle aria-hidden="true" size={17} />
                  </Link>
                </li>
              );
            })}
          </ul>
        )}
      </section>
    );
  }

  const name =
    eligibility.contact.profile?.displayName ??
    shortId(eligibility.contact.accountId);
  return (
    <section
      className="messages-route messages-conversation"
      aria-labelledby="messages-heading"
      data-peer-account-id={eligibility.contact.accountId}
    >
      <header className="messages-route-header">
        <UserRound aria-hidden="true" size={22} />
        <div>
          <span>{messages.messages.classicTitle}</span>
          <h1 id="messages-heading" ref={headingRef} tabIndex={-1}>
            {messages.messages.conversationWith(name)}
          </h1>
          <p>{messages.messages.localHistoryNotice}</p>
        </div>
        <HubIconButton
          type="button"
          className="message-profile-trigger"
          label={messages.messages.openProfile(name)}
          data-focus-origin="conversation-profile-trigger"
          onClick={() =>
            void openInspector({
              kind: "conversation-profile",
              target: {
                accountId,
                peerAccountId: eligibility.contact.accountId,
              },
              origin: "conversation-profile-trigger",
            })
          }
        >
          <UserRound aria-hidden="true" size={18} />
        </HubIconButton>
      </header>
      <ConversationPanel
        accountId={accountId}
        contact={eligibility.contact}
        canonicalRevision={canonicalRevision}
        onSnapshot={onSnapshot}
      />
    </section>
  );
}
