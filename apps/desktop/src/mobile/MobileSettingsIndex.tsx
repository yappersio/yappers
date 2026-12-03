import { useCanonicalStore } from "../state/canonical/canonicalStore";
import { useActivityStore } from "../features/activity/activityStore";
import { activityNeedsAttention } from "../features/activity/activityFilters";
import { useRecentActivityLease } from "../features/activity/useRecentActivityLease";
import { HubBadge } from "../shared/ui/primitive/HubBadge";
import { ChevronRight } from "lucide-react";
import { useNavigate } from "react-router";
import {
  productLocationState,
  buildSettingsRoute,
} from "../app/router/routeDescriptors";
import { settingsGroupIds, settingsSectionsOf } from "../features/settings/settingsSections";
import { groupLabel, sectionLabel } from "../features/settings/settingsLabels";
import { useI18n } from "../i18n/I18nProvider";
import { MobileChatModeRow } from "./MobileChatModeRow";
import "./MobileSettings.css";

export function MobileSettingsIndex({ accountId }: { accountId: string }) {
  const { messages } = useI18n();
  const navigate = useNavigate();
  const revision = useCanonicalStore((state) => state.revision);
  useRecentActivityLease(revision);
  const attention = useActivityStore(
    (state) => state.recent.items?.filter(activityNeedsAttention).length ?? 0,
  );
  return (
    <div className="mobile-settings-index">
      {settingsGroupIds.map((group) => (
        <section key={group}>
          {group !== "account" && <h2>{groupLabel(group, messages.settings)}</h2>}
          {group === "experience" && <MobileChatModeRow accountId={accountId} />}
          {settingsSectionsOf(group)
            .filter(({ id }) => id !== "workspaces")
            .map(({ id, icon: Icon }) => (
              <button
                key={id}
                type="button"
                onClick={() =>
                  void navigate(buildSettingsRoute(id), { state: productLocationState(accountId) })
                }
              >
                <Icon size={22} aria-hidden="true" />
                <span>
                  {id === "contribution"
                    ? messages.settings.mobileDataStorage
                    : id === "storage"
                      ? messages.settings.sectionStorage
                      : sectionLabel(
                          id as never,
                          messages.settings,
                          messages.mailbox.section,
                          messages.notifications.section,
                        )}
                </span>
                {id === "diagnostics" && attention > 0 && (
                  <HubBadge kind="attention" tone="danger" value={attention} />
                )}
                <ChevronRight size={20} aria-hidden="true" />
              </button>
            ))}
        </section>
      ))}
    </div>
  );
}
