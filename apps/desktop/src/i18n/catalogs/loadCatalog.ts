// The message catalogs by locale. English is the source catalog every module may read at any time;
// Turkish is a chunk of its own, fetched only on a device that shows it (before the first render,
// or when the reader picks it).

import type { Locale, MessageCatalog } from "../types";
import { enCatalog } from "./en";

const loaded: Partial<Record<Locale, MessageCatalog>> = { en: enCatalog };
const loading: Partial<Record<Locale, Promise<MessageCatalog>>> = {};

/** The catalog of `locale` once it has loaded, else null. */
export function loadedCatalog(locale: Locale): MessageCatalog | null {
  return loaded[locale] ?? null;
}

/** Loads the catalog of `locale` (once; a failed load is tried again on the next call). */
export function loadCatalog(locale: Locale): Promise<MessageCatalog> {
  const held = loaded[locale];
  if (held !== undefined) return Promise.resolve(held);
  const pending = loading[locale] ?? import("./tr").then(({ trCatalog }) => {
    loaded.tr = trCatalog;
    return trCatalog;
  }).finally(() => {
    delete loading[locale];
  });
  loading[locale] = pending;
  return pending;
}
