import { AlertIcon } from "../../shared/ui/icons/HubIcons";
import { useNavigate } from "react-router";

import { DevicesRoute as DevicesSurface } from "../../features/devices/DevicesRoute";
import { ActivityRoute } from "../../features/activity/ActivityRoute";
import { projectReadyDevices } from "../../features/devices/deviceModel";
import { HomeRoute } from "../../features/home/HomeRoute";
import { ScopedSpacesRoute } from "../../features/scopedSpaces/ScopedSpacesRoute";
import { SettingsRoute } from "../../features/settings/SettingsRoute";
import { SpacesRoute } from "../../features/spaces/SpacesRoute";
import { MessagesRoute } from "../../features/messages/MessagesRoute";
import { PeopleLibrary } from "../../features/people/PeopleLibrary";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { useSnapshotCoordinator } from "../bootstrap/SnapshotOwner";
import {
  productLocationState,
  productRoutePaths,
} from "./routeDescriptors";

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

export function PeopleRoute() {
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
  view: "bare" | "classic" | "canvas";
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
  return projection === null ? null : <DevicesSurface projection={projection} />;
}

export function SpacesProductRoute() {
  const state = useCanonicalStore((canonical) => canonical.loadState);
  if (
    state.kind !== "ready" ||
    state.snapshot.account.state !== "ready" ||
    state.snapshot.account.backupPending
  ) {
    return null;
  }
  return (
    <SpacesRoute
      accountId={state.snapshot.account.accountId}
      canonicalRevision={state.snapshot.revision}
    />
  );
}

export function ScopedSpacesProductRoute() {
  const state = useCanonicalStore((canonical) => canonical.loadState);
  if (
    state.kind !== "ready" ||
    state.snapshot.account.state !== "ready" ||
    state.snapshot.account.backupPending
  ) {
    return null;
  }
  return <ScopedSpacesRoute accountId={state.snapshot.account.accountId} />;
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

export function ProductNotFoundRoute() {
  const { messages } = useI18n();
  const navigate = useNavigate();
  const accountId = useCanonicalStore((state) => {
    if (
      state.loadState.kind !== "ready" ||
      state.loadState.snapshot.account.state !== "ready"
    ) {
      return null;
    }
    return state.loadState.snapshot.account.accountId;
  });

  return (
    <section className="route-not-found" aria-labelledby="route-not-found-title">
      <AlertIcon aria-hidden="true" size={28} />
      <h1 id="route-not-found-title">{messages.app.destinationUnavailable}</h1>
      <p>{messages.app.destinationUnavailableDetail}</p>
      {accountId !== null && (
        <HubButton
          type="button"
          onClick={() =>
            void navigate(productRoutePaths.people, {
              replace: true,
              state: productLocationState(accountId),
            })
          }
        >
          {messages.app.returnToPeople}
        </HubButton>
      )}
    </section>
  );
}
