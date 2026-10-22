import { useEffect, useState } from "react";

import {
  commandErrorCode,
  updateProfile,
  type AppSnapshot,
} from "../../bridge/backend";
import { classifyFeedback } from "../../features/feedback/feedbackModel";
import {
  FriendInviteQrDialog,
  FriendRequestModal,
} from "../../features/people/PeopleDialogs";
import { BlockContactModal } from "../../features/people/BlockContactModal";
import { ProfileDialog } from "../../features/profile/ProfileDialog";
import { PersonProfileModal } from "../../features/profile/PersonProfileModal";
import { profileBannerChange } from "../../features/profile/profileBanner";
import {
  avatarChangeOf,
  planProfilePhotoSave,
  type ProfilePhotoChange,
} from "../../features/profile/profilePhoto";
import type { ProfilePhotoOutcome } from "../../features/profile/ProfilePhotoEditor";
import { analyzeProfileDraft } from "../../features/onboarding/create/profileDraft";
import { AdminEnableModal } from "../../features/devices/AdminEnableModal";
import { PairDeviceModal } from "../../features/devices/PairingFlow";
import { ClearConversationModal } from "../../features/messages/ClearConversationModal";
import { CanvasModalHost } from "../../features/messages/CanvasModalHost";
import { DockFolderModalHost } from "../../features/dock/DockFolderModalHost";
import { DeleteCanvasModal } from "../../features/messages/DeleteCanvasModal";
import { useI18n } from "../../i18n/I18nProvider";
import { feedbackStore } from "../../state/utility/feedbackStore";
import {
  useUtilityStore,
  type ModalSlot,
  type UtilityState,
} from "../../state/utility/utilityStore";
import {
  clearFriendRequestPrefill,
  readFriendRequestPrefill,
} from "../../app/open-intents/friendRequestPrefill";
import { beginModalAsyncOperation } from "./modalAsyncOperation";

type OpenModal = Extract<ModalSlot, { status: "open" }>;
type ReadyAccount = Extract<AppSnapshot["account"], { state: "ready" }>;

