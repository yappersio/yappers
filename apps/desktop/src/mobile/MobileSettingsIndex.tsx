import { Activity, ChevronRight } from "lucide-react";
import { useNavigate } from "react-router";
import { productLocationState, productRoutePaths, buildSettingsRoute } from "../app/router/routeDescriptors";
import { settingsGroupIds, settingsSectionsOf } from "../features/settings/settingsSections";
import { groupLabel, sectionLabel } from "../features/settings/settingsLabels";
import { useI18n } from "../i18n/I18nProvider";
import { MobileChatModeRow } from "./MobileChatModeRow";
import "./MobileSettings.css";

export function MobileSettingsIndex({ accountId }: { accountId: string }) {
  const { messages } = useI18n();
  const navigate = useNavigate();
  return <div className="mobile-settings-index">
    <MobileChatModeRow accountId={accountId} />
    {/* Activity left the bottom navigation (owner, 2026-10-18); it opens from here and Back returns here. */}
    <section>
      <button type="button" onClick={() => void navigate(productRoutePaths.activity, { state: productLocationState(accountId) })}>
        <Activity size={22} aria-hidden="true" /><span>{messages.shell.routes.activity}</span><ChevronRight size={20} aria-hidden="true" />
      </button>
    </section>
    {settingsGroupIds.map(group => <section key={group}>
      <h2>{groupLabel(group, messages.settings)}</h2>
      {settingsSectionsOf(group).filter(({id}) => id !== "workspaces").map(({ id, icon: Icon }) => <button key={id} type="button"
        onClick={() => void navigate(buildSettingsRoute(id), { state: productLocationState(accountId) })}>
        <Icon size={22} aria-hidden="true" /><span>{id === "contribution" ? messages.settings.mobileDataStorage : sectionLabel(id, messages.settings, messages.mailbox.section, messages.notifications.section)}</span><ChevronRight size={20} aria-hidden="true" />
      </button>)}
    </section>)}
  </div>;
}
