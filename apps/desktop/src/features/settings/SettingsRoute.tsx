import { SettingsDiagnosticsSection } from "./SettingsDiagnosticsSection";
import { SettingsWorkspaceSection } from "./SettingsWorkspaceSection";
import { Navigate, useNavigate, useParams } from "react-router";

import type { AppSnapshot } from "../../bridge/backend";
import { productLocationState, productRoutePaths } from "../../app/router/routeDescriptors";
import { ContentContributionSection } from "./ContentContributionSection";
import { StorageSection } from "./StorageSection";
import { SettingsAboutSection } from "./SettingsAboutSection";
import { SettingsAccountsSection } from "./SettingsAccountsSection";
import { SettingsHelpSection } from "./SettingsHelpSection";
import { SettingsAppearanceSection } from "./SettingsAppearanceSection";
import { SettingsLanguageSection } from "./SettingsLanguageSection";
import { SettingsMailboxSection } from "./SettingsMailboxSection";
import { SettingsNavigator } from "./SettingsNavigator";
import { SettingsNetworkSection } from "./SettingsNetworkSection";
import { SettingsNotificationsSection } from "./SettingsNotificationsSection";
import { SettingsChatSection } from "./SettingsChatSection";
import { SettingsPrivacySection } from "./SettingsPrivacySection";
import { SettingsActivitySection } from "./SettingsActivitySection";
import { SettingsProfileSection } from "./SettingsProfileSection";
import { isSettingsSectionId } from "./settingsSections";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { MobileSettingsIndex } from "../../mobile/MobileSettingsIndex";
import { SettingsVoiceSection } from "./SettingsVoiceSection";
import { SettingsStickersSection } from "./SettingsStickersSection";
import { MyBotsSection } from "../bots/MyBotsSection";

type ReadyAccount = Extract<AppSnapshot["account"], { state: "ready" }>;

export function SettingsRoute({
  snapshot,
  account,
  onSnapshot,
  onRefresh,
}: {
  snapshot: AppSnapshot;
  account: ReadyAccount;
  onSnapshot(snapshot: AppSnapshot): void;
  onRefresh(): Promise<void>;
}) {
  const { section } = useParams();
  const navigate = useNavigate();

  if (section === undefined && isMobileRuntime()) return <MobileSettingsIndex accountId={account.accountId} />;

  if (!isSettingsSectionId(section) || (isMobileRuntime() && section === "workspaces")) {
    return (
      <Navigate
        replace
        to={`${productRoutePaths.settings}/profile`}
        state={productLocationState(account.accountId)}
      />
    );
  }

  // Devices is the device manager itself (F20).
  if (section === "devices") {
    return <Navigate replace to={productRoutePaths.devices} state={productLocationState(account.accountId)} />;
  }

  return (
    <>
      <SettingsNavigator accountId={account.accountId} activeSection={section} />
      <div className="settings-route hub-has-scope hub-scope-settings-route hub-has-part hub-part-root" data-scope="settings-route" data-part="root">
        {section === "profile" && (
          <SettingsProfileSection
            accountId={account.accountId}
            profile={account.profile}
            onSnapshot={onSnapshot}
            onRefresh={onRefresh}
          />
        )}
        {section === "accounts" && <SettingsAccountsSection />}
        {section === "appearance" && <SettingsAppearanceSection accountId={account.accountId} />}
        {section === "language" && <SettingsLanguageSection />}
        {section === "chat" && <SettingsChatSection />}
        {section === "privacy" && <SettingsPrivacySection accountId={account.accountId}
          onOpenBlocked={() => void navigate(`${productRoutePaths.people}/blocked`, { state: productLocationState(account.accountId) })} />}
        {section === "activity" && <SettingsActivitySection accountId={account.accountId} profile={account.profile} />}
        {section === "contribution" && <ContentContributionSection />}
        {section === "storage" && <StorageSection />}
        {section === "voice" && <SettingsVoiceSection />}
        {section === "stickers" && <SettingsStickersSection />}
        {section === "bots" && <MyBotsSection />}
        {section === "workspaces" && <SettingsWorkspaceSection accountId={account.accountId} />}
        {section === "notifications" && <SettingsNotificationsSection />}
        {section === "mailbox" && <SettingsMailboxSection />}
        {section === "network" && <SettingsNetworkSection />}
        {section === "diagnostics" && <SettingsDiagnosticsSection accountId={account.accountId} revision={snapshot.revision} />}
        {section === "help" && <SettingsHelpSection />}
        {section === "about" && <SettingsAboutSection backend={snapshot.backend} />}
      </div>
    </>
  );
}
