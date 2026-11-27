// System navigation (design-system 9.4): Home, Messages, Workspaces, People, Spaces, the
// notification bell and Devices, then the Settings gear. Every row control shares one anatomy
// (icon, name, count). The header row measures its fit: names, then icons with tooltips, then
// "More" takes destinations one at a time; the vertical rail counts how many rows fit.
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
import { useRef, type HTMLAttributes, type ReactNode } from "react";
import { Link, useLocation, useNavigate } from "react-router";
import { useStore } from "zustand";

import { dmSummaryStore } from "../../features/messages/useDmSummaries";
import { unreadDmSummaries } from "../../features/messages/dmSummaryModel";
import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { getThemePack, navLabelsStoreFor } from "../../shared/theme/packRegistry";
import { useFirstRunPulse } from "../../features/onboarding/firstSpace/useFirstRun";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubMenu, type HubMenuEntry } from "../../shared/ui/primitive/HubMenu";
import { SlidingIndicator } from "../../shared/ui/primitive/HubSegmented";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { openInbox, useInboxBell } from "../notifications/InboxCentre";
import {
  buildSettingsRoute,
  productLocationState,
  productRoutePaths,
} from "../router/routeDescriptors";
import { NAV_PRIORITY, type NavDestination } from "./horizontalNavFitModel";
import { useShellMetrics, type SystemDestination } from "./RegionSlots";
import { useHorizontalNavFit } from "./useHorizontalNavFit";
import { useVerticalNavFit } from "./useVerticalNavFit";

type Destination = SystemDestination;

const DESTINATIONS: readonly { id: Destination; icon: LucideIcon }[] = [
  { id: "home", icon: House },
  { id: "people", icon: ContactRound },
  { id: "messages", icon: MessageCircle },
  { id: "spaces", icon: Boxes },
  { id: "workspaces", icon: PanelsTopLeft },
  { id: "devices", icon: Laptop },
  { id: "activity", icon: Bell },
];

const INDICATOR_GROUP = "shell:sysnav:indicator";
/** Lucide's drawing size; the skin shows every glyph at `--hub-nav-icon-size`. */
const GLYPH = 18;

/** An icon alone has room for one digit; a named control shows two. */
function formatCount(value: number, compact: boolean): string {
  const cap = compact ? 9 : 99;
  return value > cap ? `${cap}+` : String(value);
}

function NavCount({ value, compact }: { value: number; compact: boolean }) {
  return <HubBadge kind="attention" tone="danger" emphasis="solid" size="xs" value={value}
    format={(n) => formatCount(n, compact)} />;
}

function isUnder(pathname: string, path: string): boolean {
  return pathname === path || pathname.startsWith(`${path}/`);
}

/** What needs the user at each destination: requests, unread messages, the inbox. */
function useNavCounts(accountId: string, activity: number): Partial<Record<Destination, number>> {
  const people = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.contacts.filter(
          (contact) => contact.state === "pending" && contact.canAccept,
        ).length
      : 0,
  );
  const messages = useStore(dmSummaryStore, state => state.accountId === accountId ? unreadDmSummaries(state.entries) : 0);
  return { people, messages, activity };
}

interface NavFaceProps {
  icon: ReactNode;
  /** The visible name; none for the gear. */
  name: string | null;
  count: number;
  compact: boolean;
  active: boolean;
}

/** The anatomy every row control shares: icon, visible name, count, current marker. */
function NavFace({ icon, name, count, compact, active }: NavFaceProps) {
  return (
    <>
      <span data-scope="sysnav" data-part="icon" aria-hidden="true"
        className="hub-has-scope hub-scope-sysnav hub-has-part hub-part-icon">
        {icon}
      </span>
      {name !== null && (
        <span data-scope="sysnav" data-part="label" data-type="nav-item" aria-hidden="true"
          className="hub-has-scope hub-scope-sysnav hub-has-part hub-part-label">
          {name}
        </span>
      )}
      {count > 0 && (
        <span data-scope="sysnav" data-part="badge" aria-hidden="true"
          className="hub-has-scope hub-scope-sysnav hub-has-part hub-part-badge">
          <NavCount value={count} compact={compact} />
        </span>
      )}
      {active && (
        <SlidingIndicator group={INDICATOR_GROUP} data-scope="sysnav" data-part="indicator"
          aria-hidden="true"
          className="hub-has-scope hub-scope-sysnav hub-has-part hub-part-indicator" />
      )}
    </>
  );
}

