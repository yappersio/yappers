import {
  Activity,
  Laptop,
  Network,
  UsersRound,
} from "lucide-react";
import { AlertIcon } from "../../shared/ui/icons/HubIcons";
import { Link } from "react-router";

import {
  productLocationState,
  productRoutePaths,
} from "../../app/router/routeDescriptors";
import type {
  AppSnapshot,
  ContactSnapshot,
  DeviceListSnapshot,
  ProfileSnapshot,
} from "../../bridge/backend";
import { formatNumber } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubStatus } from "../../shared/ui/primitive/HubStatus";
import type { RefreshState } from "../../state/canonical/canonicalStore";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { deriveHomeAttention, type HomeAttention } from "./homeModel";
import { IdentityConstellation } from "./IdentityConstellation";

export function HomeRoute({
  accountId,
  profile,
  contacts,
  devices,
  isAdmin,
  backend,
  refreshState,
}: {
  accountId: string;
  profile: ProfileSnapshot | null;
  contacts: ContactSnapshot[];
  devices: DeviceListSnapshot;
  isAdmin: boolean;
  backend: AppSnapshot["backend"];
  refreshState: RefreshState;
}) {
  const { localeTag, messages } = useI18n();
  const openInspector = useUtilityStore((state) => state.openInspector);
  const acceptedCount = contacts.filter(
    (contact) => contact.state === "accepted",
  ).length;
  const pendingCount = contacts.filter(
    (contact) => contact.state === "pending",
  ).length;
  const attention = deriveHomeAttention({
    pendingContacts: pendingCount,
    contentStorageDegraded: backend.contentStorageDegraded,
    networkState: backend.network.state,
    refreshState,
  });
  return (
    <section className="home-surface" aria-labelledby="home-title">
      <header className="home-heading">
        <p>{messages.home.eyebrow}</p>
        <h1 id="home-title">{messages.home.title}</h1>
        <span>{messages.home.introduction}</span>
      </header>

      <div className="home-composition">
        <div className="home-identity-zone">
          <IdentityConstellation
            accountId={accountId}
            profile={profile}
            devices={devices}
            isAdmin={isAdmin}
            onSelectDevice={(device) =>
              void openInspector({
                kind: "device-detail",
                target: {
                  deviceId: device.deviceId,
                  deviceGeneration: device.deviceGeneration,
                },
                origin: "device-trigger",
              })
            }
          />

          <section
            className="home-runtime"
            aria-labelledby="home-runtime-title"
          >
            <Network aria-hidden="true" size={20} />
            <div>
              <p>{messages.home.localRuntime}</p>
              <h2 id="home-runtime-title">
                {messages.home.networkState(backend.network.state)}
              </h2>
              <span>{messages.home.networkMeaning}</span>
            </div>
          </section>
        </div>

        <div className="home-flow" data-has-attention={attention.length > 0}>
          {attention.length > 0 && (
            <section
              className="home-attention"
              aria-labelledby="home-attention-title"
            >
              <div className="home-section-heading">
                <AlertIcon aria-hidden="true" size={18} />
                <h2 id="home-attention-title">{messages.home.attention}</h2>
              </div>
              <ul>
                {attention.map((item) => (
                  <AttentionItem
                    key={attentionKey(item)}
                    item={item}
                    localeTag={localeTag}
                  />
                ))}
              </ul>
            </section>
          )}

          <section
            className="home-continue"
            aria-labelledby="home-continue-title"
          >
            <div className="home-section-heading">
              <h2 id="home-continue-title">{messages.home.continue}</h2>
              <HubButton
                variant="quiet"
                size="compact"
                type="button"
                onClick={() =>
                  void openInspector({
                    kind: "network-activity",
                    target: { scope: "recent" },
                    origin: "activity-trigger",
                  })
                }
              >
                <Activity aria-hidden="true" size={16} />
                {messages.home.openActivity}
              </HubButton>
            </div>
            <nav aria-label={messages.home.destinations}>
              <Link
                to={productRoutePaths.people}
                state={productLocationState(accountId)}
              >
                <UsersRound aria-hidden="true" size={20} />
                <span>
                  <strong>{messages.home.people}</strong>
                  <small>
                    {messages.home.peopleSummary(
                      formatNumber(acceptedCount, localeTag, 0),
                      formatNumber(pendingCount, localeTag, 0),
                    )}
                  </small>
                </span>
              </Link>
              <Link
                to={productRoutePaths.devices}
                state={productLocationState(accountId)}
              >
                <Laptop aria-hidden="true" size={20} />
                <span>
                  <strong>{messages.home.devices}</strong>
                  <small>
                    {messages.home.deviceSummary(
                      formatNumber(devices.items.length, localeTag, 0),
                    )}
                  </small>
                </span>
              </Link>
            </nav>
          </section>
        </div>
      </div>
    </section>
  );
}

function AttentionItem({
  item,
  localeTag,
}: {
  item: HomeAttention;
  localeTag: string;
}) {
  const { messages } = useI18n();
  switch (item.kind) {
    case "pending-relationships":
      return (
        <li>
          <HubStatus variant="pending">
            {messages.home.pendingRelationships(
              formatNumber(item.count, localeTag, 0),
            )}
          </HubStatus>
        </li>
      );
    case "content-storage-degraded":
      return (
        <li>
          <HubStatus variant="warning">
            {messages.home.contentStorageDegraded}
          </HubStatus>
        </li>
      );
    case "network-state":
      return (
        <li>
          <HubStatus variant="offline">
            {messages.home.networkState(item.state)}
          </HubStatus>
        </li>
      );
    case "refreshing":
      return (
        <li>
          <HubStatus variant="info">{messages.home.refreshing}</HubStatus>
        </li>
      );
    case "refresh-failed":
      return (
        <li>
          <HubStatus variant="warning">
            {messages.home.refreshFailed(item.code)}
          </HubStatus>
        </li>
      );
  }
}

function attentionKey(item: HomeAttention): string {
  return item.kind === "network-state"
    ? `${item.kind}:${item.state}`
    : item.kind;
}
