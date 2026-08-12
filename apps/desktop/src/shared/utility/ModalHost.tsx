import {
  canonicalStore,
  useCanonicalStore,
} from "../../state/canonical/canonicalStore";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { ModalAccountHost } from "./ModalAccountHost";

export function ModalHost() {
  const modal = useUtilityStore((state) => state.modal);
  const closeModal = useUtilityStore((state) => state.closeModal);
  const loadState = useCanonicalStore((state) => state.loadState);
  const acceptSnapshot = useCanonicalStore((state) => state.acceptSnapshot);

  if (
    modal.status === "closed" ||
    loadState.kind !== "ready" ||
    loadState.snapshot.account.state !== "ready"
  ) {
    return null;
  }

  return (
    <ModalAccountHost
      key={modal.sessionId}
      modal={modal}
      account={loadState.snapshot.account}
      snapshotRevision={loadState.snapshot.revision}
      onSnapshot={acceptSnapshot}
      getCurrentSnapshot={() => {
        const current = canonicalStore.getState().loadState;
        return current.kind === "ready" ? current.snapshot : null;
      }}
      closeModal={closeModal}
    />
  );
}