export function ModalAccountHost({
  modal,
  account,
  snapshotRevision,
  onSnapshot,
  getCurrentSnapshot,
  closeModal,
}: {
  modal: OpenModal;
  account: ReadyAccount;
  snapshotRevision: number;
  onSnapshot(snapshot: AppSnapshot): boolean;
  getCurrentSnapshot(): AppSnapshot | null;
  closeModal: UtilityState["closeModal"];
}) {
  if (modal.descriptor.kind === "friend-request") {
    const targetAccountId = modal.descriptor.target.accountId;
    const displayName =
      account.accountId === targetAccountId
        ? (account.profile?.displayName ?? null)
        : null;
    return (
      <FriendRequestModal
        key={modal.sessionId}
        sessionId={modal.sessionId}
        accountId={targetAccountId}
        displayName={displayName}
        initialCode={readFriendRequestPrefill(targetAccountId)}
        origin={modal.descriptor.origin}
        onSnapshot={onSnapshot}
        onClose={() => {
          clearFriendRequestPrefill(targetAccountId);
          closeModal(modal.sessionId, "user");
        }}
        onInvalidTarget={() => {
          clearFriendRequestPrefill(targetAccountId);
          closeModal(modal.sessionId, "invalid-target-or-system");
        }}
      />
    );
  }

  if (modal.descriptor.kind === "friend-code-qr") {
    const friendInvite =
      account.accountId === modal.descriptor.target.accountId
        ? account.friendInvite
        : null;
    return friendInvite === null ? (
      <CloseInvalidModal sessionId={modal.sessionId} />
    ) : (
      <FriendInviteQrDialog
        key={modal.sessionId}
        friendInvite={friendInvite}
        origin={modal.descriptor.origin}
        onClose={() => void closeModal(modal.sessionId, "user")}
      />
    );
  }

  if (
    modal.descriptor.kind === "pair-device" ||
    modal.descriptor.kind === "enable-device-admin"
  ) {
    if (account.accountId !== modal.descriptor.target.accountId) {
      return <CloseInvalidModal sessionId={modal.sessionId} />;
    }
    return modal.descriptor.kind === "pair-device" ? (
      <PairDeviceModal
        key={modal.sessionId}
        sessionId={modal.sessionId}
        accountId={account.accountId}
        onSnapshot={onSnapshot}
        onClose={() => void closeModal(modal.sessionId, "user")}
      />
    ) : (
      <AdminEnableModal
        key={modal.sessionId}
        sessionId={modal.sessionId}
        accountId={account.accountId}
        onSnapshot={onSnapshot}
        onClose={() => void closeModal(modal.sessionId, "user")}
      />
    );
  }

  if (modal.descriptor.kind === "clear-conversation") {
    const target = modal.descriptor.target;
    const contact = account.contacts.find(
      (candidate) =>
        candidate.accountId === target.peerAccountId &&
        candidate.state === "accepted",
    );
    if (account.accountId !== target.accountId || contact === undefined) {
      return <CloseInvalidModal sessionId={modal.sessionId} />;
    }
    return (
      <ClearConversationModal
        key={modal.sessionId}
        sessionId={modal.sessionId}
        accountId={target.accountId}
        peerAccountId={target.peerAccountId}
        displayName={contact.profile?.displayName ?? null}
        onClose={() => void closeModal(modal.sessionId, "user")}
      />
    );
  }

  if (modal.descriptor.kind === "block-contact") {
    const target = modal.descriptor.target;
    const contact = account.contacts.find(
      (candidate) => candidate.accountId === target.peerAccountId,
    );
    if (
      account.accountId !== target.accountId ||
      contact === undefined ||
      !contact.canBlock
    ) {
      return <CloseInvalidModal sessionId={modal.sessionId} />;
    }
    return (
      <BlockContactModal
        key={modal.sessionId}
        sessionId={modal.sessionId}
        accountId={target.accountId}
        contact={contact}
        snapshotRevision={snapshotRevision}
        onSnapshot={onSnapshot}
        getCurrentSnapshot={getCurrentSnapshot}
        onClose={() => void closeModal(modal.sessionId, "user")}
      />
    );
  }

  if (modal.descriptor.kind === "person-profile") {
    const target = modal.descriptor.target;
    if (account.accountId !== target.accountId) {
      return <CloseInvalidModal sessionId={modal.sessionId} />;
    }
    return (
      <PersonProfileModal
        key={modal.sessionId}
        accountId={target.accountId}
        peerAccountId={target.peerAccountId}
        contact={
          account.contacts.find((candidate) => candidate.accountId === target.peerAccountId) ??
          null
        }
        onClose={() => void closeModal(modal.sessionId, "user")}
      />
    );
  }

  if (modal.descriptor.kind === "delete-canvas") {
    const target = modal.descriptor.target;
    if (account.accountId !== target.accountId) {
      return <CloseInvalidModal sessionId={modal.sessionId} />;
    }
    return (
      <DeleteCanvasModal
        key={modal.sessionId}
        sessionId={modal.sessionId}
        accountId={target.accountId}
        canvasId={target.canvasId}
        onClose={() => void closeModal(modal.sessionId, "user")}
        onInvalidTarget={() =>
          void closeModal(modal.sessionId, "invalid-target-or-system")
        }
      />
    );
  }

  if (
    modal.descriptor.kind === "canvas-create" ||
    modal.descriptor.kind === "canvas-rename"
  ) {
    if (account.accountId !== modal.descriptor.target.accountId) {
      return <CloseInvalidModal sessionId={modal.sessionId} />;
    }
    return (
      <CanvasModalHost
        key={modal.sessionId}
        sessionId={modal.sessionId}
        descriptor={modal.descriptor}
        onClose={() => void closeModal(modal.sessionId, "user")}
        onInvalidTarget={() =>
          void closeModal(modal.sessionId, "invalid-target-or-system")
        }
      />
    );
  }

  if (modal.descriptor.kind === "dock-folder-rename") {
    if (account.accountId !== modal.descriptor.target.accountId) {
      return <CloseInvalidModal sessionId={modal.sessionId} />;
    }
    return (
      <DockFolderModalHost
        key={modal.sessionId}
        sessionId={modal.sessionId}
        descriptor={modal.descriptor}
        onClose={() => void closeModal(modal.sessionId, "user")}
        onInvalidTarget={() =>
          void closeModal(modal.sessionId, "invalid-target-or-system")
        }
      />
    );
  }

  if (modal.descriptor.kind === "profile-edit") {
    return (
      <ProfileModal
        key={modal.sessionId}
        sessionId={modal.sessionId}
        targetAccountId={modal.descriptor.target.accountId}
        account={account}
        snapshotRevision={snapshotRevision}
        onSnapshot={onSnapshot}
        onClose={() => void closeModal(modal.sessionId, "user")}
      />
    );
  }

  return <CloseInvalidModal sessionId={modal.sessionId} />;
}

