// #182: mounts the one requester dialog the drawer row and the restore hint open.
import { useChatLockHides } from "../../chatLock/chatLockStore";
import { HistoryRequestDialog } from "./HistoryRequestDialog";
import { useHistoryRequestUi } from "./ui";

export function HistoryRequestDialogHost() {
  const target = useHistoryRequestUi((store) => store.open);
  const close = useHistoryRequestUi((store) => store.close);
  // #173: a locked chat's dialog waits for its open Locked chats session.
  const locked = useChatLockHides(target === null ? null : `dm:${target.peerAccountId}`);
  if (target === null || locked) return null;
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
