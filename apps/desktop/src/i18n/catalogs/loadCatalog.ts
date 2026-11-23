// The message catalogs by locale. English is the source catalog every module may read at any time;
// each other language is a chunk of its own, fetched only on a device that shows it (before the
// first render, or when the reader picks it).

import type { Locale, MessageCatalog } from "../types";
import { enCatalog } from "./en";

const loaded: Partial<Record<Locale, MessageCatalog>> = { en: enCatalog };
const loading: Partial<Record<Locale, Promise<MessageCatalog>>> = {};

/** The catalog of `locale` once it has loaded, else null. */
export function loadedCatalog(locale: Locale): MessageCatalog | null {
  return loaded[locale] ?? null;
}

/** Each non-English catalog is its own lazy chunk, so a device only downloads the language it shows. */
function catalogChunk(locale: Exclude<Locale, "en">): Promise<MessageCatalog> {
  switch (locale) {
    case "tr":
      return import("./tr").then(({ trCatalog }) => trCatalog);
    case "de":
      return import("./de").then(({ deCatalog }) => deCatalog);
    case "es":
      return import("./es").then(({ esCatalog }) => esCatalog);
    case "fr":
      return import("./fr").then(({ frCatalog }) => frCatalog);
    case "pt-BR":
      return import("./pt-BR").then(({ ptBrCatalog }) => ptBrCatalog);
  }
}

/** Loads the catalog of `locale` (once; a failed load is tried again on the next call). */
export function loadCatalog(locale: Locale): Promise<MessageCatalog> {
  const held = loaded[locale];
  if (held !== undefined) return Promise.resolve(held);
  if (locale === "en") return Promise.resolve(enCatalog);
  const pending = loading[locale] ?? catalogChunk(locale).then((catalog) => {
    loaded[locale] = catalog;
    return catalog;
  }).finally(() => {
    delete loading[locale];
  });
  loading[locale] = pending;
  return pending;
}
