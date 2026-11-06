import { ChatList } from "../groups/ChatList";
import { GroupNavSection } from "../groups/GroupNavSection";
import { useGroupsCopy } from "../groups/groupsCopy";
import { usePersonPresenceLookup } from "../../shared/presence/contactPresenceStore";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import "../../mobile/MobileMessages.css";
import { LayoutGrid } from "lucide-react";
import { useMemo, useState, type MouseEvent } from "react";
import { Link, useNavigate } from "react-router";

import {
  buildConversationRoute,
  productLocationState,
  productRoutePaths,
} from "../../app/router/routeDescriptors";
import { NavSlot } from "../../app/shell/RegionSlots";
import { usePeerTravel } from "../../app/shell/spaceTravel";
import type { ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { chatMuteEntries } from "../../app/notifications/muteMenu";
import { useNotificationPreferences } from "../../app/notifications/notificationPreferences";
import { useChatPreferences } from "../groups/chatPreferences";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { directMessageEntries, pinnedContactIds } from "./messagesNavModel";
export { directMessageEntries, pinnedContactIds } from "./messagesNavModel";
export type { DirectMessageEntry } from "./messagesNavModel";
import { HubContextMenu } from "../../shared/ui/primitive/HubMenu";
import { HubSearchField } from "../../shared/ui/primitive/HubSearchField";
import { useUiLayoutStore } from "../../state/layout/uiLayoutStore";
import { openWorkspaceLabel, openWorkspaceSource } from "../workspaces/openWorkspaceSource";

export type MessagesNavActive =
  | { type: "classic"; peerAccountId: string | null }
  | { type: "group"; groupId: string | null };

/**
 * The Messages drawer (design-system 9.6, 10.9): one search over "Direct messages" -- accepted
 * friends -- and "Groups", the same two sections and rows whichever conversation is open (test
 * 0.0.1 #73). A normal click on a friend opens the inbox through the peer portal; an explicit
 * context action opens a Workspace view.
 */
export function MessagesNav({
  accountId,
  contacts,
  active,
}: {
  accountId: string;
  contacts: readonly ContactSnapshot[];
  active: MessagesNavActive;
}) {
  const { locale, localeTag, messages } = useI18n();
  const navigate = useNavigate();
  const text = messages.messages;
  const groupsCopy = useGroupsCopy();
  const document = useUiLayoutStore((state) => state.document);
  const mobile = isMobileRuntime();
  const presenceOf = usePersonPresenceLookup(accountId);
  const notices = useNotificationPreferences((state) => state.preferences);
  const chats = useChatPreferences(accountId);
  const [query, setQuery] = useState("");
  const peerTravel = usePeerTravel();
  const pinned = useMemo(
    () => (document?.accountId === accountId ? pinnedContactIds(document) : []),
    [accountId, document],
  );
  const entries = useMemo(
    () => directMessageEntries(contacts, pinned, query, localeTag, messages),
    [contacts, localeTag, messages, pinned, query],
  );
  const acceptedCount = contacts.filter((contact) => contact.state === "accepted").length;
  const activePeer = active.type === "classic" ? active.peerAccountId : null;

  function openPerson(event: MouseEvent<HTMLAnchorElement>, peerAccountId: string) {
    if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) {
      return;
    }
    event.preventDefault();
    const avatar = event.currentTarget.querySelector<HTMLElement>("[data-part='icon']");
    peerTravel({
      peerAccountId,
      origin: (avatar ?? event.currentTarget).getBoundingClientRect(),
      keyboard: event.detail === 0,
    });
  }

  return (
    <NavSlot label={text.navLabel}>
      {mobile ? <ChatList accountId={accountId} contacts={contacts} /> :
      <div data-scope="messages-nav" data-part="root" className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-root">
        <div data-scope="messages-nav" data-part="search" className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-search">
          <HubSearchField
            value={query}
            onValueChange={setQuery}
            label={groupsCopy.search}
            placeholder={groupsCopy.search}
            clearLabel={messages.ui.searchField.clear}
          />
        </div>
        <section
          data-scope="messages-nav"
          data-part="section"
          data-section="direct"
          aria-labelledby="messages-nav-direct" className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-section"
        >
          <div data-scope="messages-nav" data-part="section-header" className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-section-header">
            <h2
              id="messages-nav-direct"
              data-scope="messages-nav"
              data-part="section-title"
              data-type="section-label" className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-section-title"
            >
              {text.directMessages}
            </h2>
            {acceptedCount > 0 && (
              <span data-scope="messages-nav" data-part="section-count" data-type="meta" data-numeric="" className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-section-count">
                {acceptedCount}
              </span>
            )}
          </div>
          {acceptedCount === 0 ? (
            <p data-scope="messages-nav" data-part="note" data-type="caption" className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-note">
              {text.noAcceptedPeopleNav}{" "}
              <Link to={productRoutePaths.people} state={productLocationState(accountId)}>
                {text.goToPeople}
              </Link>
            </p>
          ) : entries.length === 0 ? (
            <p data-scope="messages-nav" data-part="note" data-type="caption" className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-note">
              {text.noMatchingPeople}
            </p>
          ) : (
            <ul data-scope="messages-nav" data-part="list" aria-labelledby="messages-nav-direct" className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-list">
              {entries.map((entry) => {
                const current = entry.contact.accountId === activePeer;
                const shown = presenceOf(entry.contact.accountId, entry.contact.profile?.status ?? null);
                const status = shown.label;
                return (
                  <li key={entry.contact.accountId} data-scope="messages-nav" data-part="item" className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-item">
                    <HubContextMenu label={text.conversationActions(entry.name)} items={[{
                      id: "open-workspace", label: openWorkspaceLabel(locale), icon: <LayoutGrid size={16} aria-hidden="true" />,
                      onSelect: () => { openWorkspaceSource({ accountId, source: { kind: "dm", peerId: entry.contact.accountId }, title: entry.name, locale, navigate }); },
                    }, ...chatMuteEntries(accountId, `dm:${entry.contact.accountId}`, { ...messages.notifications.mute, mute: messages.notifications.mute.muteChat, unmute: messages.notifications.mute.unmuteChat }, notices, chats.muted)]} renderTarget={(targetProps) => <Link
                      {...targetProps}
                      to={buildConversationRoute(entry.contact.accountId)}
                      state={productLocationState(accountId)}
                      aria-current={current ? "page" : undefined}
                      data-scope="nav-item"
                      data-part="root"
                      data-selected={current ? "" : undefined}
                      data-row="person"
                      data-pinned={entry.pinned ? "" : undefined}
                      onClick={(event) => openPerson(event, entry.contact.accountId)} className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-root"
                    >
                      <span data-scope="nav-item" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-icon">
                        <HubAvatar seed={entry.contact.accountId} name={entry.name} size="lg" standalone={false} presence={shown.dot} />
                      </span>
                      <span data-scope="nav-item" data-part="label" data-type="nav-item" className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-label">
                        <span data-scope="messages-nav" data-part="name" data-user-text="" className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-name">
                          {entry.name}
                        </span>
                        {status !== null && status.length > 0 && (
                          <>
                            {/* A real space, so the name and the status never run together when read out. */}{" "}
                            <span data-scope="messages-nav" data-part="status" data-type="caption" dir="auto" className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-status">
                              {status}
                            </span>
                          </>
                        )}
                      </span>
                    </Link>} />
                  </li>
                );
              })}
            </ul>
          )}
        </section>
        <GroupNavSection accountId={accountId} contacts={contacts} query={query}
          activeGroupId={active.type === "group" ? active.groupId : null} />
      </div>}
    </NavSlot>
  );
}
