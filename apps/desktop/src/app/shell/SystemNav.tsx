// Shared measured navigation: names, then icon tooltips, then individual overflow entries.
import { InboxBell, openInbox, useInboxUnreadCount } from "../notifications/InboxCentre";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import {
  Bell,
  Boxes,
  ContactRound,
  House,
  Laptop,
  MessageCircle,
  MoreHorizontal,
  PanelsTopLeft,
  Settings,
  type LucideIcon,
} from "lucide-react";
import { useRef, type ReactNode } from "react";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { useVerticalNavFit } from "./useVerticalNavFit";
import { useHorizontalNavFit } from "./useHorizontalNavFit";
import { NAV_PRIORITY, type NavDestination } from "./horizontalNavFitModel";
import { Link, useLocation, useNavigate } from "react-router";
import { useStore } from "zustand";

import {
  conversationStore,
  type ConversationEntry,
} from "../../features/messages/conversationStore";
import { compareDecimalStrings } from "../../features/messages/messagesModel";
import { useI18n } from "../../i18n/I18nProvider";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubMenu } from "../../shared/ui/primitive/HubMenu";
import { SlidingIndicator } from "../../shared/ui/primitive/HubSegmented";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import {
  buildSettingsRoute,
  productLocationState,
  productRoutePaths,
} from "../router/routeDescriptors";
import { useShellMetrics, type SystemDestination } from "./RegionSlots";

type Destination = SystemDestination;

const DESTINATIONS: readonly { id: Destination; icon: LucideIcon }[] = [
  { id: "home", icon: House },
  { id: "messages", icon: MessageCircle },
  { id: "workspaces", icon: PanelsTopLeft },
  { id: "people", icon: ContactRound },
  { id: "spaces", icon: Boxes },
  { id: "activity", icon: Bell },
  { id: "devices", icon: Laptop },
];

const INDICATOR_GROUP = "shell:sysnav:indicator";

function formatIconCount(value: number): string {
  return value > 9 ? "9+" : String(value);
}

function formatCount(value: number): string {
  return value > 99 ? "99+" : String(value);
}

function isUnder(pathname: string, path: string): boolean {
  return pathname === path || pathname.startsWith(`${path}/`);
}

/**
 * Unread direct messages in the conversations this session has loaded:
 * incoming messages past each conversation's read marks -- the archive
 * sequence one and the creation time another device read through -- (all of
 * them where none was ever read). A conversation not loaded yet adds nothing:
 * the count never claims more than the app knows.
 */
export function unreadDirectMessages(entries: Readonly<Record<string, ConversationEntry>>): number {
  let count = 0;
  for (const entry of Object.values(entries)) {
    const mark = entry.readThroughSeq;
    const readThroughMs = entry.readThroughCreatedAtMs;
    for (const message of entry.messages) {
      if (message.direction !== "incoming") continue;
      if (readThroughMs != null && message.createdAtMs <= readThroughMs) continue;
      if (mark === null || compareDecimalStrings(message.archiveSeq, mark) > 0) count += 1;
    }
  }
  return count;
}

function usePendingRequests(): number {
  return useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.contacts.filter(
          (contact) => contact.state === "pending" && contact.canAccept,
        ).length
      : 0,
  );
}

interface SysnavLinkProps {
  to: string;
  active: boolean;
  accountId: string;
  /** The accessible name (with the attention count when there is one). */
  label: string;
  /** The visible name; none for the gear. */
  name: string | null;
  icon: ReactNode;
  badge: ReactNode;
  tooltip: boolean;
  fallback: boolean;
}

