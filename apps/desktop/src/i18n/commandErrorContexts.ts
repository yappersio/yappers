import type { Locale } from "./locale";

import { securityErrorCopy } from "./securityErrorCopy";
import { communicationErrorCopy } from "./communicationErrorCopy";

const rows = [...securityErrorCopy, ...communicationErrorCopy];

const copy = new Map(rows.map(([context, code, en, tr]) => [context + ":" + code, [en, tr] as const]));
export function contextualErrorCopy(locale: Locale, context: string, code: string, date?: string | null): string | null {
  if (context === "mailbox.refusal" && code === "mailbox_rotation_in_grace" && date != null) {
    return locale === "tr"
      ? `Posta kutun yakın zamanda değişti. ${date} sonrasında başka bir kutuya geçebilirsin; önceki posta kutuna geri dönmek şimdi de mümkün.`
      : `Your mailbox changed recently. You can switch to another one after ${date}; switching back to the previous mailbox works now.`;
  }
  const parents: Readonly<Record<string, string>> = {
    "dmFiles.errorMessage": "scopedSpaces.errorMessage",
    "dmFiles.sendFailed": "messages.sendFailed",
    "spaceManage.errorMessage": "scopedSpaces.errorMessage",
  };
  const message = copy.get(context + ":" + code)?.[locale === "tr" ? 1 : 0];
  if (message !== undefined) return context === "network.serverRelayFailed" && date != null
    ? message.replace("{host}", () => date) : message;
  const parent = parents[context];
  return parent === undefined ? null : contextualErrorCopy(locale, parent, code, date);
}
