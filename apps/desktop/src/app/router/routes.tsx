import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { Navigate } from "react-router";
import { WorkspaceRoute } from "../../features/workspaces/WorkspaceRoute";
import { GroupChatPage } from "../../features/groups/GroupChatPage";
import { House } from "lucide-react";
import { useNavigate } from "react-router";

import { DevicesRoute as DevicesSurface } from "../../features/devices/DevicesRoute";
import { ActivityRoute } from "../../features/activity/ActivityRoute";
import { projectReadyDevices } from "../../features/devices/deviceModel";
import { HomeRoute } from "../../features/home/HomeRoute";
import { ScopedSpacesRoute } from "../../features/scopedSpaces/ScopedSpacesRoute";
import { SettingsRoute } from "../../features/settings/SettingsRoute";
import { MessagesRoute } from "../../features/messages/MessagesRoute";
import { PeopleLibrary } from "../../features/people/PeopleLibrary";
import type { PeopleCollection } from "../../features/people/peopleModel";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { useSnapshotCoordinator } from "../bootstrap/SnapshotOwner";
import { productLocationState, productRoutePaths } from "./routeDescriptors";

export function HomeProductRoute() {
  const state = useCanonicalStore((canonical) => canonical.loadState);
  const refreshState = useCanonicalStore(
    (canonical) => canonical.refreshState,
  );
  if (
    state.kind !== "ready" ||
    state.snapshot.account.state !== "ready" ||
    state.snapshot.account.backupPending
  ) {
    return null;
  }
  const { account, backend } = state.snapshot;
  return (
    <HomeRoute
      accountId={account.accountId}
      profile={account.profile}
      contacts={account.contacts}
      devices={account.devices}
      backend={backend}
      refreshState={refreshState}
    />
  );
}

export function PeopleRoute({ collection = "accepted" }: { collection?: PeopleCollection }) {
  const state = useCanonicalStore((canonical) => canonical.loadState);
  const acceptSnapshot = useCanonicalStore(
    (canonical) => canonical.acceptSnapshot,
  );
  if (
    state.kind !== "ready" ||
    state.snapshot.account.state !== "ready" ||
    state.snapshot.account.backupPending
  ) {
    return null;
  }
  const { account } = state.snapshot;
  return (
    <PeopleLibrary
      key={collection}
      initialCollection={collection}
      accountId={account.accountId}
      profile={account.profile}
      friendInvite={account.friendInvite}
      contacts={account.contacts}
      onSnapshot={acceptSnapshot}
    />
  );
}

export function MessagesProductRoute({
  view,
}: {
  view: "bare" | "classic";
}) {
  const state = useCanonicalStore((canonical) => canonical.loadState);
  const acceptSnapshot = useCanonicalStore(
    (canonical) => canonical.acceptSnapshot,
  );
  if (
    state.kind !== "ready" ||
    state.snapshot.account.state !== "ready" ||
    state.snapshot.account.backupPending
  ) {
    return null;
  }
  return (
    <MessagesRoute
      view={view}
      accountId={state.snapshot.account.accountId}
      contacts={state.snapshot.account.contacts}
      canonicalRevision={state.snapshot.revision}
      onSnapshot={acceptSnapshot}
    />
  );
}

export function WorkspaceProductRoute() {
  const state = useCanonicalStore((canonical) => canonical.loadState);
  const acceptSnapshot = useCanonicalStore((canonical) => canonical.acceptSnapshot);
  if (state.kind !== "ready" || state.snapshot.account.state !== "ready" || state.snapshot.account.backupPending) return null;
  if (isMobileRuntime()) return <Navigate replace to={productRoutePaths.messages} state={productLocationState(state.snapshot.account.accountId)} />;
  return <WorkspaceRoute key={state.snapshot.account.accountId} accountId={state.snapshot.account.accountId} contacts={state.snapshot.account.contacts} canonicalRevision={state.snapshot.revision} onSnapshot={acceptSnapshot} />;
}

