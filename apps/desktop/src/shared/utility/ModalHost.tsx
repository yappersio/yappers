import { useEffect, useState } from "react";

import {
  commandErrorCode,
  updateProfile,
  type AppSnapshot,
} from "../../bridge/backend";
import { ActivityHistory } from "../../features/activity/ActivitySidebar";
import { ProfileDialog } from "../../features/profile/ProfileDialog";
import { useI18n } from "../../i18n/I18nProvider";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { useUtilityStore } from "../../state/utility/utilityStore";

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

  if (modal.descriptor.kind === "activity-history") {
    return (
      <ActivityHistory
        revision={loadState.snapshot.revision}
        contacts={loadState.snapshot.account.contacts}
        onClose={() => void closeModal(modal.sessionId)}
      />
    );
  }

  return (
    <ProfileModal
      key={modal.sessionId}
      sessionId={modal.sessionId}
      targetAccountId={modal.descriptor.target.accountId}
      snapshot={loadState.snapshot}
      onSnapshot={acceptSnapshot}
      onClose={() => void closeModal(modal.sessionId)}
    />
  );
}

function ProfileModal({
  sessionId,
  targetAccountId,
  snapshot,
  onSnapshot,
  onClose,
}: {
  sessionId: number;
  targetAccountId: string;
  snapshot: AppSnapshot;
  onSnapshot(snapshot: AppSnapshot): void;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const closeModal = useUtilityStore((state) => state.closeModal);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const account =
    snapshot.account.state === "ready" &&
    snapshot.account.accountId === targetAccountId
      ? snapshot.account
      : null;

  useEffect(() => {
    if (account === null) {
      closeModal(sessionId);
    }
  }, [account, closeModal, sessionId]);

  if (account === null) return null;

  async function saveProfile(
    displayName: string,
    about: string,
    status: string,
  ) {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      onSnapshot(await updateProfile(displayName, about, status));
      onClose();
    } catch (cause) {
      const code = commandErrorCode(cause);
      if (code === "profile_refresh_pending") {
        onClose();
      } else {
        setError(
          code === "profile_invalid"
            ? messages.profile.invalid
            : messages.profile.saveFailed,
        );
      }
    } finally {
      setBusy(false);
    }
  }

  return (
    <ProfileDialog
      profile={account.profile}
      busy={busy}
      error={error}
      onClose={() => {
        if (!busy) onClose();
      }}
      onSubmit={saveProfile}
    />
  );
}
