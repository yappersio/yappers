import { usePersonPresenceLookup } from "../../shared/presence/contactPresenceStore";
import { Eraser, Images, MoreHorizontal, Paintbrush } from "lucide-react";
import { useRef, type Ref } from "react";
import { MobileHeaderActions } from "../../mobile/MobileHeaderActions";
import { MobileHeaderTool } from "../../mobile/MobileHeaderTool";
import { MobileHeaderPrimary } from "../../mobile/MobileHeaderPrimary";
import "../../mobile/MobileMessages.css";

import type { ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubListRow } from "../../shared/ui/primitive/HubListRow";
import { HubMenu } from "../../shared/ui/primitive/HubMenu";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { useCameraAvailable } from "../screenShare/cameraHooks";
import { DmCallButton } from "./calls/DmCallButton";
import { markConversationClearOpener } from "./ClearConversationModal";

/**
 * A direct conversation's stage header (design-system 10.9): the person --
 * avatar, name and the status text of their profile (never presence) -- as
 * the button that shows their profile in the context column, then the
 * shared-content button (their media, files and links in the context column,
 * test round 1, T23), the call button (a voice call with the person),
 * Appearance, and More (clear this device's copy), sized and dressed as the
 * channel header's tools
 * (`channel-header` / `tool`). The visually hidden heading names the stage
 * and takes focus when the conversation is opened from the keyboard.
 */
export function ConversationHeader({
  accountId,
  contact,
  appearanceOpen,
  sharedOpen,
  onShowProfile,
  onToggleShared,
  onToggleAppearance,
  headingRef,
}: {
  accountId: string;
  contact: ContactSnapshot;
  appearanceOpen: boolean;
  sharedOpen: boolean;
  onShowProfile(trigger: HTMLElement): void;
  onToggleShared(): void;
  onToggleAppearance(trigger: HTMLElement): void;
  headingRef: Ref<HTMLHeadingElement>;
}) {
  const cameraAvailable = useCameraAvailable();
  const { messages } = useI18n();
  const text = messages.messages;
  const openModal = useUtilityStore((state) => state.openModal);
  const moreTool = useRef<HTMLSpanElement>(null);
  const name = contact.profile?.displayName ?? shortId(contact.accountId);
  const presenceOf = usePersonPresenceLookup(accountId);
  const shown = presenceOf(contact.accountId, contact.profile?.status ?? null);
  const status = shown.label;

  const callButtons = [false, ...(cameraAvailable ? [true] : [])].map((video) => (
    <span key={String(video)} data-scope="channel-header" data-part="tool"
      className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-tool"
    >
      <DmCallButton peerAccountId={contact.accountId} name={name} video={video} />
    </span>
  ));
  const clearConversation = (trigger: HTMLElement | null) => {
    markConversationClearOpener(trigger, contact.accountId);
    openModal({
      kind: "clear-conversation",
      target: { accountId, peerAccountId: contact.accountId },
      origin: "conversation-clear-trigger",
    });
  };

  return (
    <>
    <MobileHeaderTool>
      <div className="mobile-dm-call-tools">{callButtons}</div>
    </MobileHeaderTool>
    <MobileHeaderPrimary>
      <button type="button" className="mobile-message-person" aria-label={text.openProfile(name)}
        data-focus-origin="conversation-profile-trigger" onClick={(event) => onShowProfile(event.currentTarget)}>
        <HubAvatar seed={contact.accountId} name={name} presence={shown.dot} size="md" standalone={false} />
        <span className="mobile-message-person-copy">
          <span className="mobile-message-person-name" data-user-text="" dir="auto">{name}</span>
          {status !== null && status.length > 0 && <span className="mobile-message-person-status" dir="auto">{status}</span>}
        </span>
      </button>
    </MobileHeaderPrimary>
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
        <MobileHeaderActions className="mobile-conversation-actions">
          {[
            { id: "shared", label: messages.sharedContent.title, Icon: Images,
              run: () => onToggleShared() },
            { id: "appearance", label: text.appearanceTitle, Icon: Paintbrush,
              run: (trigger: HTMLElement) => onToggleAppearance(trigger) },
            { id: "clear", label: text.clearOnThisDeviceEllipsis, Icon: Eraser,
              run: (trigger: HTMLElement) => clearConversation(trigger) },
          ].map(({ id, label, Icon, run }) => (
            <button key={id} type="button" data-tone={id === "clear" ? "danger" : undefined}
              data-conversation-action={id} onClick={(event) => run(event.currentTarget)}>
              <HubListRow icon={<Icon aria-hidden="true" size={20} />} label={label} />
            </button>
          ))}
        </MobileHeaderActions>
      ) : (
      <div data-scope="messages-header" data-part="actions"
        className="hub-has-scope hub-scope-messages-header hub-has-part hub-part-actions"
      >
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
        <span data-scope="channel-header" data-part="tool"
          className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-tool"
        >
          <HubIconButton
            size="md"
            label={text.appearanceOpenClassic}
            icon={<Paintbrush aria-hidden="true" />}
            pressed={appearanceOpen}
            data-focus-origin="messages-appearance-trigger"
            onClick={(event) => onToggleAppearance(event.currentTarget)}
          />
        </span>
        <span ref={moreTool} data-scope="channel-header" data-part="tool"
          className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-tool"
        >
          <HubMenu
            label={text.conversationActions(name)}
            items={[
              {
                id: "clear-conversation",
                label: text.clearThisDeviceEllipsis,
                tone: "danger",
                icon: <Eraser aria-hidden="true" />,
                onSelect: () => clearConversation(
                  moreTool.current?.querySelector("button") ?? null,
                ),
              },
            ]}
            trigger={{
              kind: "icon",
              size: "default",
              icon: <MoreHorizontal aria-hidden="true" />,
            }}
          />
        </span>
      </div>
      )}
    </div>
    </>
  );
}
