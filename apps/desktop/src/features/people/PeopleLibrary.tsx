import {
  Ban,
  Clock3,
  Copy,
  EyeOff,
  Layers3,
  Plus,
  QrCode,
  RefreshCw,
  Search,
  UsersRound,
} from "lucide-react";
import { LayoutGroup } from "motion/react";
import { useEffect, useMemo, useRef, useState } from "react";
import { useNavigate } from "react-router";

import {
  productLocationState,
  productRoutePaths,
} from "../../app/router/routeDescriptors";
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
} from "./peopleSessionStore";

type PeopleCollection = "accepted" | "pending" | "ignored" | "blocked";
const PEOPLE_COLLECTIONS: readonly PeopleCollection[] = [
  "accepted",
  "pending",
  "ignored",
  "blocked",
];

export function PeopleLibrary({
  accountId,
  profile,
  friendInvite,
  contacts,
  onSnapshot,
}: {
  accountId: string;
  profile: ProfileSnapshot | null;
  friendInvite: string | null;
  contacts: ContactSnapshot[];
  onSnapshot(snapshot: AppSnapshot): void;
}) {
  const { messages } = useI18n();
  const navigate = useNavigate();
  const headingRef = useRef<HTMLHeadingElement>(null);
  const libraryRef = useRef<HTMLElement>(null);
  const [query, setQuery] = useState("");
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [publishingCode, setPublishingCode] = useState(false);
  const [copyStatus, setCopyStatus] = useState<"idle" | "copied">("idle");
  const [collection, setCollection] =
    useState<PeopleCollection>("accepted");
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
  const searchResultCount =
    library.accepted.length + library.pending.length;
  const friendInviteProposal = isFriendInvite(query.trim());
  const friendInviteActionAvailable = friendInviteProposal && profile !== null;

  useEffect(() => {
    peopleSessionStore.getState().activate(accountId);
    headingRef.current?.focus({ preventScroll: true });
    return () => {
      const modal = utilityStore.getState().modal;
      if (
        modal.status === "open" &&
        (modal.descriptor.kind === "friend-request" ||
          modal.descriptor.kind === "friend-code-qr" ||
          modal.descriptor.kind === "block-contact") &&
        modal.descriptor.target.accountId === accountId
      ) {
        utilityStore
          .getState()
          .closeModal(modal.sessionId, "invalid-target-or-system");
      }
      peopleSessionStore.getState().deactivate(accountId);
    };
  }, [accountId]);
  useEffect(() => {
    setCopyStatus("idle");
  }, [friendInvite]);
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
      onSnapshot(await prepareFriendInvite());
    } catch (error) {
      setErrorCode(commandErrorCode(error));
    } finally {
      setPublishingCode(false);
    }
  }

  async function copyFriendInvite() {
    if (friendInvite === null) return;
    setErrorCode(null);
    try {
      await navigator.clipboard.writeText(friendInvite);
      setCopyStatus("copied");
    } catch {
      setErrorCode("clipboard_write_failed");
    }
  }

  async function runRelationshipAction(
    contact: ContactSnapshot,
    action: "accept" | "ignore",
  ) {
    const requestId = contact.requestId;
    if (action === "accept" && (!contact.canAccept || requestId === null)) return;
    if (action === "ignore" && (!contact.canIgnore || requestId === null)) return;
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

  function openBlockContact(contact: ContactSnapshot) {
    if (!contact.canBlock) return;
    void openModal({
      kind: "block-contact",
      target: { accountId, peerAccountId: contact.accountId },
      origin: "people-row-actions-trigger",
    });
  }

  return (
    <>
      <section
        ref={libraryRef}
        className="friends-main"
        aria-labelledby="people-heading"
        data-space-surface="gated"
        onKeyDown={(event) => {
          if (
            !library.queryActive ||
            (event.key !== "ArrowDown" && event.key !== "ArrowUp")
          ) {
            return;
          }
          const target = event.target;
          if (
            !(target instanceof HTMLElement) ||
            (!target.matches(".people-search input") &&
              !target.matches("[data-people-search-result]"))
          ) {
            return;
          }
          const results = [
            ...(libraryRef.current?.querySelectorAll<HTMLElement>(
              "[data-people-search-result]",
            ) ?? []),
          ];
          if (results.length === 0) return;
          event.preventDefault();
          const current = results.indexOf(target);
          const next =
            event.key === "ArrowDown"
              ? current < 0
                ? 0
                : (current + 1) % results.length
              : current <= 0
                ? results.length - 1
                : current - 1;
          results[next]?.focus();
        }}
      >
        <div className="friends-header">
          <h1
            className="hub-visually-hidden"
            id="people-heading"
            ref={headingRef}
            tabIndex={-1}
            data-people-focus-fallback
          >
            {messages.people.title}
          </h1>
          <button
            className="icon-button compact-icon-button"
            type="button"
            onClick={() =>
              void navigate(productRoutePaths.spaces, {
                state: productLocationState(accountId),
              })
            }
            aria-label={messages.people.openSpaces}
            title={messages.people.openSpaces}
          >
            <Layers3 aria-hidden="true" size={18} />
          </button>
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
          <div className="friend-code" aria-label={messages.people.friendInvite}>
            {friendInvite === null ? (
              <button
                className="friend-code-publish"
                type="button"
                onClick={() => void publishCode()}
                aria-label={messages.people.prepareFriendInvite}
                disabled={publishingCode}
              >
                <RefreshCw
                  className={publishingCode ? "button-spinner" : undefined}
                  aria-hidden="true"
                  size={14}
                />
                {messages.people.prepareFriendInvite}
              </button>
            ) : (
              <div className="friend-code-actions">
                <strong className="hub-visually-hidden">{friendInvite}</strong>
                <button
                  type="button"
                  onClick={() => void copyFriendInvite()}
                  aria-label={messages.people.copyFriendInvite}
                  title={messages.people.copyFriendInvite}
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
                  aria-label={messages.people.showFriendInviteQr}
                  title={messages.people.showFriendInviteQr}
                  data-focus-origin="friend-code-qr-trigger"
                >
                  <QrCode aria-hidden="true" size={15} />
                </button>
                <span aria-live="polite">
                  {copyStatus === "copied"
                    ? messages.people.friendInviteCopied
                    : ""}
                </span>
              </div>
            )}
          </div>
          {profile === null && (
            <p>{messages.people.profileRequiredForRequest}</p>
          )}
        </div>

        <label className="people-search">
          <Search aria-hidden="true" size={18} />
          <input
            type="search"
            aria-label={messages.people.search}
            placeholder={messages.people.search}
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            autoComplete="off"
            spellCheck={false}
          />
        </label>

        <span className="hub-visually-hidden" role="status" aria-live="polite">
          {library.queryActive
            ? messages.people.searchResultCount(
                searchResultCount + (friendInviteActionAvailable ? 1 : 0),
              )
            : ""}
        </span>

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
          {library.queryActive ? (
            <div className="people-search-groups" aria-label={messages.people.searchResults}>
              {library.accepted.length > 0 && (
                <ContactSection
                  state="accepted"
                  title={messages.people.accepted}
                  icon={<UsersRound aria-hidden="true" size={16} />}
                  contacts={library.accepted}
                  duplicateNameAccountIds={library.duplicateNameAccountIds}
                  relationship={relationship}
                  highlightedContactId={highlightedContactId}
                  onHighlightChange={setHighlightedContactId}
                  messageOwnerAccountId={accountId}
                  onAction={(contact, action) =>
                    void runRelationshipAction(contact, action)
                  }
                  onBlock={openBlockContact}
                  onMessage={(contact) =>
                    void executeMessagesContactIntent(
                      accountId,
                      contact.accountId,
                      navigate,
                    )
                  }
                  searchResult
                />
              )}
              {library.pending.length > 0 && (
                <ContactSection
                  state="pending"
                  title={messages.people.pending}
                  icon={<Clock3 aria-hidden="true" size={16} />}
                  contacts={library.pending}
                  duplicateNameAccountIds={library.duplicateNameAccountIds}
                  showProfileDetails={false}
                  relationship={relationship}
                  highlightedContactId={highlightedContactId}
                  onHighlightChange={setHighlightedContactId}
                  onAction={(contact, action) =>
                    void runRelationshipAction(contact, action)
                  }
                  onBlock={openBlockContact}
                  searchResult
                />
              )}
              {friendInviteActionAvailable && (
                <section className="people-search-actions" aria-labelledby="people-search-actions-title">
                  <h2 id="people-search-actions-title">
                    {messages.people.actions}
                  </h2>
                  <button
                    type="button"
                    data-people-search-result=""
                    onClick={() => {
                      setFriendRequestPrefill(accountId, query.trim());
                      void openModal({
                        kind: "friend-request",
                        target: { accountId },
                        origin: "add-person-trigger",
                      });
                    }}
                  >
                    <Plus aria-hidden="true" size={16} />
                    {messages.people.addUsingFriendInvite}
                  </button>
                </section>
              )}
              {searchResultCount === 0 && !friendInviteActionAvailable && (
                <p className="people-search-empty" role="status">
                  {messages.people.noSearchResults}
                </p>
              )}
            </div>
          ) : (
          <div className="people-collections">
            <div className="people-tabs" role="tablist">
              {(
                [
                  ["accepted", messages.people.accepted, library.accepted.length],
                  ["pending", messages.people.pending, library.pending.length],
                  ["ignored", messages.people.ignored, library.ignored.length],
                  ["blocked", messages.people.blocked, library.blocked.length],
                ] as const
              ).map(([value, label, count]) => (
                <button
                  key={value}
                  id={`people-tab-${value}`}
                  type="button"
                  role="tab"
                  aria-selected={collection === value}
                  aria-controls="people-collection-panel"
                  tabIndex={collection === value ? 0 : -1}
                  onClick={() => setCollection(value)}
                  onKeyDown={(event) => {
                    const current = PEOPLE_COLLECTIONS.indexOf(value);
                    const next =
                      event.key === "ArrowRight"
                        ? (current + 1) % PEOPLE_COLLECTIONS.length
                        : event.key === "ArrowLeft"
                          ? (current - 1 + PEOPLE_COLLECTIONS.length) %
                            PEOPLE_COLLECTIONS.length
                          : event.key === "Home"
                            ? 0
                            : event.key === "End"
                              ? PEOPLE_COLLECTIONS.length - 1
                              : null;
                    if (next === null) return;
                    event.preventDefault();
                    const nextCollection = PEOPLE_COLLECTIONS[next];
                    setCollection(nextCollection);
                    window.requestAnimationFrame(() =>
                      document
                        .getElementById(`people-tab-${nextCollection}`)
                        ?.focus(),
                    );
                  }}
                >
                  <span>{label}</span>
                  <small>{count}</small>
                </button>
              ))}
            </div>
            <div
              id="people-collection-panel"
              className="people-tab-panel"
              role="tabpanel"
              aria-labelledby={`people-tab-${collection}`}
            >
              {collection === "accepted" ? (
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
                  onBlock={openBlockContact}
                  onMessage={(contact) =>
                    void executeMessagesContactIntent(
                      accountId,
                      contact.accountId,
                      navigate,
                    )
                  }
                />
              ) : collection === "pending" ? (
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
                  onBlock={openBlockContact}
                />
              ) : collection === "ignored" ? (
                <ContactSection
                  state="ignored"
                  title={messages.people.ignored}
                  icon={<EyeOff aria-hidden="true" size={16} />}
                  contacts={library.ignored}
                  duplicateNameAccountIds={library.duplicateNameAccountIds}
                  empty={
                    library.queryActive
                      ? messages.people.noSearchResults
                      : messages.people.noIgnored
                  }
                  relationship={relationship}
                  highlightedContactId={highlightedContactId}
                  onHighlightChange={setHighlightedContactId}
                  onAction={(contact, action) =>
                    void runRelationshipAction(contact, action)
                  }
                  onBlock={openBlockContact}
                />
              ) : (
                <ContactSection
                  state="blocked"
                  title={messages.people.blocked}
                  icon={<Ban aria-hidden="true" size={16} />}
                  contacts={library.blocked}
                  duplicateNameAccountIds={library.duplicateNameAccountIds}
                  empty={
                    library.queryActive
                      ? messages.people.noSearchResults
                      : messages.people.noBlocked
                  }
                  relationship={relationship}
                  highlightedContactId={highlightedContactId}
                  onHighlightChange={setHighlightedContactId}
                  onAction={(contact, action) =>
                    void runRelationshipAction(contact, action)
                  }
                  onBlock={openBlockContact}
                />
              )}
            </div>
          </div>
          )}
        </LayoutGroup>
      </section>

    </>
  );
}
