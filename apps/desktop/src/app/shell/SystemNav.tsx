// System navigation (design-system 9.4, owner decision D12): Home, Messages,
// People (pending friend requests), Activity (items that need attention,
// 1 to 99+) and Devices, then Settings as a gear at the end, which opens
// Appearance. A Spaces destination is rendered too, for the experiences
// whose navigation shows one (Relay, Horizon); the default layout hides it,
// the switcher being the way to Spaces there. Each entry carries
// `data-destination`, so a layout may hide the ones its mockup leaves out
// (Open Sky's and Pixel City's wordmark is the Home link). The current route
// carries `aria-current="page"` and the look's indicator slides to it (M4).
// Icons with label tooltips are the default; the labels show from 1600 px,
// or at every width where the experience opts in with
// `--hub-sysnav-labels: always` on the shell root (Relay's numbered tabs).
// A count hangs on the icon's corner and never takes room in the row.

import { Activity, Boxes, House, Laptop, MessageCircle, Settings, UsersRound, type LucideIcon } from "lucide-react";
import { motion } from "motion/react";
import type { ReactNode } from "react";
import { Link, useLocation } from "react-router";

import { activityNeedsAttention } from "../../features/activity/activityFilters";
import { useActivityStore } from "../../features/activity/activityStore";
import { useI18n } from "../../i18n/I18nProvider";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { useIndicatorTransition } from "../../shared/ui/primitive/HubSegmented";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { buildSettingsRoute, productLocationState, productRoutePaths } from "../router/routeDescriptors";
import { useShellMetrics } from "./RegionSlots";

type Destination = "home" | "messages" | "people" | "spaces" | "activity" | "devices";

const DESTINATIONS: readonly { id: Destination; icon: LucideIcon }[] = [
  { id: "home", icon: House },
  { id: "messages", icon: MessageCircle },
  { id: "people", icon: UsersRound },
  { id: "spaces", icon: Boxes },
  { id: "activity", icon: Activity },
  { id: "devices", icon: Laptop },
];

const INDICATOR_LAYOUT_ID = "shell:sysnav:indicator";

function formatCount(value: number): string {
  return value > 99 ? "99+" : String(value);
}

function isUnder(pathname: string, path: string): boolean {
  return pathname === path || pathname.startsWith(`${path}/`);
}

function usePendingRequests(): number {
  return useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.contacts.filter((contact) => contact.state === "pending" && contact.canAccept)
          .length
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

function SysnavLink({ to, active, accountId, label, name, icon, badge, tooltip, fallback }: SysnavLinkProps) {
  const indicator = useIndicatorTransition();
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
    >
      <span data-scope="sysnav" data-part="icon" aria-hidden="true">
        {icon}
      </span>
      {name !== null && (
        <span data-scope="sysnav" data-part="label" data-type="nav-item" aria-hidden="true">
          {name}
        </span>
      )}
      {badge}
      {active && (
        <motion.span
          layoutId={INDICATOR_LAYOUT_ID}
          data-scope="sysnav"
          data-part="indicator"
          aria-hidden="true"
          transition={indicator}
        />
      )}
    </Link>
  );
  return (
    <HubTooltip content={name ?? label} disabled={!tooltip}>
      {link}
    </HubTooltip>
  );
}

export function SystemNav({ accountId }: { accountId: string }) {
  const { messages } = useI18n();
  const { pathname } = useLocation();
  const { compactNav } = useShellMetrics();
  const pending = usePendingRequests();
  const attention = useActivityStore((state) => state.recent.items?.filter(activityNeedsAttention).length ?? 0);
  const text = messages.shell;

  return (
    <nav data-scope="sysnav" data-part="root" data-region="sysnav" aria-label={text.regions.sysnav}>
      <ul data-scope="sysnav" data-part="list">
        {DESTINATIONS.map(({ id, icon: Icon }) => {
          const count = id === "people" ? pending : id === "activity" ? attention : 0;
          const label =
            id === "people" && count > 0
              ? text.sysnav.peopleAttention(count)
              : id === "activity" && count > 0
                ? text.sysnav.activityAttention(count)
                : text.routes[id];
          return (
            <li key={id} data-scope="sysnav" data-part="entry" data-destination={id}>
              <SysnavLink
                to={productRoutePaths[id]}
                active={isUnder(pathname, productRoutePaths[id])}
                accountId={accountId}
                label={label}
                name={text.routes[id]}
                icon={<Icon size={18} />}
                tooltip={compactNav}
                fallback={id === "home"}
                badge={
                  count > 0 ? (
                    <span data-scope="sysnav" data-part="badge">
                      <HubBadge kind="attention" tone="danger" emphasis="solid" size="xs" value={count} format={formatCount} />
                    </span>
                  ) : null
                }
              />
            </li>
          );
        })}
        <li data-scope="sysnav" data-part="entry" data-destination="settings">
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
      </ul>
    </nav>
  );
}
