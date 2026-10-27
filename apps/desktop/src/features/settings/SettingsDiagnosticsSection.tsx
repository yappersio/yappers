import { useNavigate } from "react-router";
import { useI18n } from "../../i18n/I18nProvider";
import { inboxCopy } from "../../app/notifications/inboxCopy";
import { productLocationState } from "../../app/router/routeDescriptors";
import { useRecentActivityLease } from "../activity/useRecentActivityLease";
import { activityNeedsAttention } from "../activity/activityFilters";
import { useActivityStore } from "../activity/activityStore";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { SettingsGroup, SettingsPage, SettingsRow } from "./SettingsPage";
import { SettingsDiagnostics } from "./SettingsDiagnostics";

export function SettingsDiagnosticsSection({
  accountId,
  revision,
}: {
  accountId: string;
  revision: number;
}) {
  const { locale, messages } = useI18n(),
    text = inboxCopy(locale);
  const navigate = useNavigate();
  const count = useActivityStore((s) => s.recent.items?.filter(activityNeedsAttention).length ?? 0);
  useRecentActivityLease(revision);
  return (
    <SettingsPage
      titleId="settings-diagnostics-title"
      scope={messages.settings.scopeDevice}
      title={text.diagnostics}
    >
      <SettingsGroup>
        <SettingsRow label={text.delivery}>
          <HubButton
            size="sm"
            variant="secondary"
            trailing={count ? <HubBadge kind="attention" value={count} /> : undefined}
            onClick={() =>
              void navigate("/settings/diagnostics/delivery", {
                state: productLocationState(accountId),
              })
            }
          >
            {text.open}
          </HubButton>
        </SettingsRow>
      </SettingsGroup>
      <SettingsDiagnostics />
    </SettingsPage>
  );
}
