// The invite dialog's sending view (test round 1, wave 3, T41): the view the picker morphs into when
// Invite is pressed. One row per person with the delivery tick of the messages, a plain-words
// status that claims only what is proven (`inviteFlow.ts`), and Retry on a person whose invite did
// not go out. The motif above the rows is decoration the looks draw while anyone is still being
// invited; it carries no state.

import { useEffect, useRef, type CSSProperties } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubDeliveryTick } from "../../shared/ui/composite/HubDeliveryTick";
import type { DeliveryTickState } from "../../shared/ui/composite/deliveryTickModel";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { announceMessage } from "../../shared/ui/primitive/liveAnnouncer";

import type { InviteRow, InviteStatus } from "./inviteFlow";

export interface InviteSendingViewProps {
  rows: readonly InviteRow[];
  onRetry(accountId: string): void;
  onRetryAll(): void;
  onBack(): void;
}

/** The delivery tick a row's status draws (pure). */
export function inviteTickState(status: InviteStatus): DeliveryTickState {
  switch (status.kind) {
    case "sending":
      return "sending";
    case "queued":
      return "queued";
    case "delivered":
      return "delivered";
    case "failed":
      return "failed";
  }
}

/** Whether anyone is still being invited (pure). */
export function inviteInFlight(rows: readonly InviteRow[]): boolean {
  return rows.some((row) => row.status.kind === "sending");
}

export function InviteSendingView({ rows, onRetry, onRetryAll, onBack }: InviteSendingViewProps) {
  const { messages } = useI18n();
  const words = messages.inviteFlow.sending;
  const busy = inviteInFlight(rows);
  const done = rows.filter((row) => row.status.kind !== "sending").length;
  // A person whose invite did not go out is said at once, in words, to anyone who cannot see the row.
  const failedBefore = useRef(new Set<string>());
  useEffect(() => {
    for (const row of rows) {
      const { accountId } = row.person;
      if (row.status.kind !== "failed") {
        failedBefore.current.delete(accountId);
      } else if (!failedBefore.current.has(accountId)) {
        failedBefore.current.add(accountId);
        announceMessage(`${row.person.name}: ${words.failure(row.status.errorCode)}`, {
          politeness: "assertive",
        });
      }
    }
  }, [rows, words]);
  const retryable = rows.some((row) => row.status.kind === "failed" && row.status.retryable);
  return (
    <div data-scope="invite-flow" data-part="sending" data-busy={busy ? "" : undefined}
      className="hub-has-scope hub-scope-invite-flow hub-has-part hub-part-sending"
    >
      <div data-scope="invite-flow" data-part="motif" aria-hidden="true"
        className="hub-has-scope hub-scope-invite-flow hub-has-part hub-part-motif"
      >
        <i />
        <i />
        <i />
        <i />
        <i />
      </div>
      <ul role="list" aria-label={words.listLabel} aria-busy={busy} data-scope="invite-flow" data-part="rows"
        className="hub-has-scope hub-scope-invite-flow hub-has-part hub-part-rows"
      >
        {rows.map((row, index) => {
          const status = row.status;
          const label = words.statusLabel(status.kind);
          const detail =
            status.kind === "failed"
              ? words.failure(status.errorCode)
              : words.statusDetail(status.kind);
          return (
            <li
              key={row.person.accountId}
              data-scope="invite-flow"
              data-part="row"
              data-status={status.kind}
              style={{ "--i": index } as CSSProperties}
              className="hub-has-scope hub-scope-invite-flow hub-has-part hub-part-row"
            >
              <HubAvatar seed={row.person.accountId} name={row.person.name} size="lg" standalone={false} />
              <div data-scope="invite-flow" data-part="who"
                className="hub-has-scope hub-scope-invite-flow hub-has-part hub-part-who"
              >
                <span data-scope="invite-flow" data-part="name" data-type="author" data-truncate=""
                  className="hub-has-scope hub-scope-invite-flow hub-has-part hub-part-name"
                >
                  {row.person.name}
                </span>
                <span data-scope="invite-flow" data-part="detail" data-type="caption"
                  className="hub-has-scope hub-scope-invite-flow hub-has-part hub-part-detail"
                >
                  {detail}
                </span>
              </div>
              <span data-scope="invite-flow" data-part="status" data-type="meta"
                className="hub-has-scope hub-scope-invite-flow hub-has-part hub-part-status"
              >
                <span aria-hidden="true">
                  <HubDeliveryTick state={inviteTickState(status)} label={label} description={detail} />
                </span>
                {label}
              </span>
              {status.kind === "failed" && status.retryable && (
                <HubButton
                  type="button"
                  variant="secondary"
                  size="xs"
                  aria-label={words.retryLabel(row.person.name)}
                  onClick={() => onRetry(row.person.accountId)}
                >
                  {words.retry}
                </HubButton>
              )}
            </li>
          );
        })}
      </ul>
      <div data-scope="invite-flow" data-part="foot"
        className="hub-has-scope hub-scope-invite-flow hub-has-part hub-part-foot"
      >
        <p data-scope="invite-flow" data-part="progress" data-type="caption" role="status"
          className="hub-has-scope hub-scope-invite-flow hub-has-part hub-part-progress"
        >
          {words.progress(done, rows.length)}
        </p>
        <div data-scope="invite-flow" data-part="actions"
          className="hub-has-scope hub-scope-invite-flow hub-has-part hub-part-actions"
        >
          {retryable && !busy && (
            <HubButton type="button" variant="secondary" size="sm" onClick={onRetryAll}>
              {words.retryAll}
            </HubButton>
          )}
          <HubButton type="button" variant="primary" size="sm" disabled={busy} onClick={onBack}>
            {words.back}
          </HubButton>
        </div>
      </div>
    </div>
  );
}
