import {
  CircleAlert,
  Laptop,
  Pencil,
  UserRound,
  UsersRound,
} from "lucide-react";
import { useRef, useState, type RefObject } from "react";
import {
  Navigate,
  NavLink,
  Outlet,
  useLocation,
} from "react-router";

import {
  commandErrorCode,
  updateProfile,
  type AccountSnapshot,
  type AppSnapshot,
} from "../../bridge/backend";
import {
  ActivityHistory,
  ActivitySidebar,
} from "../../features/activity/ActivitySidebar";
import { ContentSettingsSidebar } from "../../features/content-settings/ContentSettingsSidebar";
import { ProfileDialog } from "../../features/profile/ProfileDialog";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { useShellStore } from "../../state/shell/shellStore";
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
  revision: number;
  backend: AppSnapshot["backend"];
  account: ReadyAccount;
  onSnapshot(snapshot: AppSnapshot): void;
}

export function DesktopShell() {
  const loadState = useCanonicalStore((state) => state.loadState);
  const acceptSnapshot = useCanonicalStore((state) => state.acceptSnapshot);
  if (
    loadState.kind !== "ready" ||
    loadState.snapshot.account.state !== "ready" ||
    loadState.snapshot.account.backupPending
  ) {
    return null;
  }
  return (
    <ReadyDesktopShell
      revision={loadState.snapshot.revision}
      backend={loadState.snapshot.backend}
      account={loadState.snapshot.account}
      onSnapshot={acceptSnapshot}
    />
  );
}

function ReadyDesktopShell({
  revision,
  backend,
  account,
  onSnapshot,
}: ReadyDesktopShellProps) {
  const { messages } = useI18n();
  const coordinator = useSnapshotCoordinator();
  const location = useLocation();
  const activeRoute = parseBackedProductRoute(location.pathname);
  const inspector = useShellStore((state) => state.inspector);
  const modal = useShellStore((state) => state.modal);
  const toggleInspector = useShellStore((state) => state.toggleInspector);
  const closeInspector = useShellStore((state) => state.closeInspector);
  const showActivityHistory = useShellStore(
    (state) => state.showActivityHistory,
  );
  const closeModal = useShellStore((state) => state.closeModal);
  const activityOpen = inspector === "activity";
  const contentSettingsOpen = inspector === "content-settings";
  const activityHistoryOpen = modal === "activity-history";
  const [profileOpen, setProfileOpen] = useState(false);
  const [profileBusy, setProfileBusy] = useState(false);
  const [profileError, setProfileError] = useState<string | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [refreshError, setRefreshError] = useState(false);
  const activityButton = useRef<HTMLButtonElement>(null);
  const settingsButton = useRef<HTMLButtonElement>(null);
  const profileButton = useRef<HTMLButtonElement>(null);
  const acceptedCount = account.contacts.filter(
    (contact) => contact.state === "accepted",
  ).length;
  const activeDeviceCount = account.devices.items.filter(
    (device) => device.status === "active",
  ).length;

  if (readProductLocationAccount(location.state) !== account.accountId) {
    return (
      <Navigate
        to={productRoutePaths.people}
        replace
        state={productLocationState(account.accountId)}
      />
    );
  }

  function restoreFocus(ref: RefObject<HTMLButtonElement | null>) {
    window.setTimeout(() => ref.current?.focus(), 0);
  }

  async function saveProfile(
    displayName: string,
    about: string,
    status: string,
  ) {
    setProfileBusy(true);
    setProfileError(null);
    try {
      onSnapshot(await updateProfile(displayName, about, status));
      setProfileOpen(false);
    } catch (error) {
      const code = commandErrorCode(error);
      if (code === "profile_refresh_pending") {
        setProfileOpen(false);
      } else {
        setProfileError(
          code === "profile_invalid"
            ? messages.profile.invalid
            : messages.profile.saveFailed,
        );
      }
    } finally {
      setProfileBusy(false);
    }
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
    activeRoute?.kind === "devices"
      ? messages.app.devices
      : activeRoute?.kind === "people"
        ? messages.app.friends
        : messages.app.destinationUnavailable;
  const routeSummary =
    activeRoute?.kind === "devices"
      ? messages.app.activeCount(activeDeviceCount)
      : activeRoute?.kind === "people"
        ? messages.app.connectionCount(acceptedCount)
        : messages.app.destinationUnavailableShort;

  return (
    <main className="shell product-root">
      <div className="product-shell">
        <GlobalStatusEdge
          routeTitle={routeTitle}
          routeSummary={routeSummary}
          activityButton={activityButton}
          settingsButton={settingsButton}
          activityOpen={activityOpen}
          contentSettingsOpen={contentSettingsOpen}
          refreshing={refreshing}
          onToggleActivity={() => toggleInspector("activity")}
          onToggleContentSettings={() => toggleInspector("content-settings")}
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
                  ref={profileButton}
                  className="profile-edit-button"
                  size="compact"
                  type="button"
                  onClick={() => {
                    setProfileError(null);
                    setProfileOpen(true);
                  }}
                  label={messages.app.editProfile}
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

        {activityOpen && (
          <ActivitySidebar
            revision={revision}
            contacts={account.contacts}
            onClose={() => {
              closeInspector();
              restoreFocus(activityButton);
            }}
            onViewAll={showActivityHistory}
          />
        )}
        {activityHistoryOpen && (
          <ActivityHistory
            revision={revision}
            contacts={account.contacts}
            onClose={() => {
              closeModal();
              restoreFocus(activityButton);
            }}
          />
        )}
        {contentSettingsOpen && (
          <ContentSettingsSidebar
            onClose={() => {
              closeInspector();
              restoreFocus(settingsButton);
            }}
          />
        )}
        {profileOpen && (
          <ProfileDialog
            profile={account.profile}
            busy={profileBusy}
            error={profileError}
            onClose={() => {
              if (profileBusy) return;
              setProfileOpen(false);
            }}
            onSubmit={saveProfile}
          />
        )}
      </div>
    </main>
  );
}
