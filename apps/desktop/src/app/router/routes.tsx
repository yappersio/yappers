import { CircleAlert } from "lucide-react";
import { useNavigate } from "react-router";

import { DevicesPanel } from "../../features/devices/DevicesPanel";
import { HomeRoute } from "../../features/home/HomeRoute";
import { PeopleLibrary } from "../../features/people/PeopleLibrary";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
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
      isAdmin={account.isAdmin}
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
  const { account, backend } = state.snapshot;
  return (
    <PeopleLibrary
      profile={account.profile}
      friendCode={account.friendCode}
      contacts={account.contacts}
      networkReady={backend.network.state === "ready"}
      onSnapshot={acceptSnapshot}
    />
  );
}

export function DevicesRoute() {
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
  const { account, backend } = state.snapshot;
  return (
    <DevicesPanel
      accountId={account.accountId}
      devices={account.devices}
      isAdmin={account.isAdmin}
      networkReady={backend.network.state === "ready"}
      onSnapshot={acceptSnapshot}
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
      <CircleAlert aria-hidden="true" size={28} />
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
