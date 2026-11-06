import { Ban } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import {
  blockContact,
  commandErrorCode,
  type AppSnapshot,
  type ContactSnapshot,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import type { ConfirmActionResult } from "../../shared/ui/overlay/confirmQueue";

import { beginModalAsyncOperation } from "../../shared/utility/modalAsyncOperation";
import { utilityStore } from "../../state/utility/utilityStore";
import {
  endPersonCallsAfter,
  heldPersonCalls,
  personCallLines,
  withCallLines,
} from "../calls/callImpact";
import {
  peopleSessionStore,
  type RelationshipMutationClaim,
} from "./peopleSessionStore";
import { AccountIdentity } from "../../shared/ui/identity/AccountIdentity";
import { contactDisplayName, useKnownMemberNames } from "./personName";

/**
 * Block confirmation (design-system 7.5, 10.11): a danger alert dialog
 * naming the person through `useConfirm`, retaining its async claim and
 * stale-target tracking through `peopleSessionStore`. A call
 * with the person, or a stream of theirs the reader watches, is named in what
 * it says and ends with the block (`callImpact.ts`).
 */
export function BlockContactModal({
  sessionId,
  accountId,
  contact,
  snapshotRevision,
  onSnapshot,
  getCurrentSnapshot,
  onClose,
}: {
  sessionId: number;
  accountId: string;
  contact: ContactSnapshot;
  snapshotRevision: number;
  onSnapshot(snapshot: AppSnapshot): boolean;
  getCurrentSnapshot(): AppSnapshot | null;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.people;
  const [busy, setBusy] = useState(false);
  const ask = useConfirm();
  // The calls the reader had with the person when the question opened.
  const [calls] = useState(() => heldPersonCalls(contact.accountId, true));
  const activeClaim = useRef<RelationshipMutationClaim | null>(null);
  const mounted = useRef(false);
  const target = useRef({
    accountId,
    peerAccountId: contact.accountId,
    snapshotRevision,
  });
  const displayName = contactDisplayName(contact, useKnownMemberNames(), messages);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      activeClaim.current?.abandon();
      activeClaim.current = null;
    };
  }, []);

  async function confirm(): Promise<ConfirmActionResult<void>> {
    const stale = { ok: false, message: messages.common.confirm.invalidated } as const;
    if (busy || !contact.canBlock) return stale;
    const starting = target.current;
    if (
      !Number.isSafeInteger(starting.snapshotRevision) ||
      starting.snapshotRevision < 0 ||
      accountId !== starting.accountId ||
      contact.accountId !== starting.peerAccountId
    ) {
      return stale;
    }
    const operation = beginModalAsyncOperation(sessionId);
    if (operation === null) return stale;
    let keepsModalOpen = true;
    const invalidate = () => {
      keepsModalOpen = false;
      operation.invalidate();
    };
    setBusy(true);
    activeClaim.current?.abandon();
    const claim = peopleSessionStore
      .getState()
      .claimRelationship(starting.accountId, starting.peerAccountId, "block", contact.state);
    activeClaim.current = claim;
    try {
      const snapshot = await blockContact(starting.peerAccountId);
      // The person is blocked whatever happens to this dialog; the calls with them end too.
      await endPersonCallsAfter(starting.peerAccountId, true);
      if (!claim.isPending()) {
        invalidate();
        return stale;
      }
      if (!blockSnapshotMatchesTarget(snapshot, starting)) {
        claim.abandon();
        activeClaim.current = null;
        invalidate();
        return stale;
      }
      if (!onSnapshot(snapshot)) {
        claim.abandon();
        activeClaim.current = null;
        invalidate();
        return stale;
      }
      const accepted = getCurrentSnapshot();
      if (
        accepted === null ||
        accepted.account.state !== "ready" ||
        !blockSnapshotMatchesTarget(accepted, starting)
      ) {
        claim.abandon();
        activeClaim.current = null;
        invalidate();
        return stale;
      }
      if (!claim.complete()) {
        invalidate();
        return stale;
      }
      activeClaim.current = null;
      keepsModalOpen = false;
      operation.complete();
      return { ok: true };
    } catch (error) {
      if (!claim.isPending()) {
        invalidate();
        return stale;
      }
      const code = commandErrorCode(error);
      claim.fail(code);
      activeClaim.current = null;
      return { ok: false, message: text.relationshipError(code) };
    } finally {
      operation.release();
      if (keepsModalOpen && mounted.current) setBusy(false);
    }
  }

  const latest = useRef({ confirm, onClose, getCurrentSnapshot });
  latest.current = { confirm, onClose, getCurrentSnapshot };
  useEffect(() => {
    let active = true;
    void Promise.resolve().then(async () => {
      if (!active) return;
      const result = await ask({
        title: text.blockContactTitle,
        description: withCallLines(
          text.blockContactDetail(displayName),
          personCallLines(messages.calls, displayName, calls),
        ),
        details: (
          <>
            <span data-scope="confirm" data-part="icon" aria-hidden="true"
              className="hub-has-scope hub-scope-confirm hub-has-part hub-part-icon">
              <Ban aria-hidden="true" size={25} />
            </span>
            <p data-scope="confirm" data-part="subject" data-user-text="" dir="auto"
              className="hub-has-scope hub-scope-confirm hub-has-part hub-part-subject">
              {displayName}
            </p>
            <AccountIdentity accountId={contact.accountId} />
            <p data-scope="confirm" data-part="boundary"
              className="hub-has-scope hub-scope-confirm hub-has-part hub-part-boundary">
              {text.blockContactBoundary}
            </p>
          </>
        ),
        confirmLabel: text.block,
        tone: "danger",
        target: {
          key: `block:${sessionId}:${accountId}:${contact.accountId}`,
          isCurrent: () => {
            const current = latest.current.getCurrentSnapshot();
            const modal = utilityStore.getState().modal;
            return active && mounted.current && modal.status === "open" &&
              modal.sessionId === sessionId && current?.account.state === "ready" &&
              current.account.accountId === accountId && current.account.contacts.some(
                (candidate) => candidate.accountId === contact.accountId && candidate.canBlock,
              );
          },
        },
        action: () => latest.current.confirm(),
      });
      if (active && result.status !== "confirmed") latest.current.onClose();
    });
    return () => { active = false; };
  }, [ask, accountId, calls, contact.accountId, displayName, messages.calls, sessionId, text]);
  return null;
}
/** The person as the latest canonical snapshot has them (a stale-target guard). */
function blockSnapshotMatchesTarget(
  snapshot: AppSnapshot | null,
  target: {
    accountId: string;
    peerAccountId: string;
    snapshotRevision: number;
  },
) {
  return (
    snapshot !== null &&
    Number.isSafeInteger(snapshot.revision) &&
    snapshot.revision > target.snapshotRevision &&
    snapshot.account.state === "ready" &&
    snapshot.account.accountId === target.accountId &&
    snapshot.account.contacts.some(
      (candidate) =>
        candidate.accountId === target.peerAccountId &&
        candidate.state === "blocked" &&
        candidate.requestId === null &&
        !candidate.canAccept &&
        !candidate.canIgnore &&
        !candidate.canBlock,
    )
  );
}
