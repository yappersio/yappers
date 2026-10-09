import { BellDot, HardDrive, RotateCw, Users, WifiOff } from "lucide-react";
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
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubScrollArea } from "../../shared/ui/overlay/HubScrollArea";
import type { HomeAttention as HomeAttentionItem } from "./homeModel";
import { HomePanel, HomePanelHeader } from "./HomePanel";
import { HomeUnreadSpaces } from "./HomeUnreadSpaces";
import { HomeVoiceCard } from "./HomeVoiceCard";
import { useUnreadSpaces } from "./useUnreadSpaces";
import { useScopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";

/**
 * Home's Attention panel (design-system 10.10, THEME2): the first of the
 * panels under the hero. With nothing to show it is a calm, centred
 * all-clear in the row; with something to show it takes the whole first row
 * and, past a set height, scrolls inside it. In order (owner 2026-09-29): the
 * voice card while in a call, the attention items (friend requests and the
 * rest), then the Spaces with unread messages. "Refreshing" is not an
 * attention item (the status pill already shows it, design-system 10.10).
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
  const inVoice = useScopedVoiceStore((state) => state.voice?.channel != null);
  const unread = useUnreadSpaces(accountId).rows;
  const calm = shown.length === 0 && unread.length === 0 && !inVoice;
  const splitHeadings = unread.length > 0 && (inVoice || shown.length > 0);
  const attentionBadge = shown.length > 0
    ? <HubBadge kind="attention" tone="warning" size="sm" value={shown.length} />
    : undefined;

  return (
    <HomePanel
      id="home-attention-title"
      panel="attention"
      icon={<BellDot size={16} />}
      title={text.attention}
      busy={!calm}
      headerInBody={splitHeadings}
      meta={unread.length === 0 ? attentionBadge : undefined}
    >
      {calm ? (
        <div data-scope="home-attention" data-part="empty"
          className="hub-empty-region hub-has-scope hub-scope-home-attention hub-has-part hub-part-empty"
        >
          <HubEmptyState kind="nothing-needs-you" size="inline" description={text.attentionEmpty} />
        </div>
      ) : (
        <HubScrollArea tier="a" label={text.attention} className="home-attention-scroll">
          <div data-scope="home-attention" data-part="stack"
            className="hub-has-scope hub-scope-home-attention hub-has-part hub-part-stack"
          >
            {(inVoice || shown.length > 0) && (
              <div data-scope="home-attention" data-part="now"
                className="hub-has-scope hub-scope-home-attention hub-has-part hub-part-now"
              >
                {splitHeadings && <HomePanelHeader id="home-attention-title" icon={<BellDot size={16} />} title={text.attention} />}
                <HomeVoiceCard accountId={accountId} />
                {shown.length > 0 && (
                  <ul data-scope="home-attention" data-part="list"
                    className="hub-has-scope hub-scope-home-attention hub-has-part hub-part-list"
                  >
                    {shown.map((item) => (
                      <li key={attentionKey(item)} data-scope="home-attention" data-part="item"
                        className={
                          "hub-has-scope " +
                          "hub-scope-home-attention " +
                          "hub-has-part " +
                          "hub-part-item"
                        }
                      >
                        <AttentionCallout accountId={accountId} item={item} localeTag={localeTag} />
                      </li>
                    ))}
                  </ul>
                )}
              </div>
            )}
            {unread.length > 0 && <HomeUnreadSpaces accountId={accountId} rows={unread} headerMeta={attentionBadge} />}
          </div>
        </HubScrollArea>
      )}
    </HomePanel>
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
        />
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
