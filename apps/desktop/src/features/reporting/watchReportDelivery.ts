import { canonicalStore } from "../../state/canonical/canonicalStore";
import { reportDelivery } from "../../bridge/reportingBridge";
import { toast } from "../../shared/ui/overlay/toast";
import { onReportChanges } from "./reportPermissions";

export function watchReportDelivery(account: string, spaceId: string, id: string, sent: string) {
  let finished = false;
  const currentAccount = () => {
    const load = canonicalStore.getState().loadState;
    return load.kind === "ready" && load.snapshot.account.state === "ready"
      ? load.snapshot.account.accountId
      : null;
  };
  const check = async () => {
    if (finished || currentAccount() !== account) return;
    try {
      if (
        (await reportDelivery(spaceId, id)).received &&
        !finished &&
        currentAccount() === account
      ) {
        finished = true;
        stop();
        clearTimeout(expiry);
        toast.show({ tone: "positive", title: sent, dedupeKey: `report-delivery:${id}` });
      }
    } catch {
      /* A later source invalidation can retry without reopening the sheet. */
    }
  };
  const stop = onReportChanges(account, spaceId, () => void check());
  const expiry = setTimeout(() => {
    finished = true;
    stop();
  }, 60_000);
  void check();
}
