// The approved 16-grid bird in the existing Home slot; the product name comes from the catalog.

import { useI18n } from "../../../../i18n/I18nProvider";
import { HubVisuallyHidden } from "../../../ui/primitive/HubVisuallyHidden";
import { BrandBird } from "../../../ui/brand/BrandBird";

export function Wordmark({ size }: { size: "sm" | "md" | "lg" }) {
  const { messages } = useI18n();
  return (
    <span data-scope="wordmark" data-part="root" data-size={size}
      className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-root"
    >
      <span data-scope="wordmark" data-part="mark" aria-hidden="true"
        className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-mark"
      >
        <BrandBird size={size === "lg" ? 48 : 32} />
      </span>
      <span data-scope="wordmark" data-part="sign" aria-hidden="true"
        className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-sign"
      >
        {messages.common.appName}
      </span>
      <HubVisuallyHidden lang="en">{messages.common.appName}</HubVisuallyHidden>
    </span>
  );
}
