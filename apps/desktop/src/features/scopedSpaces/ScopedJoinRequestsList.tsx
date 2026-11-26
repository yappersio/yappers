import { useState } from "react";

import type { ScopedJoinRequestSummary } from "../../bridge/scopedJoinBridge";
import { formatDateTime } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { AccountIdentity } from "../../shared/ui/identity/AccountIdentity";

import { approveScopedJoinRequestAction, denyScopedJoinRequestAction } from "./scopedSpaceSettingsActions";
import { fetchScopedJoinRequests } from "./scopedSpaceQueries";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "./scopedSpaceQueryStore";
import { scopedListPhase } from "./scopedSpaceViewModel";

/**
 * Pending join requests under Ask to join (design-system 10.5, ADR 0055 plan
 * slice S7b2c): each by the name the requester gave ("unnamed" without one)
 * and when they asked, what the reader's own records vouch for and the
 * account code (`AccountIdentity`: a friendship, the invite link the request
 * came through and who made it, shared Spaces, a ban or removal here), their
 * note as a quote when they wrote one -- the name and the note are their own
 * words -- with Approve and Deny and the row's reserved error line; loading,
 * error with Retry, and empty. `entry` is the route's `scopedJoinRequestsKey`
 * entry, refetched on the Space's `space` invalidation.
 */
export function ScopedJoinRequestsList({ spaceId, entry }: { spaceId: string; entry: ScopedQueryEntry | null }) {
  const { localeTag, messages } = useI18n();
  const text = messages.scopedSpaces;
  const data = entry?.kind === "joinRequests" ? entry : null;
  const requests = data?.requests ?? [];
  const phase = scopedListPhase(entry, requests.length);

  if (phase === "loading") {
    return (
      <div data-scope="space-join-requests" data-part="loading" role="status" aria-label={text.joinRequestsLoading}
        className="hub-has-scope hub-scope-space-join-requests hub-has-part hub-part-loading"
      >
        <HubSkeleton shape="line" width="medium" />
        <HubSkeleton shape="line" width="short" />
      </div>
    );
  }
  if (phase === "error") {
    return (
      <HubEmptyState
        kind="error"
        title={text.joinRequestsErrorTitle}
        description={text.errorMessage(entry?.errorCode ?? null)}
        actions={
          <HubButton
            type="button"
            variant="secondary"
            size="sm"
            onClick={() => void fetchScopedJoinRequests(scopedSpaceQueryStore, spaceId)}
          >
            {text.retry}
          </HubButton>
        }
      />
    );
  }
  if (phase === "empty") return <HubEmptyState description={text.joinRequestsEmpty} />;
  const refused = data !== null && data.refusedCount > 0 ? (
    <p data-scope="space-join-requests" data-part="refused" role="status"
      className="hub-has-scope hub-scope-space-join-requests hub-has-part hub-part-refused"
    >
      {text.joinRequestsRefused(
        data.refusedCount,
        data.lastRefusedAtMs === null ? null : formatDateTime(data.lastRefusedAtMs, localeTag),
      )}
    </p>
  ) : null;
  return (
    <>
      {refused}
      <ul data-scope="space-join-requests" data-part="list"
        className="hub-has-scope hub-scope-space-join-requests hub-has-part hub-part-list"
      >
        {requests.map((request) => (
          <ScopedJoinRequestRow key={request.requesterAccountId} spaceId={spaceId} request={request} localeTag={localeTag} />
        ))}
      </ul>
    </>
  );
}

function ScopedJoinRequestRow({
  spaceId,
  request,
  localeTag,
}: {
  spaceId: string;
  request: ScopedJoinRequestSummary;
  localeTag: string;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const [busy, setBusy] = useState<"idle" | "approving" | "denying">("idle");
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const name = request.displayName ?? text.joinRequestUnnamed;

  async function respond(action: "approve" | "deny") {
    setBusy(action === "approve" ? "approving" : "denying");
    setErrorCode(null);
    const result = await (action === "approve" ? approveScopedJoinRequestAction : denyScopedJoinRequestAction)(
      scopedSpaceQueryStore,
      spaceId,
      request.requesterAccountId,
    );
    setBusy("idle");
    if (!result.ok) setErrorCode(result.errorCode);
  }

  return (
    <li data-scope="space-join-requests" data-part="row"
      className="hub-has-scope hub-scope-space-join-requests hub-has-part hub-part-row"
    >
      <HubAvatar seed={request.requesterAccountId} name={name} size="lg" standalone={false} />
      <span data-scope="space-join-requests" data-part="text"
        className="hub-has-scope hub-scope-space-join-requests hub-has-part hub-part-text"
      >
        <HubTooltip kind="truncation" content={name}>
          <span data-scope="space-join-requests" data-part="name" data-user-text="" data-truncate="" dir="auto"
            className="hub-has-scope hub-scope-space-join-requests hub-has-part hub-part-name"
          >
            {name}
          </span>
        </HubTooltip>
        <span data-numeric="">{formatDateTime(request.requestedAtMs, localeTag)}</span>
      </span>
      <span data-scope="space-join-requests" data-part="actions"
        className="hub-has-scope hub-scope-space-join-requests hub-has-part hub-part-actions"
      >
        <HubButton
          type="button"
          variant="primary"
          size="sm"
          state={Boolean(busy === "approving") ? "busy" : "idle"}
          disabled={busy !== "idle"}
          onClick={() => void respond("approve")}
        >
          {text.approveRequest}
        </HubButton>
        <HubButton
          type="button"
          variant="secondary"
          size="sm"
          state={Boolean(busy === "denying") ? "busy" : "idle"}
          disabled={busy !== "idle"}
          onClick={() => void respond("deny")}
        >
          {text.denyRequest}
        </HubButton>
      </span>
      <div data-scope="space-join-requests" data-part="identity"
        className="hub-has-scope hub-scope-space-join-requests hub-has-part hub-part-identity"
      >
        <AccountIdentity accountId={request.requesterAccountId} spaceId={spaceId}
          linkOperationId={request.linkOperationId} claimedName={request.displayName} />
      </div>
      {request.note !== null && (
        <blockquote data-scope="space-join-requests" data-part="note" data-user-text="" dir="auto"
          aria-label={messages.people.identity.noteLabel}
          className="hub-has-scope hub-scope-space-join-requests hub-has-part hub-part-note"
        >
          {request.note}
        </blockquote>
      )}
      <p
        data-scope="space-join-requests"
        data-part="message"
        role={errorCode !== null ? "alert" : undefined}
        className="hub-has-scope hub-scope-space-join-requests hub-has-part hub-part-message"
      >
        {errorCode !== null ? text.errorMessage(errorCode) : null}
      </p>
    </li>
  );
}
