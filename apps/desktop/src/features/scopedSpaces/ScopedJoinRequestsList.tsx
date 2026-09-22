import { useState } from "react";

import type { ScopedJoinRequestSummary } from "../../bridge/scopedJoinBridge";
import { formatDateTime } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubSkeleton } from "../../shared/ui/primitive/HubSkeleton";

import {
  approveScopedJoinRequestAction,
  denyScopedJoinRequestAction,
} from "./scopedSpaceSettingsActions";
import { fetchScopedJoinRequests } from "./scopedSpaceQueries";
import { scopedSpaceQueryStore, type ScopedQueryEntry } from "./scopedSpaceQueryStore";
import { scopedListPhase } from "./scopedSpaceViewModel";

/** Pending join requests under an approval policy, with approve/deny actions (ADR 0055 plan slice S7b2c, brief item 3). `entry` is read by `ScopedSpacesRoute` (`scopedJoinRequestsKey`) and passed down, matching every other list in this feature; its own refetch on the `spaceJoinRequests` invalidation scope is already wired in `scopedSpaceInvalidation.ts`. */
export function ScopedJoinRequestsList({
  spaceId,
  entry,
}: {
  spaceId: string;
  entry: ScopedQueryEntry | null;
}) {
  const { localeTag, messages } = useI18n();
  const data = entry?.kind === "joinRequests" ? entry : null;
  const requests = data?.requests ?? [];
  const phase = scopedListPhase(entry, requests.length);

  return (
    <div className="scoped-join-requests">
      <h3>{messages.scopedSpaces.joinRequestsHeading}</h3>

      {phase === "loading" && (
        <div role="status" aria-label={messages.scopedSpaces.joinRequestsLoading}>
          <HubSkeleton shape="line" width="medium" />
        </div>
      )}

      {phase === "error" && (
        <HubEmptyState
          title={messages.scopedSpaces.joinRequestsErrorTitle}
          description={messages.scopedSpaces.errorMessage(entry?.errorCode ?? null)}
        >
          <HubButton
            type="button"
            size="compact"
            onClick={() => void fetchScopedJoinRequests(scopedSpaceQueryStore, spaceId)}
          >
            {messages.scopedSpaces.retry}
          </HubButton>
        </HubEmptyState>
      )}

      {phase === "empty" && <HubEmptyState description={messages.scopedSpaces.joinRequestsEmpty} />}

      {phase === "ready" && (
        <ul className="scoped-join-requests-list">
          {requests.map((request) => (
            <ScopedJoinRequestRow
              key={request.requesterAccountId}
              spaceId={spaceId}
              request={request}
              localeTag={localeTag}
            />
          ))}
        </ul>
      )}
    </div>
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
  const [busy, setBusy] = useState<"idle" | "approving" | "denying">("idle");
  const [errorCode, setErrorCode] = useState<string | null>(null);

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
    <li>
      <div className="scoped-join-request-identity">
        <strong>{request.displayName ?? messages.scopedSpaces.joinRequestUnnamed}</strong>
        <span>{formatDateTime(request.requestedAtMs, localeTag)}</span>
      </div>
      <div className="scoped-join-request-actions">
        <HubButton
          type="button"
          variant="primary"
          size="compact"
          busy={busy === "approving"}
          disabled={busy !== "idle"}
          onClick={() => void respond("approve")}
        >
          {messages.scopedSpaces.approveRequest}
        </HubButton>
        <HubButton
          type="button"
          variant="danger"
          size="compact"
          busy={busy === "denying"}
          disabled={busy !== "idle"}
          onClick={() => void respond("deny")}
        >
          {messages.scopedSpaces.denyRequest}
        </HubButton>
      </div>
      {errorCode !== null && (
        <p className="scoped-join-request-error" role="alert">
          {messages.scopedSpaces.errorMessage(errorCode)}
        </p>
      )}
    </li>
  );
}
