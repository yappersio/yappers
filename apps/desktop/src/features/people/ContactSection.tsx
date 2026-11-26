import { openBackupBuddy } from "../backup/backupBuddyStore";
import { useBackupBuddyCopy } from "../backup/backupBuddyCopy";
import { usePersonPresenceLookup } from "../../shared/presence/contactPresenceStore";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  Ban,
  Check,
  EyeOff,
  MessageCircle,
  MoreHorizontal,
  Trash2,
  Undo2,
  UserMinus,
} from "lucide-react";
import { motion } from "motion/react";
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type CSSProperties,
  type FocusEvent,
  type KeyboardEvent,
  type MouseEvent,
  type PointerEvent,
  type ReactNode,
} from "react";

import type { ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { MobileContactRow } from "../../mobile/MobileContactRow";
import { shortId } from "../../shared/format/shortId";
import type { RelationshipMutationSession } from "./peopleSessionStore";
import { AccountIdentityLine } from "../../shared/ui/identity/AccountIdentity";
import { contactDisplayName, useKnownMemberNames } from "./personName";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import type { EmptyArtKind } from "../../shared/theme/decorSlots";
import { HubRow } from "../../shared/ui/primitive/HubRow";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import {
  HubContextMenu,
  HubMenu,
  type HubContextMenuTargetProps,
  type HubMenuItem,
} from "../../shared/ui/primitive/HubMenu";
import { hubMotionTransitions } from "../../shared/ui/motion/motionConfig";
import { INDICATOR_SLIDE_STYLE, useIndicatorSlide } from "../../shared/ui/primitive/useIndicatorSlide";
import { LIST_ANIMATE_MAX } from "../../shared/theme/breakpoints";
import { anatomyProps } from "../../shared/ui/anatomy";

const MotionHubRow = motion.create(HubRow);

/** The hover highlight of the animated rows: it slides in from the previous row's (M4, `useIndicatorSlide`). */
function RowHighlight() {
  const ref = useIndicatorSlide<HTMLSpanElement>("people-row-highlight", hubMotionTransitions.control);
  return <span ref={ref} {...anatomyProps("span", {
        "data-scope": "person-row",
        "data-part": "highlight",
        "aria-hidden": "true",
        "style": INDICATOR_SLIDE_STYLE,
      })} />;
}

const OVERSCAN = 8;

interface WindowMetrics {
  /** The list's top inside the stage's scrolling area. */
  origin: number;
  /** `--hub-layout-person-h` of the applied experience. */
  row: number;
  /** The list's row gap. */
  gap: number;
}

/** The windowed list's metrics until the first measure. */
const FIRST_METRICS: WindowMetrics = { origin: 0, row: 44, gap: 2 };

/** A People row's More and context menu entries (THEME2 adds Remove friend). */
export type ContactMenuItemId = "ignore" | "remove-friend" | "block" | "unblock" | "remove-ignored";

/**
 * The ids of a row's menu entries, in menu order (pure): Ignore for a request
 * that can be ignored, Remove friend for an accepted friend, Block, and
 * Unblock in the Blocked collection, Remove in the Ignored one -- each only where the list can
 * run it.
 */
export function contactMenuItemIds(
  contact: ContactSnapshot,
  can: { removeFriend: boolean; unblock: boolean; removeIgnored: boolean },
): ContactMenuItemId[] {
  const ids: ContactMenuItemId[] = [];
  if (contact.canIgnore && contact.requestId !== null) ids.push("ignore");
  if (contact.state === "accepted" && can.removeFriend) ids.push("remove-friend");
  if (contact.canBlock) ids.push("block");
  if (contact.state === "blocked" && can.unblock) ids.push("unblock");
  // BKP-03: an ignore a restored backup carried has no request of its own; Remove lifts it too.
  if (contact.state === "ignored" && can.removeIgnored) ids.push("remove-ignored");
  return ids;
}

/** What a key pressed on a person row asks for. */
export type PersonRowIntent =
  | { kind: "select"; accountId: string | null }
  | { kind: "move"; to: "next" | "previous" | "first" | "last" };

/**
 * A row's keyboard (design-system 10.11): Enter or Space selects the person
 * (the context column pins their card), or clears the selection when they
 * are the one selected; Escape clears a selection; the arrows, Home and End
 * move between rows. `null` for any other key.
 */
export function personRowIntent(
  key: string,
  accountId: string,
  selectedContactId: string | null,
): PersonRowIntent | null {
  switch (key) {
    case "Enter":
    case " ":
      return { kind: "select", accountId: selectedContactId === accountId ? null : accountId };
    case "Escape":
      return selectedContactId === null ? null : { kind: "select", accountId: null };
    case "ArrowDown":
      return { kind: "move", to: "next" };
    case "ArrowUp":
      return { kind: "move", to: "previous" };
    case "Home":
      return { kind: "move", to: "first" };
    case "End":
      return { kind: "move", to: "last" };
    default:
      return null;
  }
}

/**
 * One People collection's rows (design-system 10.11): avatar, name (with a
 * short id suffix for duplicate names), about, and Message / Accept / a
 * "More" menu (Ignore, Block; Unblock in the Blocked collection); the same
 * actions as a context menu. A click or Enter on a friend's row opens the
 * conversation; otherwise a click, Enter or Space selects a row
 * (`personRowIntent`); pointer and focus only preview it. Up to `LIST_ANIMATE_MAX` rows render in flow and share one
 * hover highlight that slides from row to row; above that the rows
 * window through `@tanstack/react-virtual` over the stage's scrolling area
 * and nothing animates (the 500-member mandate).
 */
export function ContactSection({
  state,
  title,
  titleHidden = false,
  icon,
  contacts,
  duplicateNameAccountIds,
  empty,
  emptyArt,
  emptyContent,
  showProfileDetails = true,
  relationship,
  highlightedContactId,
  onHighlightChange,
  selectedContactId,
  onSelect,
  messageOwnerAccountId,
  onAction,
  onBlock,
  onUnblock,
  onRemoveFriend,
  onRemoveIgnored,
  onMessage,
  searchResult = false,
}: {
  state: ContactSnapshot["state"];
  title: string;
  /** A collection's own page already names it in its header: the title stays for assistive technology only. */
  titleHidden?: boolean;
  icon: ReactNode;
  contacts: ContactSnapshot[];
  duplicateNameAccountIds: Set<string>;
  empty?: string;
  /** A collection's designed empty state (THEME2): the pack's art and a short title over `empty`. */
  emptyArt?: { kind: EmptyArtKind; title: string };
  /** A collection's own empty state in place of the designed one (the phone's empty friends list). */
  emptyContent?: ReactNode;
  showProfileDetails?: boolean;
  relationship: RelationshipMutationSession;
  highlightedContactId: string | null;
  onHighlightChange(accountId: string | null): void;
  selectedContactId: string | null;
  onSelect(accountId: string | null): void;
  messageOwnerAccountId?: string;
  onAction(contact: ContactSnapshot, action: "accept" | "ignore"): void;
  onBlock(contact: ContactSnapshot): void;
  /** The Blocked collection's Unblock (a confirmation first). */
  onUnblock?(contact: ContactSnapshot): void;
  /** An accepted friend's Remove friend (a confirmation first). */
  onRemoveFriend?(contact: ContactSnapshot): void;
  /** The Ignored collection's Remove (a confirmation first). */
  onRemoveIgnored?(contact: ContactSnapshot): void;
  onMessage?(contact: ContactSnapshot): void;
  searchResult?: boolean;
}) {
  const { messages } = useI18n();
  const backupText = useBackupBuddyCopy();
  const mobile = isMobileRuntime();
  const presenceOf = usePersonPresenceLookup(messageOwnerAccountId);
  const memberNames = useKnownMemberNames();
  const windowed = contacts.length > LIST_ANIMATE_MAX;
  const listRef = useRef<HTMLUListElement>(null);
  const rows = useRef(new Map<string, HTMLElement>());
  const pendingFocus = useRef<string | null>(null);
  const [scrollElement, setScrollElement] = useState<HTMLElement | null>(null);
  const [metrics, setMetrics] = useState<WindowMetrics>(() => mobile ? { ...FIRST_METRICS, row: 72, gap: 0 } : FIRST_METRICS);

  // The stage's scrolling area and the list's place in it, measured only in
  // ResizeObserver callbacks, never in a commit.
  useEffect(() => {
    const list = listRef.current;
    if (!windowed || list === null) return undefined;
    const scroll = list.closest<HTMLElement>('[data-scope="shell"][data-part="stage-content"]');
    if (scroll === null) return undefined;
    setScrollElement(scroll);
    const observer = new ResizeObserver(() => {
      const style = getComputedStyle(list);
      const row = Number.parseFloat(style.getPropertyValue("--hub-layout-person-h"));
      const gap = Number.parseFloat(style.rowGap);
      const origin = list.getBoundingClientRect().top - scroll.getBoundingClientRect().top + scroll.scrollTop;
      setMetrics((current) => {
        const next: WindowMetrics = {
          origin,
          row: Number.isFinite(row) && row > 0 ? row : current.row,
          gap: Number.isFinite(gap) ? gap : current.gap,
        };
        return next.origin === current.origin && next.row === current.row && next.gap === current.gap
          ? current
          : next;
      });
    });
    observer.observe(scroll);
    observer.observe(list);
    return () => observer.disconnect();
  }, [windowed]);

  const virtualizer = useVirtualizer<HTMLElement, HTMLElement>({
    count: windowed ? contacts.length : 0,
    getScrollElement: () => scrollElement,
    estimateSize: () => metrics.row,
    gap: metrics.gap,
    scrollMargin: metrics.origin,
    getItemKey: (index) => contacts[index]?.accountId ?? index,
    overscan: OVERSCAN,
    // The first window renders before the area is measured, so the list never opens empty.
    initialRect: { width: 0, height: 800 },
    enabled: windowed,
  });

  const register = useCallback((accountId: string, element: HTMLElement | null) => {
    if (element === null) {
      rows.current.delete(accountId);
      return;
    }
    rows.current.set(accountId, element);
    if (pendingFocus.current === accountId) {
      pendingFocus.current = null;
      element.focus();
    }
  }, []);

  function focusRow(index: number) {
    const contact = contacts[index];
    if (contact === undefined) return;
    const element = rows.current.get(contact.accountId);
    if (element !== undefined) {
      element.focus();
      return;
    }
    // Windowed and off screen: it takes focus once scrolled into the window.
    pendingFocus.current = contact.accountId;
    virtualizer.scrollToIndex(index, { align: "auto" });
  }

  function onRowKeyDown(event: KeyboardEvent<HTMLElement>, contact: ContactSnapshot, index: number) {
    if (event.defaultPrevented || event.target !== event.currentTarget) return;
    if (event.key === "Enter" && opensConversation(contact)) {
      event.preventDefault();
      event.stopPropagation();
      onMessage?.(contact);
      return;
    }
    const intent = personRowIntent(event.key, contact.accountId, selectedContactId);
    if (intent === null) return;
    if (intent.kind === "select") {
      event.preventDefault();
      event.stopPropagation();
      onSelect(intent.accountId);
      return;
    }
    // While searching, PeopleList moves between the search field and every result.
    if (searchResult) return;
    event.preventDefault();
    const last = contacts.length - 1;
    focusRow(
      intent.to === "next"
        ? Math.min(index + 1, last)
        : intent.to === "previous"
          ? Math.max(index - 1, 0)
          : intent.to === "first"
            ? 0
            : last,
    );
  }

  /** A friend's row opens the conversation (click or Enter); Space still pins their card. */
  function opensConversation(contact: ContactSnapshot): boolean {
    return contact.state === "accepted" && onMessage !== undefined;
  }

  function onRowClick(event: MouseEvent<HTMLElement>, contact: ContactSnapshot) {
    // The row's own buttons act on their own.
    if (event.target instanceof Element && event.target.closest("button") !== null) return;
    if (opensConversation(contact)) {
      onMessage?.(contact);
      return;
    }
    onSelect(selectedContactId === contact.accountId ? null : contact.accountId);
  }

  function renderContact(contact: ContactSnapshot, index: number, offset?: number) {
    const displayName = contactDisplayName(contact, memberNames, messages);
    const busy =
      relationship.contactAccountId === contact.accountId &&
      (relationship.phase === "pending" || relationship.phase === "awaiting_canonical");
    const secondaryItems: HubMenuItem[] = contactMenuItemIds(contact, {
      removeFriend: onRemoveFriend !== undefined,
      unblock: onUnblock !== undefined,
      removeIgnored: onRemoveIgnored !== undefined,
    }).map((id): HubMenuItem => {
      switch (id) {
        case "ignore":
          return {
            id,
            label: messages.people.ignore,
            icon: <EyeOff aria-hidden="true" size={16} />,
            disabled: busy,
            onSelect: () => onAction(contact, "ignore"),
          };
        case "remove-friend":
          return {
            id,
            label: messages.people.removeFriend,
            icon: <UserMinus aria-hidden="true" size={16} />,
            disabled: busy,
            onSelect: () => onRemoveFriend?.(contact),
          };
        case "block":
          return {
            id,
            label: messages.people.block,
            icon: <Ban aria-hidden="true" size={16} />,
            disabled: busy,
            onSelect: () => onBlock(contact),
          };
        case "remove-ignored":
          return {
            id,
            label: messages.people.removeIgnored,
            icon: <Trash2 aria-hidden="true" size={16} />,
            disabled: busy,
            onSelect: () => onRemoveIgnored?.(contact),
          };
        case "unblock":
          return {
            id,
            label: messages.people.unblock,
            icon: <Undo2 aria-hidden="true" size={16} />,
            disabled: busy,
            onSelect: () => onUnblock?.(contact),
          };
      }
    });
    if (contact.state === "accepted") secondaryItems.unshift({ id: "backup-buddy", label: backupText.action(displayName), onSelect: () => openBackupBuddy(contact.accountId, displayName) });
    const shown = presenceOf(contact.accountId, contact.profile?.status ?? null);
    const content = mobile ? <MobileContactRow contact={contact} name={displayName}
      status={contact.state === "accepted" ? shown.label : null} presence={contact.state === "accepted" ? shown.dot : null}
      busy={busy} actions={secondaryItems}
      onActivate={() => opensConversation(contact) ? onMessage?.(contact) : onSelect(selectedContactId === contact.accountId ? null : contact.accountId)}
      onMessage={contact.state === "accepted" && onMessage ? () => onMessage(contact) : undefined}
      onAccept={contact.canAccept && contact.requestId !== null ? () => onAction(contact, "accept") : undefined}
      onUnblock={contact.state === "blocked" && onUnblock ? () => onUnblock(contact) : undefined} /> : (
      <>
        {highlightedContactId === contact.accountId &&
          (windowed ? <span {...anatomyProps("span", {
        "data-scope": "person-row",
        "data-part": "highlight",
        "aria-hidden": "true",
      })} /> : <RowHighlight />)}
        <HubAvatar seed={contact.accountId} name={displayName} size="lg" standalone={false} presence={contact.state === "accepted" ? shown.dot : null} />
        <span {...anatomyProps("span", {
        "data-scope": "person-row",
        "data-part": "copy",
      })} >
          <span {...anatomyProps("span", {
        "data-scope": "person-row",
        "data-part": "name",
        "data-user-text": "",
      })} >
            <strong>{displayName}</strong>
            {duplicateNameAccountIds.has(contact.accountId) && <code>{shortId(contact.accountId)}</code>}
          </span>
          {contact.state === "accepted" && (!showProfileDetails || contact.profile?.about === null || contact.profile?.about === undefined) && <span {...anatomyProps("span", { "data-scope": "person-row", "data-part": "presence", "data-type": "caption" })}>{shown.label}</span>}
          {contact.state === "restoring" && <span>{messages.people.restoreWaiting}</span>}
          {contact.state === "pending" && (
            <span {...anatomyProps("span", { "data-scope": "person-row", "data-part": "about", "data-type": "caption" })}>
              <AccountIdentityLine accountId={contact.accountId} claimedName={contact.profile?.displayName ?? null} />
            </span>
          )}
          {contact.state !== "pending" && showProfileDetails && contact.profile?.about !== null && contact.profile?.about !== undefined && (
            <span {...anatomyProps("span", {
        "data-scope": "person-row",
        "data-part": "about",
        "data-type": "caption",
        "dir": "auto",
        "data-user-text": "",
      })} >
              {contact.state === "accepted" ? `${shown.label}${contact.profile.about.length > 0 ? ` · ${contact.profile.about}` : ""}` : contact.profile.about}
            </span>
          )}
        </span>
        <span {...anatomyProps("span", {
        "data-scope": "person-row",
        "data-part": "actions",
      })} >
          {contact.state === "accepted" && onMessage !== undefined && (
            <ContactMessageAction
              contact={contact}
              displayName={displayName}
              disabled={busy}
              ownerAccountId={messageOwnerAccountId}
              onMessage={onMessage}
            />
          )}
          {contact.canAccept && contact.requestId !== null && (
            <button {...anatomyProps("button", {
        "data-scope": "person-row",
        "data-part": "action",
        "type": "button",
        "onClick": () => onAction(contact, "accept"),
        "aria-label": messages.people.acceptPerson(displayName),
        "disabled": busy,
      })} >
              {busy && relationship.action === "accept" ? (
                <HubSpinner size={16} />
              ) : (
                <Check aria-hidden="true" size={16} />
              )}
            </button>
          )}
          {contact.state === "ignored" && onRemoveIgnored !== undefined && (
            <button {...anatomyProps("button", {
        "data-scope": "person-row",
        "data-part": "action",
        "data-action": "remove-ignored",
        "type": "button",
        "onClick": () => onRemoveIgnored(contact),
        "aria-label": messages.people.removeIgnoredPerson(displayName),
        "disabled": busy,
      })} >
              <Trash2 aria-hidden="true" size={16} />
            </button>
          )}
          {contact.state === "blocked" && onUnblock !== undefined && (
            <button {...anatomyProps("button", {
        "data-scope": "person-row",
        "data-part": "action",
        "data-action": "unblock",
        "type": "button",
        "onClick": () => onUnblock(contact),
        "aria-label": messages.people.unblockPerson(displayName),
        "disabled": busy,
      })} >
              <Undo2 aria-hidden="true" size={16} />
            </button>
          )}
          {secondaryItems.length > 0 && (
            <HubMenu
              label={messages.people.moreActions(displayName)}
              items={secondaryItems}
              trigger={{
                kind: "custom",
                render: (props) => (
                  <button {...anatomyProps("button", {
        "data-scope": "person-row",
        "data-part": "action",
        ...props,
        "aria-label": messages.people.moreActions(displayName),
        "data-focus-origin": "people-row-actions-trigger",
        "data-focus-target": `person:${contact.accountId}`,
      })} >
                    <MoreHorizontal aria-hidden="true" size={16} />
                  </button>
                ),
              }}
            />
          )}
        </span>
      </>
    );
    const style: CSSProperties | undefined =
      offset === undefined
        ? undefined
        : {
            position: "absolute",
            top: 0,
            insetInline: 0,
            height: metrics.row,
            transform: `translateY(${offset}px)`,
          };
    const renderRow = (menuProps?: HubContextMenuTargetProps) => {
      const rowProps = anatomyProps("li", {
        as: "li" as const,
        ref: (element: HTMLElement | null) => register(contact.accountId, element),
        "data-scope": "person-row",
        "data-part": "root",
        "aria-busy": busy || undefined,
        className: mobile ? "mobile-list-row" : undefined,
        "aria-current": selectedContactId === contact.accountId ? ("true" as const) : undefined,
        "data-contact-account-id": contact.accountId,
        "data-people-search-result": searchResult ? "" : undefined,
        style,
        ...menuProps,
        tabIndex: 0,
        onKeyDown: (event: KeyboardEvent<HTMLElement>) => {
          menuProps?.onKeyDown?.(event);
          onRowKeyDown(event, contact, index);
        },
        onClick: (event: MouseEvent<HTMLElement>) => onRowClick(event, contact),
        onPointerEnter: () => onHighlightChange(contact.accountId),
        onPointerLeave: (event: PointerEvent<HTMLElement>) => {
          if (!event.currentTarget.contains(document.activeElement)) onHighlightChange(null);
        },
        onFocusCapture: () => onHighlightChange(contact.accountId),
        onBlurCapture: (event: FocusEvent<HTMLElement>) => {
          if (!(event.relatedTarget instanceof Node) || !event.currentTarget.contains(event.relatedTarget)) {
            onHighlightChange(null);
          }
        },
      });
      return windowed || mobile ? (
        <HubRow key={contact.accountId} {...rowProps}>
          {content}
        </HubRow>
      ) : (
        <MotionHubRow
          key={contact.accountId}
          {...rowProps}
          layout
          layoutId={`people-contact-${contact.accountId}`}
          initial={false}
          transition={hubMotionTransitions.utility}
        >
          {content}
        </MotionHubRow>
      );
    };
    return secondaryItems.length === 0 ? (
      renderRow()
    ) : (
      <HubContextMenu
        key={contact.accountId}
        label={messages.people.moreActions(displayName)}
        items={secondaryItems}
        focusFallback={() =>
          document.querySelector<HTMLElement>(`[data-focus-target="person:${contact.accountId}"]`)
        }
        renderTarget={(props) => renderRow(props)}
      />
    );
  }

  return (
    <section {...anatomyProps("section", {
        "data-scope": "person-section",
        "data-part": "root",
        "data-contact-state": state,
      })} >
      <h2 {...anatomyProps("h2", {
        "data-scope": "person-section",
        "data-part": "title",
        "data-type": "section-label",
        "className": titleHidden ? "hub-visually-hidden" : undefined,
      })} >
        {icon}
        <span>{title}</span>
        <span {...anatomyProps("span", {
        "data-scope": "person-section",
        "data-part": "count",
        "aria-label": `${contacts.length} ${title.toLocaleLowerCase("en-US")}`,
      })} >
          {contacts.length}
        </span>
      </h2>
      {contacts.length === 0 ? (
        emptyContent !== undefined ? (
          <div {...anatomyProps("div", {
        "data-scope": "person-section",
        "data-part": "empty",
      })} >
            {emptyContent}
          </div>
        ) : emptyArt !== undefined ? (
          <div {...anatomyProps("div", {
        "data-scope": "person-section",
        "data-part": "empty",
      })} >
            <HubEmptyState
              kind={emptyArt.kind}
              title={emptyArt.title}
              description={empty ?? ""}
              role="status"
              size="panel"
            />
          </div>
        ) : (
          <HubEmptyState description={empty ?? ""} role="status" size="inline" />
        )
      ) : (
        <ul ref={listRef} {...anatomyProps("ul", {
        "data-scope": "person-section",
        "data-part": "list",
        "data-windowed": windowed ? "" : undefined,
        "style": windowed ? { height: virtualizer.getTotalSize() } : undefined,
      })} >
          {windowed
            ? virtualizer.getVirtualItems().map((virtual) => {
                const contact = contacts[virtual.index];
                return contact === undefined
                  ? null
                  : renderContact(contact, virtual.index, virtual.start - metrics.origin);
              })
            : contacts.map((contact, index) => renderContact(contact, index))}
        </ul>
      )}
    </section>
  );
}

function ContactMessageAction({
  contact,
  displayName,
  disabled,
  ownerAccountId,
  onMessage,
}: {
  contact: ContactSnapshot;
  displayName: string;
  disabled: boolean;
  ownerAccountId?: string;
  onMessage(contact: ContactSnapshot): void;
}) {
  const { messages } = useI18n();
  return (
    <button {...anatomyProps("button", {
        "data-scope": "person-row",
        "data-part": "action",
        "type": "button",
        "onClick": () => onMessage(contact),
        "aria-label": messages.people.messagePerson(displayName),
        "disabled": disabled,
      })} >
      <MessageCircle aria-hidden="true" size={16} />
    </button>
  );
}
