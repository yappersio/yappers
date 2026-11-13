import { acceptContact, commandErrorCode, ignoreContact, type AppSnapshot, type ContactSnapshot } from "../../bridge/backend";
import type { MessageCatalog } from "../../i18n/types";
import { toast } from "../../shared/ui/overlay/toast";
import { peopleSessionStore } from "./peopleSessionStore";
import { rememberContactProfile } from "./knownContactProfiles";

/**
 * Accepts or ignores `contact`'s pending friend request through the people session (People's rows
 * and Home's pending requests). Resolves to the refusal's code, or null when it went through or
 * no longer applies; "not synced yet" is said once as a toast.
 */
export async function respondToRequest(
  accountId: string,
  contact: ContactSnapshot,
  action: "accept" | "ignore",
  onSnapshot: (snapshot: AppSnapshot) => void,
  text: MessageCatalog["people"],
): Promise<string | null> {
  const requestId = contact.requestId;
  if (requestId === null) return null;
  if (action === "accept" && !contact.canAccept) return null;
  if (action === "ignore" && !contact.canIgnore) return null;
  const session = peopleSessionStore.getState();
  const generation = session.beginRelationship(accountId, contact.accountId, action, contact.state);
  // The pending preview is about to leave the canonical contact; keep its name for the accepted
  // row until the profile card arrives (#200).
  if (action === "accept") rememberContactProfile(accountId, contact);
  try {
    const response = action === "accept"
      ? await acceptContact(requestId)
      : await ignoreContact(contact.accountId, requestId);
    const current = peopleSessionStore.getState();
    if (!current.isRelationshipCurrent(accountId, contact.accountId, generation)) return null;
    const snapshot = "snapshot" in response ? response.snapshot : response;
    current.settleRelationship(accountId, contact.accountId, generation);
    onSnapshot(snapshot);
    current.reconcileRelationship(accountId, snapshot.account.state === "ready" ? snapshot.account.contacts : []);
    return null;
  } catch (error) {
    const code = commandErrorCode(error);
    const current = peopleSessionStore.getState();
    if (!current.isRelationshipCurrent(accountId, contact.accountId, generation)) return null;
    if (code === "friend_request_not_synced") {
      current.completeRelationship(accountId, contact.accountId, generation);
      toast.show({ tone: "info", title: text.relationshipError(code) });
      return null;
    }
    current.failRelationship(accountId, contact.accountId, generation, code);
    return code;
  }
}
