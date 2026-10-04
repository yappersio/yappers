import { usePersonPresenceLookup } from "../../shared/presence/contactPresenceStore";
import { Ban, Check, EyeOff, MessageCircle, Undo2 } from "lucide-react";
import { useNavigate } from "react-router";

import { executeMessagesContactIntent } from "../../app/targets/messagesContactHandoff";
import type { ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { userTextLang } from "../../shared/theme/userTextLang";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCopyField } from "../../shared/ui/primitive/HubCopyField";
import type { RelationshipMutationSession } from "./peopleSessionStore";
import { contactDisplayName, useKnownMemberNames } from "./personName";

/**
 * The People context column's selected person (design-system 9.6, 10.11):
 * avatar, name, status, about and account id, with Message and Block for an
 * accepted friend, Accept and Ignore for a pending request, or Unblock for a
 * blocked person.
 */
export function PersonCard({
  accountId,
  contact,
  relationship,
  onAction,
  onBlock,
  onUnblock,
}: {
  accountId: string;
  contact: ContactSnapshot;
  relationship: RelationshipMutationSession;
  onAction(contact: ContactSnapshot, action: "accept" | "ignore"): void;
  onBlock(contact: ContactSnapshot): void;
  onUnblock(contact: ContactSnapshot): void;
}) {
  const { messages } = useI18n();
  const text = messages.people;
  const navigate = useNavigate();
  const name = contactDisplayName(contact, useKnownMemberNames());
  const presenceOf = usePersonPresenceLookup(accountId);
  const shown = presenceOf(contact.accountId, contact.profile?.status ?? null);
  const about = contact.profile?.about ?? null;
  const busy =
    relationship.contactAccountId === contact.accountId &&
    (relationship.phase === "pending" || relationship.phase === "awaiting_canonical");

  return (
    <section
      data-scope="person-card"
      data-part="root"
      aria-labelledby="person-card-name"
      data-contact-account-id={contact.accountId}
      className="hub-has-scope hub-scope-person-card hub-has-part hub-part-root"
    >
      <div data-scope="person-card" data-part="identity"
        className="hub-has-scope hub-scope-person-card hub-has-part hub-part-identity"
      >
        <HubAvatar seed={contact.accountId} name={name} presence={contact.state === "accepted" ? shown.dot : null} size="2xl" standalone={false} />
        <h3
          id="person-card-name"
          data-scope="person-card"
          data-part="name"
          data-type="space-title"
          lang={userTextLang(name)}
          className="hub-has-scope hub-scope-person-card hub-has-part hub-part-name"
        >
          {name}
        </h3>
        {contact.state === "accepted" && shown.label.length > 0 && (
          <p data-scope="person-card" data-part="status" data-type="caption" dir="auto"
            className="hub-has-scope hub-scope-person-card hub-has-part hub-part-status"
          >
            {shown.label}
          </p>
        )}
      </div>
      <dl data-scope="person-card" data-part="fields"
        className="hub-has-scope hub-scope-person-card hub-has-part hub-part-fields"
      >
        <div data-scope="person-card" data-part="field"
          className="hub-has-scope hub-scope-person-card hub-has-part hub-part-field"
        >
          <dt data-type="section-label">{text.aboutLabel}</dt>
          <dd data-type="body" dir="auto" data-empty={about === null || about.length === 0 ? "" : undefined}>
            {about === null || about.length === 0 ? text.notProvided : about}
          </dd>
        </div>
        <div data-scope="person-card" data-part="field" data-field="account"
          className="hub-has-scope hub-scope-person-card hub-has-part hub-part-field"
        >
          <dt data-type="section-label">{text.accountIdLabel}</dt>
          <dd>
            <HubCopyField
              value={contact.accountId}
              label={text.accountIdLabel}
              copyLabel={messages.ui.copyField.copy}
              copiedLabel={messages.ui.copyField.copied}
              failedLabel={messages.ui.copyField.failed}
              format="middle"
            />
          </dd>
        </div>
      </dl>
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
            {contact.canBlock && (
              <HubButton
                type="button"
                variant="quiet"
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
                busy={busy && relationship.action === "accept"}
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