interface NavEntryProps extends HTMLAttributes<HTMLLIElement> {
  id: NavDestination | "overflow";
  /** Folded into "More": it leaves the layout and stays in the DOM for the fit probe. */
  folded?: boolean;
  count?: number;
}

function NavEntry({ id, folded = false, count = 0, children, ...rest }: NavEntryProps) {
  return (
    <li {...rest} data-scope="sysnav" data-part="entry" data-destination={id}
      data-nav-count={count ? formatCount(count, false) : undefined}
      data-fit-hidden={folded ? "" : undefined} style={folded ? { display: "none" } : undefined}
      className="hub-has-scope hub-scope-sysnav hub-has-part hub-part-entry">
      {children}
    </li>
  );
}

interface SysnavLinkProps extends NavFaceProps {
  to: string;
  accountId: string;
  /** The accessible name: the visible name, with the attention count when there is one. */
  label: string;
  tooltip: boolean;
  fallback: boolean;
  /** Settings is a control of its own kind (its own box in a row), named or not. */
  settings?: boolean;
  /** The first-run hint this task carries: its ring and the card beside the entry. */
  firstRun?: { hint: "friends"; placement: string };
}

function SysnavLink({
  to, accountId, label, tooltip, fallback, settings = false, firstRun, ...face
}: SysnavLinkProps) {
  return (
    <HubTooltip content={label} disabled={!tooltip}>
      <Link to={to} state={productLocationState(accountId)} aria-label={label}
        aria-current={face.active ? "page" : undefined} data-scope="sysnav" data-part="item"
        data-kind={settings ? "settings" : "destination"}
        data-route-focus-fallback={fallback ? "" : undefined}
        {...(firstRun === undefined
          ? undefined
          : {
              "data-first-run-hint": firstRun.hint,
              "data-first-run-placement": firstRun.placement,
            })}
        className="hub-has-scope hub-scope-sysnav hub-has-part hub-part-item">
        <NavFace {...face} />
      </Link>
    </HubTooltip>
  );
}

/** The bell is a row control like the others; it opens the inbox instead of a route. */
function BellEntry({ bell, folded, face }: {
  bell: ReturnType<typeof useInboxBell>; folded: boolean; face: Omit<NavFaceProps, "active">;
}) {
  return (
    <NavEntry id="activity" folded={folded} count={face.count}>
      <HubTooltip content={bell.props["aria-label"]} disabled={!face.compact}>
        <button type="button" {...bell.props} data-scope="sysnav" data-part="item"
          data-kind="destination"
          className="hub-has-scope hub-scope-sysnav hub-has-part hub-part-item">
          <NavFace {...face} active={false} />
        </button>
      </HubTooltip>
    </NavEntry>
  );
}

interface MoreEntryProps {
  shown: boolean;
  label: string;
  /** The folded destinations' summed count. */
  count: number;
  /** "More" stands in for the bell as the inbox's origin while the bell is folded. */
  holdsBell: boolean;
  items: readonly HubMenuEntry[];
}

function MoreEntry({ shown, label, count, holdsBell, items }: MoreEntryProps) {
  return (
    <NavEntry id="overflow" folded={!shown} data-inbox-origin={holdsBell ? "" : undefined}>
      {/* A fresh menu each time "More" returns: an open one never outlives its trigger. */}
      <HubMenu key={String(shown)} label={`${label}${count ? ` (${count})` : ""}`} items={items}
        trigger={{ kind: "icon", icon: <MoreHorizontal size={GLYPH} />,
          badge: count ? <NavCount value={count} compact /> : undefined }} />
    </NavEntry>
  );
}

