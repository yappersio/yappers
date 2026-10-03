// Default wordmark (design-system 2.7): the product name in the brand role.
// Functional: it doubles as the Home link where a layout says so.

import { useI18n } from "../../../i18n/I18nProvider";

export function Wordmark({ size }: { size: "sm" | "md" | "lg" }) {
  const { messages } = useI18n();
  return (
    <span data-scope="wordmark" data-part="root" data-size={size} data-type="brand" lang="en"
      className="hub-has-scope hub-scope-wordmark hub-has-part hub-part-root"
    >
      {messages.common.appName}
    </span>
  );
}
