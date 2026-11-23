import type { Locale } from "./locale";
import { localizedValue } from "./locale";

import { securityErrorCopy } from "./securityErrorCopy";
import { communicationErrorCopy } from "./communicationErrorCopy";

const rows = [...securityErrorCopy, ...communicationErrorCopy];

const copy = new Map(
  rows.map(([context, code, en, tr]) => [context + ":" + code, { en, tr }] as const),
);
export function contextualErrorCopy(locale: Locale, context: string, code: string, date?: string | null): string | null {
  const parents: Readonly<Record<string, string>> = {
    "dmFiles.errorMessage": "scopedSpaces.errorMessage",
    "dmFiles.sendFailed": "messages.sendFailed",
    "spaceManage.errorMessage": "scopedSpaces.errorMessage",
  };
  const entry = copy.get(context + ":" + code);
  const message = entry === undefined ? undefined : localizedValue(locale, entry);
  if (message !== undefined) return context === "network.serverRelayFailed" && date != null
    ? message.replace("{host}", () => date) : message;
  const parent = parents[context];
  return parent === undefined ? null : contextualErrorCopy(locale, parent, code, date);
}
