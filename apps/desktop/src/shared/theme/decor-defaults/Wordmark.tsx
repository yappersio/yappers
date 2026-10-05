// Default wordmark (design-system 2.7): the product name in the brand role.
// Functional: it doubles as the Home link where a layout says so.

import { BrandBird } from "../../ui/brand/BrandBird";

import { useI18n } from "../../../i18n/I18nProvider";

export function Wordmark({ size }: { size: "sm" | "md" | "lg" }) {
  const { messages } = useI18n();
  return (
    <span data-scope="wordmark" data-part="root" data-size={size} data-type="brand" lang="en"
      className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-root"
    >
      <BrandBird size={size === "sm" ? 20 : size === "lg" ? 36 : 26} />
      <span data-scope="wordmark" data-part="name" className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-name">{messages.common.appName}</span>
    </span>
  );
}
