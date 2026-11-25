// The requests this device sent (#35), in the Spaces list (the dashboard, or the empty Spaces
// page) and in the desktop dock: each Space it asked to join by name and avatar, "Waiting for a
// member" while nobody answered the link (#165), "Waiting for approval" once the link device
// stored it, or "Request declined" with Dismiss. Text left, the button right. The row stays a row;
// opening it shows the same state on the shared status layout (#184): the look's large animation,
// one step line, and Cancel request or Dismiss at the bottom. Nothing renders while there are
// none. `PendingJoinStatusHost` mounts once (in the switcher's host) so a dock row can open it.

import { Hourglass, XCircle } from "lucide-react";
import { useEffect, useState } from "react";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import type { ScopedPendingJoin } from "../../bridge/scopedJoinBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubStatusDialog } from "../../shared/ui/overlay/HubStatusDialog";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";

import { useScopedPendingJoins } from "./scopedJoins";
import { cancelScopedPendingJoin } from "./useScopedJoinsOwner";

export function ScopedPendingJoinsList() {
  return <ScopedPendingJoinsView joins={useScopedPendingJoins()} />;
}

/** The list as `joins` shows it, presentational (the store holds the requests). */
export function ScopedPendingJoinsView({ joins }: { joins: readonly ScopedPendingJoin[] }) {
  const { messages } = useI18n();
  if (joins.length === 0) return null;
  return (
    <section data-scope="pending-joins" data-part="root" aria-labelledby="pending-joins-title"
      className="hub-has-scope hub-scope-pending-joins hub-has-part hub-part-root">
      <h2 id="pending-joins-title" data-type="section-label" data-scope="pending-joins" data-part="title"
        className="hub-has-scope hub-scope-pending-joins hub-has-part hub-part-title">
        {messages.scopedSpaces.pendingJoinsTitle}
      </h2>
      <ul data-scope="pending-joins" data-part="list" className="hub-has-scope hub-scope-pending-joins hub-has-part hub-part-list">
        {joins.map((join) => <PendingJoinRow key={join.spaceId} join={join} />)}
      </ul>
    </section>
  );
}

/** What a pending request's row and status say now. */
function pendingJoinState(join: Pick<ScopedPendingJoin, "status" | "waitingForMember">,
  text: { pendingJoinWaiting: string; pendingJoinWaitingForMember: string; pendingJoinDeclined: string }): string {
  if (join.status === "declined") return text.pendingJoinDeclined;
  return join.waitingForMember ? text.pendingJoinWaitingForMember : text.pendingJoinWaiting;
}