function SysnavLink({
  to,
  active,
  accountId,
  label,
  name,
  icon,
  badge,
  tooltip,
  fallback,
}: SysnavLinkProps) {
  const link = (
    <Link
      to={to}
      state={productLocationState(accountId)}
      aria-label={label}
      aria-current={active ? "page" : undefined}
      data-scope="sysnav"
      data-part="item"
      data-kind={name === null ? "settings" : "destination"}
      data-route-focus-fallback={fallback ? "" : undefined}
      className="hub-has-scope hub-scope-sysnav hub-has-part hub-part-item"
    >
      <span
        data-scope="sysnav"
        data-part="icon"
        aria-hidden="true"
        className="hub-has-scope hub-scope-sysnav hub-has-part hub-part-icon"
      >
        {icon}
      </span>
      {name !== null && (
        <span
          data-scope="sysnav"
          data-part="label"
          data-type="nav-item"
          aria-hidden="true"
          className="hub-has-scope hub-scope-sysnav hub-has-part hub-part-label"
        >
          {name}
        </span>
      )}
      {badge}
      {active && (
        <SlidingIndicator
          group={INDICATOR_GROUP}
          data-scope="sysnav"
          data-part="indicator"
          aria-hidden="true"
          className="hub-has-scope hub-scope-sysnav hub-has-part hub-part-indicator"
        />
      )}
    </Link>
  );
  return (
    <HubTooltip content={label} disabled={!tooltip}>
      {link}
    </HubTooltip>
  );
}

interface DestinationEntryProps {
  id: Destination;
  icon: LucideIcon;
  accountId: string;
  /** What needs the user there (0: nothing). */
  count: number;
  hidden?: boolean;
  compact: boolean;
}

function DestinationEntry({
  id, icon: Icon, accountId, count, hidden, compact,
}: DestinationEntryProps) {
  const { messages } = useI18n();
  const { pathname } = useLocation();
  const text = messages.shell;
  const label =
    id === "people" && count > 0
      ? text.sysnav.peopleAttention(count)
      : id === "activity" && count > 0
        ? text.sysnav.activityAttention(count)
        : id === "messages" && count > 0
          ? text.sysnav.messagesUnread(count)
          : text.routes[id];
  if (id === "activity")
    return (
      <li
        data-scope="sysnav"
        data-part="entry"
        data-destination="activity"
        data-nav-count={formatIconCount(count)}
        data-fit-hidden={hidden ? "" : undefined}
        style={{ display: hidden ? "none" : undefined }}
        inert={hidden || undefined}
        aria-hidden={hidden || undefined}
        className="hub-has-scope hub-scope-sysnav hub-has-part hub-part-entry"
      >
        <InboxBell name={text.routes.activity} compact={compact} />
      </li>
    );
  return (
    <li
      data-scope="sysnav"
      data-part="entry"
      data-destination={id}
      data-nav-count={formatCount(count)}
      data-fit-hidden={hidden ? "" : undefined}
      style={{ display: hidden ? "none" : undefined }}
      inert={hidden || undefined}
      aria-hidden={hidden || undefined}
      className="hub-has-scope hub-scope-sysnav hub-has-part hub-part-entry"
    >
      <SysnavLink
        to={productRoutePaths[id]}
        active={isUnder(pathname, productRoutePaths[id])}
        accountId={accountId}
        label={label}
        name={text.routes[id]}
        icon={<Icon size={18} />}
        tooltip={compact}
        fallback={id === "home"}
        badge={
          count > 0 ? (
            <span
              data-scope="sysnav"
              data-part="badge"
              className="hub-has-scope hub-scope-sysnav hub-has-part hub-part-badge"
            >
              <HubBadge
                kind="attention"
                tone="danger"
                emphasis="solid"
                size="xs"
                value={count}
                format={compact ? formatIconCount : formatCount}
              />
            </span>
          ) : null
        }
      />
    </li>
  );
}

