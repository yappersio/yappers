import {
  CircleAlert,
  House,
  Laptop,
  Pencil,
  UserRound,
  UsersRound,
} from "lucide-react";
import { motion, useReducedMotion } from "motion/react";
import { useEffect, useRef, useState } from "react";
import {
  Navigate,
  NavLink,
  Outlet,
  useLocation,
} from "react-router";

import type { AccountSnapshot, AppSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import type { PersistedEntityRef } from "../../shared/entities/EntityRef";
import { shortId } from "../../shared/format/shortId";
import {
  hubMotionTransitions,
  hubShellHandoffAnimation,
} from "../../shared/ui/motion/motionConfig";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { uiLayoutStore } from "../../state/layout/uiLayoutStore";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { UtilityLayer } from "../../shared/utility/UtilityLayer";
import { useSnapshotCoordinator } from "../bootstrap/SnapshotOwner";
import {
  parseBackedProductRoute,
  productLocationState,
  productRoutePaths,
  readProductLocationAccount,
} from "../router/routeDescriptors";
import { CoarseNetworkStatus, GlobalStatusEdge } from "./GlobalStatusEdge";

type ReadyAccount = Extract<AccountSnapshot, { state: "ready" }>;

interface ReadyDesktopShellProps {
  backend: AppSnapshot["backend"];
  account: ReadyAccount;
}

export function DesktopShell() {
  const loadState = useCanonicalStore((state) => state.loadState);
  if (
    loadState.kind !== "ready" ||
    loadState.snapshot.account.state !== "ready" ||
    loadState.snapshot.account.backupPending
  ) {
    return null;
  }
  return (
    <ReadyDesktopShell
      backend={loadState.snapshot.backend}
      account={loadState.snapshot.account}
    />
  );
}

function ReadyDesktopShell({
  backend,
  account,
}: ReadyDesktopShellProps) {
  const { messages } = useI18n();
  const coordinator = useSnapshotCoordinator();
  const location = useLocation();
  const activeRoute = parseBackedProductRoute(location.pathname);
  const inspector = useUtilityStore((state) => state.inspector);
  const toggleInspector = useUtilityStore((state) => state.toggleInspector);
  const openModal = useUtilityStore((state) => state.openModal);
  const activityOpen =
    inspector.status === "open" &&
    inspector.descriptor.kind === "network-activity";
  const contentSettingsOpen =
    inspector.status === "open" &&
    inspector.descriptor.kind === "content-settings";
  const inspectorOpen = inspector.status === "open";
  const [refreshing, setRefreshing] = useState(false);
  const [refreshError, setRefreshError] = useState(false);
  const shellRoot = useRef<HTMLElement>(null);
  const reducedMotion = useReducedMotion() ?? false;
  const handoffAnimation = hubShellHandoffAnimation(reducedMotion);
  const locationAccountId = readProductLocationAccount(location.state);
  const acceptedCount = account.contacts.filter(
    (contact) => contact.state === "accepted",
  ).length;
  const activeDeviceCount = account.devices.items.filter(
    (device) => device.status === "active",
  ).length;

  useEffect(() => {
    let cancelled = false;
    const eligibleContacts: PersistedEntityRef[] = account.contacts
      .filter((contact) => contact.state === "accepted")
      .map((contact) => ({
        kind: "contact",
        accountId: contact.accountId,
      }));
    void (async () => {
      await uiLayoutStore.getState().hydrate(account.accountId);
      if (
        cancelled ||
        uiLayoutStore.getState().accountId !== account.accountId
      ) {
        return;
      }
      await uiLayoutStore.getState().reconcile(eligibleContacts);
    })();
    return () => {
      cancelled = true;
    };
  }, [account.accountId, account.contacts]);

  useEffect(() => {
    if (locationAccountId === account.accountId) {
      shellRoot.current?.focus({ preventScroll: true });
    }
  }, [account.accountId, locationAccountId]);

  if (locationAccountId !== account.accountId) {
    return (
      <Navigate
        to={productRoutePaths.home}
        replace
        state={productLocationState(account.accountId)}
      />
    );
  }

  async function refreshSnapshot() {
    if (refreshing) return;
    setRefreshing(true);
    setRefreshError(false);
    try {
      await coordinator.refresh();
    } catch {
      setRefreshError(true);
    } finally {
      setRefreshing(false);
    }
  }

  const routeTitle =
    activeRoute?.kind === "home"
      ? messages.home.title
      : activeRoute?.kind === "devices"
      ? messages.app.devices
      : activeRoute?.kind === "people"
        ? messages.app.friends
        : messages.app.destinationUnavailable;
  const routeSummary =
    activeRoute?.kind === "home"
      ? messages.home.introduction
      : activeRoute?.kind === "devices"
      ? messages.app.activeCount(activeDeviceCount)
      : activeRoute?.kind === "people"
        ? messages.app.connectionCount(acceptedCount)
        : messages.app.destinationUnavailableShort;

  return (
    <motion.main
      ref={shellRoot}
      className="shell product-root"
      tabIndex={-1}
      data-onboarding-shell-handoff=""
      data-handoff-motion={reducedMotion ? "static" : "bounded"}
      data-handoff-media="static"
      initial={handoffAnimation.initial}
      animate={handoffAnimation.animate}
      transition={
        reducedMotion
          ? { duration: 0 }
          : hubMotionTransitions.utility
      }
    >
      <div
        className={`product-shell${inspectorOpen ? " utility-inspector-open" : ""}`}
      >
        <GlobalStatusEdge
          routeTitle={routeTitle}
          routeSummary={routeSummary}
          activityOpen={activityOpen}
          contentSettingsOpen={contentSettingsOpen}
          refreshing={refreshing}
          onToggleActivity={() =>
            void toggleInspector({
              kind: "network-activity",
              target: { scope: "recent" },
              origin: "activity-trigger",
            })
          }
          onToggleContentSettings={() =>
            void toggleInspector({
              kind: "content-settings",
              target: { section: "overview" },
              origin: "content-settings-trigger",
            })
          }
          onRefresh={() => void refreshSnapshot()}
        />

        <div className="product-workspace">
          <aside className="product-sidebar">
            <div className="account-summary">
              <div className="avatar" aria-hidden="true">
                <UserRound size={22} />
              </div>
              <div className="account-labels">
                <strong>
                  {account.profile?.displayName ?? messages.app.myAccount}
                </strong>
                <span>{shortId(account.accountId)}</span>
              </div>
              <HubTooltip label={messages.app.editProfile}>
                <HubIconButton
                  className="profile-edit-button"
                  size="compact"
                  type="button"
                  onClick={() =>
                    void openModal({
                      kind: "profile-edit",
                      target: { accountId: account.accountId },
                      origin: "profile-trigger",
                    })
                  }
                  label={messages.app.editProfile}
                  data-focus-origin="profile-trigger"
                >
                  <Pencil aria-hidden="true" size={15} />
                </HubIconButton>
              </HubTooltip>
            </div>

            <nav
              className="primary-nav"
              aria-label={messages.app.primarySections}
            >
              <NavLink
                to={productRoutePaths.home}
                state={productLocationState(account.accountId)}
                className={({ isActive }) => (isActive ? "active" : undefined)}
                aria-label={messages.home.title}
                data-route-focus-fallback
                end
              >
                <House aria-hidden="true" size={18} />
                <span>{messages.home.title}</span>
              </NavLink>
              <NavLink
                to={productRoutePaths.people}
                state={productLocationState(account.accountId)}
                className={({ isActive }) => (isActive ? "active" : undefined)}
                aria-label={messages.app.friends}
                end
              >
                <UsersRound aria-hidden="true" size={18} />
                <span>{messages.app.friends}</span>
                <small>{acceptedCount}</small>
              </NavLink>
              <NavLink
                to={productRoutePaths.devices}
                state={productLocationState(account.accountId)}
                className={({ isActive }) => (isActive ? "active" : undefined)}
                aria-label={messages.app.devices}
              >
                <Laptop aria-hidden="true" size={18} />
                <span>{messages.app.devices}</span>
                <small>{activeDeviceCount}</small>
              </NavLink>
            </nav>

            <div className="sidebar-spacer" />
            <CoarseNetworkStatus state={backend.network.state} />
          </aside>

          <section className="product-view">
            {(refreshError ||
              backend.prereleaseDataArchived ||
              backend.contentStorageDegraded) && (
              <div className="product-notices" role="status">
                {refreshError && (
                  <span className="product-refresh-error" role="alert">
                    <CircleAlert aria-hidden="true" size={15} />
                    {messages.app.refreshFailed}
                  </span>
                )}
                {backend.prereleaseDataArchived && (
                  <span>
                    <CircleAlert aria-hidden="true" size={15} />
                    {messages.app.prereleaseDataArchived}
                  </span>
                )}
                {backend.contentStorageDegraded && (
                  <span>
                    <CircleAlert aria-hidden="true" size={15} />
                    {messages.app.contentStorageDegraded}
                  </span>
                )}
              </div>
            )}
            <Outlet />
          </section>
        </div>

        <UtilityLayer />
      </div>
    </motion.main>
  );
}
