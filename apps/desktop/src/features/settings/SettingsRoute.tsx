import { Navigate, useParams } from "react-router";

import type { AppSnapshot } from "../../bridge/backend";
import {
  productLocationState,
  productRoutePaths,
  settingsRedirects,
  type RetiredSettingsSection,
} from "../../app/router/routeDescriptors";
import { ContentContributionSection } from "./ContentContributionSection";
import { SettingsAboutSection } from "./SettingsAboutSection";
import { SettingsAppearanceSection } from "./SettingsAppearanceSection";
import { SettingsDevicesSection } from "./SettingsDevicesSection";
import { SettingsLanguageSection } from "./SettingsLanguageSection";
import { SettingsMailboxSection } from "./SettingsMailboxSection";
import { SettingsNavigator } from "./SettingsNavigator";
import { SettingsNetworkSection } from "./SettingsNetworkSection";
import { SettingsNotificationsSection } from "./SettingsNotificationsSection";
import { SettingsPrivacySection } from "./SettingsPrivacySection";
import { SettingsProfileSection } from "./SettingsProfileSection";
import { isSettingsSectionId } from "./settingsSections";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { MobileSettingsIndex } from "../../mobile/MobileSettingsIndex";
import { SettingsVoiceSection } from "./SettingsVoiceSection";

type ReadyAccount = Extract<AppSnapshot["account"], { state: "ready" }>;

function isRetiredSettingsSection(value: string): value is RetiredSettingsSection {
  return value in settingsRedirects;
}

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

  if (section === undefined && isMobileRuntime()) return <MobileSettingsIndex accountId={account.accountId} />;

  if (section !== undefined && isRetiredSettingsSection(section)) {
    return (
      <Navigate
        replace
        to={`${productRoutePaths.settings}/${settingsRedirects[section]}`}
        state={productLocationState(account.accountId)}
      />
    );
  }
  if (!isSettingsSectionId(section)) {
    return (
      <Navigate
        replace
        to={`${productRoutePaths.settings}/profile`}
        state={productLocationState(account.accountId)}
      />
    );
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
        {section === "appearance" && <SettingsAppearanceSection accountId={account.accountId} />}
        {section === "language" && <SettingsLanguageSection />}
        {section === "privacy" && <SettingsPrivacySection accountId={account.accountId} />}
        {section === "contribution" && <ContentContributionSection />}
        {section === "voice" && <SettingsVoiceSection />}
        {section === "notifications" && <SettingsNotificationsSection />}
        {section === "mailbox" && <SettingsMailboxSection />}
        {section === "network" && <SettingsNetworkSection />}
        {section === "devices" && <SettingsDevicesSection account={account} />}
        {section === "about" && <SettingsAboutSection backend={snapshot.backend} />}
      </div>
    </>
  );
}
