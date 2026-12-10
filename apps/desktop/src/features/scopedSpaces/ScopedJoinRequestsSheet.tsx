// The Join requests sheet (#36): one Space's requests in an inbox the approver reaches from the
// toast that announces them, the badge on the Space and the members list, not only from Space
// settings. Each row is the requester's avatar, name, time and note with Approve and Deny
// (`ScopedJoinRequestsList`); Approve all asks first, then approves them one by one. The list is
// the Space's cached join-requests read, which every invalidation of the Space reads again, so
// another approver's answer shows here live. A full page on phones.

import { Inbox } from "lucide-react";
import { useEffect, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

import { ScopedJoinRequestsList } from "./ScopedJoinRequestsList";
import { scopedJoinsStore, useScopedJoinRequestCount, useScopedJoins } from "./scopedJoins";
import { approveScopedJoinRequestAction } from "./scopedSpaceSettingsActions";
import { fetchScopedJoinRequests } from "./scopedSpaceQueries";
import { scopedJoinRequestsKey, SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "./scopedSpaceQueryStore";
import { refreshScopedJoins } from "./useScopedJoinsOwner";

export function ScopedJoinRequestsSheetHost({ accountId }: { accountId: string }) {
  const spaceId = useScopedJoins((state) => state.sheetSpaceId);
  if (spaceId === null) return null;
  return <ScopedJoinRequestsSheet key={spaceId} accountId={accountId} spaceId={spaceId}
    onClose={() => scopedJoinsStore.getState().openSheet(null)} />;
}

function ScopedJoinRequestsSheet({ accountId, spaceId, onClose }: { accountId: string; spaceId: string; onClose(): void }) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const confirm = useConfirm();
  const entry = useScopedSpaceQuery(accountId, scopedJoinRequestsKey(spaceId));
  const list = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const spaceName = list?.kind === "spaceList" ? (list.spaces.find((space) => space.spaceId === spaceId)?.name ?? "") : "";
  const requests = entry?.kind === "joinRequests" ? entry.requests : [];
  const [approving, setApproving] = useState(false);

  useEffect(() => {
    void fetchScopedJoinRequests(scopedSpaceQueryStore, spaceId);
  }, [spaceId]);

  async function approveAll() {
    const ids = requests.map((request) => request.requesterAccountId);
    const answer = await confirm({ title: text.approveAllTitle(ids.length), description: text.approveAllDescription,
      confirmLabel: text.approveAllRequests(ids.length) });
    if (answer.status !== "confirmed") return;
    setApproving(true);
    let failed: string | null = null;
    for (const id of ids) {
      const result = await approveScopedJoinRequestAction(scopedSpaceQueryStore, spaceId, id);
      if (!result.ok) { failed = result.errorCode; break; }
    }
    setApproving(false);
    refreshScopedJoins();
    if (failed !== null) toast.show({ tone: "danger", title: text.errorMessage(failed), dedupeKey: `join-approve-all:${spaceId}` });
  }

  return (
    <HubDialog open onClose={onClose} size="md" title={text.joinRequestsTitle} description={spaceName || undefined}
      closeLabel={messages.common.close} contentProps={{ "data-mobile-page": "", "data-join-requests-sheet": "" }}
      footer={<>
        {/* A phone's page closes with Back, left of the title. */}
        {!isMobileRuntime() && <HubButton variant="secondary" onClick={onClose}>{messages.common.close}</HubButton>}
        {requests.length > 1 && (
          <HubButton variant="primary" state={Boolean(approving) ? "busy" : "idle"} disabled={approving} onClick={() => void approveAll()}>
            {text.approveAllRequests(requests.length)}
          </HubButton>
        )}
      </>}
    >
      <ScopedJoinRequestsList spaceId={spaceId} entry={entry} />
    </HubDialog>
  );
}

/**
 * "3 join requests · Review" where an approver looks at a Space (#36): above its channel list and
 * its members. The count is the backend's for this reader, so nothing shows without the
 * permission or with none waiting; Review opens the sheet.
 */
export function ScopedJoinRequestsNotice({ spaceId }: { spaceId: string }) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const count = useScopedJoinRequestCount(spaceId);
  if (count === 0) return null;
  return (
    <div data-scope="join-requests-notice" data-part="root" role="status"
      className="hub-has-scope hub-scope-join-requests-notice hub-has-part hub-part-root">
      <Inbox aria-hidden="true" size={16} />
      <span data-scope="join-requests-notice" data-part="text" className="hub-has-scope hub-scope-join-requests-notice hub-has-part hub-part-text">
        {text.joinRequestsCount(count)}
      </span>
      <HubButton variant="secondary" size="sm" onClick={() => scopedJoinsStore.getState().openSheet(spaceId)}>
        {text.joinRequestsReview}
      </HubButton>
    </div>
  );
}

/**
 * The phone's member list: the same count and the same sheet as the notice, as one 48 px button
 * in the search row ("Inbox 4") instead of a row of its own above the list.
 */
export function ScopedJoinRequestsChip({ spaceId }: { spaceId: string }) {
  const { messages } = useI18n();
  const count = useScopedJoinRequestCount(spaceId);
  if (count === 0) return null;
  return (
    <HubButton variant="secondary" icon={<Inbox aria-hidden="true" size={20} />} aria-label={messages.scopedSpaces.joinRequestsCount(count)}
      onClick={() => scopedJoinsStore.getState().openSheet(spaceId)}>
      {count}
    </HubButton>
  );
}
