import { useI18n } from "../../../../i18n/I18nProvider";
import { BrandBird } from "../../../ui/brand/BrandBird";
import { logoSymbols } from "../BrandMark";

export function Wordmark({ size }: { size: "sm" | "md" | "lg" }) {
  const { messages } = useI18n();
  const height = size === "sm" ? 16 : size === "lg" ? 32 : 24;
  return <span data-scope="wordmark" data-part="root" data-size={size}
    className="hub-scope-wordmark hub-part-root" role="img" aria-label={messages.common.appName}>
    <BrandBird size={height} />
    <svg width={Math.round(height * 8 / 3)} height={Math.round(height * 2 / 3)}
      viewBox="-6 -6 424 82" data-scope="wordmark" data-part="word"
      className="hub-scope-wordmark hub-part-word"
      aria-hidden="true" dangerouslySetInnerHTML={{ __html: logoSymbols.word }} />
  </span>;
}
