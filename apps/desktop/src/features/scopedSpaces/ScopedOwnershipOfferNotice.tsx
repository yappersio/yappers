import { useState } from "react";
import { Crown } from "lucide-react";

import type { ScopedOwnershipOffer } from "../../bridge/scopedRolesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { announceMessage } from "../../shared/ui/primitive/liveAnnouncer";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";

import { useRootPassword } from "../lock/useRootPassword";
import {
  acceptScopedOwnershipAction,
  declineScopedOwnershipOfferAction,
} from "./scopedRoleActions";
import { scopedRolesKey } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/**
 * The heir's open ownership offer (ADR 0063), where the Space shows its
 * notices: who offered it, and Accept or Decline. Accept asks through the
 * shared confirmation first -- ownership changes hands and cannot be undone
 * by the heir alone -- then for the account root's password when one is set;
 * Decline closes the offer the same way.
 */
export function ScopedOwnershipOfferNotice({
  spaceId,
  spaceName,
  ownerName,
  offer,
}: {
  spaceId: string;
  spaceName: string;
  ownerName: string;
  offer: ScopedOwnershipOffer;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const confirm = useConfirm();
  const password = useRootPassword(
    useCanonicalStore((state) =>
      state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
        ? state.loadState.snapshot.account.accountId
        : "",
    ),
  );
  const [busy, setBusy] = useState<"accept" | "decline" | null>(null);

  async function accept() {
    if (busy !== null) return;
    const answer = await confirm({
      title: text.ownershipAcceptTitle(spaceName),
      description: text.ownershipAcceptDetail,
      confirmLabel: text.ownershipAccept,
      tone: "danger",
      target: {
        key: `ownership-offer:${spaceId}:${offer.offerId}`,
        isCurrent: () => {
          const entry = scopedSpaceQueryStore.getState().entries[scopedRolesKey(spaceId)];
          return (
            entry?.kind === "roles" &&
            entry.offers.some(
              (current) => current.offerId === offer.offerId && current.mine,
            )
          );
        },
        invalidatedMessage: text.offerStale,
      },
    });
    if (answer.status !== "confirmed") return;
    const secret = await password.request();
    if (secret === null) return;
    setBusy("accept");
    const result = await acceptScopedOwnershipAction(
      scopedSpaceQueryStore,
      spaceId,
      offer.offerId,
      secret,
    );
    setBusy(null);
    if (result.ok) {
      announceMessage(text.ownershipAccepted(spaceName));
      toast.show({ tone: "positive", title: text.ownershipAccepted(spaceName) });
    } else {
      toast.show({ tone: "danger", title: text.errorMessage(result.errorCode) });
    }
  }

  async function decline() {
    if (busy !== null) return;
    const secret = await password.request();
    if (secret === null) return;
    setBusy("decline");
    const result = await declineScopedOwnershipOfferAction(
      scopedSpaceQueryStore,
      spaceId,
      offer.offerId,
      secret,
    );
    setBusy(null);
    toast.show(result.ok
      ? { tone: "info", title: text.ownershipDeclined }
      : { tone: "danger", title: text.errorMessage(result.errorCode) });
  }

  return (
    <>
      <HubCallout
        className="space-ownership-offer-notice"
        tone="accent"
        icon={<Crown aria-hidden="true" size={16} />}
        title={text.ownershipOfferFrom(ownerName, spaceName)}
        actions={
          <>
            <HubButton
              type="button"
              variant="primary"
              size="sm"
              state={Boolean(busy === "accept") ? "busy" : "idle"}
              disabled={busy !== null}
              onClick={() => void accept()}
            >
              {text.ownershipAccept}
            </HubButton>
            <HubButton
              type="button"
              variant="secondary"
              size="sm"
              state={Boolean(busy === "decline") ? "busy" : "idle"}
              disabled={busy !== null}
              onClick={() => void decline()}
            >
              {text.ownershipDecline}
            </HubButton>
          </>
        }
      />
      {password.prompt}
    </>
  );
}
