import { BrandBird } from "../../../ui/brand/BrandBird";

import { useI18n } from "../../../../i18n/I18nProvider";

export function Wordmark({ size }: { size: "sm" | "md" | "lg" }) {
  const { messages } = useI18n();
  return (
    <span data-scope="wordmark" data-part="root" data-size={size} data-type="brand"
      className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-root"
    >
      <BrandBird size={size === "sm" ? 20 : size === "lg" ? 36 : 26} />
      <span data-scope="wordmark" data-part="word" lang="en"
        className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-word"
      >
        {messages.common.appName}
      </span>
    </span>
  );
}
