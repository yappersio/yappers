import { Network } from "lucide-react";
import { AlertIcon } from "../../shared/ui/icons/HubIcons";

import type {
  AppSnapshot,
  ContactSnapshot,
  DeviceListSnapshot,
  ProfileSnapshot,
} from "../../bridge/backend";
import { formatNumber } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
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
  backend,
  refreshState,
}: {
  accountId: string;
  profile: ProfileSnapshot | null;
  contacts: ContactSnapshot[];
  devices: DeviceListSnapshot;
  backend: AppSnapshot["backend"];
  refreshState: RefreshState;
}) {
  const { localeTag, messages } = useI18n();
  const openInspector = useUtilityStore((state) => state.openInspector);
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
      <h1 className="hub-visually-hidden" id="home-title">
        {messages.home.title}
      </h1>

      <div className="home-composition">
        <div className="home-identity-zone">
          <IdentityConstellation
            accountId={accountId}
            profile={profile}
            devices={devices}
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
            <h2 id="home-runtime-title">
              {messages.home.networkState(backend.network.state)}
            </h2>
            <span className="hub-visually-hidden">
              {messages.home.networkMeaning}
            </span>
          </section>
        </div>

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
