import { usePersonPresenceLookup } from "../../shared/presence/contactPresenceStore";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import "../../mobile/MobileMessages.css";
import { anatomyProps } from "../../shared/ui/anatomy";
import {
  ChevronDown,
  ChevronUp,
  LayoutGrid,
  MoreHorizontal,
  Pencil,
  Plus,
  Trash2,
} from "lucide-react";
import { useMemo, useState, type MouseEvent } from "react";
import { Link, useNavigate } from "react-router";

import {
  buildConversationRoute,
  buildMessagesCanvasRoute,
  productLocationState,
  productRoutePaths,
} from "../../app/router/routeDescriptors";
import { NavSlot } from "../../app/shell/RegionSlots";
import { usePeerTravel } from "../../app/shell/spaceTravel";
import type { ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import { userTextLang } from "../../shared/theme/userTextLang";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { matchRange } from "../../shared/ui/primitive/HubCombobox";
import { HubContextMenu, HubMenu } from "../../shared/ui/primitive/HubMenu";
import { HubSearchField } from "../../shared/ui/primitive/HubSearchField";
import type { HubMenuEntry } from "../../shared/ui/primitive/menuModel";
import type { UiLayoutDocument } from "../../state/layout/schema";
import { UI_LAYOUT_MAX_CANVASES } from "../../state/layout/limits";
import { useUiLayoutStore } from "../../state/layout/uiLayoutStore";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";

export type MessagesNavActive =
  | { type: "classic"; peerAccountId: string | null }
  | { type: "canvas"; canvasId: string };

/** A direct-message row: an accepted friend and whether they are pinned to the switcher. */
export interface DirectMessageEntry {
  contact: ContactSnapshot;
  name: string;
  pinned: boolean;
}

/**
 * The people in "Direct messages" (design-system 10.9): accepted friends,
 * those pinned to the switcher first in their pinned order, then the rest
 * by name in the reader's locale; a query keeps the names that contain it,
 * ignoring case and diacritics.
 */
export function directMessageEntries(
  contacts: readonly ContactSnapshot[],
  pinnedOrder: readonly string[],
  query: string,
  localeTag: string,
): DirectMessageEntry[] {
  const collator = new Intl.Collator(localeTag, { sensitivity: "base" });
  const pinnedRank = new Map(pinnedOrder.map((accountId, index) => [accountId, index]));
  return contacts
    .filter((contact) => contact.state === "accepted")
    .map((contact) => ({
      contact,
      name: contact.profile?.displayName ?? shortId(contact.accountId),
      pinned: pinnedRank.has(contact.accountId),
    }))
    .filter((entry) => query.trim() === "" || matchRange(entry.name, query) !== null)
    .sort((left, right) => {
      const leftRank = pinnedRank.get(left.contact.accountId);
      const rightRank = pinnedRank.get(right.contact.accountId);
      if (leftRank !== undefined || rightRank !== undefined) {
        if (leftRank === undefined) return 1;
        if (rightRank === undefined) return -1;
        return leftRank - rightRank;
      }
      return collator.compare(left.name, right.name);
    });
}

/** The contacts pinned to the switcher, in pinned order. */
export function pinnedContactIds(document: UiLayoutDocument): string[] {
  return document.dock.pinned.flatMap((ref) =>
    ref.kind === "contact" ? [ref.accountId] : [],
  );
}

/**
 * The Messages route's navigation column (design-system 9.6, 10.9): "Direct
 * messages" -- accepted friends with a search -- and "Canvases" -- up to 12
 * local layouts with their actions and the create button. A person opens
 * with the peer portal; a Canvas is a plain route change.
 */
export function MessagesNav({
  accountId,
  document,
  contacts,
  active,
}: {
  accountId: string;
  /** The account's layout document (the route renders only once it is hydrated). */
  document: UiLayoutDocument;
  contacts: readonly ContactSnapshot[];
  active: MessagesNavActive;
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.messages;
  const mobile = isMobileRuntime();
  const openModal = useUtilityStore((state) => state.openModal);
  const navigate = useNavigate();
  const canAddFriend = useCanonicalStore((state) => state.loadState.kind === "ready" &&
    state.loadState.snapshot.account.state === "ready" && state.loadState.snapshot.account.profile !== null);
  const presenceOf = usePersonPresenceLookup(accountId);
  const [query, setQuery] = useState("");
  const peerTravel = usePeerTravel();
  const pinned = useMemo(() => pinnedContactIds(document), [document]);
  const entries = useMemo(
    () => directMessageEntries(contacts, pinned, query, localeTag),
    [contacts, localeTag, pinned, query],
  );
  const acceptedCount = contacts.filter((contact) => contact.state === "accepted").length;
  const activePeer = active.type === "classic" ? active.peerAccountId : null;

  function openPerson(event: MouseEvent<HTMLAnchorElement>, peerAccountId: string) {
    // On a Canvas the row is a plain link to the classic conversation; the
    // portal would drop the person into the open Canvas instead.
    if (active.type === "canvas") return;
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
      <div data-scope="messages-nav" data-part="root" className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-root">
        {mobile && <div className="mobile-messages-people">
          <HubButton variant="secondary" onClick={() => void navigate(productRoutePaths.people, { state: productLocationState(accountId) })}>{messages.people.accepted}</HubButton>
          <HubButton variant="secondary" disabled={!canAddFriend} icon={<Plus aria-hidden="true" />} data-focus-origin="add-person-trigger"
            onClick={() => openModal({ kind: "friend-request", target: { accountId }, origin: "add-person-trigger" })}>
            {messages.people.addFriend}
          </HubButton>
        </div>}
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
          {(acceptedCount > 0 || mobile) && (
            <div data-scope="messages-nav" data-part="search" className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-search">
              <HubSearchField
                value={query}
                onValueChange={setQuery}
                label={text.searchPeople}
                placeholder={text.searchPeople}
                clearLabel={messages.ui.searchField.clear}
                resultCountLabel={
                  query.trim() === "" ? undefined : messages.ui.searchField.resultCount(entries.length)
                }
              />
            </div>
          )}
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
                    <Link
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
                        <span data-scope="messages-nav" data-part="name" lang={userTextLang(entry.name)} className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-name">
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
                    </Link>
                  </li>
                );
              })}
            </ul>
          )}
        </section>

        {!mobile && <CanvasSection accountId={accountId} document={document} active={active} />}
      </div>
    </NavSlot>
  );
}

