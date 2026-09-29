import { useState } from "react";

import fireCodeLicense from "../../shared/fonts/FIRA-CODE-OFL.txt?raw";
import mondaLicense from "../../shared/fonts/MONDA-OFL.txt?raw";
import type { AppSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubDisclosure } from "../../shared/ui/primitive/HubDisclosure";
import { SettingsDiagnostics } from "./SettingsDiagnostics";
import { SettingsGroup, SettingsPage } from "./SettingsPage";

/**
 * Design-system 10.12.10: local projection facts, then the diagnostics a bug
 * report needs (the build, the relays and paths, the sync state, with Copy
 * diagnostics; `SettingsDiagnostics`), plus the bundled fonts' licences.
 */
export function SettingsAboutSection({ backend }: { backend: AppSnapshot["backend"] }) {
  const { messages } = useI18n();
  const text = messages.settings;
  const [licensesOpen, setLicensesOpen] = useState(false);

  return (
    <SettingsPage
      titleId="settings-about-title"
      scope={text.scopeDevice}
      title={text.aboutTitle}
      description={text.aboutDescription}
    >
      <SettingsGroup>
        <dl data-scope="settings-page" data-part="diagnostics">
          <DiagnosticRow label={text.schemaVersion} value={backend.schemaVersion} />
          <DiagnosticRow label={text.supportedSchemaVersion} value={backend.supportedSchemaVersion} />
          <DiagnosticRow label={text.storeOpen} value={backend.storeOpen ? text.yes : text.no} />
          <DiagnosticRow label={text.contentDegraded} value={backend.contentStorageDegraded ? text.yes : text.no} />
          <DiagnosticRow
            label={text.coarseNetwork}
            value={messages.activity.networkState(backend.network.state)}
          />
        </dl>
      </SettingsGroup>
      <SettingsDiagnostics />
      <SettingsGroup title={text.fontsTitle}>
        <HubDisclosure
          open={licensesOpen}
          onOpenChange={setLicensesOpen}
          trigger={text.fontLicensesTrigger}
          heavy
        >
          <div data-scope="settings-page" data-part="license">
            <h4 data-type="body">Monda</h4>
            <pre data-scope="settings-page" data-part="license-text" data-type="caption">{mondaLicense}</pre>
          </div>
          <div data-scope="settings-page" data-part="license">
            <h4 data-type="body">Fira Code</h4>
            <pre data-scope="settings-page" data-part="license-text" data-type="caption">{fireCodeLicense}</pre>
          </div>
        </HubDisclosure>
      </SettingsGroup>
    </SettingsPage>
  );
}

function DiagnosticRow({ label, value }: { label: string; value: string | number }) {
  return (
    <div>
      <dt>{label}</dt>
      <dd data-numeric={typeof value === "number" ? "" : undefined}>{value}</dd>
    </div>
  );
}
