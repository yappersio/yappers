import { usePersonPresenceLookup } from "../../shared/presence/contactPresenceStore";
import { BotBadge } from "../people/BotBadge";
import { Images, Pin } from "lucide-react";
import type { Ref } from "react";
import { MobileChatHeader } from "../../mobile/MobileChatHeader";
import { MobileConversationActions } from "../../mobile/MobileConversationActions";

import type { ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { friendName } from "../people/personName";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { useCamera } from "../calls/cameraHooks";
import { DmCallButton } from "./calls/DmCallButton";

/** Conversation identity and actions; the hidden heading receives keyboard navigation focus. */
export function ConversationHeader({
  accountId,
  contact,
  sharedOpen,
  pinsOpen = false,
  onShowProfile,
  onToggleShared,
  onTogglePins = () => undefined,
  headingRef,
}: {
  accountId: string;
  contact: ContactSnapshot;
  sharedOpen: boolean;
  pinsOpen?: boolean;
  onShowProfile(trigger: HTMLElement): void;
  onToggleShared(): void;
  onTogglePins?(): void;
  headingRef: Ref<HTMLHeadingElement>;
}) {
  const cameraAvailable = useCamera().available;
  const { messages } = useI18n();
  const text = messages.messages;
  const name = friendName(contact, messages);
  const presenceOf = usePersonPresenceLookup(accountId);
  const shown = presenceOf(contact.accountId, contact.profile?.status ?? null);
  const status = shown.label;
  const bot = contact.profile?.automated === true;

  const callButtons = [false, ...(cameraAvailable ? [true] : [])].map((video) => (
    <span key={String(video)} data-scope="channel-header" data-part="tool"
      className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-tool"
    >
      <DmCallButton peerAccountId={contact.accountId} name={name} video={video} />
    </span>
  ));
  return (
    <>
    <MobileChatHeader name={name} badge={bot ? <BotBadge /> : null} subtitle={status} label={text.openProfile(name)}
      avatar={<HubAvatar seed={contact.accountId} name={name} presence={shown.dot}
        size="md" standalone={false} />} onOpen={onShowProfile} calls={callButtons} />
    <div data-scope="messages-header" data-part="root" data-view="classic"
      className="hub-has-scope hub-scope-messages-header hub-has-part hub-part-root"
    >
      <h1
        ref={headingRef}
        id="messages-heading"
        tabIndex={-1}
        data-stage-heading=""
        className="hub-visually-hidden"
      >
        {text.conversationWith(name)}
      </h1>
      <button
        type="button"
        data-scope="messages-header"
        data-part="person"
        aria-label={text.openProfile(name)}
        data-focus-origin="conversation-profile-trigger"
        onClick={(event) => onShowProfile(event.currentTarget)}
        className="hub-has-scope hub-scope-messages-header hub-has-part hub-part-person"
      >
        <HubAvatar seed={contact.accountId} name={name} presence={shown.dot} size="lg" standalone={false} />
        <span data-scope="messages-header" data-part="person-copy"
          className="hub-has-scope hub-scope-messages-header hub-has-part hub-part-person-copy"
        >
          <span
            data-scope="messages-header"
            data-part="title"
            data-type="channel-title"
            data-truncate=""
            data-user-text=""
            className="hub-has-scope hub-scope-messages-header hub-has-part hub-part-title"
          >
            {name}
          </span>
          {bot && <BotBadge />}
          {status !== null && status.length > 0 && (
            <span
              data-scope="messages-header"
              data-part="subtitle"
              data-type="caption"
              data-truncate=""
              dir="auto"
              className="hub-has-scope hub-scope-messages-header hub-has-part hub-part-subtitle"
            >
              {status}
            </span>
          )}
        </span>
      </button>
      {isMobileRuntime() ? (
        <MobileConversationActions actions={[
          { id: "pins", label: text.pinnedOpen, icon: <Pin size={20} />,
            run: () => onTogglePins() },
          { id: "shared", label: messages.sharedContent.title, icon: <Images size={20} />,
            run: () => onToggleShared() },
        ]} />
      ) : (
      <div data-scope="messages-header" data-part="actions"
        className="hub-has-scope hub-scope-messages-header hub-has-part hub-part-actions"
      >
        <span data-scope="channel-header" data-part="tool" data-tool="pins"
          className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-tool"
        >
          <HubIconButton
            size="md"
            label={text.pinnedOpen}
            pressed={pinsOpen}
            icon={<Pin aria-hidden="true" />}
            onClick={onTogglePins}
          />
        </span>
        <span data-scope="channel-header" data-part="tool" data-tool="shared"
          className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-tool"
        >
          <HubIconButton
            size="md"
            label={messages.sharedContent.open}
            pressed={sharedOpen}
            shortcut={{ keys: [messages.shell.keys.ctrl, messages.shell.keys.shift, messages.shell.keys.names.f] }}
            icon={<Images aria-hidden="true" />}
            onClick={onToggleShared}
          />
        </span>
        {callButtons}
      </div>
      )}
    </div>
    </>
  );
}