function CanvasSection({
  accountId,
  document,
  active,
}: {
  accountId: string;
  document: UiLayoutDocument;
  active: MessagesNavActive;
}) {
  const { messages } = useI18n();
  const text = messages.messages;
  const moveCanvas = useUiLayoutStore((state) => state.moveCanvas);
  const openModal = useUtilityStore((state) => state.openModal);
  const { canvasOrder, canvases } = document.messages;
  const activeCanvasId = active.type === "canvas" ? active.canvasId : null;
  const full = canvasOrder.length >= UI_LAYOUT_MAX_CANVASES;

  function canvasItems(canvasId: string): HubMenuEntry[] {
    const index = canvasOrder.indexOf(canvasId);
    return [
      {
        id: "rename-canvas",
        label: text.renameCanvas,
        icon: <Pencil aria-hidden="true" />,
        onSelect: () => {
          openModal({
            kind: "canvas-rename",
            target: { accountId, canvasId },
            origin: "canvas-actions-trigger",
          });
        },
      },
      {
        id: "move-canvas-backward",
        label: text.moveCanvasBackward,
        icon: <ChevronUp aria-hidden="true" />,
        disabled: index <= 0,
        onSelect: async () => {
          if ((await moveCanvas(canvasId, "backward")).status === "committed") focusCanvasRow(canvasId);
        },
      },
      {
        id: "move-canvas-forward",
        label: text.moveCanvasForward,
        icon: <ChevronDown aria-hidden="true" />,
        disabled: index < 0 || index >= canvasOrder.length - 1,
        onSelect: async () => {
          if ((await moveCanvas(canvasId, "forward")).status === "committed") focusCanvasRow(canvasId);
        },
      },
      { kind: "separator", id: "danger" },
      {
        id: "delete-canvas",
        label: text.deleteCanvasEllipsis,
        tone: "danger",
        icon: <Trash2 aria-hidden="true" />,
        onSelect: () => {
          openModal({
            kind: "delete-canvas",
            target: { accountId, canvasId },
            origin: "canvas-delete-trigger",
          });
        },
      },
    ];
  }

  return (
    <section
      data-scope="messages-nav"
      data-part="section"
      data-section="canvases"
      aria-labelledby="messages-nav-canvases" className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-section"
    >
      <div data-scope="messages-nav" data-part="section-header" className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-section-header">
        <h2
          id="messages-nav-canvases"
          data-scope="messages-nav"
          data-part="section-title"
          data-type="section-label" className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-section-title"
        >
          {text.canvasesTitle}
        </h2>
        <span data-scope="messages-nav" data-part="section-count" data-type="meta" data-numeric="" className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-section-count">
          {text.canvasCount(canvasOrder.length, UI_LAYOUT_MAX_CANVASES)}
        </span>
      </div>
      {canvasOrder.length > 0 && (
        <ul data-scope="messages-nav" data-part="list" aria-labelledby="messages-nav-canvases" className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-list">
          {canvasOrder.map((canvasId) => {
            const canvas = canvases[canvasId];
            if (canvas === undefined) return null;
            const current = canvasId === activeCanvasId;
            const label = text.canvasViewActions(canvas.name);
            const items = canvasItems(canvasId);
            return (
              <li key={canvasId} data-scope="messages-nav" data-part="item" data-row="canvas" className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-item">
                <HubContextMenu
                  label={label}
                  items={items}
                  renderTarget={(props) => (
                    <Link
                      {...anatomyProps("a", {
...(props),
"aria-label": undefined,
"to": buildMessagesCanvasRoute(canvasId),
"state": productLocationState(accountId),
"aria-current": current ? "page" : undefined,
"data-scope": "nav-item",
"data-part": "root",
"data-selected": current ? "" : undefined,
"data-row": "canvas",
"data-focus-target": `canvas:${canvasId}`
})}
                    >
                      <span data-scope="nav-item" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-icon">
                        <LayoutGrid focusable={false} />
                      </span>
                      <span data-scope="nav-item" data-part="label" data-type="nav-item" className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-label">
                        <span data-scope="messages-nav" data-part="name" lang={userTextLang(canvas.name)} className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-name">
                          {canvas.name}
                        </span>
                      </span>
                    </Link>
                  )}
                />
                <span data-scope="messages-nav" data-part="row-actions" className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-row-actions">
                  <HubMenu
                    label={label}
                    items={items}
                    trigger={{
                      kind: "icon",
                      size: "compact",
                      icon: <MoreHorizontal aria-hidden="true" />,
                    }}
                  />
                </span>
              </li>
            );
          })}
        </ul>
      )}
      <div data-scope="messages-nav" data-part="create" className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-create">
        <HubButton
          type="button"
          variant="quiet"
          size="sm"
          icon={<Plus aria-hidden="true" />}
          disabled={full}
          data-focus-origin="canvas-create-trigger"
          onClick={() => {
            openModal({
              kind: "canvas-create",
              target: { accountId },
              origin: "canvas-create-trigger",
            });
          }}
        >
          {text.createCanvas}
        </HubButton>
        {full && (
          <p data-scope="messages-nav" data-part="note" data-type="caption" className="hub-has-scope hub-scope-messages-nav hub-has-part hub-part-note">
            {text.canvasLimitNote(UI_LAYOUT_MAX_CANVASES)}
          </p>
        )}
      </div>
    </section>
  );
}

/**
 * After a row moves, focus follows it: the menu that moved it closes with
 * nothing to return to, and reordering the list drops the focus. A frame
 * later, so the list has rendered in its new order.
 */
function focusCanvasRow(canvasId: string) {
  window.requestAnimationFrame(() => {
    const row = [...window.document.querySelectorAll<HTMLElement>("[data-focus-target]")].find(
      (candidate) => candidate.dataset.focusTarget === `canvas:${canvasId}`,
    );
    row?.focus({ preventScroll: false });
  });
}
