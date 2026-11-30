import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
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
import { activityDeliveryTone, activityDisplayState, type ActivityDisplayState } from "./activityDeliveryModel";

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
      className="hub-has-scope hub-scope-activity-row hub-has-part hub-part-root"
    >
      <HubTooltip label={messages.activity.outgoingContent}><span data-scope="activity-row" data-part="direction" role="img" aria-label={messages.activity.outgoingContent}
        className="hub-has-scope hub-scope-activity-row hub-has-part hub-part-direction"
      >
        <HardDriveUpload aria-hidden="true" size={17} />
      </span></HubTooltip>
      <span data-scope="activity-row" data-part="summary"
        className="hub-has-scope hub-scope-activity-row hub-has-part hub-part-summary"
      >
        <strong>
          {item.authorizedPeerAccountId ?? item.endpointIdPrefix ?? messages.common.unknownPeer}
        </strong>
        <span>
          {messages.activity.providerOutcome(item.outcome)} &middot;{" "}
          {item.contentIdPrefix ?? item.ciphertextHashPrefix} &middot;{" "}
          {formatBytes(item.byteCount, localeTag, messages.common.units)}
        </span>
      </span>
      <time data-scope="activity-row" data-part="time" dateTime={activityTimestampIso(item.occurredAtMs)}
        className="hub-has-scope hub-scope-activity-row hub-has-part hub-part-time"
      >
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
}: {
  item: ActivityItemSnapshot;
  peerName: string;
  selected?: boolean;
}) {
  const { localeTag, messages } = useI18n();
  const issue = item.issue;
  const state = activityDisplayState(item);
  return (
    <div
      data-scope="activity-row"
      data-part="root"
      data-kind="delivery"
      data-state={state}
      data-tone={activityDeliveryTone(item)}
      data-selected={selected === true ? "" : undefined}
      data-attention={issue.needsUserAction ? "" : undefined}
      className="hub-has-scope hub-scope-activity-row hub-has-part hub-part-root"
    >
      <HubTooltip label={messages.activity.direction(item.direction)}><span data-scope="activity-row" data-part="direction" role="img" aria-label={messages.activity.direction(item.direction)}
        className="hub-has-scope hub-scope-activity-row hub-has-part hub-part-direction"
      >
        {item.direction === "incoming" ? (
          <ArrowDownLeft aria-hidden="true" size={17} />
        ) : (
          <ArrowUpRight aria-hidden="true" size={17} />
        )}
      </span></HubTooltip>
      <span data-scope="activity-row" data-part="summary"
        className="hub-has-scope hub-scope-activity-row hub-has-part hub-part-summary"
      >
        <strong>{peerName}</strong>
        {/* Human words, never the raw content type or size: those sit in the
         * expandable detail panel a row's own click opens
         * (`ActivityDetails.tsx`), not crowding this row (design-system
         * 10.16). */}
        <span>{messages.activity.packetKind(item.packetKind)}</span>
        {issue.reason !== "none" && <span data-part="reason"
          className="hub-has-part hub-part-reason"
        >{messages.activity.deliveryReason(issue.reason)}</span>}
      </span>
      <span data-scope="activity-row" data-part="state"
        className="hub-has-scope hub-scope-activity-row hub-has-part hub-part-state"
      >
        <StateIcon state={state} />
        <span>{messages.activity.state(state)}</span>
      </span>
      <time data-scope="activity-row" data-part="time" dateTime={activityTimestampIso(item.createdAtMs)}
        className="hub-has-scope hub-scope-activity-row hub-has-part hub-part-time"
      >
        {formatRelativeTime(item.createdAtMs, localeTag)}
      </time>
    </div>
  );
}

export function formatRelativeTime(atMs: number, localeTag: string): string {
  if (activityTimestampIso(atMs) === undefined) return "–";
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

export function activityTimestampIso(atMs: number): string | undefined {
  const date = new Date(atMs);
  return Number.isFinite(atMs) && !Number.isNaN(date.getTime()) ? date.toISOString() : undefined;
}

function StateIcon({ state }: { state: ActivityDisplayState }) {
  switch (state) {
    case "sent":
    case "received":
      return <SuccessIcon aria-hidden="true" size={16} />;
    case "pending":
    case "waiting":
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
    case "cancelled":
      return <Ban aria-hidden="true" size={16} />;
  }
}
