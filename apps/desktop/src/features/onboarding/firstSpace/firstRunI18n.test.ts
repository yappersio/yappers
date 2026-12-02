import { describe, expect, it } from "vitest";

import { deCatalog } from "../../../i18n/catalogs/de";
import { enCatalog } from "../../../i18n/catalogs/en";
import { esCatalog } from "../../../i18n/catalogs/es";
import { frCatalog } from "../../../i18n/catalogs/fr";
import { ptBrCatalog } from "../../../i18n/catalogs/pt-BR";
import { trCatalog } from "../../../i18n/catalogs/tr";
import type { MessageCatalog } from "../../../i18n/types";

import { FIRST_SPACE_TEMPLATE_IDS } from "./firstRunModel";
import { builtinSpaceTemplate } from "../../spaceTemplates/builtinSpaceTemplates";

const CATALOGS: readonly [string, MessageCatalog][] = [
  ["en", enCatalog],
  ["tr", trCatalog],
  ["de", deCatalog],
  ["es", esCatalog],
  ["fr", frCatalog],
  ["pt-BR", ptBrCatalog],
];

function leafKeys(value: object, prefix = ""): string[] {
  return Object.entries(value).flatMap(([key, entry]) => {
    const path = prefix === "" ? key : `${prefix}.${key}`;
    return typeof entry === "object" && entry !== null ? leafKeys(entry, path) : [path];
  }).sort();
}

describe("first-run copy in all six catalogs", () => {
  const expected = leafKeys(enCatalog.firstSpace);

  it("has the same keys in every language", () => {
    for (const [locale, catalog] of CATALOGS) {
      expect({ locale, keys: leafKeys(catalog.firstSpace) }).toEqual({ locale, keys: expected });
    }
  });

  it("leaves no empty template, channel, hint or action copy", () => {
    for (const [locale, catalog] of CATALOGS) {
      const text = catalog.firstSpace;
      expect(text.title.length, locale).toBeGreaterThan(0);
      expect(text.titleLater.length, locale).toBeGreaterThan(0);
      expect(text.benefit.length, locale).toBeGreaterThan(0);
      expect(text.makeMyOwn.length, locale).toBeGreaterThan(0);
      expect(text.templatesHeading.length, locale).toBeGreaterThan(0);
      expect(text.templateLanguageLabel.length, locale).toBeGreaterThan(0);
      expect(text.templateLanguageHint.length, locale).toBeGreaterThan(0);
      expect(text.discordImport.length, locale).toBeGreaterThan(0);
      expect(text.joinInvite.length, locale).toBeGreaterThan(0);
      expect(text.pulseSpacesTitle.length, locale).toBeGreaterThan(0);
      expect(text.pulseSpacesLine.length, locale).toBeGreaterThan(0);
      expect(text.pulseFriendsTitle.length, locale).toBeGreaterThan(0);
      expect(text.pulseFriendsLine.length, locale).toBeGreaterThan(0);
      for (const id of FIRST_SPACE_TEMPLATE_IDS) {
        expect(text.templates[id].length, `${locale}.${id}`).toBeGreaterThan(0);
        const template = builtinSpaceTemplate(locale, id);
        for (const channel of template.channels) {
          expect(channel.name.length, `${locale}.${id}.${channel.kind}`).toBeGreaterThan(0);
        }
      }
    }
  });
});
