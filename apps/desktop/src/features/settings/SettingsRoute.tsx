import { type ReactNode } from "react";
import { Navigate, useNavigate, useParams } from "react-router";

import type { AppSnapshot } from "../../bridge/backend";
import {
  productLocationState,
  productRoutePaths,
} from "../../app/router/routeDescriptors";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { ContentContributionSection } from "./ContentContributionSection";
import { SettingsAppearanceSection } from "./SettingsAppearanceSection";
import {
  isSettingsSectionId,
  SettingsNavigator,
} from "./SettingsNavigator";
import { SettingsProfileSection } from "./SettingsProfileSection";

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
  const { messages } = useI18n();
  const navigate = useNavigate();
  const { section } = useParams();
  const activeSection = isSettingsSectionId(section) ? section : "general";

  if (section !== undefined && !isSettingsSectionId(section)) {
    return (
      <Navigate
        replace
        to={`${productRoutePaths.settings}/general`}
        state={productLocationState(account.accountId)}
      />
    );
  }

  return (
    <section className="settings-route" aria-labelledby="settings-route-title">
      <header className="settings-route-header">
        <span className="route-eyebrow">{messages.settings.scopeDevice}</span>
        <h1 id="settings-route-title">{messages.settings.routeTitle}</h1>
        <p>{messages.settings.routeSummary}</p>
      </header>
      <div className="settings-surface">
        <SettingsNavigator
          accountId={account.accountId}
          activeSection={activeSection}
        />
        <div className="settings-pane">
          {activeSection === "general" && (
            <InfoSection
              title={messages.settings.generalTitle}
              description={messages.settings.generalDescription}
            >
              <div className="settings-info-row">
                <div>
                  <strong>{messages.settings.languageTitle}</strong>
                  <p>{messages.settings.englishOnly}</p>
                </div>
                <span>{messages.settings.scopeDevice}</span>
              </div>
            </InfoSection>
          )}
          {activeSection === "profile" && (
            <SettingsProfileSection
              accountId={account.accountId}
              profile={account.profile}
              onSnapshot={onSnapshot}
              onRefresh={onRefresh}
            />
          )}
          {activeSection === "appearance" && <SettingsAppearanceSection />}
          {activeSection === "language" && (
            <InfoSection
              title={messages.settings.languageSectionTitle}
              description={messages.settings.languageDescription}
            >
              <div className="settings-info-row">
                <div>
                  <strong>{messages.settings.englishLanguage}</strong>
                  <p>{messages.settings.englishOnly}</p>
                </div>
                <span>{messages.settings.scopeDevice}</span>
              </div>
            </InfoSection>
          )}
          {activeSection === "privacy" && (
            <InfoSection
              title={messages.settings.privacyTitle}
              description={messages.settings.privacyDescription}
            >
              <ul className="settings-disclosure-list">
                <li>{messages.settings.privacyRoot}</li>
                <li>{messages.settings.privacyRestore}</li>
                <li>{messages.settings.privacyRelationship}</li>
              </ul>
            </InfoSection>
          )}
          {activeSection === "contribution" && (
            <ContentContributionSection />
          )}
          {activeSection === "desktop" && (
            <InfoSection
              title={messages.settings.desktopTitle}
              description={messages.settings.desktopDescription}
            >
              <p className="settings-capability-note">
                {messages.settings.desktopUnavailable}
              </p>
            </InfoSection>
          )}
          {activeSection === "devices" && (
            <InfoSection
              title={messages.settings.devicesTitle}
              description={messages.settings.devicesDescription}
            >
              <dl className="settings-diagnostics">
                <div>
                  <dt>{messages.dock.devices}</dt>
                  <dd>{account.devices.items.length}</dd>
                </div>
                <div>
                  <dt>{messages.devices.adminState}</dt>
                  <dd>{account.isAdmin ? messages.settings.yes : messages.settings.no}</dd>
                </div>
              </dl>
              <HubButton
                type="button"
                onClick={() =>
                  void navigate(productRoutePaths.devices, {
                    state: productLocationState(account.accountId),
                  })
                }
              >
                {messages.settings.manageDevices}
              </HubButton>
            </InfoSection>
          )}
          {activeSection === "about" && (
            <InfoSection
              title={messages.settings.aboutTitle}
              description={messages.settings.aboutDescription}
            >
              <dl className="settings-diagnostics">
                <DiagnosticRow label={messages.settings.schemaVersion} value={snapshot.backend.schemaVersion} />
                <DiagnosticRow label={messages.settings.supportedSchemaVersion} value={snapshot.backend.supportedSchemaVersion} />
                <DiagnosticRow label={messages.settings.storeOpen} value={snapshot.backend.storeOpen ? messages.settings.yes : messages.settings.no} />
                <DiagnosticRow label={messages.settings.prereleaseArchived} value={snapshot.backend.prereleaseDataArchived ? messages.settings.yes : messages.settings.no} />
                <DiagnosticRow label={messages.settings.contentDegraded} value={snapshot.backend.contentStorageDegraded ? messages.settings.yes : messages.settings.no} />
                <DiagnosticRow label={messages.settings.coarseNetwork} value={messages.activity.networkState(snapshot.backend.network.state)} />
              </dl>
            </InfoSection>
          )}
        </div>
      </div>
    </section>
  );
}

function InfoSection({
  title,
  description,
  children,
}: {
  title: string;
  description: string;
  children: ReactNode;
}) {
  return (
    <section className="settings-section">
      <header>
        <h2>{title}</h2>
        <p>{description}</p>
      </header>
      {children}
    </section>
  );
}

function DiagnosticRow({ label, value }: { label: string; value: string | number }) {
  return (
    <div>
      <dt>{label}</dt>
      <dd>{value}</dd>
    </div>
  );
}
