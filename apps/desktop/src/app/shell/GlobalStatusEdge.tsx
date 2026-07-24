import {
  Activity,
  CircleAlert,
  CircleCheck,
  LoaderCircle,
  RefreshCw,
  Settings,
} from "lucide-react";

import type { AppSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubStatus } from "../../shared/ui/primitive/HubStatus";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";

interface GlobalStatusEdgeProps {
  routeTitle: string;
  routeSummary: string;
  activityOpen: boolean;
  contentSettingsOpen: boolean;
  refreshing: boolean;
  onToggleActivity(): void;
  onToggleContentSettings(): void;
  onRefresh(): void;
}

export function GlobalStatusEdge({
  routeTitle,
  routeSummary,
  activityOpen,
  contentSettingsOpen,
  refreshing,
  onToggleActivity,
  onToggleContentSettings,
  onRefresh,
}: GlobalStatusEdgeProps) {
  const { messages } = useI18n();
  return (
    <header className="product-topbar">
      <div className="brand-lockup" aria-label={messages.common.appName}>
        <span className="brand-mark" aria-hidden="true">
          {messages.common.appMark}
        </span>
        <strong>{messages.common.appName}</strong>
      </div>
      <div className="product-topbar-title">
        <strong>{routeTitle}</strong>
        <span>{routeSummary}</span>
      </div>
      <div className="topbar-actions">
        <HubTooltip label={messages.app.contentSharing}>
          <HubIconButton
            type="button"
            onClick={onToggleContentSettings}
            label={messages.app.contentSharingSettings}
            aria-expanded={contentSettingsOpen}
            aria-controls="content-settings-sidebar"
            data-focus-origin="content-settings-trigger"
          >
            <Settings aria-hidden="true" size={18} />
          </HubIconButton>
        </HubTooltip>
        <HubTooltip label={messages.app.networkActivity}>
          <HubIconButton
            type="button"
            onClick={onToggleActivity}
            label={messages.app.networkActivity}
            aria-expanded={activityOpen}
            aria-controls="activity-sidebar"
            data-focus-origin="activity-trigger"
          >
            <Activity aria-hidden="true" size={18} />
          </HubIconButton>
        </HubTooltip>
        <HubTooltip label={messages.app.refreshStatus}>
          <HubIconButton
            type="button"
            onClick={onRefresh}
            label={messages.app.refreshStatus}
            disabled={refreshing}
          >
            {refreshing ? (
              <LoaderCircle
                className="button-spinner"
                aria-hidden="true"
                size={18}
              />
            ) : (
              <RefreshCw aria-hidden="true" size={18} />
            )}
          </HubIconButton>
        </HubTooltip>
      </div>
    </header>
  );
}

export function CoarseNetworkStatus({
  state,
}: {
  state: AppSnapshot["backend"]["network"]["state"];
}) {
  const { messages } = useI18n();
  const descriptor = coarseNetworkState(state);
  return (
    <div
      className={`sidebar-network${descriptor.tone === "running" ? " ready" : ""}`}
      data-network-state={state}
    >
      {descriptor.tone === "running" ? (
        <CircleCheck aria-hidden="true" size={16} />
      ) : descriptor.tone === "pending" ? (
        <LoaderCircle className="button-spinner" aria-hidden="true" size={16} />
      ) : (
        <CircleAlert aria-hidden="true" size={16} />
      )}
      <span>
        <strong>{messages.app[descriptor.title]}</strong>
        <small>{messages.app[descriptor.detail]}</small>
      </span>
    </div>
  );
}

export type CoarseNetworkDescriptor = {
  tone: "running" | "pending" | "unavailable";
  title:
    | "networkServiceRunning"
    | "networkServiceStarting"
    | "networkWaitingForAccount"
    | "networkNotConfigured"
    | "networkServiceError"
    | "networkServiceStopped";
  detail: "peerPresenceNotInferred" | "durableOutboxPreserved";
};

export function coarseNetworkState(
  state: AppSnapshot["backend"]["network"]["state"],
): CoarseNetworkDescriptor {
  switch (state) {
    case "ready":
      return {
        tone: "running",
        title: "networkServiceRunning",
        detail: "peerPresenceNotInferred",
      };
    case "starting":
      return {
        tone: "pending",
        title: "networkServiceStarting",
        detail: "durableOutboxPreserved",
      };
    case "waiting_for_account":
      return {
        tone: "pending",
        title: "networkWaitingForAccount",
        detail: "durableOutboxPreserved",
      };
    case "unconfigured":
      return {
        tone: "unavailable",
        title: "networkNotConfigured",
        detail: "durableOutboxPreserved",
      };
    case "error":
      return {
        tone: "unavailable",
        title: "networkServiceError",
        detail: "durableOutboxPreserved",
      };
    case "stopped":
      return {
        tone: "unavailable",
        title: "networkServiceStopped",
        detail: "durableOutboxPreserved",
      };
  }
}