/** One request's state on the shared status layout (#184); a static specimen with `portal={false}`. */
export function PendingJoinStatus({
  join,
  open,
  busy,
  onClose,
  onCancel,
  portal,
}: {
  join: ScopedPendingJoin;
  open: boolean;
  busy: boolean;
  onClose(): void;
  onCancel(): void;
  /** `false`: a static specimen (markup tests), rendered in place, not modal. */
  portal?: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const name = join.spaceName ?? text.pendingJoinUnnamed;
  const declined = join.status === "declined";
  return (
    <HubStatusDialog
      open={open}
      portal={portal}
      onClose={onClose}
      size="sm"
      mobilePresentation="compact"
      title={<span data-user-text="" dir="auto">{name}</span>}
      closeLabel={messages.common.close}
      step={declined ? "" : pendingJoinState(join, text)}
      result={declined ? text.pendingJoinDeclined : null}
      tip={declined ? undefined : {
        label: messages.common.details,
        children: join.waitingForMember ? text.joinQueuedDetail : text.joinRequestSentDetail,
      }}
      dismissLocked={busy}
      busy={busy}
      footer={
        <HubButton type="button" variant="secondary" size="sm" state={Boolean(busy) ? "busy" : "idle"} onClick={onCancel}>
          {declined ? text.pendingJoinDismiss : text.pendingJoinCancel}
        </HubButton>
      }
    />
  );
}

/** The status of one request, opened from anywhere (the dock, the Spaces list). */
const pendingStatus = createStore<{ spaceId: string | null }>(() => ({ spaceId: null }));

/** Opens the status of this device's pending join for `spaceId`. */
export function openPendingJoinStatus(spaceId: string): void {
  pendingStatus.setState({ spaceId });
}

/** Mounts once; renders the open pending join's status while the request exists. */
export function PendingJoinStatusHost() {
  const spaceId = useStore(pendingStatus, (state) => state.spaceId);
  const join = useScopedPendingJoins().find((candidate) => candidate.spaceId === spaceId) ?? null;
  useEffect(() => {
    if (spaceId !== null && join === null) pendingStatus.setState({ spaceId: null });
  }, [join, spaceId]);
  if (join === null) return null;
  return <PendingJoinStatusController join={join} onClose={() => pendingStatus.setState({ spaceId: null })} />;
}

function PendingJoinStatusController({ join, onClose }: { join: ScopedPendingJoin; onClose(): void }) {
  const { busy, letGo } = usePendingJoinCancel(join);
  return <PendingJoinStatus join={join} open busy={busy} onClose={onClose}
    onCancel={() => void letGo().then((gone) => { if (gone) onClose(); })} />;
}

function usePendingJoinCancel(join: ScopedPendingJoin) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const confirm = useConfirm();
  const [busy, setBusy] = useState(false);
  const declined = join.status === "declined";
  const name = join.spaceName ?? text.pendingJoinUnnamed;

  async function letGo(): Promise<boolean> {
    if (!declined) {
      const answer = await confirm({ title: text.pendingJoinCancelTitle(name), description: text.pendingJoinCancelDescription,
        confirmLabel: text.pendingJoinCancel, tone: "danger" });
      if (answer.status !== "confirmed") return false;
    }
    setBusy(true);
    try {
      await cancelScopedPendingJoin(join.spaceId, join.requestedAtMs);
      return true;
    } catch (error) {
      toast.show({ tone: "danger", title: text.errorMessage(commandErrorCode(error)), dedupeKey: `pending-join:${join.spaceId}` });
      return false;
    } finally {
      setBusy(false);
    }
  }

  return { busy, declined, name, letGo };
}

function PendingJoinRow({ join }: { join: ScopedPendingJoin }) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const { busy, declined, name, letGo } = usePendingJoinCancel(join);
  const [statusOpen, setStatusOpen] = useState(false);

  return (
    <li data-scope="pending-joins" data-part="row" data-status={join.status}
      data-waiting-for-member={join.waitingForMember ? "" : undefined}
      className="hub-has-scope hub-scope-pending-joins hub-has-part hub-part-row">
      <button type="button" data-scope="pending-joins" data-part="open" aria-haspopup="dialog"
        className="hub-has-scope hub-scope-pending-joins hub-has-part hub-part-open"
        onClick={() => setStatusOpen(true)}
      >
        <HubAvatar seed={join.spaceId} name={name} size="lg" standalone={false} />
        <span data-scope="pending-joins" data-part="text" className="hub-has-scope hub-scope-pending-joins hub-has-part hub-part-text">
          <b data-user-text="" dir="auto">{name}</b>
          <span data-scope="pending-joins" data-part="status" className="hub-has-scope hub-scope-pending-joins hub-has-part hub-part-status">
            {declined ? <XCircle aria-hidden="true" size={14} /> : <Hourglass aria-hidden="true" size={14} />}
            {pendingJoinState(join, text)}
          </span>
        </span>
      </button>
      <HubButton type="button" variant="secondary" size="sm" state={Boolean(busy) ? "busy" : "idle"} disabled={busy} onClick={() => void letGo()}>
        {declined ? text.pendingJoinDismiss : text.pendingJoinCancel}
      </HubButton>
      <PendingJoinStatus join={join} open={statusOpen} busy={busy}
        onClose={() => setStatusOpen(false)} onCancel={() => void letGo()} />
    </li>
  );
}
