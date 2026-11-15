// #182: mounts the one requester dialog the drawer row and the restore hint open.
import { HistoryRequestDialog } from "./HistoryRequestDialog";
import { useHistoryRequestUi } from "./ui";

export function HistoryRequestDialogHost() {
  const target = useHistoryRequestUi((store) => store.open);
  const close = useHistoryRequestUi((store) => store.close);
  if (target === null) return null;
  return (
    <HistoryRequestDialog
      open
      onClose={close}
      accountId={target.accountId}
      peerAccountId={target.peerAccountId}
      name={target.name}
    />
  );
}
