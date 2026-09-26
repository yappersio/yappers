import { Ban, Eraser, X } from "lucide-react";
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
import { userTextLang } from "../../shared/theme/userTextLang";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubCopyField } from "../../shared/ui/primitive/HubCopyField";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { markConversationClearOpener } from "./ClearConversationModal";
import {
  blockSnapshotMatchesTarget,
  projectConversationProfile,
} from "./messageControlsModel";

/**
 * The conversation profile (design-system 10.9): the Messages route's
 * context column content for a direct conversation, and the Utility
 * Layer's profile inspector elsewhere. The person as their profile says
 * (never presence), their account id to copy, the relationship, and this
 * device's local controls: clear this device's copy (type-to-confirm) and
 * block (confirmation, D8). A contact that is no longer accepted shows the
 * unavailable state.
 */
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
  /** Where the profile has its own close control (an overlay inspector); the context column has the shell's. */
  onClose?(): void;
}) {
  const { messages } = useI18n();
  const text = messages.messages;
  const navigate = useNavigate();
  const confirm = useConfirm();
  const openModal = useUtilityStore((state) => state.openModal);
  const valid =
    contact !== null &&
    contact.state === "accepted" &&
    accountId === target.accountId &&
    contact.accountId === target.peerAccountId;

  const close =
    onClose === undefined ? null : (
      <HubIconButton
        label={messages.common.close}
        size="sm"
        icon={<X aria-hidden="true" />}
        onClick={onClose}
      />
    );

  if (!valid || contact === null) {
    return (
      <section
        data-scope="messages-profile"
        data-part="root"
        data-state="unavailable"
        aria-labelledby="conversation-profile-title"
      >
        <header data-scope="messages-profile" data-part="header">
          <h3
            id="conversation-profile-title"
            data-scope="messages-profile"
            data-part="kicker"
            data-type="panel-title"
          >
            {text.profileUnavailable}
          </h3>
          {close}
        </header>
        <HubEmptyState
          kind="no-friends"
          size="panel"
          description={text.profileUnavailableDetail}
        />
      </section>
    );
  }

  const current = contact;
  const profile = projectConversationProfile(current);
  const name = profile.displayName ?? shortId(profile.accountId);

  async function block() {
    const answer = await confirm<AppSnapshot>({
      title: text.blockTitle(name),
      description: text.blockDetail,
      confirmLabel: text.blockPerson,
      tone: "danger",
      target: {
        key: `block:${current.accountId}`,
        isCurrent: () => liveContact(accountId, current.accountId)?.canBlock === true,
      },
      action: async () => {
        try {
          const snapshot = await blockContact(current.accountId);
          if (!blockSnapshotMatchesTarget(snapshot, accountId, current.accountId)) {
            return {
              ok: false,
              message: text.controlFailed("message_control_target_mismatch"),
            };
          }
          return { ok: true, value: snapshot };
        } catch (error) {
          return { ok: false, message: text.controlFailed(commandErrorCode(error)) };
        }
      },
    });
    if (answer.status !== "confirmed" || answer.value === undefined) return;
    onSnapshot(answer.value);
    onClose?.();
    void navigate(productRoutePaths.people, {
      replace: true,
      state: productLocationState(accountId),
    });
  }

  return (
    <section
      data-scope="messages-profile"
      data-part="root"
      aria-labelledby="conversation-profile-title"
      data-profile-account-id={profile.accountId}
      data-request-generation={sessionId}
    >
      <header data-scope="messages-profile" data-part="header">
        <span data-scope="messages-profile" data-part="kicker" data-type="panel-title" aria-hidden="true">
          {text.profileEyebrow}
        </span>
        {close}
      </header>
      <div data-scope="messages-profile" data-part="identity">
        <HubAvatar seed={profile.accountId} name={name} size="2xl" standalone={false} />
        <h3
          id="conversation-profile-title"
          data-scope="messages-profile"
          data-part="name"
          data-type="space-title"
          lang={userTextLang(name)}
        >
          {name}
        </h3>
        {profile.status !== null && profile.status.length > 0 && (
          <p data-scope="messages-profile" data-part="status" data-type="caption" dir="auto">
            {profile.status}
          </p>
        )}
      </div>
      <dl data-scope="messages-profile" data-part="fields">
        <div data-scope="messages-profile" data-part="field">
          <dt data-type="section-label">{text.profileAbout}</dt>
          <dd data-type="body" dir="auto" data-empty={profile.about === null || profile.about.length === 0 ? "" : undefined}>
            {profile.about === null || profile.about.length === 0
              ? text.profileNotProvided
              : profile.about}
          </dd>
        </div>
        <div data-scope="messages-profile" data-part="field">
          <dt data-type="section-label">{text.profileRelationship}</dt>
          <dd data-type="body">{messages.people.contactState(profile.relationship)}</dd>
        </div>
        <div data-scope="messages-profile" data-part="field" data-field="account">
          <dt data-type="section-label">{text.profileAccountId}</dt>
          <dd>
            <HubCopyField
              value={profile.accountId}
              label={text.profileAccountId}
              copyLabel={messages.ui.copyField.copy}
              copiedLabel={messages.ui.copyField.copied}
              failedLabel={messages.ui.copyField.failed}
              format="middle"
            />
          </dd>
        </div>
      </dl>
      <section
        data-scope="messages-profile"
        data-part="local"
        aria-labelledby="conversation-profile-local"
      >
        <h4
          id="conversation-profile-local"
          data-scope="messages-profile"
          data-part="local-title"
          data-type="section-label"
        >
          {text.localControls}
        </h4>
        <p data-scope="messages-profile" data-part="local-detail" data-type="caption">
          {text.localControlsDetail}
        </p>
        <HubButton
          type="button"
          variant="secondary"
          size="sm"
          icon={<Eraser aria-hidden="true" />}
          data-focus-origin="conversation-clear-trigger"
          onClick={(event) => {
            markConversationClearOpener(event.currentTarget, profile.accountId);
            void openModal({
              kind: "clear-conversation",
              target: { accountId, peerAccountId: profile.accountId },
              origin: "conversation-clear-trigger",
            });
          }}
        >
          {text.clearThisDeviceEllipsis}
        </HubButton>
        {current.canBlock && (
          <HubButton
            type="button"
            variant="quiet"
            size="sm"
            icon={<Ban aria-hidden="true" />}
            data-tone="danger"
            onClick={() => void block()}
          >
            {text.blockEllipsis}
          </HubButton>
        )}
      </section>
    </section>
  );
}

/** The person as the latest canonical snapshot has them (a confirmation's stale guard). */
function liveContact(accountId: string, peerAccountId: string): ContactSnapshot | null {
  const load = canonicalStore.getState().loadState;
  if (load.kind !== "ready") return null;
  const account = load.snapshot.account;
  if (account.state !== "ready" || account.accountId !== accountId) return null;
  return (
    account.contacts.find(
      (contact) => contact.accountId === peerAccountId && contact.state === "accepted",
    ) ?? null
  );
}
