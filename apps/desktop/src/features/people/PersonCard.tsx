import { usePersonPresenceLookup } from "../../shared/presence/contactPresenceStore";
import { sharedActivityLabel } from "../../shared/presence/presenceActivity";
import { Ban, Check, EyeOff, MessageCircle, Undo2, UserMinus } from "lucide-react";
import { useNavigate } from "react-router";

import { executeMessagesContactIntent } from "../../app/targets/messagesContactHandoff";
import type { ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { MobilePersonCard } from "../../mobile/MobilePersonCard";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { ProfileSummary } from "../profile/ProfileSummary";
import { AccountIdentity } from "../../shared/ui/identity/AccountIdentity";
import type { RelationshipMutationSession } from "./peopleSessionStore";
import { contactDisplayName, useKnownMemberNames } from "./personName";
import { TrustedFriendTag } from "../../shared/backup/BackupBuddyProfile";

/**
 * The People context column's selected person (design-system 9.6, 10.11):
 * their profile as friends see it (`ProfileSummary`) and what the reader knows of the account with its
 * code (`AccountIdentity`), with Message, Remove friend
 * and Block for an accepted friend, Accept and Ignore for a pending request, or Unblock for a
 * blocked person.
 */
export function PersonCard({
  accountId,
  contact,
  relationship,
  onAction,
  onBlock,
  onUnblock,
  onRemoveFriend,
}: {
  accountId: string;
  contact: ContactSnapshot;
  relationship: RelationshipMutationSession;
  onAction(contact: ContactSnapshot, action: "accept" | "ignore"): void;
  onBlock(contact: ContactSnapshot): void;
  onUnblock(contact: ContactSnapshot): void;
  /** Remove friend (a confirmation first). */
  onRemoveFriend(contact: ContactSnapshot): void;
}) {
  const { messages } = useI18n();
  const text = messages.people;
  const navigate = useNavigate();
  const name = contactDisplayName(contact, useKnownMemberNames(), messages);
  const presenceOf = usePersonPresenceLookup(accountId);
  const shown = presenceOf(contact.accountId, contact.profile?.status ?? null);
  const activity = contact.state === "accepted" ? sharedActivityLabel(shown.presence, messages.presence.activity) : null;
  const busy =
    relationship.contactAccountId === contact.accountId &&
    (relationship.phase === "pending" || relationship.phase === "awaiting_canonical");

  if (isMobileRuntime()) return <MobilePersonCard key={contact.accountId} contact={contact} name={name}
    status={contact.state === "accepted" ? shown.label : null} presence={contact.state === "accepted" ? shown.dot : null} busy={busy}
    onMessage={() => void executeMessagesContactIntent(accountId, contact.accountId, navigate)}
    onRemove={() => onRemoveFriend(contact)} onBlock={() => onBlock(contact)} onUnblock={() => onUnblock(contact)}
    onAccept={() => onAction(contact, "accept")} onIgnore={() => onAction(contact, "ignore")} />;

  return (
    <section
      data-scope="person-card"
      data-part="root"
      aria-labelledby="person-card-name"
      data-contact-account-id={contact.accountId}
      className="hub-has-scope hub-scope-person-card hub-has-part hub-part-root"
    >
      <ProfileSummary
        scope="person-card"
        titleId="person-card-name"
        accountId={contact.accountId}
        name={name}
        presence={contact.state === "accepted" ? shown.dot : null}
        status={contact.state === "accepted" ? shown.label : null}
        activity={activity}
        about={contact.profile?.about ?? null}
        aboutLabel={text.aboutLabel}
        banner={contact.profile?.banner}
        bot={contact.profile?.automated === true}
        ai={contact.profile?.aiOperated === true}
        fields={
          <div data-scope="person-card" data-part="field" data-field="account"
            className="hub-has-scope hub-scope-person-card hub-has-part hub-part-field"
          >
            <dt data-type="section-label">{text.identity.fieldLabel}</dt>
            <dd>
              <AccountIdentity accountId={contact.accountId} claimedName={contact.profile?.displayName ?? null}
                trailing={<TrustedFriendTag peer={contact.accountId} name={name} />} />
            </dd>
          </div>
        }
      />
      <div data-scope="person-card" data-part="actions"
        className="hub-has-scope hub-scope-person-card hub-has-part hub-part-actions"
      >
        {contact.state === "accepted" && (
          <>
            <HubButton
              type="button"
              variant="primary"
              size="sm"
              icon={<MessageCircle aria-hidden="true" />}
              onClick={() => void executeMessagesContactIntent(accountId, contact.accountId, navigate)}
            >
              {text.message}
            </HubButton>
            <HubButton
              type="button"
              variant="ghost"
              size="sm"
              data-tone="danger"
              icon={<UserMinus aria-hidden="true" />}
              disabled={busy}
              onClick={() => onRemoveFriend(contact)}
            >
              {text.removeFriend}
            </HubButton>
            {contact.canBlock && (
              <HubButton
                type="button"
                variant="ghost"
                size="sm"
                data-tone="danger"
                icon={<Ban aria-hidden="true" />}
                data-focus-origin="people-row-actions-trigger"
                onClick={() => onBlock(contact)}
              >
                {text.blockEllipsis}
              </HubButton>
            )}
          </>
        )}
        {contact.state === "blocked" && (
          <HubButton
            type="button"
            variant="secondary"
            size="sm"
            icon={<Undo2 aria-hidden="true" />}
            onClick={() => onUnblock(contact)}
          >
            {text.unblock}
          </HubButton>
        )}
        {contact.state === "pending" && (
          <>
            {contact.canAccept && (
              <HubButton
                type="button"
                variant="primary"
                size="sm"
                state={Boolean(busy && relationship.action === "accept") ? "busy" : "idle"}
                icon={<Check aria-hidden="true" />}
                disabled={busy}
                onClick={() => onAction(contact, "accept")}
              >
                {text.accept}
              </HubButton>
            )}
            {contact.canIgnore && (
              <HubButton
                type="button"
                variant="secondary"
                size="sm"
                disabled={busy}
                icon={<EyeOff aria-hidden="true" />}
                onClick={() => onAction(contact, "ignore")}
              >
                {text.ignore}
              </HubButton>
            )}
          </>
        )}
      </div>
    </section>
  );
}
