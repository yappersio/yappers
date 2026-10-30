import { inboxMessages as en } from "../../i18n/catalogs/en/inbox";
import { inboxMessages as tr } from "../../i18n/catalogs/tr/inbox";
export function inboxCopy(locale: string) {
  return locale === "tr" ? tr : en;
}
export { registeredInboxTitle as inboxTitle } from "./inboxRegistry";
