// The words of a refusal while starting, joining or answering a call. A DM call command's codes
// (`dmCallsBridge.ts`) read from the calls catalog; every other code is a Space voice refusal and
// reads as the Spaces do.

import { DM_CALL_ERROR_CODES } from "../../bridge/dmCallsBridge";
import type { MessageCatalog } from "../../i18n/types";

/** The DM call codes, plus the one every friend command answers without a running network. */
const CALL_ERROR_CODES: ReadonlySet<string> = new Set([
  ...DM_CALL_ERROR_CODES,
  "friend_network_unavailable",
]);

export function callErrorMessage(messages: MessageCatalog, code: string): string {
  return CALL_ERROR_CODES.has(code)
    ? messages.calls.errorMessage(code)
    : messages.scopedSpaces.errorMessage(code);
}
