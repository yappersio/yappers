import {
  ArrowDownLeft,
  ArrowUpRight,
  Ban,
  CircleHelp,
  CircleX,
  Clock3,
  EyeOff,
  HardDriveUpload,
  RefreshCw,
  TimerOff,
} from "lucide-react";
import { SuccessIcon } from "../../shared/ui/icons/HubIcons";

import type { ActivityItemSnapshot, ContentProviderActivitySnapshot } from "../../bridge/backend";
import { formatBytes } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";

/**
 * One content-transfer row (design-system 10.16): direction icon, peer,
 * outcome and size, relative time. Presentational only -- neither this row
 * nor `ActivityRow` opens anything; the stream (`ActivityRoute`) wraps a row
 * in a button when it is theirs to select, and the status pill's read-only
 * sidebar (`ActivitySidebar`) never does.
 */
export function ProviderActivityRow({ item }: { item: ContentProviderActivitySnapshot }) {
  const { localeTag, messages } = useI18n();
  return (
    <div
      data-scope="activity-row"
      data-part="root"
      data-kind="provider"
      data-outcome={item.outcome}
    >
      <span data-scope="activity-row" data-part="direction" title={messages.activity.outgoingContent}>
        <HardDriveUpload aria-hidden="true" size={17} />
      </span>
      <span data-scope="activity-row" data-part="summary">
        <strong>
          {item.authorizedPeerAccountId ?? item.endpointIdPrefix ?? messages.common.unknownPeer}
        </strong>
        <span>
          {messages.activity.providerOutcome(item.outcome)} &middot;{" "}
          {item.contentIdPrefix ?? item.ciphertextHashPrefix} &middot;{" "}
          {formatBytes(item.byteCount, localeTag, messages.common.units)}
        </span>
      </span>
      <time data-scope="activity-row" data-part="time" dateTime={new Date(item.occurredAtMs).toISOString()}>
        {formatRelativeTime(item.occurredAtMs, localeTag)}
      </time>
    </div>
  );
}

/** One delivery row (design-system 10.16): direction, peer, kind, content type and size, state, relative time. */
export function ActivityRow({
  item,
  peerName,
  selected,
  needsAttention,
}: {
  item: ActivityItemSnapshot;
  peerName: string;
  selected?: boolean;
  needsAttention?: boolean;
}) {
  const { localeTag, messages } = useI18n();
  return (
    <div
      data-scope="activity-row"
      data-part="root"
      data-kind="delivery"
      data-state={item.state}
      data-selected={selected === true ? "" : undefined}
      data-attention={needsAttention === true ? "" : undefined}
    >
      <span data-scope="activity-row" data-part="direction" title={messages.activity.direction(item.direction)}>
        {item.direction === "incoming" ? (
          <ArrowDownLeft aria-hidden="true" size={17} />
        ) : (
          <ArrowUpRight aria-hidden="true" size={17} />
        )}
      </span>
      <span data-scope="activity-row" data-part="summary">
        <strong>{peerName}</strong>
        {/* Human words, never the raw content type or size: those sit in the
         * expandable detail panel a row's own click opens
         * (`ActivityDetails.tsx`), not crowding this row (design-system
         * 10.16). */}
        <span>{messages.activity.packetKind(item.packetKind)}</span>
      </span>
      <span data-scope="activity-row" data-part="state">
        <StateIcon state={item.state} />
        <span>{messages.activity.state(item.state)}</span>
      </span>
      <time data-scope="activity-row" data-part="time" dateTime={new Date(item.createdAtMs).toISOString()}>
        {formatRelativeTime(item.createdAtMs, localeTag)}
      </time>
    </div>
  );
}

export function formatRelativeTime(atMs: number, localeTag: string): string {
  const deltaSeconds = Math.round((atMs - Date.now()) / 1000);
  const absolute = Math.abs(deltaSeconds);
  const [value, unit]: [number, Intl.RelativeTimeFormatUnit] =
    absolute < 60
      ? [deltaSeconds, "second"]
      : absolute < 3_600
        ? [Math.round(deltaSeconds / 60), "minute"]
        : absolute < 86_400
          ? [Math.round(deltaSeconds / 3_600), "hour"]
          : [Math.round(deltaSeconds / 86_400), "day"];
  return new Intl.RelativeTimeFormat(localeTag, { numeric: "auto" }).format(value, unit);
}

function StateIcon({ state }: { state: ActivityItemSnapshot["state"] }) {
  switch (state) {
    case "sent":
    case "received":
      return <SuccessIcon aria-hidden="true" size={16} />;
    case "pending":
      return <Clock3 aria-hidden="true" size={16} />;
    case "retrying":
      return <RefreshCw aria-hidden="true" size={16} />;
    case "failed":
      return <CircleX aria-hidden="true" size={16} />;
    case "expired":
      return <TimerOff aria-hidden="true" size={16} />;
    case "unavailable":
      return <CircleHelp aria-hidden="true" size={16} />;
    case "ignored":
      return <EyeOff aria-hidden="true" size={16} />;
    case "blocked":
      return <Ban aria-hidden="true" size={16} />;
  }
}
