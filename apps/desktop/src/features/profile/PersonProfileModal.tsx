import { openReport, profileReport } from "../reporting/reportStore";
import "../reporting/reporting.css";
import { MessageCircle, UserPlus } from "lucide-react";
import { useState, type ReactNode } from "react";
import { useNavigate } from "react-router";

import { useSpacePresence } from "../../app/shell/spacePresence";
import { executeMessagesContactIntent } from "../../app/targets/messagesContactHandoff";
import type { ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { MobilePublicProfile } from "../../mobile/MobilePersonCard";
import { usePersonPresenceLookup } from "../../shared/presence/contactPresenceStore";
import { activityText } from "../../shared/presence/presenceActivity";
import { recentPress } from "../../shared/ui/motion/morphOrigin";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { canonicalStore, useCanonicalStore } from "../../state/canonical/canonicalStore";
import { announceMessage } from "../../shared/ui/primitive/liveAnnouncer";
import { deriveFriendRequestOutcome, FRIEND_REQUEST_NOTICE_MS, friendRequestNotice } from "../people/friendRequestSession";
import { runMemberFriendRequest } from "../scopedSpaces/memberRelation";
import { useAccountHints } from "../people/useAccountHints";
import { utilityStore } from "../../state/utility/utilityStore";
import { AccountIdentity } from "../../shared/ui/identity/AccountIdentity";
import { contactDisplayName, unnamedContactName, useKnownMemberNames } from "../people/personName";
import { isAiBotAccount, isBotAccount, useKnownAiBots, useKnownBots } from "../people/automatedAccounts";
import { FriendSafetyEntry, VerifiedFriendTag } from "../friendSafety/FriendSafetyWords";
import { ProfileSummary } from "./ProfileSummary";
import { BotProfileCommands } from "../scopedSpaces/botCommands/BotProfileCommands";
import { TrustedFriendTag } from "../../shared/backup/BackupBuddyProfile";

/**
 * Opens the profile of the person `peerAccountId` names, wherever a person is shown (a message's
 * author, a Space member): the reader's own name opens the profile editor instead. `spaceId` is
 * the Space the profile was opened from, when there is one; Add friend sends through that Space.
 */
export function openPersonProfile(peerAccountId: string, spaceId?: string): void {
  const load = canonicalStore.getState().loadState;
  if (load.kind !== "ready" || load.snapshot.account.state !== "ready") return;
  const accountId = load.snapshot.account.accountId;
  void utilityStore.getState().openModal(
    peerAccountId === accountId
      ? { kind: "profile-edit", target: { accountId }, origin: "profile-trigger" }
      : {
          kind: "person-profile",
          target: { accountId, peerAccountId, ...(spaceId === undefined ? {} : { spaceId }) },
          origin: "person-profile-trigger",
        },
  );
}

/** The name, contact card and presence a person profile draws, wherever it is hosted. */
export function usePersonProfileDetails(
  accountId: string,
  peerAccountId: string,
  contact: ContactSnapshot | null,
) {
  const { messages } = useI18n();
  const text = messages.people;
  const memberNames = useKnownMemberNames();
  const knownBots = useKnownBots();
  const knownAiBots = useKnownAiBots();
  const presenceOf = usePersonPresenceLookup(accountId);
  const friend = contact?.state === "accepted" ? contact : null;
  const name =
    contact !== null
      ? contactDisplayName(contact, memberNames, messages)
      : (memberNames.get(peerAccountId) ??
        unnamedContactName({ accountId: peerAccountId, state: "pending" }, messages));
  const shown = presenceOf(peerAccountId, friend?.profile?.status ?? null);
  const bot = isBotAccount(peerAccountId, contact, knownBots);
  const ai = bot && isAiBotAccount(peerAccountId, contact, knownAiBots);
  const activity =
    shown.presence?.state === "online" && !shown.presence.hidden && shown.presence.activity != null
      ? activityText(shown.presence.activity, messages.presence.activity)
      : null;
  return { messages, text, friend, name, shown, bot, ai, activity };
}

/**
 * A person's profile card (C25): the banner, avatar, name, status and about a friend's signed card
 * gives, the name a Space member list gives anyone else, and what the reader knows of the account
 * with its code (`AccountIdentity`, which copies the full id). The dialog and the desktop popover
 * draw this same card.
 */
export function PersonProfileCard({
  accountId,
  peerAccountId,
  contact,
  titleId,
  placement = "dialog",
  spaceId,
}: {
  accountId: string;
  peerAccountId: string;
  contact: ContactSnapshot | null;
  /** The Space the card opened in: a bot's card there lists its commands and what it can do. */
  spaceId?: string;
  /** The profile name's id, for a host that names its dialog from it. */
  titleId?: string;
  placement?: "dialog" | "popover";
}) {
  const { text, friend, name, shown, bot, ai, activity } = usePersonProfileDetails(
    accountId,
    peerAccountId,
    contact,
  );
  return (
    <section data-scope="person-card" data-part="root" data-placement={placement}
      data-contact-account-id={peerAccountId}
      className="hub-has-scope hub-scope-person-card hub-has-part hub-part-root"
    >
      <ProfileSummary
        scope="person-card"
        titleId={titleId}
        accountId={peerAccountId}
        name={name}
        presence={friend === null ? null : shown.dot}
        status={friend === null ? null : shown.label}
        activity={friend === null ? null : activity}
        about={friend?.profile?.about ?? null}
        aboutLabel={text.aboutLabel}
        banner={friend?.profile?.banner}
        bot={bot}
        ai={ai}
        fields={
          <div data-scope="person-card" data-part="field" data-field="account"
            className="hub-has-scope hub-scope-person-card hub-has-part hub-part-field"
          >
            <dt data-type="section-label">{text.identity.fieldLabel}</dt>
            <dd>
              <AccountIdentity accountId={peerAccountId} claimedName={friend === null ? name : null}
                trailing={
                  <>
                    <VerifiedFriendTag accountId={accountId} peerAccountId={peerAccountId}
                      friend={friend !== null} />
                    <TrustedFriendTag peer={peerAccountId} name={name} />
                  </>
                } />
            </dd>
          </div>
        }
      />
      <FriendSafetyEntry
        accountId={accountId}
        peerAccountId={peerAccountId}
        name={name}
        friend={friend !== null}
      />
      {bot && spaceId !== undefined && (
        <BotProfileCommands accountId={accountId} spaceId={spaceId} botAccountId={peerAccountId} botName={name} />
      )}
    </section>
  );
}

/**
 * A person's profile actions: Message for a friend, Add friend through the Space the reader shares
 * with them (sent as the member list's own Add friend is; a refusal stays under the actions with
 * its reason and the way around it, never dropped, test 0.0.1 #150), and Report. Null when there
 * is nothing the reader can do.
 */
export function usePersonProfileActions({
  accountId,
  peerAccountId,
  name,
  contact,
  spaceId,
  onClose,
}: {
  accountId: string;
  peerAccountId: string;
  name: string;
  contact: ContactSnapshot | null;
  /** The Space the profile was opened from, when it was opened from one (#224). */
  spaceId?: string;
  onClose(): void;
}): ReactNode {
  const { messages } = useI18n();
  const text = messages.people;
  const navigate = useNavigate();
  const friend = contact?.state === "accepted" ? contact : null;
  const target = profileReport(peerAccountId, name);
  const add = useProfileAddFriend(accountId, peerAccountId, name, contact, spaceId);
  if (friend === null && target === null && add === null) return null;
  return (
    <div className="report-profile-actions">
      {add !== null && (add.askCode ? (
        <HubButton variant="primary" icon={<UserPlus aria-hidden="true" />}
          onClick={() => {
            onClose();
            void utilityStore.getState().openModal({
              kind: "friend-request",
              target: { accountId },
              origin: "add-person-trigger",
            });
          }}>
          {text.askForFriendCode}
        </HubButton>
      ) : (
        <HubButton variant="primary" icon={<UserPlus aria-hidden="true" />} state={Boolean(add.sending) ? "busy" : "idle"}
          onClick={add.send}>
          {messages.scopedSpaces.memberAddFriend}
        </HubButton>
      ))}
      {add?.failure != null && <p role="alert" data-type="caption" className="person-card-add-failure">
        {text.error(add.failure)}
      </p>}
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
  );
}

/**
 * A person's profile card as a dialog: the same card and actions a popover draws, for the phone and
 * for the places that still ask for a modal. The card grows out of the name or row the reader
 * pressed (a container transform).
 */
export function PersonProfileModal({
  accountId,
  peerAccountId,
  contact,
  spaceId,
  onClose,
}: {
  accountId: string;
  peerAccountId: string;
  contact: ContactSnapshot | null;
  spaceId?: string;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const { friend, name, shown, bot, ai, activity } = usePersonProfileDetails(accountId, peerAccountId, contact);
  const [origin] = useState(() => recentPress()?.getBoundingClientRect() ?? null);
  const actions = usePersonProfileActions({ accountId, peerAccountId, name, contact, spaceId, onClose });

  if (isMobileRuntime()) {
    return (
      <HubDialog open onClose={onClose} size="sm" title={messages.messages.profileEyebrow}
        closeLabel={messages.common.close} initialFocus="close"
        contentProps={{ "data-person-profile": "" }} footer={actions ?? undefined}>
        <MobilePublicProfile
          key={peerAccountId} accountId={peerAccountId} name={name}
          presence={friend === null ? null : shown.dot}
          status={friend === null ? null : shown.label}
          activity={friend === null ? null : activity}
          about={friend?.profile?.about ?? null} banner={friend?.profile?.banner} bot={bot} ai={ai}
        />
        {bot && spaceId !== undefined && (
          <BotProfileCommands accountId={accountId} spaceId={spaceId} botAccountId={peerAccountId} botName={name} />
        )}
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
      footer={actions ?? undefined}
    >
      <PersonProfileCard
        accountId={accountId}
        peerAccountId={peerAccountId}
        contact={contact}
        placement="dialog"
        spaceId={spaceId}
      />
    </HubDialog>
  );
}

/**
 * Add friend on a person's card: offered for someone who is no friend, no pending request and not
 * blocked, whom the reader shares a Space with (the request goes through that Space's member card,
 * `runMemberFriendRequest`). Null when it is not offered. A refusal is kept as its error code.
 */
function useProfileAddFriend(
  accountId: string,
  peerAccountId: string,
  name: string,
  contact: ContactSnapshot | null,
  spaceId?: string,
) {
  const { messages } = useI18n();
  const hints = useAccountHints(peerAccountId);
  // #224: the Space the profile was opened from; another shared Space only when it was opened
  // somewhere else (a message, a call) that does not name one.
  const sharedSpaceId = spaceId ??
    hints.find((hint) => hint.kind === "sharedSpaces")?.spaces[0]?.spaceId ?? null;
  // The Space's own presence knows every member, friends or not; the contact lane is the fallback.
  const spacePresence = useSpacePresence(accountId, sharedSpaceId);
  const memberPresence = spacePresence?.members.find((member) => member.accountId === peerAccountId);
  const presenceOf = usePersonPresenceLookup(accountId);
  const presence = presenceOf(peerAccountId, contact?.profile?.status ?? null).presence;
  const offline = memberPresence !== undefined ? !memberPresence.online : presence?.state === "offline";
  const localName = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.profile?.displayName ?? null : null);
  const acceptSnapshot = useCanonicalStore((state) => state.acceptSnapshot);
  const [sending, setSending] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const offered = contact === null || contact.state === "ignored";
  if (!offered || sharedSpaceId === null) return null;
  return {
    sending,
    failure,
    /** #224: an offline member would leave the request waiting; offer the friend-code path instead. */
    askCode: offline,
    send() {
      setSending(true);
      setFailure(null);
      void runMemberFriendRequest(sharedSpaceId, peerAccountId, localName, acceptSnapshot)
        .then((result) => {
          setSending(false);
          if (result.errorCode !== null) {
            setFailure(result.errorCode);
          } else if (result.notice !== null) {
            const copy = messages.people.requestNotice[result.notice];
            toast.show({
              tone: "warning", title: copy.title, description: copy.detail,
              duration: FRIEND_REQUEST_NOTICE_MS, owner: "friend-request",
            });
          } else {
            announceMessage(messages.shortCodes.memberRequestSent(name));
          }
        });
    },
  };
}