function CloseInvalidModal({ sessionId }: { sessionId: number }) {
  const closeModal = useUtilityStore((state) => state.closeModal);
  useEffect(() => {
    closeModal(sessionId, "invalid-target-or-system");
  }, [closeModal, sessionId]);
  return null;
}

function ProfileModal({
  sessionId,
  targetAccountId,
  account: readyAccount,
  snapshotRevision,
  onSnapshot,
  onClose,
}: {
  sessionId: number;
  targetAccountId: string;
  account: ReadyAccount;
  snapshotRevision: number;
  onSnapshot(snapshot: AppSnapshot): void;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const closeModal = useUtilityStore((state) => state.closeModal);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<{
    message: string;
    code: string;
  } | null>(null);
  const account =
    readyAccount.accountId === targetAccountId ? readyAccount : null;

  useEffect(() => {
    if (account === null) {
      closeModal(sessionId, "invalid-target-or-system");
    }
  }, [account, closeModal, sessionId]);

  if (account === null) return null;
  const currentAccount = account;

  async function saveProfile(
    displayName: string,
    about: string,
    status: string,
    banner: string | null,
  ) {
    if (busy) return;
    const operation = beginModalAsyncOperation(sessionId);
    if (operation === null) return;
    setBusy(true);
    setError(null);
    try {
      onSnapshot(
        await updateProfile(
          displayName,
          about,
          status,
          { kind: "keep" },
          profileBannerChange(currentAccount.profile?.banner, banner),
        ),
      );
      operation.complete();
    } catch (cause) {
      const code = commandErrorCode(cause);
      const classification = classifyFeedback("profile-save", code);
      if (classification.code === "profile_refresh_pending") {
        feedbackStore.getState().publish(
          {
            owner: {
              accountId: currentAccount.accountId,
              surface: "profile",
              targetId: currentAccount.accountId,
              generation: currentAccount.profile?.revision ?? 0,
            },
            placement: classification.placement,
            tone: classification.tone,
            message: "profile-refresh-pending",
            code: classification.code,
            retry: {
              kind: "refresh-snapshot",
              target: {
                accountId: currentAccount.accountId,
                generation: snapshotRevision,
              },
            },
            policy: {
              durability: "persistent",
              dismissal: "explicit-or-canonical-resolution",
            },
          },
          messages.feedback.profileRefreshPending,
        );
        operation.complete();
      } else {
        setError({
          message:
            code === "profile_invalid"
              ? messages.profile.invalid
              : messages.profile.saveFailed(code),
          code: classification.code,
        });
      }
    } finally {
      operation.release();
      setBusy(false);
    }
  }

  /**
   * Saves the photo at once, with the saved profile's text, as Settings does
   * (`SettingsProfileSection`): a half-typed draft is never published by a photo change.
   */
  async function changePhoto(change: ProfilePhotoChange): Promise<ProfilePhotoOutcome> {
    if (busy) return { ok: false, message: messages.photos.profileBusy };
    const saved = currentAccount.profile;
    const plan = planProfilePhotoSave(
      saved,
      analyzeProfileDraft(saved?.displayName ?? "", saved?.about ?? "", saved?.status ?? ""),
    );
    if (plan.kind === "refuse") return { ok: false, message: messages.onboarding.error(plan.code) };
    setBusy(true);
    try {
      const { displayName, about, status } = plan.text;
      onSnapshot(await updateProfile(displayName, about, status, avatarChangeOf(change)));
      return { ok: true };
    } catch (cause) {
      const code = commandErrorCode(cause);
      return code === "profile_refresh_pending"
        ? { ok: true }
        : { ok: false, message: messages.photos.saveError(code) };
    } finally {
      setBusy(false);
    }
  }

  return (
    <ProfileDialog
      accountId={currentAccount.accountId}
      profile={currentAccount.profile}
      busy={busy}
      error={error?.message ?? null}
      errorCode={error?.code ?? null}
      onClose={() => {
        if (!busy) onClose();
      }}
      onSubmit={saveProfile}
      onChangePhoto={changePhoto}
    />
  );
}
