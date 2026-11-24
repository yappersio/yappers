import { enCatalog } from "../../i18n/catalogs/en";
import { loadedCatalog } from "../../i18n/catalogs/loadCatalog";
import type { Locale } from "../../i18n/locale";

export function inboxCopy(locale: Locale) {
  return (loadedCatalog(locale) ?? enCatalog).inbox;
}

export { registeredInboxTitle as inboxTitle } from "./inboxRegistry";
