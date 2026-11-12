// The invite flow of each Space, wired to the app (test round 1, wave 3, T41): one session per
// account and Space (`createInviteFlow`), made on first use and kept, so a run that is still going
// when the dialog closes keeps going, and reopening the dialog finds it. The senders are the
// bridge's; the contacts and the member list are read live from the canonical and Space stores, so
// a person who joined or was blocked since they were picked is caught when Invite is pressed.

import { getRecentActivity, sendDirectMessage, type ContactSnapshot } from "../../bridge/backend";
import { enCatalog } from "../../i18n/catalogs/en";
import type { MessageCatalog } from "../../i18n/types";
import { toast } from "../../shared/ui/overlay/toast";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { subscribeDeliveryProjectionInvalidations } from "../messages/deliveryProjector";

import { inviteEligibility } from "./inviteCandidates";
import { createInviteFlow, type InviteFlow } from "./inviteFlow";
import { createScopedInviteAction } from "./scopedMemberActions";
import { scopedMembersKey } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** Idle flows kept before the oldest are dropped. */
const MAX_IDLE_FLOWS = 8;

const flows = new Map<string, InviteFlow>();
let words: MessageCatalog["inviteFlow"] = enCatalog.inviteFlow;

/** The words the toast of a run that ended with the dialog closed uses: the language on screen. */
export function setInviteFlowWords(next: MessageCatalog["inviteFlow"]): void {
  words = next;
}

/** The account's contacts as the canonical snapshot holds them now. */
function liveContacts(): readonly ContactSnapshot[] {
  const load = canonicalStore.getState().loadState;
  return load.kind === "ready" && load.snapshot.account.state === "ready"
    ? load.snapshot.account.contacts
    : [];
}

/** Who is in the Space as the member list holds them now; `null` while it has not been read. */
function liveMemberIds(spaceId: string): ReadonlySet<string> | null {
  const entry = scopedSpaceQueryStore.getState().entries[scopedMembersKey(spaceId)];
  if (entry?.kind !== "members") return null;
  if (entry.status === "loading" && entry.members.length === 0) return null;
  return new Set(entry.members.map((member) => member.accountId));
}

function isIdle(flow: InviteFlow): boolean {
  const state = flow.store.getState();
  // A row's settled outcome is still worth showing, but it must not keep an old dialog's session
  // forever: only a send that is still going holds the flow.
  return (
    state.phase === "compose" &&
    state.chosen.length === 0 &&
    !state.rows.some((row) => row.status.kind === "sending")
  );
}

function dropIdleFlows(): void {
  if (flows.size < MAX_IDLE_FLOWS) return;
  for (const [key, flow] of flows) {
    if (flows.size < MAX_IDLE_FLOWS) return;
    if (!isIdle(flow)) continue;
    flow.dispose();
    flows.delete(key);
  }
}

/**
 * A revoked invite of `spaceId` on `accountId`: the session never sends it again from its reuse
 * cache, and an answer still on its way cannot put it back.
 */
export function forgetRevokedInvite(accountId: string, spaceId: string, inviteOperationId: string): void {
  flows.get(`${accountId}:${spaceId}`)?.forgetInvite(inviteOperationId);
}

/** The session for `spaceId` on `accountId`. */
export function inviteFlowFor(accountId: string, spaceId: string): InviteFlow {
  const key = `${accountId}:${spaceId}`;
  const known = flows.get(key);
  if (known !== undefined) return known;
  dropIdleFlows();
  const flow = createInviteFlow({
    localAccountId: accountId,
    createInvite: (target) => createScopedInviteAction(spaceId, target),
    sendMessage: (target, text) => sendDirectMessage(target, text),
    async readActivity() {
      return (await getRecentActivity()).items;
    },
    watchDeliveries: (local, peer, onChange) =>
      subscribeDeliveryProjectionInvalidations(local, peer, () => onChange()),
    eligibility: (target) => inviteEligibility(target, liveContacts(), liveMemberIds(spaceId)),
    adoptSnapshot: (snapshot) => {
      canonicalStore.getState().acceptSnapshot(snapshot);
    },
    now: () => Date.now(),
    notify(summary) {
      toast.show({
        tone: summary.failed > 0 ? "warning" : "positive",
        title: words.toastTitle(summary.failed),
        description: words.summary(summary),
      });
    },
    notifyPersonFailure(name, errorCode) {
      toast.show({
        tone: "warning",
        title: words.toastTitle(1),
        description: `${name}: ${words.sending.failure(errorCode)}`,
      });
    },
  });
  flows.set(key, flow);
  return flow;
}
