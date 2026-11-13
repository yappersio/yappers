// The invite dialog's Friends tab (test round T69, after T41's picker; per-row actions in the #74
// follow-up): every friend who is not in the Space as one plain list, each with its own Invite.
// Pressing it puts a spinner in that row; on success the same place becomes a non-action "Sent",
// while a failure keeps the row actionable with its own error and Retry. A search sits above the
// list once it is long. Nothing opens over it. When nobody is left to invite, one line says why
// and, where the Space takes codes, points to the Link or code tab.

import { CloseIcon, SuccessIcon } from "../../shared/ui/icons/HubIcons";
import { forwardRef, useRef, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCheckbox } from "../../shared/ui/primitive/HubCheckbox";
import { HubSearchField } from "../../shared/ui/primitive/HubSearchField";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";

import {
  searchCandidates,
  type InviteCandidate,
  type InvitePerson,
  type PickerAvailability,
} from "./inviteCandidates";
import type { InviteRow, InviteStatus } from "./inviteFlow";
import type { PickerNote } from "./inviteNote";

/** From this many friends on, a search sits above the list. */
export const FRIEND_SEARCH_FROM = 8;

export interface InviteFriendsProps {
  candidates: readonly InviteCandidate[];
  /** The people ticked for one multi-person run. */
  chosen: readonly InvitePerson[];
  /** The people this visit has invited, by account: their row's spinner, outcome or failure. */
  rows: readonly InviteRow[];
  availability: PickerAvailability;
  note: PickerNote;
  /** The dialog is on the sending view: nothing here takes input. */
  disabled: boolean;
  /** Opens the Link or code tab; `null` where the Space takes no code. */
  onOtherTab: (() => void) | null;
  onToggle(person: InvitePerson, ticked: boolean): void;
  /** Invites one friend from their own row. */
  onInvite(person: InvitePerson): void;
  /** Invites everyone ticked in one run, with its own sending view. */
  onInviteChosen(): void;
  onRetryInvite(accountId: string): void;
  /** Reads who is already in the Space again after the check failed. */
  onRetry(): void;
  onDismissNote(): void;
}

/** The friends list; its ref is the tab's own root, which takes focus when the dialog comes back. */
export const InviteFriends = forwardRef<HTMLDivElement, InviteFriendsProps>(function InviteFriends(
  {
    candidates,
    chosen,
    rows,
    availability,
    note,
    disabled,
    onOtherTab,
    onToggle,
    onInvite,
    onInviteChosen,
    onRetryInvite,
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
  const rowOf = (accountId: string) => rows.find((row) => row.person.accountId === accountId);
  const busy = rows.some((row) => row.status.kind === "sending");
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
            <ul aria-label={words.label} aria-busy={busy || undefined} data-scope="invite-friends"
              data-part="list" role="list"
              className="hub-has-scope hub-scope-invite-friends hub-has-part hub-part-list"
            >
              {shown.map((candidate) => {
                const row = rowOf(candidate.accountId);
                const locked = row !== undefined && !rowCanBePickedAgain(row.status);
                return (
                  <li key={candidate.accountId} data-scope="invite-friends" data-part="item"
                    data-status={row?.status.kind ?? "idle"}
                    className="hub-has-scope hub-scope-invite-friends hub-has-part hub-part-item"
                  >
                    <HubCheckbox
                      checked={ticked.has(candidate.accountId)}
                      disabled={disabled || locked}
                      onCheckedChange={(next) =>
                        onToggle({ accountId: candidate.accountId, name: candidate.name }, next)
                      }
                      label={
                        <span data-scope="invite-friends" data-part="person"
                          className="hub-has-scope hub-scope-invite-friends hub-has-part hub-part-person"
                        >
                          <HubAvatar
                            seed={candidate.accountId}
                            name={candidate.name}
                            size="sm"
                            standalone={false}
                          />
                          <span data-scope="invite-friends" data-part="name" data-truncate=""
                            className="hub-has-scope hub-scope-invite-friends hub-has-part hub-part-name"
                          >
                            {candidate.label}
                          </span>
                        </span>
                      }
                    />
                    <FriendInviteAction
                      status={row?.status}
                      name={candidate.label}
                      disabled={disabled}
                      onInvite={() => onInvite({ accountId: candidate.accountId, name: candidate.name })}
                      onRetry={() => onRetryInvite(candidate.accountId)}
                    />
                    {row?.status.kind === "failed" && (
                      <p data-scope="invite-friends" data-part="failure" data-type="caption" role="alert"
                        className="hub-has-scope hub-scope-invite-friends hub-has-part hub-part-failure"
                      >
                        {text.sending.failure(row.status.errorCode)}
                      </p>
                    )}
                  </li>
                );
              })}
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
        {chosen.length > 0 && (
          <HubButton
            type="button"
            variant="primary"
            size="sm"
            disabled={disabled || busy}
            onClick={onInviteChosen}
          >
            {words.inviteSelected(chosen.length)}
          </HubButton>
        )}
      </div>
    </div>
  );
});

/** Whether a row whose status is known can be picked for another invite (or another run). */
function rowCanBePickedAgain(status: InviteStatus): boolean {
  return status.kind === "failed" && status.retryable;
}

/** One friend's own action: Invite, a spinner while it is sent, "Sent", or Retry with the reason. */
function FriendInviteAction({
  status,
  name,
  disabled,
  onInvite,
  onRetry,
}: {
  status: InviteStatus | undefined;
  name: string;
  disabled: boolean;
  onInvite(): void;
  onRetry(): void;
}) {
  const { messages } = useI18n();
  const text = messages.inviteFlow;
  const words = text.picker;
  const action = useRef<HTMLSpanElement>(null);
  const begin = (run: () => void) => {
    // The button gives way to the spinner or to "Sent": keep the reader's place on the row.
    action.current?.focus({ preventScroll: true });
    run();
  };
  let body;
  if (status?.kind === "sending") {
    body = <HubSpinner size={16} label={words.sendingOne(name)} />;
  } else if (status?.kind === "queued" || status?.kind === "delivered") {
    body = (
      <span data-scope="invite-friends" data-part="sent" data-type="caption" role="status"
        aria-label={words.sentOneLabel(name)}
        className="hub-has-scope hub-scope-invite-friends hub-has-part hub-part-sent"
      >
        <SuccessIcon aria-hidden="true" size={14} />
        {words.sentOne}
      </span>
    );
  } else if (status?.kind === "failed") {
    body = status.retryable ? (
      <HubButton
        type="button"
        variant="secondary"
        size="xs"
        disabled={disabled}
        aria-label={text.sending.retryLabel(name)}
        onClick={() => begin(onRetry)}
      >
        {text.sending.retry}
      </HubButton>
    ) : null;
  } else {
    body = (
      <HubButton
        type="button"
        variant="secondary"
        size="xs"
        disabled={disabled}
        aria-label={words.inviteOneLabel(name)}
        onClick={() => begin(onInvite)}
      >
        {words.inviteOne}
      </HubButton>
    );
  }
  return (
    <span ref={action} tabIndex={-1} data-scope="invite-friends" data-part="action"
      className="hub-has-scope hub-scope-invite-friends hub-has-part hub-part-action"
    >
      {body}
    </span>
  );
}

/** What stands in the list's place when there is nobody to invite. */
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
