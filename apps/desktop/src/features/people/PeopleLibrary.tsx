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
import { useEffect, useMemo, useState } from "react";

import {
  commandErrorCode,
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
  const [query, setQuery] = useState("");
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [publishingCode, setPublishingCode] = useState(false);
  const [copyStatus, setCopyStatus] = useState<"idle" | "copied">("idle");
  const sessionAccountId = usePeopleSessionStore((state) => state.accountId);
  const storedRequestSession = usePeopleSessionStore((state) => state.request);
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

  return (
    <>
      <section className="friends-main" aria-labelledby="people-heading">
        <div className="friends-header">
          <div>
            <div className="friends-title-row">
              <div>
                <h1 id="people-heading">{messages.people.title}</h1>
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
        <FriendRequestOutcomePanel session={requestSession} />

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
            />
            <ContactSection
              state="blocked"
              title={messages.people.blocked}
              icon={<Ban aria-hidden="true" size={16} />}
              contacts={library.blocked}
              duplicateNameAccountIds={library.duplicateNameAccountIds}
              empty={messages.people.noBlocked}
              collapsed
            />
          </>
        )}
      </section>

    </>
  );
}
