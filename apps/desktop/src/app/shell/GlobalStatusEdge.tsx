import {
  Activity,
  LoaderCircle,
  RefreshCw,
  Settings,
  UserRound,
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
  onEditProfile(): void;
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
  onEditProfile,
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
        <HubTooltip label={messages.app.editProfile}>
          <HubIconButton
            type="button"
            onClick={onEditProfile}
            label={messages.app.editProfile}
            data-focus-origin="profile-trigger"
          >
            <UserRound aria-hidden="true" size={18} />
          </HubIconButton>
        </HubTooltip>
      </div>
    </header>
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
