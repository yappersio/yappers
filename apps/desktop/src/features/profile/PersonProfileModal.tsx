import { openReport, profileReport } from "../reporting/reportStore";
import "../reporting/reporting.css";
import { MessageCircle } from "lucide-react";
import { useState } from "react";
import { useNavigate } from "react-router";

import { executeMessagesContactIntent } from "../../app/targets/messagesContactHandoff";
import type { ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { MobilePublicProfile } from "../../mobile/MobilePersonCard";
import { usePersonPresenceLookup } from "../../shared/presence/contactPresenceStore";
import { recentPress } from "../../shared/ui/motion/morphOrigin";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { utilityStore } from "../../state/utility/utilityStore";
import { AccountIdentity } from "../../shared/ui/identity/AccountIdentity";
import { contactDisplayName, unnamedContactName, useKnownMemberNames } from "../people/personName";
import { ProfileSummary } from "./ProfileSummary";
import { TrustedFriendTag } from "../../shared/backup/BackupBuddyProfile";

/**
 * Opens the profile of the person `peerAccountId` names, wherever a person is shown (a message's
 * author, a Space member): the reader's own name opens the profile editor instead.
 */
export function openPersonProfile(peerAccountId: string): void {
  const load = canonicalStore.getState().loadState;
  if (load.kind !== "ready" || load.snapshot.account.state !== "ready") return;
  const accountId = load.snapshot.account.accountId;
  void utilityStore.getState().openModal(
    peerAccountId === accountId
      ? { kind: "profile-edit", target: { accountId }, origin: "profile-trigger" }
      : {
          kind: "person-profile",
          target: { accountId, peerAccountId },
          origin: "person-profile-trigger",
        },
  );
}

/**
 * A person's profile card (C25) as a dialog: the banner, avatar, name, status and about a friend's
 * signed card gives, the name a Space member list gives anyone else, what the reader knows of the
 * account with its code (`AccountIdentity`, which copies the full id), and Message for a friend.
 */
export function PersonProfileModal({
  accountId,
  peerAccountId,
  contact,
  onClose,
}: {
  accountId: string;
  peerAccountId: string;
  contact: ContactSnapshot | null;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.people;
  const navigate = useNavigate();
  const memberNames = useKnownMemberNames();
  const presenceOf = usePersonPresenceLookup(accountId);
  const friend = contact?.state === "accepted" ? contact : null;
  const name =
    contact !== null
      ? contactDisplayName(contact, memberNames, messages)
      : (memberNames.get(peerAccountId) ??
        unnamedContactName({ accountId: peerAccountId, state: "pending" }, messages));
  const shown = presenceOf(peerAccountId, friend?.profile?.status ?? null);
  // The card grows out of the name or row the reader pressed (a container transform).
  const [origin] = useState(() => recentPress()?.getBoundingClientRect() ?? null);

  const target = profileReport(peerAccountId, name);
  const footer = friend !== null || target !== null ? (
    <div className="report-profile-actions">
      {friend !== null && (
        <HubButton variant="primary" icon={<MessageCircle aria-hidden="true" />}
          onClick={() => {
            onClose();
            void executeMessagesContactIntent(accountId, peerAccountId, navigate);
          }}>
          {text.message}
        </HubButton>
      )}
      {target !== null && (
        <HubButton variant="danger" size="lg" className="report-action"
          onClick={() => { onClose(); openReport(target); }}>
          {messages.reporting.report}
        </HubButton>
      )}
    </div>
  ) : undefined;

  if (isMobileRuntime()) {
    return (
      <HubDialog open onClose={onClose} size="sm" title={messages.messages.profileEyebrow}
        closeLabel={messages.common.close} initialFocus="close"
        contentProps={{ "data-person-profile": "" }} footer={footer}>
        <MobilePublicProfile
          key={peerAccountId} accountId={peerAccountId} name={name}
          presence={friend === null ? null : shown.dot}
          status={friend === null ? null : shown.label}
          about={friend?.profile?.about ?? null} banner={friend?.profile?.banner}
        />
      </HubDialog>
    );
  }

  return (
    <HubDialog
      open
      onClose={onClose}
      size="sm"
      morphFrom={origin}
      title={<span className="hub-visually-hidden">{name}</span>}
      closeLabel={messages.common.close}
      initialFocus="close"
      contentProps={{ "data-person-profile": "" }}
      footer={footer}
    >
      <section data-scope="person-card" data-part="root" data-placement="dialog"
        data-contact-account-id={peerAccountId}
        className="hub-has-scope hub-scope-person-card hub-has-part hub-part-root"
      >
        <ProfileSummary
          scope="person-card"
          accountId={peerAccountId}
          name={name}
          presence={friend === null ? null : shown.dot}
          status={friend === null ? null : shown.label}
          about={friend?.profile?.about ?? null}
          aboutLabel={text.aboutLabel}
          banner={friend?.profile?.banner}
          fields={
            <div data-scope="person-card" data-part="field" data-field="account"
              className="hub-has-scope hub-scope-person-card hub-has-part hub-part-field"
            >
              <dt data-type="section-label">{text.identity.fieldLabel}</dt>
              <dd>
                <AccountIdentity accountId={peerAccountId} claimedName={friend === null ? name : null}
                  trailing={<TrustedFriendTag peer={peerAccountId} name={name} />} />
              </dd>
            </div>
          }
        />
      </section>
    </HubDialog>
  );
}
