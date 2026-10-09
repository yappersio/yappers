import { useI18n } from "../i18n/I18nProvider";
import { shortId } from "../shared/format/shortId";
export function useMobilePersonName(name: string, accountId: string): string {
  const { locale } = useI18n();
  return name === accountId || name === shortId(accountId) ? (locale === "tr" ? "Kişi" : "Person") : name;
}
