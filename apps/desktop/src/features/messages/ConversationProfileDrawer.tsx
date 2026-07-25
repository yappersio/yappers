import { Ban, Eraser } from "lucide-react";
import { BusyIcon, CloseIcon } from "../../shared/ui/icons/HubIcons";
import { useEffect, useState } from "react";
import { useNavigate } from "react-router";

import {
  blockContact,
  commandErrorCode,
  type AppSnapshot,
  type ContactSnapshot,
} from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import {
  productLocationState,
  productRoutePaths,
} from "../../app/router/routeDescriptors";
import { shortId } from "../../shared/format/shortId";
import {
  HubButton,
  HubIconButton,
} from "../../shared/ui/primitive/HubButton";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { useUtilityStore } from "../../state/utility/utilityStore";
import {
  blockSnapshotMatchesTarget,
  projectConversationProfile,
} from "./messageControlsModel";

export function ConversationProfileDrawer({
  accountId,
  contact,
  target,
  sessionId,
  onSnapshot,
  onClose,
}: {
  accountId: string;
  contact: ContactSnapshot | null;
  target: { accountId: string; peerAccountId: string };
  sessionId: number;
  onSnapshot(snapshot: AppSnapshot): void;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const navigate = useNavigate();
  const openModal = useUtilityStore((state) => state.openModal);
  const [blocking, setBlocking] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const valid =
    contact !== null &&
    contact.state === "accepted" &&
    accountId === target.accountId &&
    contact.accountId === target.peerAccountId;

  useEffect(() => {
    if (!valid) onClose();
  }, [onClose, valid]);

  if (!valid || contact === null) {
    return (
      <aside
        className="conversation-profile-drawer conversation-profile-unavailable"
        aria-labelledby="conversation-profile-title"
      >
        <header className="conversation-profile-header">
          <h2 id="conversation-profile-title">
            {messages.messages.profileUnavailable}
          </h2>
          <HubIconButton
            type="button"
            size="compact"
            label={messages.common.close}
            onClick={onClose}
            autoFocus
          >
            <CloseIcon aria-hidden="true" size={18} />
          </HubIconButton>
        </header>
      </aside>
    );
  }

  const currentContact = contact;
  const profile = projectConversationProfile(currentContact);
  const name = profile.displayName ?? shortId(profile.accountId);

  async function block() {
    if (blocking || !currentContact.canBlock) return;
    setBlocking(true);
    setErrorCode(null);
    try {
      const snapshot = await blockContact(currentContact.accountId);
      if (
        !blockSnapshotMatchesTarget(
          snapshot,
          accountId,
          currentContact.accountId,
        )
      ) {
        setErrorCode("message_control_target_mismatch");
        return;
      }
      onSnapshot(snapshot);
      onClose();
      void navigate(productRoutePaths.people, {
        replace: true,
        state: productLocationState(accountId),
      });
    } catch (error) {
      setErrorCode(commandErrorCode(error));
    } finally {
      setBlocking(false);
    }
  }

  return (
    <aside
      className="conversation-profile-drawer"
      aria-labelledby="conversation-profile-title"
      data-profile-account-id={profile.accountId}
      data-request-generation={sessionId}
    >
      <header className="conversation-profile-header">
        <HubIconButton
          type="button"
          size="compact"
          label={messages.common.close}
          onClick={onClose}
          autoFocus
        >
          <CloseIcon aria-hidden="true" size={18} />
        </HubIconButton>
      </header>
      <div className="conversation-profile-body">
        <div className="conversation-profile-identity">
          <HubAvatar
            label={name}
            fallback={name}
            size="large"
            aria-hidden="true"
            data-avatar-source={
              currentContact.profile?.hasAvatar ? "profile-present" : "initial"
            }
          />
          <div>
            <h2 id="conversation-profile-title">{name}</h2>
            {profile.status && <p>{profile.status}</p>}
          </div>
        </div>
        <dl className="conversation-profile-fields">
          <ProfileField
            label={messages.messages.profileAbout}
            value={profile.about}
          />
          <ProfileField
            label={messages.messages.profileAccountId}
            value={profile.accountId}
            code
          />
          <ProfileField
            label={messages.messages.profileRelationship}
            value={messages.people.contactState(profile.relationship)}
          />
        </dl>
        <section className="conversation-local-controls">
          <h3>{messages.messages.localControls}</h3>
          <p>{messages.messages.localControlsDetail}</p>
          <HubButton
            type="button"
            data-focus-origin="conversation-clear-trigger"
            onClick={() =>
              void openModal({
                kind: "clear-conversation",
                target: {
                  accountId,
                  peerAccountId: profile.accountId,
                },
                origin: "conversation-clear-trigger",
              })
            }
          >
            <Eraser aria-hidden="true" size={17} />
            {messages.messages.clearThisDevice}
          </HubButton>
          {currentContact.canBlock && (
            <HubButton
              type="button"
              variant="danger"
              busy={blocking}
              onClick={() => void block()}
            >
              {blocking ? (
                <BusyIcon
                  className="button-spinner"
                  aria-hidden="true"
                  size={17}
                />
              ) : (
                <Ban aria-hidden="true" size={17} />
              )}
              {messages.messages.blockPerson}
            </HubButton>
          )}
          {errorCode !== null && (
            <p className="form-error" role="alert">
              {messages.messages.controlFailed(errorCode)}
            </p>
          )}
        </section>
      </div>
    </aside>
  );
}

function ProfileField({
  label,
  value,
  code = false,
}: {
  label: string;
  value: string | null;
  code?: boolean;
}) {
  const { messages } = useI18n();
  return (
    <div>
      <dt>{label}</dt>
      <dd>
        {value === null || value.length === 0
          ? messages.messages.profileNotProvided
          : code
            ? <code>{value}</code>
            : value}
      </dd>
    </div>
  );
}
