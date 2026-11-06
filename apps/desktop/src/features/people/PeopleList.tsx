import { Plus, UsersRound, Clock3, EyeOff, Ban } from "lucide-react";
import { useEffect, useRef } from "react";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

import { StageHeaderSlot, StageNoticeSlot } from "../../app/shell/RegionSlots";
import { registerShortcut } from "../../app/shell/shortcuts";
import { useStageNotices } from "../../app/shell/StageFrame";
import type { ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSearchField } from "../../shared/ui/primitive/HubSearchField";
import type { PeopleLibraryGroups } from "./peopleModel";
import type { RelationshipMutationSession } from "./peopleSessionStore";
import type { FriendRequestSession } from "./friendRequestSession";
import { ContactSection } from "./ContactSection";
import { FriendRequestOutcomePanel } from "./FriendRequestOutcomePanel";
import { peopleSessionStore } from "./peopleSessionStore";

import type { PeopleCollection } from "./peopleModel";
export type { PeopleCollection } from "./peopleModel";

/**
 * People's stage (design-system 9.6, 10.11): the collection title and search
 * field in the stage header, the friend-request outcome in the stage's
 * notice slot, and the active collection's rows (or, while searching, the
 * matching friends and pending requests together).
 */
export function PeopleList({
  accountId,
  collection,
  library,
  query,
  onQueryChange,
  requestSession,
  relationship,
  highlightedContactId,
  onHighlightChange,
  selectedContactId,
  onSelect,
  onAction,
  onBlock,
  onUnblock,
  onRemoveFriend,
  onRemoveIgnored,
  onMessage,
  friendInviteActionAvailable,
  onAddUsingInvite,
  errorCode,
  relationshipErrorCode,
}: {
  accountId: string;
  collection: PeopleCollection;
  library: PeopleLibraryGroups;
  query: string;
  onQueryChange(query: string): void;
  requestSession: FriendRequestSession;
  relationship: RelationshipMutationSession;
  highlightedContactId: string | null;
  onHighlightChange(accountId: string | null): void;
  selectedContactId: string | null;
  onSelect(accountId: string | null): void;
  onAction(contact: ContactSnapshot, action: "accept" | "ignore"): void;
  onBlock(contact: ContactSnapshot): void;
  onUnblock(contact: ContactSnapshot): void;
  onRemoveFriend(contact: ContactSnapshot): void;
  onRemoveIgnored(contact: ContactSnapshot): void;
  onMessage(contact: ContactSnapshot): void;
  friendInviteActionAvailable: boolean;
  onAddUsingInvite(): void;
  errorCode: string | null;
  relationshipErrorCode: string | null;
}) {
  const { messages } = useI18n();
  const text = messages.people;
  const searchWrapRef = useRef<HTMLDivElement>(null);
  const bodyRef = useRef<HTMLDivElement>(null);
  // The notice line is reserved only while a request's outcome can show there: a quiet list sits
  // right under its header, with no empty band above it.
  useStageNotices(requestSession.phase !== "idle");

  useEffect(
    () =>
      registerShortcut({
        id: "people-search",
        scope: "route",
        keys: [{ key: "f", ctrl: true }],
        editable: true,
        run: () => {
          searchWrapRef.current?.querySelector("input")?.focus();
          return true;
        },
      }),
    [],
  );

  const searchResultCount = library.accepted.length + library.pending.length;
  const collectionTitle: Record<PeopleCollection, string> = {
    accepted: text.accepted,
    pending: text.pending,
    ignored: text.ignored,
    blocked: messages.settings.blockedPeople,
  };
  const title = library.queryActive ? text.searchResults : collectionTitle[collection];

  return (
    <>
      <StageHeaderSlot>
        <div data-scope="people-stage" data-part="header"
          className="hub-has-scope hub-scope-people-stage hub-has-part hub-part-header"
        >
          <h1
            id="people-heading"
            tabIndex={-1}
            data-stage-heading=""
            data-scope="people-stage"
            data-part="title"
            data-type="page-title"
            className="hub-has-scope hub-scope-people-stage hub-has-part hub-part-title"
          >
            {title}
          </h1>
          <div ref={searchWrapRef} data-scope="people-stage" data-part="search"
            className="hub-has-scope hub-scope-people-stage hub-has-part hub-part-search"
          >
            <HubSearchField
              value={query}
              onValueChange={onQueryChange}
              label={text.search}
              placeholder={text.search}
              shortcut={{ keys: ["Ctrl", "F"] }}
              clearLabel={messages.ui.searchField.clear}
              resultCountLabel={
                library.queryActive
                  ? messages.ui.searchField.resultCount(
                      searchResultCount + (friendInviteActionAvailable ? 1 : 0),
                    )
                  : undefined
              }
            />
          </div>
        </div>
      </StageHeaderSlot>
      <StageNoticeSlot>
        <FriendRequestOutcomePanel
          session={requestSession}
          onDismiss={() => peopleSessionStore.getState().dismiss(accountId)}
        />
      </StageNoticeSlot>
      <div
        ref={bodyRef}
        id={isMobileRuntime() && collection !== "blocked" ? "mobile-people-collection" : undefined}
        role={isMobileRuntime() && collection !== "blocked" ? "tabpanel" : undefined}
        aria-labelledby={isMobileRuntime() && collection !== "blocked" ? `mobile-people-${collection}` : undefined}
        data-scope="people-stage" data-part="body"
        onKeyDown={(event) => {
          if (!library.queryActive || (event.key !== "ArrowDown" && event.key !== "ArrowUp")) return;
          const target = event.target;
          if (
            !(target instanceof HTMLElement) ||
            (!target.matches('[data-scope="people-stage"][data-part="search"] input') &&
              !target.matches("[data-people-search-result]"))
          ) {
            return;
          }
          const results = [...(bodyRef.current?.querySelectorAll<HTMLElement>("[data-people-search-result]") ?? [])];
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
        className="hub-has-scope hub-scope-people-stage hub-has-part hub-part-body"
      >
        {errorCode !== null && (
          <p data-scope="people-stage" data-part="error" role="alert"
            className="hub-has-scope hub-scope-people-stage hub-has-part hub-part-error"
          >
            {text.error(errorCode)}
          </p>
        )}
        {relationshipErrorCode !== null && (
          <p data-scope="people-stage" data-part="error" role="alert" data-error-code={relationshipErrorCode}
            className="hub-has-scope hub-scope-people-stage hub-has-part hub-part-error"
          >
            {text.relationshipError(relationshipErrorCode)}
          </p>
        )}
        <span className="hub-visually-hidden" role="status" aria-live="polite">
          {library.queryActive
            ? messages.people.searchResultCount(searchResultCount + (friendInviteActionAvailable ? 1 : 0))
            : ""}
        </span>
        {library.queryActive ? (
          <div data-scope="people-stage" data-part="search-groups" aria-label={text.searchResults}
            className="hub-has-scope hub-scope-people-stage hub-has-part hub-part-search-groups"
          >
            {library.accepted.length > 0 && (
              <ContactSection
                state="accepted"
                title={text.accepted}
                icon={<UsersRound aria-hidden="true" size={16} />}
                contacts={library.accepted}
                duplicateNameAccountIds={library.duplicateNameAccountIds}
                relationship={relationship}
                highlightedContactId={highlightedContactId}
                onHighlightChange={onHighlightChange}
                selectedContactId={selectedContactId}
                onSelect={onSelect}
                messageOwnerAccountId={accountId}
                onAction={onAction}
                onBlock={onBlock}
                onRemoveFriend={onRemoveFriend}
                onMessage={onMessage}
                searchResult
              />
            )}
            {library.pending.length > 0 && (
              <ContactSection
                state="pending"
                title={text.pending}
                icon={<Clock3 aria-hidden="true" size={16} />}
                contacts={library.pending}
                duplicateNameAccountIds={library.duplicateNameAccountIds}
                showProfileDetails={false}
                relationship={relationship}
                highlightedContactId={highlightedContactId}
                onHighlightChange={onHighlightChange}
                selectedContactId={selectedContactId}
                onSelect={onSelect}
                onAction={onAction}
                onBlock={onBlock}
                searchResult
              />
            )}
            {friendInviteActionAvailable && (
              <section data-scope="people-stage" data-part="search-actions" aria-labelledby="people-search-actions-title"
                className={
                  "hub-has-scope " +
                  "hub-scope-people-stage " +
                  "hub-has-part " +
                  "hub-part-search-actions"
                }
              >
                <h2 id="people-search-actions-title" data-type="section-label">
                  {text.actions}
                </h2>
                <button type="button" data-people-search-result="" onClick={onAddUsingInvite}>
                  <Plus aria-hidden="true" size={16} />
                  {text.addUsingFriendInvite}
                </button>
              </section>
            )}
            {searchResultCount === 0 && !friendInviteActionAvailable && (
              <p data-scope="people-stage" data-part="search-empty" role="status"
                className="hub-has-scope hub-scope-people-stage hub-has-part hub-part-search-empty"
              >
                {text.noSearchResults}
              </p>
            )}
          </div>
        ) : (
          <CollectionSection
            collection={collection}
            library={library}
            accountId={accountId}
            relationship={relationship}
            highlightedContactId={highlightedContactId}
            onHighlightChange={onHighlightChange}
            selectedContactId={selectedContactId}
            onSelect={onSelect}
            onAction={onAction}
            onBlock={onBlock}
            onUnblock={onUnblock}
            onRemoveFriend={onRemoveFriend}
            onRemoveIgnored={onRemoveIgnored}
            onMessage={onMessage}
          />
        )}
      </div>
    </>
  );
}

function CollectionSection({
  collection,
  library,
  accountId,
  relationship,
  highlightedContactId,
  onHighlightChange,
  selectedContactId,
  onSelect,
  onAction,
  onBlock,
  onUnblock,
  onRemoveFriend,
  onRemoveIgnored,
  onMessage,
}: {
  collection: PeopleCollection;
  library: PeopleLibraryGroups;
  accountId: string;
  relationship: RelationshipMutationSession;
  highlightedContactId: string | null;
  onHighlightChange(accountId: string | null): void;
  selectedContactId: string | null;
  onSelect(accountId: string | null): void;
  onAction(contact: ContactSnapshot, action: "accept" | "ignore"): void;
  onBlock(contact: ContactSnapshot): void;
  onUnblock(contact: ContactSnapshot): void;
  onRemoveFriend(contact: ContactSnapshot): void;
  onRemoveIgnored(contact: ContactSnapshot): void;
  onMessage(contact: ContactSnapshot): void;
}) {
  const { messages } = useI18n();
  const text = messages.people;
  switch (collection) {
    case "accepted":
      return (
        <ContactSection
          state="accepted"
          title={text.accepted}
          titleHidden
          icon={<UsersRound aria-hidden="true" size={16} />}
          contacts={library.accepted}
          duplicateNameAccountIds={library.duplicateNameAccountIds}
          empty={text.emptyAcceptedDetail}
          emptyArt={{ kind: "no-friends", title: text.emptyAcceptedTitle }}
          relationship={relationship}
          highlightedContactId={highlightedContactId}
          onHighlightChange={onHighlightChange}
          selectedContactId={selectedContactId}
          onSelect={onSelect}
          messageOwnerAccountId={accountId}
          onAction={onAction}
          onBlock={onBlock}
          onRemoveFriend={onRemoveFriend}
          onMessage={onMessage}
        />
      );
    case "pending":
      return (
        <ContactSection
          state="pending"
          title={text.pending}
          titleHidden
          icon={<Clock3 aria-hidden="true" size={16} />}
          contacts={library.pending}
          duplicateNameAccountIds={library.duplicateNameAccountIds}
          empty={text.emptyPendingDetail}
          emptyArt={{ kind: "no-requests", title: text.emptyPendingTitle }}
          showProfileDetails={false}
          relationship={relationship}
          highlightedContactId={highlightedContactId}
          onHighlightChange={onHighlightChange}
          selectedContactId={selectedContactId}
          onSelect={onSelect}
          onAction={onAction}
          onBlock={onBlock}
        />
      );
    case "ignored":
      return (
        <ContactSection
          state="ignored"
          title={text.ignored}
          titleHidden
          icon={<EyeOff aria-hidden="true" size={16} />}
          onRemoveIgnored={onRemoveIgnored}
          contacts={library.ignored}
          duplicateNameAccountIds={library.duplicateNameAccountIds}
          empty={text.emptyIgnoredDetail}
          emptyArt={{ kind: "no-ignored", title: text.emptyIgnoredTitle }}
          relationship={relationship}
          highlightedContactId={highlightedContactId}
          onHighlightChange={onHighlightChange}
          selectedContactId={selectedContactId}
          onSelect={onSelect}
          onAction={onAction}
          onBlock={onBlock}
        />
      );
    case "blocked":
      return (
        <ContactSection
          state="blocked"
          title={text.blocked}
          titleHidden
          icon={<Ban aria-hidden="true" size={16} />}
          contacts={library.blocked}
          duplicateNameAccountIds={library.duplicateNameAccountIds}
          empty={text.emptyBlockedDetail}
          emptyArt={{ kind: "no-blocked", title: text.emptyBlockedTitle }}
          relationship={relationship}
          highlightedContactId={highlightedContactId}
          onHighlightChange={onHighlightChange}
          selectedContactId={selectedContactId}
          onSelect={onSelect}
          onAction={onAction}
          onBlock={onBlock}
          onUnblock={onUnblock}
        />
      );
  }
}
