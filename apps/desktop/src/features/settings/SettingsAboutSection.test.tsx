import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { AppSnapshot } from "../../bridge/backend";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, parseMarkup, textContent, type MarkupNode } from "../../test/markup";
import { SettingsAboutSection } from "./SettingsAboutSection";

const backend: AppSnapshot["backend"] = {
  storeOpen: true, schemaVersion: 1, supportedSchemaVersion: 2,
  contentStorageDegraded: false, network: { state: "stopped" }, mailbox: { state: "ready" },
};
function parts(node: MarkupNode, scope: string, part: string): MarkupNode[] {
  const found = node.attrs["data-scope"] === scope && node.attrs["data-part"] === part ? [node] : [];
  return found.concat(node.children.flatMap((child) => parts(child, scope, part)));
}

describe("About copy", () => {
  it.each(["en", "tr"] as const)("keeps %s local facts, diagnostics and credits without a release/health disclaimer", (locale) => {
    const html = renderToStaticMarkup(<I18nProvider initialPreference={locale} systemLanguages={[locale]}><SettingsAboutSection backend={backend} /></I18nProvider>);
    const header = parts(parseMarkup(html), "settings-page", "header")[0];
    expect(parts(header, "settings-page", "description")).toHaveLength(0);
    expect(textContent(header)).toContain(locale === "en" ? "This device" : "Bu cihaz");
    expect(byRole(html, "heading", locale === "en" ? "About & diagnostics" : "Hakkında")).not.toBeNull();
    expect(parts(parseMarkup(html), "settings-page", "diagnostics")).toHaveLength(1);
    const exportRow = parts(parseMarkup(html), "settings-page", "row").find(row =>
      textContent(row).includes(locale === "en" ? "Export logs" : "Günlükleri dışa aktar"));
    expect(exportRow).toBeDefined();
    expect(parts(exportRow!, "settings-page", "row-control")).toHaveLength(1);
    expect(byRole(html, "button", locale === "en" ? "Save ZIP" : "ZIP kaydet")).not.toBeNull();
    expect(parts(parseMarkup(html), "settings-page", "result")).toHaveLength(0);
    expect(html).toContain(locale === "en" ? "Data format version" : "Veri biçimi sürümü");
    expect(html).toContain("Monda");
    expect(html).toContain("Fira Code");
    expect(html).toContain("CC BY 3.0");
    expect(html).toContain("game-icons.net");
    expect(html).not.toContain(locale === "en" ? "release or health claim" : "sürüm veya sağlık iddiası");
  });
});
