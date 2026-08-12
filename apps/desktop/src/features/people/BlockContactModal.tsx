import { Ban } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import {
  blockContact,
  commandErrorCode,
  type AppSnapshot,
  type ContactSnapshot,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import { DestructiveConfirmationModal } from "../../shared/ui/utility/DestructiveConfirmationModal";
import { beginModalAsyncOperation } from "../../shared/utility/modalAsyncOperation";
import {
  peopleSessionStore,
  type RelationshipMutationClaim,
} from "./peopleSessionStore";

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
  const [busy, setBusy] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const activeClaim = useRef<RelationshipMutationClaim | null>(null);
  const mounted = useRef(false);
  const target = useRef({
    accountId,
    peerAccountId: contact.accountId,
    snapshotRevision,
  });
  const displayName = contact.profile?.displayName ?? shortId(contact.accountId);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      activeClaim.current?.abandon();
      activeClaim.current = null;
    };
  }, []);

  async function confirm() {
    if (busy || !contact.canBlock) return;
    const starting = target.current;
    if (
      !Number.isSafeInteger(starting.snapshotRevision) ||
      starting.snapshotRevision < 0 ||
      accountId !== starting.accountId ||
      contact.accountId !== starting.peerAccountId
    ) {
      return;
    }
    const operation = beginModalAsyncOperation(sessionId);
    if (operation === null) return;
    let keepsModalOpen = true;
    const invalidate = () => {
      keepsModalOpen = false;
      operation.invalidate();
    };
    setBusy(true);
    setErrorCode(null);
    activeClaim.current?.abandon();
    const claim = peopleSessionStore.getState().claimRelationship(
      starting.accountId,
      starting.peerAccountId,
      "block",
      contact.state,
    );
    activeClaim.current = claim;
    try {
      const snapshot = await blockContact(starting.peerAccountId);
      if (!claim.isPending()) {
        invalidate();
        return;
      }
      if (!blockSnapshotMatchesTarget(snapshot, starting)) {
        claim.abandon();
        activeClaim.current = null;
        invalidate();
        return;
      }
      if (!onSnapshot(snapshot)) {
        claim.abandon();
        activeClaim.current = null;
        invalidate();
        return;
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
        return;
      }
      if (!claim.complete()) {
        invalidate();
        return;
      }
      activeClaim.current = null;
      keepsModalOpen = false;
      operation.complete();
    } catch (error) {
      if (!claim.isPending()) {
        invalidate();
        return;
      }
      const code = commandErrorCode(error);
      claim.fail(code);
      activeClaim.current = null;
      if (mounted.current) setErrorCode(code);
    } finally {
      operation.release();
      if (keepsModalOpen && mounted.current) setBusy(false);
    }
  }

  return (
    <DestructiveConfirmationModal
      titleId="block-contact-title"
      title={messages.people.blockContactTitle}
      subtitle={displayName}
      closeLabel={messages.common.close}
      detail={messages.people.blockContactDetail(displayName)}
      boundary={messages.people.blockContactBoundary}
      confirmLabel={messages.people.block}
      icon={<Ban aria-hidden="true" size={25} />}
      confirmIcon={<Ban aria-hidden="true" size={17} />}
      feedback={
        errorCode === null ? null : (
          <p className="conversation-control-error" role="alert">
            {messages.people.relationshipError(errorCode)}
          </p>
        )
      }
      busy={busy}
      onClose={onClose}
      onConfirm={() => void confirm()}
    />
  );
}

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
