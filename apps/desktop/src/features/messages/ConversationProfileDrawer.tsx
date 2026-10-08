import { usePersonPresenceLookup } from "../../shared/presence/contactPresenceStore";
import { Ban, Eraser, UserMinus } from "lucide-react";
import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import { useNavigate } from "react-router";
import { useState, type ReactNode } from "react";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubDisclosure } from "../../shared/ui/primitive/HubDisclosure";
import "../../mobile/MobilePersonProfile.css";

import { blockContact, type AppSnapshot, type ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import {
  productLocationState,
  productRoutePaths,
} from "../../app/router/routeDescriptors";
import { shortId } from "../../shared/format/shortId";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubCopyField } from "../../shared/ui/primitive/HubCopyField";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { ProfileSummary } from "../profile/ProfileSummary";
import { isContactFriend, removeFriendRequest, runRemoveFriend } from "../people/removeFriend";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { endPersonCallsAfter, personCallLinesNow } from "../calls/callImpact";
import { markConversationClearOpener } from "./ClearConversationModal";
import {
  conversationBlockRequest,
  projectConversationProfile,
} from "./messageControlsModel";

/**
 * The conversation profile (design-system 10.9): the Messages route's
 * context column content for a direct conversation, and the Utility
 * Layer's profile inspector elsewhere. The person as their profile says
 * (never presence), their account id to copy, the relationship, and this
 * device's local controls: clear this device's copy (type-to-confirm) and
 * block (confirmation, D8). A contact that is no longer accepted shows the
 * unavailable state. Remove friend asks first (`removeFriend.ts`) and, like block, leaves for
 * People once confirmed.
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
  const presenceOf = usePersonPresenceLookup(accountId);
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
        icon={<CloseIcon aria-hidden="true" />}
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
        className="hub-has-scope hub-scope-messages-profile hub-has-part hub-part-root"
      >
        <header data-scope="messages-profile" data-part="header"
          className="hub-has-scope hub-scope-messages-profile hub-has-part hub-part-header"
        >
          <h3
            id="conversation-profile-title"
            data-scope="messages-profile"
            data-part="kicker"
            data-type="panel-title"
            className="hub-has-scope hub-scope-messages-profile hub-has-part hub-part-kicker"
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
  const shown = presenceOf(current.accountId, profile.status);

  async function block() {
    const answer = await confirm(
      conversationBlockRequest({
        text,
        name,
        accountId,
        peerAccountId: current.accountId,
        // A call with them, or a stream of theirs the reader watches, ends with the block.
        callLines: personCallLinesNow(messages.calls, name, current.accountId, true),
        isCurrent: () => liveContact(accountId, current.accountId)?.canBlock === true,
        block: () => blockContact(current.accountId),
        endCalls: () => endPersonCallsAfter(current.accountId, true),
      }),
    );
    if (answer.status !== "confirmed" || answer.value === undefined) return;
    onSnapshot(answer.value);
    onClose?.();
    void navigate(productRoutePaths.people, {
      replace: true,
      state: productLocationState(accountId),
    });
  }

  async function removeFriend() {
    const people = messages.people;
    const answer = await confirm(
      removeFriendRequest(
        current.accountId,
        name,
        people,
        () => runRemoveFriend(current.accountId, onSnapshot, people),
        () => isContactFriend(current.accountId),
        personCallLinesNow(messages.calls, name, current.accountId, false),
      ),
    );
    if (answer.status !== "confirmed") return;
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
      className="hub-has-scope hub-scope-messages-profile hub-has-part hub-part-root"
    >
      <header data-scope="messages-profile" data-part="header"
        className="hub-has-scope hub-scope-messages-profile hub-has-part hub-part-header"
      >
        <span data-scope="messages-profile" data-part="kicker" data-type="panel-title" aria-hidden="true"
          className="hub-has-scope hub-scope-messages-profile hub-has-part hub-part-kicker"
        >
          {text.profileEyebrow}
        </span>
        {close}
      </header>
      <ProfileSummary
        scope="messages-profile"
        titleId="conversation-profile-title"
        accountId={profile.accountId}
        name={name}
        presence={shown.dot}
        status={shown.label}
        about={profile.about}
        aboutLabel={text.profileAbout}
        banner={current.profile?.banner}
        fields={
          <>
            <div data-scope="messages-profile" data-part="field"
              className="hub-has-scope hub-scope-messages-profile hub-has-part hub-part-field"
            >
              <dt data-type="section-label">{text.profileRelationship}</dt>
              <dd data-type="body">{messages.people.contactState(profile.relationship)}</dd>
            </div>
            {!isMobileRuntime() && <div data-scope="messages-profile" data-part="field" data-field="account"
              className="hub-has-scope hub-scope-messages-profile hub-has-part hub-part-field"
            >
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
            </div>}
          </>
        }
      />
      <ProfileAdvanced key={profile.accountId} accountId={profile.accountId}>
      <section
        data-scope="messages-profile"
        data-part="local"
        aria-labelledby="conversation-profile-local"
        className="hub-has-scope hub-scope-messages-profile hub-has-part hub-part-local"
      >
        <h4
          id="conversation-profile-local"
          data-scope="messages-profile"
          data-part="local-title"
          data-type="section-label"
          className="hub-has-scope hub-scope-messages-profile hub-has-part hub-part-local-title"
        >
          {text.localControls}
        </h4>
        <p data-scope="messages-profile" data-part="local-detail" data-type="caption"
          className="hub-has-scope hub-scope-messages-profile hub-has-part hub-part-local-detail"
        >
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
        <HubButton
          type="button"
          variant="quiet"
          size="sm"
          icon={<UserMinus aria-hidden="true" />}
          data-tone="danger"
          onClick={() => void removeFriend()}
        >
          {messages.people.removeFriend}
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
      </ProfileAdvanced>
    </section>
  );
}

function ProfileAdvanced({ accountId, children }: { accountId: string; children: ReactNode }) {
  const [open, setOpen] = useState(false);
  const { messages } = useI18n();
  if (!isMobileRuntime()) return <>{children}</>;
  return <HubDisclosure open={open} onOpenChange={setOpen} trigger={messages.messages.profileAdvanced}>
    <HubCopyField value={accountId} label={messages.messages.profileAccountId}
      copyLabel={messages.ui.copyField.copy} copiedLabel={messages.ui.copyField.copied}
      failedLabel={messages.ui.copyField.failed} format="middle" />
    {children}
  </HubDisclosure>;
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