export function SystemNav({ accountId }: { accountId: string }) {
  const { messages, locale } = useI18n();
  const { pathname } = useLocation();
  const { compactNav } = useShellMetrics();
  const navigate = useNavigate();
  const experience = useStore(appliedAppearanceStore, state => state.effective.experience);
  const vertical = getThemePack(experience).navOrientation === "vertical";
  // A pack may keep its row to icons at every width (Relay's Settings > Appearance switch).
  const labels = useStore(navLabelsStoreFor(experience), state => state.value === "on");;
  const root = useRef<HTMLElement>(null);
  const firstRunFriends = useFirstRunPulse("friends", accountId);
  const capacity = useVerticalNavFit(root, vertical, DESTINATIONS.length + 1);
  const bell = useInboxBell();
  const counts = useNavCounts(accountId, bell.count);
  const fit = useHorizontalNavFit(root, !vertical, labels, [locale, experience, pathname,
    counts.people, counts.messages, counts.activity].join(":"));
  const compact = vertical ? compactNav : fit.icons;
  const text = messages.shell;
  const available = DESTINATIONS.filter(({ id }) => !(id === "workspaces" && isMobileRuntime()));
  const hidden = new Set<NavDestination>(vertical
    ? capacity < DESTINATIONS.length + 1 ? NAV_PRIORITY.slice(Math.max(0, capacity - 1)) : []
    : fit.hidden);
  const overflow = hidden.size > 0;
  const name = (id: Destination) => id === "activity" ? bell.title : text.routes[id];
  const folded = available.filter(({ id }) => hidden.has(id));
  const foldedCount = folded.reduce((total, { id }) => total + (counts[id] ?? 0), 0);
  const settingsRoute = buildSettingsRoute("profile");
  const go = (to: string) => navigate(to, { state: productLocationState(accountId) });
  const menuItems: HubMenuEntry[] = folded.map(({ id, icon: Icon }) => ({
    id, icon: <Icon size={GLYPH} />,
    label: `${name(id)}${counts[id] ? ` (${formatCount(counts[id]!, false)})` : ""}`,
    onSelect: () => (id === "activity" ? openInbox() : go(productRoutePaths[id])),
  }));
  if (hidden.has("settings")) menuItems.push({ id: "settings", label: text.sysnav.settings,
    icon: <Settings size={GLYPH} />, onSelect: () => go(settingsRoute) });
  const shown = available.filter(({ id }) => !vertical || !hidden.has(id));
  const entries = shown.map(({ id, icon: Icon }) => {
    const count = counts[id] ?? 0;
    const face = { icon: <Icon size={GLYPH} />, name: name(id), count, compact };
    if (id === "activity") {
      return <BellEntry key={id} bell={bell} folded={hidden.has(id)} face={face} />;
    }
    const label = id === "people" && count > 0 ? text.sysnav.peopleAttention(count)
      : id === "messages" && count > 0 ? text.sysnav.messagesUnread(count) : text.routes[id];
    return (
      <NavEntry key={id} id={id} folded={hidden.has(id)} count={count}>
        <SysnavLink {...face} to={productRoutePaths[id]} accountId={accountId} label={label}
          active={isUnder(pathname, productRoutePaths[id])} tooltip={compact}
          fallback={id === "home"}
          firstRun={id === "people" && firstRunFriends
            ? { hint: "friends", placement: vertical ? "right-start" : "bottom-start" }
            : undefined} />
      </NavEntry>
    );
  });

  return (
    <nav
      ref={root}
      data-scope="sysnav"
      data-part="root"
      data-region="sysnav"
      data-overflow={overflow ? "" : undefined}
      data-nav-mode={compact ? "icons" : "labels"}
      data-fit-axis={vertical ? "vertical" : "horizontal"}
      aria-label={text.regions.sysnav}
      className="hub-has-scope hub-scope-sysnav hub-has-part hub-part-root"
    >
      <ul data-scope="sysnav" data-part="list"
        className="hub-has-scope hub-scope-sysnav hub-has-part hub-part-list">
        {entries}
        {(!vertical || !overflow) && (
          <NavEntry id="settings" folded={hidden.has("settings")}>
            {/* A vertical rail names every row, Settings too; a row keeps it a gear (0.0.1 test, Horizon). */}
            <SysnavLink to={settingsRoute} accountId={accountId} label={text.sysnav.settings} settings
              name={vertical ? text.sysnav.settings : null} icon={<Settings size={GLYPH} />} count={0}
              compact={compact} active={isUnder(pathname, productRoutePaths.settings)}
              tooltip={!vertical || compact} fallback={false} />
          </NavEntry>
        )}
        {(!vertical || overflow) && (
          <MoreEntry shown={overflow} label={text.sysnav.more} count={foldedCount}
            holdsBell={hidden.has("activity")} items={menuItems} />
        )}
      </ul>
    </nav>
  );
}
