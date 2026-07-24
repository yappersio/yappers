import {
  Activity,
  CircleAlert,
  CircleCheck,
  LoaderCircle,
  RefreshCw,
  Settings,
} from "lucide-react";
import type { RefObject } from "react";

import type { AppSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubStatus } from "../../shared/ui/primitive/HubStatus";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";

interface GlobalStatusEdgeProps {
  routeTitle: string;
  routeSummary: string;
  activityButton: RefObject<HTMLButtonElement | null>;
  settingsButton: RefObject<HTMLButtonElement | null>;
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
  activityButton,
  settingsButton,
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
            ref={settingsButton}
            type="button"
            onClick={onToggleContentSettings}
            label={messages.app.contentSharingSettings}
            aria-expanded={contentSettingsOpen}
            aria-controls="content-settings-sidebar"
          >
            <Settings aria-hidden="true" size={18} />
          </HubIconButton>
        </HubTooltip>
        <HubTooltip label={messages.app.networkActivity}>
          <HubIconButton
            ref={activityButton}
            type="button"
            onClick={onToggleActivity}
            label={messages.app.networkActivity}
            aria-expanded={activityOpen}
            aria-controls="activity-sidebar"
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
  if (state === "ready") {
    return (
      <div className="sidebar-network ready">
        <CircleCheck aria-hidden="true" size={16} />
        <span>
          <strong>{messages.app.connected}</strong>
          <small>{messages.app.irohNetworkReady}</small>
        </span>
      </div>
    );
  }
  return (
    <div className="sidebar-network">
      <CircleAlert aria-hidden="true" size={16} />
      <span>
        <strong>
          {state === "starting" || state === "waiting_for_account"
            ? messages.app.connecting
            : messages.app.offline}
        </strong>
        <small>{messages.app.outboxPreserved}</small>
      </span>
    </div>
  );
}