export function SystemNav({ accountId }: { accountId: string }) {
  const { messages, locale } = useI18n();
  const { pathname } = useLocation();
  const { compactNav } = useShellMetrics();
  const navigate = useNavigate();
  const experience = useStore(appliedAppearanceStore, state => state.effective.experience);
  const vertical = experience === "horizon";
  const root = useRef<HTMLElement>(null);
  const capacity = useVerticalNavFit(root, vertical, DESTINATIONS.length + 1);
  const pending = usePendingRequests();
  const unread = useStore(conversationStore, (state) => unreadDirectMessages(state.entries));
  const activity = useInboxUnreadCount();
  const fit = useHorizontalNavFit(root, !vertical,
    `${locale}:${experience}:${pathname}:${pending}:${unread}:${activity}`);
  const compact = vertical ? compactNav : fit.icons;
  const text = messages.shell;
  const counts: Partial<Record<Destination, number>> = {
    people: pending, messages: unread, activity,
  };
  const available = DESTINATIONS.filter(({ id }) => !(id === "workspaces" && isMobileRuntime()));
  const hidden = new Set<NavDestination>(vertical
    ? capacity < DESTINATIONS.length + 1
      ? NAV_PRIORITY.slice(Math.max(0, capacity - 1))
      : []
    : fit.hidden);
  const overflow = hidden.size > 0;
  const shown = available.filter(({ id }) =>
    !vertical || !hidden.has(id),
  );
  const hiddenCount = available
    .filter(({ id }) => hidden.has(id))
    .reduce((total, { id }) => total + (counts[id] ?? 0), 0);
  const overflowItems = available
    .filter(({ id }) => hidden.has(id))
    .map(({ id, icon: Icon }) => ({
      id,
      label: `${text.routes[id]}${counts[id] ? ` (${formatCount(counts[id]!)})` : ""}`,
      icon: <Icon size={18} />,
      onSelect: () => {
        if (id === "activity") {
          openInbox(root.current?.querySelector<HTMLButtonElement>(
            '[data-destination="overflow"] button',
          ) ?? null);
        }
        else navigate(productRoutePaths[id], { state: productLocationState(accountId) });
      },
    }));
  const entries = shown.map(({ id, icon }) => (
    <DestinationEntry key={id} id={id} icon={icon} accountId={accountId} count={counts[id] ?? 0}
      compact={compact} hidden={!vertical && hidden.has(id)} />
  ));

  return (
    <nav
      ref={root}
      data-scope="sysnav"
      data-part="root"
      data-region="sysnav"
      data-overflow={overflow ? "" : undefined}
      data-nav-mode={compact ? "icons" : "labels"}
      data-fit-axis={vertical ? "vertical" : "horizontal"}
      data-fit-ready={fit.ready ? "" : undefined}
      style={{ opacity: fit.ready ? undefined : 0 }}
      inert={!fit.ready || undefined}
      aria-hidden={!fit.ready || undefined}
      aria-label={text.regions.sysnav}
      className="hub-has-scope hub-scope-sysnav hub-has-part hub-part-root"
    >
      <ul
        data-scope="sysnav"
        data-part="list"
        className="hub-has-scope hub-scope-sysnav hub-has-part hub-part-list"
      >
        {entries}
        {(!vertical || !overflow) && (
          <li
            data-scope="sysnav"
            data-part="entry"
            data-destination="settings"
            data-fit-hidden={hidden.has("settings") ? "" : undefined}
            style={{ display: hidden.has("settings") ? "none" : undefined }}
            inert={hidden.has("settings") || undefined}
            aria-hidden={hidden.has("settings") || undefined}
            className="hub-has-scope hub-scope-sysnav hub-has-part hub-part-entry"
          >
            <SysnavLink
              to={buildSettingsRoute("appearance")}
              active={isUnder(pathname, productRoutePaths.settings)}
              accountId={accountId}
              label={text.sysnav.settings}
              name={null}
              icon={<Settings size={18} />}
              tooltip
              fallback={false}
              badge={null}
            />
          </li>
        )}
        {(!vertical || overflow) && (
          <li className="hub-scope-sysnav hub-part-entry" data-destination="overflow"
            data-fit-hidden={!overflow ? "" : undefined}
            style={{ display: !overflow ? "none" : undefined }}
            inert={!overflow || undefined} aria-hidden={!overflow || undefined}>
            <HubMenu
              label={`${text.sysnav.more}${hiddenCount ? ` (${hiddenCount})` : ""}`}
              trigger={{
                kind: "icon",
                tooltipLabel: text.sysnav.more,
                icon: <MoreHorizontal size={18} />,
                badge: hiddenCount ? <HubBadge kind="attention" tone="danger"
                  value={hiddenCount} format={formatIconCount} /> : undefined,
              }}
              items={[
                ...overflowItems,
                ...(hidden.has("settings") ? [{
                  id: "settings",
                  label: text.sysnav.settings,
                  icon: <Settings size={18} />,
                  onSelect: () => {
                    navigate(buildSettingsRoute("appearance"), {
                      state: productLocationState(accountId),
                    });
                  },
                }] : []),
              ]}
            />
          </li>
        )}
      </ul>
    </nav>
  );
}
