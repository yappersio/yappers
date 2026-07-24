import {
  Ban,
  Clock3,
  EyeOff,
  Plus,
  RefreshCw,
  Search,
  UsersRound,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

import {
  commandErrorCode,
  publishFriendCode,
  requestFriend,
  type AppSnapshot,
  type ContactSnapshot,
  type ProfileSnapshot,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { AddFriendDialog } from "./PeopleDialogs";
import { ContactSection } from "./ContactSection";
import { buildPeopleLibrary } from "./peopleModel";

export function PeopleLibrary({
  profile,
  friendCode,
  contacts,
  networkReady,
  onSnapshot,
}: {
  profile: ProfileSnapshot | null;
  friendCode: string | null;
  contacts: ContactSnapshot[];
  networkReady: boolean;
  onSnapshot(snapshot: AppSnapshot): void;
}) {
  const { messages } = useI18n();
  const [query, setQuery] = useState("");
  const [addOpen, setAddOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const [publishingCode, setPublishingCode] = useState(false);
  const publishing = useRef(false);
  const addButton = useRef<HTMLButtonElement>(null);
  const library = useMemo(
    () => buildPeopleLibrary(contacts, query),
    [contacts, query],
  );

  useEffect(() => {
    if (!networkReady || friendCode !== null || publishing.current) return;
    void publishCode();
  }, [friendCode, networkReady, onSnapshot]);

  async function publishCode() {
    if (publishing.current) return;
    publishing.current = true;
    setPublishingCode(true);
    setErrorCode(null);
    try {
      onSnapshot(await publishFriendCode());
    } catch (error) {
      setErrorCode(commandErrorCode(error));
    } finally {
      publishing.current = false;
      setPublishingCode(false);
    }
  }

  function closeAddDialog() {
    setAddOpen(false);
    window.setTimeout(() => addButton.current?.focus(), 0);
  }

  async function addFriend(code: string) {
    if (profile === null) {
      setErrorCode("profile_required_for_friend_request");
      return;
    }
    setBusy(true);
    setErrorCode(null);
    try {
      const response = await requestFriend(code, profile.displayName);
      onSnapshot(response.snapshot);
      if (!response.localFriendCodePublished) {
        setErrorCode("friend_code_publication_failed");
      }
      closeAddDialog();
    } catch (error) {
      setErrorCode(commandErrorCode(error));
    } finally {
      setBusy(false);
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
                ref={addButton}
                className="icon-button compact-icon-button"
                type="button"
                onClick={() => {
                  setErrorCode(null);
                  setAddOpen(true);
                }}
                aria-label={messages.people.addFriend}
                title={messages.people.addFriend}
                disabled={!networkReady || profile === null}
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
            <div className="friend-code-value">
              <strong>
                {friendCode ?? messages.people.preparingFriendCode}
              </strong>
              {friendCode === null && networkReady && (
                <button
                  className="friend-code-retry"
                  type="button"
                  onClick={() => void publishCode()}
                  aria-label={messages.people.republishFriendCode}
                  title={messages.common.retry}
                  disabled={publishingCode}
                >
                  <RefreshCw
                    className={publishingCode ? "button-spinner" : undefined}
                    aria-hidden="true"
                    size={14}
                  />
                </button>
              )}
            </div>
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

      {addOpen && (
        <AddFriendDialog
          busy={busy}
          errorCode={errorCode}
          onClose={closeAddDialog}
          onSubmit={addFriend}
        />
      )}
    </>
  );
}
