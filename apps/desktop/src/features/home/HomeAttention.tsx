import { HardDrive, RotateCw, Users, WifiOff } from "lucide-react";
import { useState } from "react";
import { Link } from "react-router";

import { useSnapshotCoordinator } from "../../app/bootstrap/SnapshotOwner";
import {
  buildSettingsRoute,
  productLocationState,
  productRoutePaths,
} from "../../app/router/routeDescriptors";
import { formatNumber } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubScrollArea } from "../../shared/ui/overlay/HubScrollArea";
import { deriveHomeAttention, type HomeAttention as HomeAttentionItem } from "./homeModel";

/**
 * Home's Attention card (design-system 10.10): a fixed-height card beside the
 * hero, three rows visible with the rest reachable by scroll, so an item
 * appearing never moves the page. "Refreshing" is not an attention item (the
 * status pill already shows it, design-system 10.10).
 */
export function HomeAttention({
  accountId,
  items,
}: {
  accountId: string;
  items: readonly HomeAttentionItem[];
}) {
  const { localeTag, messages } = useI18n();
  const text = messages.home;
  const shown = items.filter((item) => item.kind !== "refreshing");

  return (
    <section
      data-scope="home-attention"
      data-part="root"
      aria-labelledby="home-attention-title"
    >
      <h2
        id="home-attention-title"
        data-scope="home-attention"
        data-part="title"
        data-type="panel-title"
      >
        {text.attention}
      </h2>
      {shown.length === 0 ? (
        <HubEmptyState kind="nothing-needs-you" size="inline" description={text.attentionEmpty} />
      ) : (
        <HubScrollArea tier="a" label={text.attention} className="home-attention-scroll">
          <ul data-scope="home-attention" data-part="list">
            {shown.map((item) => (
              <li key={attentionKey(item)} data-scope="home-attention" data-part="item">
                <AttentionCallout accountId={accountId} item={item} localeTag={localeTag} />
              </li>
            ))}
          </ul>
        </HubScrollArea>
      )}
    </section>
  );
}

function AttentionCallout({
  accountId,
  item,
  localeTag,
}: {
  accountId: string;
  item: HomeAttentionItem;
  localeTag: string;
}) {
  const { messages } = useI18n();
  const text = messages.home;
  switch (item.kind) {
    case "pending-relationships":
      return (
        <HubCallout
          tone="info"
          icon={<Users aria-hidden="true" size={18} />}
          title={text.pendingRelationships(formatNumber(item.count, localeTag, 0))}
          actions={
            <Link to={productRoutePaths.people} state={productLocationState(accountId)}>
              {text.reviewAction}
            </Link>
          }
        >
          {text.pendingRelationshipsDetail}
        </HubCallout>
      );
    case "content-storage-degraded":
      return (
        <HubCallout
          tone="warning"
          icon={<HardDrive aria-hidden="true" size={18} />}
          title={text.contentStorageDegraded}
          actions={
            <Link
              to={buildSettingsRoute("contribution")}
              state={productLocationState(accountId)}
            >
              {text.settingsAction}
            </Link>
          }
        >
          {text.contentStorageDegradedDetail}
        </HubCallout>
      );
    case "network-state":
      return (
        <HubCallout
          tone="danger"
          icon={<WifiOff aria-hidden="true" size={18} />}
          title={text.networkState(item.state)}
          actions={
            <Link to={productRoutePaths.activity} state={productLocationState(accountId)}>
              {text.viewActivityAction}
            </Link>
          }
        >
          {text.networkMeaning}
        </HubCallout>
      );
    case "refresh-failed":
      return <RefreshFailedCallout code={item.code} />;
    case "refreshing":
      return null;
  }
}

function RefreshFailedCallout({ code }: { code: string }) {
  const { messages } = useI18n();
  const text = messages.home;
  const coordinator = useSnapshotCoordinator();
  const [busy, setBusy] = useState(false);

  async function retry() {
    if (busy) return;
    setBusy(true);
    try {
      await coordinator.refresh();
    } finally {
      setBusy(false);
    }
  }

  return (
    <HubCallout
      tone="warning"
      icon={<RotateCw aria-hidden="true" size={18} />}
      title={text.refreshFailed(code)}
      actions={
        <button type="button" disabled={busy} onClick={() => void retry()}>
          {text.retryAction}
        </button>
      }
    >
      {text.refreshFailedDetail}
    </HubCallout>
  );
}

function attentionKey(item: HomeAttentionItem): string {
  return item.kind === "network-state" ? `${item.kind}:${item.state}` : item.kind;
}
