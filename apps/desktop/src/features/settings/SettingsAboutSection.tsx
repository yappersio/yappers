import { useState } from "react";

import cuelumeLicense from "../../app/sounds/cuelume/CUELUME-MIT.txt?raw";
import noiseSuppressionLicense from "../../shared/audio/NNNOISELESS-BSD-3-CLAUSE.txt?raw";
import fireCodeLicense from "../../shared/fonts/FIRA-CODE-OFL.txt?raw";
import mondaLicense from "../../shared/fonts/MONDA-OFL.txt?raw";
import type { AppSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { GAME_ICON_AUTHORS, GAME_ICONS_CREDIT } from "../../shared/ui/icons/game/credits";
import gameIconsLicense from "../../shared/ui/icons/game/LICENSE.txt?raw";
import emojiNotices from "../../shared/emoji/EMOJI-NOTICES.txt?raw";
import { HubDisclosure } from "../../shared/ui/primitive/HubDisclosure";
import { BUILTIN_STICKER_PACKS } from "../expressions/builtinStickerPacks";
import { SettingsGroup, SettingsPage, SettingsTabs } from "./SettingsPage";
import { quitApp } from "../../bridge/quitBridge";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { SettingsWindowsStartup } from "./SettingsWindowsStartup";
import { SettingsUpdates } from "../updates/SettingsUpdates";
import { SettingsExportLogs } from "./SettingsExportLogs";

/**
 * Design-system 10.12.10: local projection facts, then the diagnostics a bug
 * report needs (the build, the relays and paths, the sync state, with Copy
 * diagnostics; `SettingsDiagnostics`), plus the bundled fonts' licences, the
 * credit the fantasy icons' licence (CC BY 3.0) asks for (`SettingsIconsCredit`,
 * test round 1, T11), the notice of the interface sounds' licence
 * (`SettingsSoundsCredit`, test round 1, T47) and the notice of the AI noise
 * suppression's licence (`SettingsNoiseSuppressionCredit`, test round 1, T17).
 */
export function SettingsAboutSection({ backend }: { backend: AppSnapshot["backend"] }) {
  const { messages } = useI18n();
  const text = messages.settings;
  const [licensesOpen, setLicensesOpen] = useState(false);

  return (
    <SettingsPage
      titleId="settings-about-title"
      title={text.aboutTitle}
    >
      <SettingsTabs label={text.aboutTitle} tabs={[
      { id: "about", label: text.tabGeneral, content: <>
      <SettingsUpdates />
      <SettingsExportLogs />
      <SettingsGroup>
        <dl data-scope="settings-page" data-part="diagnostics"
          className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-diagnostics"
        >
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
      <SettingsWindowsStartup />
      {!isMobileRuntime() && <SettingsGroup title={text.quitTitle}>
        <p data-type="caption">{text.quitHint}</p>
        <HubButton onClick={() => void quitApp()}>{text.quitAction}</HubButton>
      </SettingsGroup>}
      </> },
      { id: "licences", label: text.tabLicences, content: <>
      <SettingsGroup title={text.fontsTitle}>
        <HubDisclosure
          open={licensesOpen}
          onOpenChange={setLicensesOpen}
          trigger={text.fontLicensesTrigger}
          heavy
        >
          <div data-scope="settings-page" data-part="license"
            className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-license"
          >
            <h4 data-type="body">Monda</h4>
            <pre data-scope="settings-page" data-part="license-text" data-type="caption"
              className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-license-text"
            >{mondaLicense}</pre>
          </div>
          <div data-scope="settings-page" data-part="license"
            className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-license"
          >
            <h4 data-type="body">Fira Code</h4>
            <pre data-scope="settings-page" data-part="license-text" data-type="caption"
              className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-license-text"
            >{fireCodeLicense}</pre>
          </div>
        </HubDisclosure>
      </SettingsGroup>
      <SettingsIconsCredit />
      <SettingsEmojiCredit />
      <SettingsStickersCredit />
      <SettingsSoundsCredit />
      <SettingsNoiseSuppressionCredit />
      </> },
      ]} />
    </SettingsPage>
  );
}

/** The artwork's attribution and the full bundled data licences remain available without a network request. */
export function SettingsEmojiCredit() {
  const { messages } = useI18n();
  const text = messages.settings;
  const [open, setOpen] = useState(false);
  return <SettingsGroup title={text.emojiCreditTitle}>
    <p data-scope="settings-page" data-part="credit" data-type="caption"
      className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-credit"
    >{text.emojiGraphicsCredit}</p>
    <p data-scope="settings-page" data-part="credit" data-type="caption"
      className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-credit"
    >{text.emojiDataCredit}</p>
    <HubDisclosure open={open} onOpenChange={setOpen} trigger={text.emojiLicenseTrigger} heavy>
      <div data-scope="settings-page" data-part="license"
        className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-license"
      >
        <pre data-scope="settings-page" data-part="license-text" data-type="caption"
          className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-license-text"
        >{emojiNotices}</pre>
      </div>
    </HubDisclosure>
  </SettingsGroup>;
}

/** Each bundled sticker pack's author and licence, as its `pack.json` names them. */
export function SettingsStickersCredit() {
  const { messages, locale } = useI18n();
  const text = messages.settings;
  if (BUILTIN_STICKER_PACKS.length === 0) return null;
  return <SettingsGroup title={text.stickersCreditTitle}>
    {BUILTIN_STICKER_PACKS.map((pack) => (
      <p key={pack.id} data-scope="settings-page" data-part="credit" data-type="caption"
        className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-credit"
      >{text.stickersCredit(pack.title[locale], pack.author, pack.license)}</p>
    ))}
  </SettingsGroup>;
}

/**
 * The credit the fantasy icons' licence (CC BY 3.0) asks for (test round 1, T11): "Icons by" the
 * artists of `GAME_ICON_AUTHORS`, joined as a list in the reader's language, "from" the site and
 * the licence of `GAME_ICONS_CREDIT`, with the licence's own text a click away.
 */
export function SettingsIconsCredit() {
  const { messages, localeTag } = useI18n();
  const text = messages.settings;
  const [licenseOpen, setLicenseOpen] = useState(false);
  const artists = new Intl.ListFormat(localeTag, { style: "long", type: "conjunction" }).format(
    GAME_ICON_AUTHORS.map((author) => author.name),
  );
  return (
    <SettingsGroup title={text.iconsTitle}>
      <p data-scope="settings-page" data-part="credit" data-type="caption"
        className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-credit"
      >
        {text.iconsCredit(artists, GAME_ICONS_CREDIT.site, GAME_ICONS_CREDIT.license)}
      </p>
      <HubDisclosure
        open={licenseOpen}
        onOpenChange={setLicenseOpen}
        trigger={text.iconLicenseTrigger}
        heavy
      >
        <div data-scope="settings-page" data-part="license"
          className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-license"
        >
          <pre data-scope="settings-page" data-part="license-text" data-type="caption"
            className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-license-text"
          >
            {gameIconsLicense}
          </pre>
        </div>
      </HubDisclosure>
    </SettingsGroup>
  );
}

/**
 * The notice the interface sounds' licence (MIT; Cuelume) asks for when a program is
 * distributed in binary form (test round 1, T47): its copyright holders and licence text.
 */
export function SettingsSoundsCredit() {
  const { messages } = useI18n();
  const text = messages.settings;
  const [licenseOpen, setLicenseOpen] = useState(false);
  return (
    <SettingsGroup title={text.soundsCreditTitle}>
      <p data-scope="settings-page" data-part="credit" data-type="caption"
        className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-credit"
      >
        {text.soundsCredit}
      </p>
      <HubDisclosure
        open={licenseOpen}
        onOpenChange={setLicenseOpen}
        trigger={text.soundsLicenseTrigger}
        heavy
      >
        <div data-scope="settings-page" data-part="license"
          className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-license"
        >
          <pre data-scope="settings-page" data-part="license-text" data-type="caption"
            className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-license-text"
          >
            {cuelumeLicense}
          </pre>
        </div>
      </HubDisclosure>
    </SettingsGroup>
  );
}

/**
 * The notice the AI noise suppression's licence (BSD-3-Clause; RNNoise through the nnnoiseless
 * library) asks for when a program is distributed in binary form (test round 1, T17): its
 * copyright holders and licence text, a click away.
 */
export function SettingsNoiseSuppressionCredit() {
  const { messages } = useI18n();
  const text = messages.settings;
  const [licenseOpen, setLicenseOpen] = useState(false);
  return (
    <SettingsGroup title={text.noiseCreditTitle}>
      <p data-scope="settings-page" data-part="credit" data-type="caption"
        className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-credit"
      >
        {text.noiseCredit}
      </p>
      <HubDisclosure
        open={licenseOpen}
        onOpenChange={setLicenseOpen}
        trigger={text.noiseLicenseTrigger}
        heavy
      >
        <div data-scope="settings-page" data-part="license"
          className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-license"
        >
          <pre data-scope="settings-page" data-part="license-text" data-type="caption"
            className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-license-text"
          >
            {noiseSuppressionLicense}
          </pre>
        </div>
      </HubDisclosure>
    </SettingsGroup>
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
