import { invoke } from "@tauri-apps/api/core";
import type { AppSnapshot } from "./backend";
import { assertScopedId, assertShortId } from "./scopedValidation";
import { parseAppSnapshot } from "./snapshotDto";

/**
 * Deletes an ignored incoming friend request from the list; the person can send a new request
 * later. `requestId` is null for an ignore a restored backup carried without its request
 * (BKP-03). Resolves the fresh snapshot, as `ignoreContact` does.
 */
export function removeIgnoredRequest(peerAccountId: string, requestId: string | null): Promise<AppSnapshot> {
  assertScopedId(peerAccountId, "peerAccountId");
  if (requestId !== null) assertShortId(requestId, "requestId");
  return invoke<unknown>("remove_ignored_request", { peerAccountId, requestId }).then(parseAppSnapshot);
}
