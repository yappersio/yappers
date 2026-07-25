import { Activity, RefreshCw, Search, UserRound } from "lucide-react";
import { BusyIcon } from "../../shared/ui/icons/HubIcons";

import type { AppSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubStatus } from "../../shared/ui/primitive/HubStatus";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { activityNeedsAttention } from "../../features/activity/activityFilters";
import { useActivityStore } from "../../features/activity/activityStore";

interface GlobalStatusEdgeProps {
  routeTitle: string;
  routeSummary: string;
  activityOpen: boolean;
  refreshing: boolean;
  commandOpen: boolean;
  onToggleActivity(): void;
  onToggleCommand(): void;
  onRefresh(): void;
  onEditProfile(): void;
}

export function GlobalStatusEdge({
  routeTitle,
  routeSummary,
  activityOpen,
  refreshing,
  commandOpen,
  onToggleActivity,
  onToggleCommand,
  onRefresh,
  onEditProfile,
}: GlobalStatusEdgeProps) {
  const { messages } = useI18n();
  const activityAttentionCount = useActivityStore(
    (state) =>
      state.recent.items?.filter(activityNeedsAttention).length ?? 0,
  );
  const activityLabel =
    activityAttentionCount > 0
      ? messages.app.networkActivityAttention(activityAttentionCount)
      : messages.app.networkActivity;
  return (
    <header className="product-topbar">
      <div className="product-topbar-title">
        <strong>{routeTitle}</strong>
        <span>{routeSummary}</span>
      </div>
      <div className="topbar-actions">
        <HubTooltip label={messages.command.label}>
          <HubIconButton
            type="button"
            onClick={onToggleCommand}
            label={messages.command.label}
            aria-expanded={commandOpen}
            aria-controls="command-lens"
            data-focus-origin="command-shortcut"
          >
            <Search aria-hidden="true" size={18} />
          </HubIconButton>
        </HubTooltip>
        <HubTooltip label={activityLabel}>
          <HubIconButton
            type="button"
            onClick={onToggleActivity}
            label={activityLabel}
            aria-expanded={activityOpen}
            aria-controls="activity-sidebar"
            data-focus-origin="activity-trigger"
          >
            <Activity aria-hidden="true" size={18} />
            {activityAttentionCount > 0 && (
              <span
                className="activity-attention-badge"
                key={activityAttentionCount}
                aria-hidden="true"
              >
                {Math.min(activityAttentionCount, 99)}
              </span>
            )}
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
              <BusyIcon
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
