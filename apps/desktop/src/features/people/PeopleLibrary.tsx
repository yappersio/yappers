import { useEffect, useMemo, useState } from "react";
import { useNavigate } from "react-router";

import { ContextSlot, useContextColumn } from "../../app/shell/RegionSlots";
import { setFriendRequestPrefill } from "../../app/open-intents/friendRequestPrefill";
import { isFriendInvite } from "../../app/open-intents/parseOpenIntent";
import { executeMessagesContactIntent } from "../../app/targets/messagesContactHandoff";
import {
  acceptContact,
  commandErrorCode,
  ignoreContact,
  prepareFriendInvite,
  type AppSnapshot,
  type ContactSnapshot,
  type ProfileSnapshot,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { useNetworkPhase } from "../../shared/network/useNetworkPhase";
import { useDecor } from "../../shared/theme/decorSlots";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { toast } from "../../shared/ui/overlay/toast";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import {
  utilityStore,
  useUtilityStore,
} from "../../state/utility/utilityStore";
import { personCallLinesNow } from "../calls/callImpact";
import { deviceDisplayName } from "../devices/deviceModel";
import { initialFriendRequestSession } from "./friendRequestSession";
import { buildPeopleLibrary, countIncomingFriendRequests } from "./peopleModel";
import { PeopleList, type PeopleCollection } from "./PeopleList";
import { PeopleNav } from "./PeopleNav";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { MobileFriendsToolbar } from "../../mobile/MobileFriendsToolbar";
import { PersonCard } from "./PersonCard";
import { useAddPerson } from "./useAddPerson";
import {
  peopleSessionStore,
  usePeopleSessionStore,
  type RelationshipMutationSession,
} from "./peopleSessionStore";
import { contactDisplayName, useKnownMemberNames } from "./personName";
import { isContactFriend, removeFriendRequest, runRemoveFriend } from "./removeFriend";
import { isContactBlocked, runUnblockContact, unblockContactRequest } from "./unblockContact";
import { removeIgnoredRequestConfirm } from "./removeIgnoredRequest";

/**
 * People (design-system 9.6, 10.11): `PeopleNav` (collections, invite block)
 * in the nav column, the search and the active collection's rows on the
 * stage (`PeopleList`), and the `ContextCard` slot followed by the selected
 * person (`PersonCard`) in the context column; while nobody is selected, the
 * row a pointer or focus rests on previews there. Unblock asks first
 * (`unblockContact.ts`) and refreshes the lists from the snapshot it returns.
 */
export function PeopleLibrary({
  accountId,
  profile,
  friendInvite,
  contacts,
  onSnapshot,
  initialCollection = "accepted",
}: {
  accountId: string;
  profile: ProfileSnapshot | null;
  friendInvite: string | null;
  contacts: ContactSnapshot[];
  onSnapshot(snapshot: AppSnapshot): void;
  initialCollection?: PeopleCollection;
}) {
  const { messages } = useI18n();
  const navigate = useNavigate();
  const [query, setQuery] = useState("");
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [preparingInvite, setPreparingInvite] = useState(false);
  const [collection, setCollection] = useState<PeopleCollection>(initialCollection);
  const [highlightedContactId, setHighlightedContactId] = useState<string | null>(null);
  const [selectedContactId, setSelectedContactId] = useState<string | null>(null);
  const context = useContextColumn();
  const sessionAccountId = usePeopleSessionStore((state) => state.accountId);
  const storedRequestSession = usePeopleSessionStore((state) => state.request);
  const relationship = usePeopleSessionStore((state) => state.relationship);
  const requestSession = sessionAccountId === accountId ? storedRequestSession : initialFriendRequestSession;
  const openModal = useUtilityStore((state) => state.openModal);
  const confirm = useConfirm();
  const memberNames = useKnownMemberNames();
  const addPerson = useAddPerson(accountId);
  const library = useMemo(() => buildPeopleLibrary(contacts, query), [contacts, query]);
  const network = useNetworkPhase();
  // The long invite prepares itself once the network runs; a failure leaves Retry to the reader.
  const [inviteAttempted, setInviteAttempted] = useState(false);
  const friendInviteProposal = isFriendInvite(query.trim());
  const friendInviteActionAvailable = friendInviteProposal && profile !== null;

  useEffect(() => {
    peopleSessionStore.getState().activate(accountId);
    return () => {
      const modal = utilityStore.getState().modal;
      if (
        modal.status === "open" &&
        (modal.descriptor.kind === "friend-request" ||
          modal.descriptor.kind === "friend-code-qr" ||
          modal.descriptor.kind === "block-contact") &&
        modal.descriptor.target.accountId === accountId
      ) {
        utilityStore.getState().closeModal(modal.sessionId, "invalid-target-or-system");
      }
      peopleSessionStore.getState().deactivate(accountId);
    };
  }, [accountId]);
  useEffect(() => {
    peopleSessionStore.getState().reconcileRelationship(accountId, contacts);
  }, [accountId, contacts]);

  useEffect(() => {
    if (friendInvite !== null || inviteAttempted || network !== "ready") return;
    setInviteAttempted(true);
    void prepareInvite();
  }, [friendInvite, inviteAttempted, network]);

  async function prepareInvite() {
    if (preparingInvite) return;
    setPreparingInvite(true);
    setErrorCode(null);
    try {
      onSnapshot(await prepareFriendInvite());
    } catch (error) {
      setErrorCode(commandErrorCode(error));
    } finally {
      setPreparingInvite(false);
    }
  }

  async function runRelationshipAction(contact: ContactSnapshot, action: "accept" | "ignore") {
    const requestId = contact.requestId;
    if (action === "accept" && (!contact.canAccept || requestId === null)) return;
    if (action === "ignore" && (!contact.canIgnore || requestId === null)) return;
    const session = peopleSessionStore.getState();
    const generation = session.beginRelationship(accountId, contact.accountId, action, contact.state);
    try {
      let response: AppSnapshot | Awaited<ReturnType<typeof acceptContact>>;
      switch (action) {
        case "accept":
          if (requestId === null) return;
          response = await acceptContact(requestId);
          break;
        case "ignore":
          if (requestId === null) return;
          response = await ignoreContact(contact.accountId, requestId);
          break;
      }
      const current = peopleSessionStore.getState();
      if (!current.isRelationshipCurrent(accountId, contact.accountId, generation)) return;
      const snapshot = "snapshot" in response ? response.snapshot : response;
      current.settleRelationship(accountId, contact.accountId, generation);
      onSnapshot(snapshot);
      current.reconcileRelationship(accountId, snapshot.account.state === "ready" ? snapshot.account.contacts : []);
    } catch (error) {
      const code = commandErrorCode(error);
      const current = peopleSessionStore.getState();
      if (!current.isRelationshipCurrent(accountId, contact.accountId, generation)) return;
      if (code === "friend_request_not_synced") {
        current.completeRelationship(accountId, contact.accountId, generation);
        toast.show({ tone: "info", title: messages.people.relationshipError(code) });
      } else {
        current.failRelationship(accountId, contact.accountId, generation, code);
      }
    }
  }

  function openBlockContact(contact: ContactSnapshot) {
    if (!contact.canBlock) return;
    void openModal({
      kind: "block-contact",
      target: { accountId, peerAccountId: contact.accountId },
      origin: "people-row-actions-trigger",
    });
  }

  function requestUnblock(contact: ContactSnapshot) {
    if (contact.state !== "blocked") return;
    const peerAccountId = contact.accountId;
    const text = messages.people;
    void confirm(
      unblockContactRequest(
        peerAccountId,
        contactDisplayName(contact, memberNames),
        text,
        () => runUnblockContact(peerAccountId, onSnapshot, text),
        () => isContactBlocked(peerAccountId),
      ),
    );
  }

  function requestRemoveIgnored(contact: ContactSnapshot) {
    if (contact.state !== "ignored" || contact.requestId === null) return;
    void confirm(
      removeIgnoredRequestConfirm(
        contact.accountId,
        contact.requestId,
        contactDisplayName(contact, memberNames),
        messages.people,
        onSnapshot,
      ),
    );
  }

  function requestRemoveFriend(contact: ContactSnapshot) {
    if (contact.state !== "accepted") return;
    const peerAccountId = contact.accountId;
    const text = messages.people;
    const name = contactDisplayName(contact, memberNames);
    void confirm(
      removeFriendRequest(
        peerAccountId,
        name,
        text,
        () => runRemoveFriend(peerAccountId, onSnapshot, text),
        () => isContactFriend(peerAccountId),
        personCallLinesNow(messages.calls, name, peerAccountId, false),
      ),
    );
  }

  function openAddFriend() {
    setErrorCode(null);
    addPerson();
  }

  function addUsingInvite() {
    setFriendRequestPrefill(accountId, query.trim());
    void openModal({ kind: "friend-request", target: { accountId }, origin: "add-person-trigger" });
  }

  function selectContact(contactAccountId: string | null) {
    setSelectedContactId(contactAccountId);
    // The narrow layout's sheet follows the selection; a docked column stays as the user left it.
    if (contactAccountId !== null) context.reveal();
    else if (context.mode === "overlay") context.hide();
  }

  // A pinned person wins over a preview; one who leaves the contacts leaves the card too.
  const shown =
    contacts.find((contact) => contact.accountId === selectedContactId) ??
    contacts.find((contact) => contact.accountId === highlightedContactId) ??
    null;

  return (
    <>
      <PeopleNav
        accountId={accountId}
        profile={profile}
        friendInvite={friendInvite}
        incomingPendingCount={countIncomingFriendRequests(contacts)}
        active={collection}
        onSelectCollection={setCollection}
        onAddFriend={openAddFriend}
        onPrepareInvite={() => void prepareInvite()}
        preparingInvite={preparingInvite || (friendInvite === null && !inviteAttempted)}
      />
      {isMobileRuntime() && initialCollection !== "blocked" && <MobileFriendsToolbar key={accountId} active={collection} count={countIncomingFriendRequests(contacts)}
        query={query} onQueryChange={setQuery} onSelect={setCollection} onAdd={openAddFriend} />}
      <PeopleList
        accountId={accountId}
        collection={collection}
        library={library}
        query={query}
        onQueryChange={setQuery}
        requestSession={requestSession}
        relationship={relationship}
        highlightedContactId={highlightedContactId}
        onHighlightChange={setHighlightedContactId}
        selectedContactId={selectedContactId}
        onSelect={selectContact}
        onAction={(contact, action) => void runRelationshipAction(contact, action)}
        onBlock={openBlockContact}
        onUnblock={requestUnblock}
        onRemoveFriend={requestRemoveFriend}
        onRemoveIgnored={requestRemoveIgnored}
        onMessage={(contact) => executeMessagesContactIntent(accountId, contact.accountId, navigate)}
        friendInviteActionAvailable={friendInviteActionAvailable}
        onAddUsingInvite={addUsingInvite}
        errorCode={errorCode}
        relationshipErrorCode={
          relationship.accountId === accountId && relationship.phase === "error" ? relationship.errorCode : null
        }
      />
      <ContextSlot title={messages.people.title}>
        <PeopleContext
          accountId={accountId}
          shown={shown}
          relationship={relationship}
          onAction={(contact, action) => void runRelationshipAction(contact, action)}
          onBlock={openBlockContact}
          onUnblock={requestUnblock}
          onRemoveFriend={requestRemoveFriend}
        />
      </ContextSlot>
    </>
  );
}

function PeopleContext({
  accountId,
  shown,
  relationship,
  onAction,
  onBlock,
  onUnblock,
  onRemoveFriend,
}: {
  accountId: string;
  shown: ContactSnapshot | null;
  relationship: RelationshipMutationSession;
  onAction(contact: ContactSnapshot, action: "accept" | "ignore"): void;
  onBlock(contact: ContactSnapshot): void;
  onUnblock(contact: ContactSnapshot): void;
  onRemoveFriend(contact: ContactSnapshot): void;
}) {
  const { messages } = useI18n();
  const ContextCard = useDecor("ContextCard");
  const backend = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.backend
      : null,
  );
  const devices = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.devices
      : null,
  );

  return (
    <div data-scope="people-context" data-part="root"
      className="hub-empty-body hub-has-scope hub-scope-people-context hub-has-part hub-part-root"
    >
      {backend !== null && (
        <ContextCard
          network={{
            network: backend.network.state,
            storageDegraded: backend.contentStorageDegraded,
          }}
          voiceLinks={null}
          devices={(devices?.items ?? []).map((device) => ({
            id: `${device.deviceId}:${device.deviceGeneration}`,
            label: deviceDisplayName(device, devices?.items ?? [], messages.devices),
            state: device.status,
            local: device.isLocal,
          }))}
        />
      )}
      {shown === null ? (
        <p data-scope="people-context" data-part="empty" data-type="caption"
          className="hub-empty-region hub-has-scope hub-scope-people-context hub-has-part hub-part-empty"
        >
          {messages.people.contextEmpty}
        </p>
      ) : (
        <PersonCard
          key={shown.accountId}
          accountId={accountId}
          contact={shown}
          relationship={relationship}
          onAction={onAction}
          onBlock={onBlock}
          onUnblock={onUnblock}
          onRemoveFriend={onRemoveFriend}
        />
      )}
    </div>
  );
}
