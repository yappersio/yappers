import {
  Ban,
  Clock3,
  Copy,
  EyeOff,
  Plus,
  QrCode,
  RefreshCw,
  Search,
  UsersRound,
} from "lucide-react";
import { LayoutGroup } from "motion/react";
import { useEffect, useMemo, useRef, useState } from "react";
import { useNavigate } from "react-router";

import { productLocationState } from "../../app/router/routeDescriptors";
import { executeMessagesContactIntent } from "../../app/targets/messagesContactHandoff";
import {
  acceptContact,
  blockContact,
  commandErrorCode,
  ignoreContact,
  publishFriendCode,
  type AppSnapshot,
  type ContactSnapshot,
  type ProfileSnapshot,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import {
  utilityStore,
  useUtilityStore,
} from "../../state/utility/utilityStore";
import { ContactSection } from "./ContactSection";
import { FriendRequestOutcomePanel } from "./FriendRequestOutcomePanel";
import { initialFriendRequestSession } from "./friendRequestSession";
import { buildPeopleLibrary } from "./peopleModel";
import {
  peopleSessionStore,
  usePeopleSessionStore,
  type RelationshipAction,
} from "./peopleSessionStore";

export function PeopleLibrary({
  accountId,
  profile,
  friendCode,
  contacts,
  onSnapshot,
}: {
  accountId: string;
  profile: ProfileSnapshot | null;
  friendCode: string | null;
  contacts: ContactSnapshot[];
  onSnapshot(snapshot: AppSnapshot): void;
}) {
  const { messages } = useI18n();
  const navigate = useNavigate();
  const headingRef = useRef<HTMLHeadingElement>(null);
  const [query, setQuery] = useState("");
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [publishingCode, setPublishingCode] = useState(false);
  const [copyStatus, setCopyStatus] = useState<"idle" | "copied">("idle");
  const [highlightedContactId, setHighlightedContactId] = useState<
    string | null
  >(null);
  const sessionAccountId = usePeopleSessionStore((state) => state.accountId);
  const storedRequestSession = usePeopleSessionStore((state) => state.request);
  const relationship = usePeopleSessionStore((state) => state.relationship);
  const requestSession =
    sessionAccountId === accountId
      ? storedRequestSession
      : initialFriendRequestSession;
  const openModal = useUtilityStore((state) => state.openModal);
  const library = useMemo(
    () => buildPeopleLibrary(contacts, query),
    [contacts, query],
  );

  useEffect(() => {
    peopleSessionStore.getState().activate(accountId);
    headingRef.current?.focus({ preventScroll: true });
    return () => {
      const modal = utilityStore.getState().modal;
      if (
        modal.status === "open" &&
        (modal.descriptor.kind === "friend-request" ||
          modal.descriptor.kind === "friend-code-qr") &&
        modal.descriptor.target.accountId === accountId
      ) {
        utilityStore.getState().closeModal(modal.sessionId);
      }
      peopleSessionStore.getState().deactivate(accountId);
    };
  }, [accountId]);
  useEffect(() => {
    setCopyStatus("idle");
  }, [friendCode]);
  useEffect(() => {
    peopleSessionStore
      .getState()
      .reconcileRelationship(accountId, contacts);
  }, [accountId, contacts]);

  async function publishCode() {
    if (publishingCode) return;
    setPublishingCode(true);
    setErrorCode(null);
    try {
      onSnapshot(await publishFriendCode());
    } catch (error) {
      setErrorCode(commandErrorCode(error));
    } finally {
      setPublishingCode(false);
    }
  }

  async function copyFriendCode() {
    if (friendCode === null) return;
    setErrorCode(null);
    try {
      await navigator.clipboard.writeText(friendCode);
      setCopyStatus("copied");
    } catch {
      setErrorCode("clipboard_write_failed");
    }
  }

  async function runRelationshipAction(
    contact: ContactSnapshot,
    action: RelationshipAction,
  ) {
    const requestId = contact.requestId;
    if (action === "accept" && (!contact.canAccept || requestId === null)) return;
    if (action === "ignore" && (!contact.canIgnore || requestId === null)) return;
    if (action === "block" && !contact.canBlock) return;
    const session = peopleSessionStore.getState();
    const generation = session.beginRelationship(
      accountId,
      contact.accountId,
      action,
      contact.state,
    );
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
        case "block":
          response = await blockContact(contact.accountId);
          break;
      }
      const current = peopleSessionStore.getState();
      if (
        !current.isRelationshipCurrent(
          accountId,
          contact.accountId,
          generation,
        )
      ) {
        return;
      }
      const snapshot = "snapshot" in response ? response.snapshot : response;
      current.settleRelationship(
        accountId,
        contact.accountId,
        generation,
      );
      onSnapshot(snapshot);
      current.reconcileRelationship(
        accountId,
        snapshot.account.state === "ready"
          ? snapshot.account.contacts
          : [],
      );
    } catch (error) {
      peopleSessionStore.getState().failRelationship(
        accountId,
        contact.accountId,
        generation,
        commandErrorCode(error),
      );
    }
  }

  return (
    <>
      <section
        className="friends-main"
        aria-labelledby="people-heading"
        data-space-surface="gated"
      >
        <div className="friends-header">
          <div>
            <div className="friends-title-row">
              <div>
                <h1 id="people-heading" ref={headingRef} tabIndex={-1}>
                  {messages.people.title}
                </h1>
                <p>
                  {messages.people.librarySummary(
                    library.accepted.length,
                    library.pending.length,
                  )}
                </p>
              </div>
              <button
                className="icon-button compact-icon-button"
                type="button"
                onClick={() => {
                  setErrorCode(null);
                  void openModal({
                    kind: "friend-request",
                    target: { accountId },
                    origin: "add-person-trigger",
                  });
                }}
                aria-label={messages.people.addFriend}
                title={messages.people.addFriend}
                disabled={profile === null}
                data-focus-origin="add-person-trigger"
              >
                <Plus aria-hidden="true" size={18} />
              </button>
            </div>
            {profile === null && (
              <p>{messages.people.profileRequiredForRequest}</p>
            )}
          </div>
          <div className="friend-code" aria-label={messages.people.friendCode}>
            <span>{messages.people.yourFriendCode}</span>
            {friendCode === null ? (
              <div className="friend-code-value">
                <button
                  className="friend-code-publish"
                  type="button"
                  onClick={() => void publishCode()}
                  aria-label={messages.people.publishFriendCode}
                  disabled={publishingCode}
                >
                  <RefreshCw
                    className={publishingCode ? "button-spinner" : undefined}
                    aria-hidden="true"
                    size={14}
                  />
                  {messages.people.publishFriendCode}
                </button>
              </div>
            ) : (
              <>
                <strong>{friendCode}</strong>
                <div className="friend-code-actions">
                  <button
                    type="button"
                    onClick={() => void copyFriendCode()}
                    aria-label={messages.people.copyFriendCode}
                  >
                    <Copy aria-hidden="true" size={15} />
                  </button>
                  <button
                    type="button"
                    onClick={() =>
                      void openModal({
                        kind: "friend-code-qr",
                        target: { accountId },
                        origin: "friend-code-qr-trigger",
                      })
                    }
                    aria-label={messages.people.showFriendCodeQr}
                    data-focus-origin="friend-code-qr-trigger"
                  >
                    <QrCode aria-hidden="true" size={15} />
                  </button>
                  <span aria-live="polite">
                    {copyStatus === "copied"
                      ? messages.people.friendCodeCopied
                      : ""}
                  </span>
                </div>
              </>
            )}
          </div>
        </div>

        <label className="people-search">
          <span>
            <Search aria-hidden="true" size={16} />
            {messages.people.search}
          </span>
          <input
            type="search"
            aria-label={messages.people.search}
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            autoComplete="off"
            spellCheck={false}
          />
          <small>{messages.people.searchPrivacy}</small>
        </label>
        <p className="people-profile-status-note">
          {messages.people.profileStatusMeaning}
        </p>

        {errorCode !== null && (
          <p className="friends-error">{messages.people.error(errorCode)}</p>
        )}
        {relationship.accountId === accountId &&
          relationship.phase === "error" &&
          relationship.errorCode !== null && (
            <p
              className="friends-error"
              data-error-code={relationship.errorCode}
            >
              {messages.people.relationshipError(relationship.errorCode)}
            </p>
          )}
        <FriendRequestOutcomePanel session={requestSession} />

        <LayoutGroup id={`people-library-${accountId}`}>
          <div className="people-collections">
            <ContactSection
              state="pending"
              title={messages.people.pending}
              icon={<Clock3 aria-hidden="true" size={16} />}
              contacts={library.pending}
              duplicateNameAccountIds={library.duplicateNameAccountIds}
              empty={
                library.queryActive
                  ? messages.people.noSearchResults
                  : messages.people.noPending
              }
              showProfileDetails={false}
              relationship={relationship}
              highlightedContactId={highlightedContactId}
              onHighlightChange={setHighlightedContactId}
              onAction={(contact, action) =>
                void runRelationshipAction(contact, action)
              }
            />
            <ContactSection
              state="accepted"
              title={messages.people.accepted}
              icon={<UsersRound aria-hidden="true" size={16} />}
              contacts={library.accepted}
              duplicateNameAccountIds={library.duplicateNameAccountIds}
              empty={
                library.queryActive
                  ? messages.people.noSearchResults
                  : messages.people.noAccepted
              }
              relationship={relationship}
              highlightedContactId={highlightedContactId}
              onHighlightChange={setHighlightedContactId}
              messageOwnerAccountId={accountId}
              onAction={(contact, action) =>
                void runRelationshipAction(contact, action)
              }
              onMessage={(contact) =>
                void executeMessagesContactIntent(
                  accountId,
                  contact.accountId,
                  navigate,
                )
              }
            />
            {!library.queryActive && (
              <>
                <ContactSection
                  state="ignored"
                  title={messages.people.ignored}
                  icon={<EyeOff aria-hidden="true" size={16} />}
                  contacts={library.ignored}
                  duplicateNameAccountIds={library.duplicateNameAccountIds}
                  empty={messages.people.noIgnored}
                  collapsed
                  relationship={relationship}
                  highlightedContactId={highlightedContactId}
                  onHighlightChange={setHighlightedContactId}
                  onAction={(contact, action) =>
                    void runRelationshipAction(contact, action)
                  }
                />
                <ContactSection
                  state="blocked"
                  title={messages.people.blocked}
                  icon={<Ban aria-hidden="true" size={16} />}
                  contacts={library.blocked}
                  duplicateNameAccountIds={library.duplicateNameAccountIds}
                  empty={messages.people.noBlocked}
                  collapsed
                  relationship={relationship}
                  highlightedContactId={highlightedContactId}
                  onHighlightChange={setHighlightedContactId}
                  onAction={(contact, action) =>
                    void runRelationshipAction(contact, action)
                  }
                />
              </>
            )}
          </div>
        </LayoutGroup>
      </section>

    </>
  );
}
