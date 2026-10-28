import { useI18n } from "../../../../i18n/I18nProvider";
import { logo } from "../BrandMark";

export function Wordmark({ size }: { size: "sm" | "md" | "lg" }) {
  const { messages } = useI18n();
  const height = size === "sm" ? 16 : size === "lg" ? 32 : 24;
  return (
    <span data-scope="wordmark" data-part="root" data-size={size}
      className="hub-scope-wordmark hub-part-root">
      <svg width={height * 4} height={height} viewBox="0 0 256 64"
        role="img" aria-label={messages.common.appName}>
        <use href={`${logo}#bird${height}`} width="64" height="64" />
        <use href={`${logo}#word`} x="84" y="13" width="168" height="34" />
      </svg>
    </span>
  );
}
