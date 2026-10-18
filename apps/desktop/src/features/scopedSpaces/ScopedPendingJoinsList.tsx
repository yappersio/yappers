// The requests this device sent (#35), in the Spaces list (the dashboard, or the empty Spaces
// page): each Space it asked to join by name and avatar, "Waiting for approval" with Cancel
// request (asked first), or "Request declined" with Dismiss. Text left, the button right. Nothing
// renders while there are none.

import { Hourglass, XCircle } from "lucide-react";
import { useState } from "react";

import type { ScopedPendingJoin } from "../../bridge/scopedJoinBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { useI18n } from "../../i18n/I18nProvider";
import { userTextLang } from "../../shared/theme/userTextLang";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";

import { useScopedPendingJoins } from "./scopedJoins";
import { cancelScopedPendingJoin } from "./useScopedJoinsOwner";

export function ScopedPendingJoinsList() {
  const { messages } = useI18n();
  const joins = useScopedPendingJoins();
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

function PendingJoinRow({ join }: { join: ScopedPendingJoin }) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const confirm = useConfirm();
  const [busy, setBusy] = useState(false);
  const name = join.spaceName ?? text.pendingJoinUnnamed;
  const declined = join.status === "declined";

  async function letGo() {
    if (!declined) {
      const answer = await confirm({ title: text.pendingJoinCancelTitle(name), description: text.pendingJoinCancelDescription,
        confirmLabel: text.pendingJoinCancel, tone: "danger" });
      if (answer.status !== "confirmed") return;
    }
    setBusy(true);
    try {
      await cancelScopedPendingJoin(join.spaceId);
    } catch (error) {
      toast.show({ tone: "danger", title: text.errorMessage(commandErrorCode(error)), dedupeKey: `pending-join:${join.spaceId}` });
      setBusy(false);
    }
  }

  return (
    <li data-scope="pending-joins" data-part="row" data-status={join.status}
      className="hub-has-scope hub-scope-pending-joins hub-has-part hub-part-row">
      <HubAvatar seed={join.spaceId} name={name} size="lg" standalone={false} />
      <span data-scope="pending-joins" data-part="text" className="hub-has-scope hub-scope-pending-joins hub-has-part hub-part-text">
        <b lang={userTextLang(name)} dir="auto">{name}</b>
        <span data-scope="pending-joins" data-part="status" className="hub-has-scope hub-scope-pending-joins hub-has-part hub-part-status">
          {declined ? <XCircle aria-hidden="true" size={14} /> : <Hourglass aria-hidden="true" size={14} />}
          {declined ? text.pendingJoinDeclined : text.pendingJoinWaiting}
        </span>
      </span>
      <HubButton type="button" variant="secondary" size="sm" busy={busy} disabled={busy} onClick={() => void letGo()}>
        {declined ? text.pendingJoinDismiss : text.pendingJoinCancel}
      </HubButton>
    </li>
  );
}