export function DevicesRoute() {
  const state = useCanonicalStore((canonical) => canonical.loadState);
  if (
    state.kind !== "ready" ||
    state.snapshot.account.state !== "ready" ||
    state.snapshot.account.backupPending
  ) {
    return null;
  }
  const projection = projectReadyDevices(state.snapshot.account);
  return <DevicesSurface projection={projection} />;
}

export function ScopedSpacesProductRoute() {
  const state = useCanonicalStore((canonical) => canonical.loadState);
  const acceptSnapshot = useCanonicalStore(
    (canonical) => canonical.acceptSnapshot,
  );
  if (
    state.kind !== "ready" ||
    state.snapshot.account.state !== "ready" ||
    state.snapshot.account.backupPending
  ) {
    return null;
  }
  return (
    <ScopedSpacesRoute
      accountId={state.snapshot.account.accountId}
      contacts={state.snapshot.account.contacts}
      onSnapshot={acceptSnapshot}
    />
  );
}

export function ActivityProductRoute() {
  const state = useCanonicalStore((canonical) => canonical.loadState);
  if (
    state.kind !== "ready" ||
    state.snapshot.account.state !== "ready" ||
    state.snapshot.account.backupPending
  ) {
    return null;
  }
  return (
    <ActivityRoute
      revision={state.snapshot.revision}
      contacts={state.snapshot.account.contacts}
      networkState={state.snapshot.backend.network.state}
    />
  );
}

export function SettingsProductRoute() {
  const coordinator = useSnapshotCoordinator();
  const state = useCanonicalStore((canonical) => canonical.loadState);
  const acceptSnapshot = useCanonicalStore(
    (canonical) => canonical.acceptSnapshot,
  );
  if (
    state.kind !== "ready" ||
    state.snapshot.account.state !== "ready" ||
    state.snapshot.account.backupPending
  ) {
    return null;
  }
  return (
    <SettingsRoute
      snapshot={state.snapshot}
      account={state.snapshot.account}
      onSnapshot={acceptSnapshot}
      onRefresh={() => coordinator.refresh()}
    />
  );
}

function useReadyAccountId(): string | null {
  return useCanonicalStore((state) => {
    if (
      state.loadState.kind !== "ready" ||
      state.loadState.snapshot.account.state !== "ready"
    ) {
      return null;
    }
    return state.loadState.snapshot.account.accountId;
  });
}

/** Not found (design-system 10.18): "Destination unavailable" with Return Home. */
export function ProductNotFoundRoute() {
  const { messages } = useI18n();
  const navigate = useNavigate();
  const accountId = useReadyAccountId();
  const text = messages.shell.notFound;

  return (
    <section data-scope="shell" data-part="route-state" aria-label={text.title} data-stage-heading="" tabIndex={-1}
      className="hub-has-scope hub-scope-shell hub-has-part hub-part-route-state"
    >
      <HubEmptyState
        kind="not-found"
        size="page"
        title={text.title}
        description={text.detail}
        actions={
          accountId === null ? undefined : (
            <HubButton
              variant="primary"
              icon={<House aria-hidden="true" size={16} />}
              data-route-focus-fallback=""
              onClick={() =>
                void navigate(productRoutePaths.home, {
                  replace: true,
                  state: productLocationState(accountId),
                })
              }
            >
              {text.home}
            </HubButton>
          )
        }
      />
    </section>
  );
}

export function GroupProductRoute() {
  const state = useCanonicalStore(canonical => canonical.loadState);
  if (state.kind !== "ready" || state.snapshot.account.state !== "ready" || state.snapshot.account.backupPending) return null;
  const account = state.snapshot.account;
  return <GroupChatPage key={account.accountId} accountId={account.accountId} contacts={account.contacts} localName={account.profile?.displayName ?? null} />;
}
