// The invite dialog's Friends tab (test round T69, after T41's picker): every friend who is not in
// the Space as one plain list of checkboxes, a search above it once the list is long, and one
// Invite button that sends each ticked friend their own invite as a message. Nothing opens over
// it. When nobody is left to tick, one line says why and, where the Space takes codes, points to
// the Link or code tab.

import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import { forwardRef, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCheckbox } from "../../shared/ui/primitive/HubCheckbox";
import { HubSearchField } from "../../shared/ui/primitive/HubSearchField";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";

import {
  searchCandidates,
  type InviteCandidate,
  type InvitePerson,
  type PickerAvailability,
} from "./inviteCandidates";
import type { PickerNote } from "./inviteNote";

/** From this many friends on, a search sits above the list. */
export const FRIEND_SEARCH_FROM = 8;

export interface InviteFriendsProps {
  candidates: readonly InviteCandidate[];
  chosen: readonly InvitePerson[];
  availability: PickerAvailability;
  note: PickerNote;
  /** The dialog is on the sending view: nothing here takes input. */
  disabled: boolean;
  /** Opens the Link or code tab; `null` where the Space takes no code. */
  onOtherTab: (() => void) | null;
  onToggle(person: InvitePerson, ticked: boolean): void;
  onInvite(): void;
  onRetry(): void;
  onDismissNote(): void;
}

/** The friends list; its ref is the tab's own root, which takes focus when the dialog comes back. */
export const InviteFriends = forwardRef<HTMLDivElement, InviteFriendsProps>(function InviteFriends(
  {
    candidates,
    chosen,
    availability,
    note,
    disabled,
    onOtherTab,
    onToggle,
    onInvite,
    onRetry,
    onDismissNote,
  },
  ref,
) {
  const { messages } = useI18n();
  const text = messages.inviteFlow;
  const words = text.picker;
  const [query, setQuery] = useState("");
  const searching = candidates.length >= FRIEND_SEARCH_FROM;
  const shown = searching ? searchCandidates(candidates, query) : candidates;
  const ticked = new Set(chosen.map((person) => person.accountId));
  return (
    <div
      ref={ref}
      tabIndex={-1}
      data-scope="invite-friends"
      data-part="root"
      data-availability={availability}
      data-disabled={disabled ? "" : undefined}
      className="hub-has-scope hub-scope-invite-friends hub-has-part hub-part-root"
    >
      {availability === "ready" ? (
        <>
          {searching && (
            <HubSearchField
              value={query}
              onValueChange={setQuery}
              label={words.search}
              placeholder={words.search}
              clearLabel={words.clearSearch}
              resultCountLabel={words.optionCount(shown.length)}
              disabled={disabled}
            />
          )}
          {shown.length === 0 ? (
            <p data-scope="invite-friends" data-part="none" data-type="caption"
              className="hub-has-scope hub-scope-invite-friends hub-has-part hub-part-none"
            >
              {words.noMatch(query.trim())}
            </p>
          ) : (
            <ul aria-label={words.label} data-scope="invite-friends" data-part="list" role="list"
              className="hub-has-scope hub-scope-invite-friends hub-has-part hub-part-list"
            >
              {shown.map((candidate) => (
                <li key={candidate.accountId} data-scope="invite-friends" data-part="item"
                  className="hub-has-scope hub-scope-invite-friends hub-has-part hub-part-item"
                >
                  <HubCheckbox
                    checked={ticked.has(candidate.accountId)}
                    disabled={disabled}
                    onCheckedChange={(next) =>
                      onToggle({ accountId: candidate.accountId, name: candidate.name }, next)
                    }
                    label={
                      <span data-scope="invite-friends" data-part="person"
                        className={
                          "hub-has-scope " +
                          "hub-scope-invite-friends " +
                          "hub-has-part " +
                          "hub-part-person"
                        }
                      >
                        <HubAvatar
                          seed={candidate.accountId}
                          name={candidate.name}
                          size="sm"
                          standalone={false}
                        />
                        <span data-scope="invite-friends" data-part="name" data-truncate=""
                          className={
                            "hub-has-scope " +
                            "hub-scope-invite-friends " +
                            "hub-has-part " +
                            "hub-part-name"
                          }
                        >
                          {candidate.label}
                        </span>
                      </span>
                    }
                  />
                </li>
              ))}
            </ul>
          )}
        </>
      ) : (
        <FriendsEmpty availability={availability} onRetry={onRetry} onOtherTab={onOtherTab} />
      )}
      <div data-scope="invite-friends" data-part="foot"
        className="hub-has-scope hub-scope-invite-friends hub-has-part hub-part-foot"
      >
        <div data-scope="invite-friends" data-part="note-row"
          className="hub-has-scope hub-scope-invite-friends hub-has-part hub-part-note-row"
        >
          <p
            data-scope="invite-friends"
            data-part="note"
            data-tone={note.tone}
            data-type="caption"
            role="status"
            className="hub-has-scope hub-scope-invite-friends hub-has-part hub-part-note"
          >
            <span key={note.text} data-scope="invite-friends" data-part="note-text"
              className="hub-has-scope hub-scope-invite-friends hub-has-part hub-part-note-text"
            >
              {note.text}
            </span>
          </p>
          {note.dismissible && (
            <button
              type="button"
              aria-label={text.dismissSummary}
              data-scope="invite-friends"
              data-part="note-dismiss"
              onClick={onDismissNote}
              className="hub-has-scope hub-scope-invite-friends hub-has-part hub-part-note-dismiss"
            >
              <CloseIcon aria-hidden="true" size={12} />
            </button>
          )}
        </div>
        <HubButton
          type="button"
          variant="primary"
          size="sm"
          disabled={chosen.length === 0 || disabled}
          onClick={onInvite}
        >
          {words.invite(chosen.length)}
        </HubButton>
      </div>
    </div>
  );
});

/** What stands in the list's place when there is nobody to tick. */
function FriendsEmpty({
  availability,
  onRetry,
  onOtherTab,
}: {
  availability: Exclude<PickerAvailability, "ready">;
  onRetry(): void;
  onOtherTab: (() => void) | null;
}) {
  const { messages } = useI18n();
  const words = messages.inviteFlow.picker;
  if (availability === "loading") {
    return (
      <div data-scope="invite-friends" data-part="empty" data-type="caption" role="status"
        className="hub-has-scope hub-scope-invite-friends hub-has-part hub-part-empty"
      >
        <HubSkeleton shape="line" width="short" />
        {words.checking}
      </div>
    );
  }
  if (availability === "failed") {
    return (
      <div data-scope="invite-friends" data-part="empty" data-type="caption" role="alert"
        className="hub-has-scope hub-scope-invite-friends hub-has-part hub-part-empty"
      >
        {words.checkFailed}
        <HubButton type="button" variant="secondary" size="xs" onClick={onRetry}>
          {words.checkRetry}
        </HubButton>
      </div>
    );
  }
  return (
    <div data-scope="invite-friends" data-part="empty" data-type="caption"
      className="hub-has-scope hub-scope-invite-friends hub-has-part hub-part-empty"
    >
      {availability === "no_friends" ? words.noFriends : words.everyoneIn}
      {onOtherTab !== null && (
        <HubButton type="button" variant="ghost" size="xs" onClick={onOtherTab}>
          {words.otherTab}
        </HubButton>
      )}
    </div>
  );
}
