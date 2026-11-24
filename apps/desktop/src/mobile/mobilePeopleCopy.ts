import { useI18n } from "../i18n/I18nProvider";
import { shortId } from "../shared/format/shortId";

/** A person's name, or the catalog's neutral word when only the code is known. */
export function useMobilePersonName(name: string, accountId: string): string {
  const { messages } = useI18n();
  return name === accountId || name === shortId(accountId) ? messages.mobile.person : name;
}
