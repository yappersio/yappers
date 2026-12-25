import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { StreamPeer } from "../../bridge/screenShareBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import { byRole } from "../../test/markup";

import { SharePermissionsList, SharePermissionsView, sharePermissions } from "./SharePermissions";

const AIKO: StreamPeer = { accountId: "a".repeat(64), deviceId: "1".repeat(64) };
const KENJI: StreamPeer = { accountId: "b".repeat(64), deviceId: "2".repeat(64) };
const nameOf = (accountId: string) => (accountId === AIKO.accountId ? "Aiko" : "Kenji");
const render = (node: React.ReactNode, locale: "en" | "tr" = "en") =>
  renderToStaticMarkup(<I18nProvider initialPreference={locale} systemLanguages={[locale]}>{node}</I18nProvider>);

describe("the permissions of a shared screen", () => {
  it("shows a button only while somebody holds one", () => {
    const button = (given: ReturnType<typeof sharePermissions>) =>
      render(<SharePermissionsView given={given} nameOf={nameOf} size="md" />);
    expect(button(sharePermissions(null, []))).toBe("");
    expect(button(sharePermissions(null, [{ peer: AIKO, color: 0 }])))
      .toContain(`${enCatalog.screenShare.permissionsTitle}: 1`);
  });

  it("lists control first and gives each permission its own Stop", () => {
    const given = sharePermissions(KENJI, [{ peer: AIKO, color: 0 }, { peer: KENJI, color: 1 }]);
    expect(given.map(({ peer, kind }) => `${nameOf(peer.accountId)} ${kind}`))
      .toEqual(["Kenji control", "Aiko draw", "Kenji draw"]);
    for (const [locale, catalog] of [["en", enCatalog], ["tr", trCatalog]] as const) {
      const text = catalog.screenShare;
      const markup = render(<SharePermissionsList given={given} nameOf={nameOf} />, locale);
      for (const label of [text.controlStopNamed("Kenji"), text.drawStop("Aiko"), text.drawStop("Kenji")]) {
        expect(byRole(markup, "button", label)).toBeDefined();
      }
    }
  });
});
