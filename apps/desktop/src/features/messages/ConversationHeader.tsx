import { usePersonPresenceLookup } from "../../shared/presence/contactPresenceStore";
import { activityText } from "../../shared/presence/presenceActivity";
import { BotBadge } from "../people/BotBadge";
import { Bell, BellOff, Hand, Images, MoreHorizontal, Pin } from "lucide-react";
import type { Ref } from "react";
import { MobileChatHeader } from "../../mobile/MobileChatHeader";
import { MobileConversationActions } from "../../mobile/MobileConversationActions";

import type { ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { friendName } from "../people/personName";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubMenu, type HubMenuEntry } from "../../shared/ui/primitive/HubMenu";
import { useCamera } from "../calls/cameraHooks";
import { DmCallButton } from "./calls/DmCallButton";
import { toast } from "../../shared/ui/overlay/toast";
import { useDmPoke } from "./useDmPoke";
import { pokeCooldownSeconds, pokeReasonMessage } from "./pokeModel";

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
  const activity = shown.presence?.state === "online" && !shown.presence.hidden
    ? shown.presence.activity ?? null
    : null;
  const avatarPresence = activity === null ? shown.dot : null;
  const status = activity === null ? shown.label : activityText(activity, messages.presence.activity);
  const poke = useDmPoke(accountId, contact.accountId);
  const pokeText = messages.messages.pokes;
  const cooldownSeconds = pokeCooldownSeconds(poke.cooldownMs);
  const pokeReason = pokeReasonMessage(pokeText, poke.gate, name, poke.cooldownMs);
  const sendPoke = async () => {
    const outcome = await poke.send();
    if (outcome === "written") return;
    const title = outcome === "no_live_connection" ? pokeText.unreachable
      : outcome === "peer_does_not_accept" ? pokeText.peerOff(name)
      : outcome === "self_off" ? pokeText.selfOff : pokeText.unavailable;
    toast.show({ tone: "danger", title });
  };
  const pokeItem: HubMenuEntry = {
    id: "poke",
    label:
      cooldownSeconds > 0 ? pokeText.wait(cooldownSeconds) : pokeText.action,
    icon: <Hand size={16} aria-hidden="true" />,
    description: pokeReason ?? undefined,
    disabled: !poke.gate.allowed,
    onSelect: () => void sendPoke(),
  };
  const muteItem: HubMenuEntry = {
    id: "poke-mute",
    label: poke.muted ? pokeText.unmute : pokeText.mute,
    icon: poke.muted ? (
      <Bell size={16} aria-hidden="true" />
    ) : (
      <BellOff size={16} aria-hidden="true" />
    ),
    onSelect: () => void poke.toggleMute(),
  };
  const pokeActions = !poke.gate.allowed && poke.gate.reason === "self_off"
    ? [muteItem]
    : [pokeItem, muteItem];
  const bot = contact.profile?.automated === true;
  const ai = contact.profile?.aiOperated === true;

  const callButtons = [false, ...(cameraAvailable ? [true] : [])].map((video) => (
    <span key={String(video)} data-scope="channel-header" data-part="tool"
      className="hub-has-scope hub-scope-channel-header hub-has-part hub-part-tool"
    >
      <DmCallButton peerAccountId={contact.accountId} name={name} video={video} />
    </span>
  ));
  return (
    <>
    <MobileChatHeader name={name} badge={bot ? <BotBadge ai={ai} /> : null} subtitle={status} label={text.openProfile(name)}
      avatar={<HubAvatar seed={contact.accountId} name={name} presence={avatarPresence}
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
        <HubAvatar seed={contact.accountId} name={name} presence={avatarPresence} size="lg" standalone={false} />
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
          {bot && <BotBadge ai={ai} />}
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
          ...(!poke.gate.allowed && poke.gate.reason === "self_off" ? [] : [
            { id: "poke", label: pokeItem.label, icon: <Hand size={20} />,
              disabled: pokeItem.disabled, run: () => void sendPoke() },
          ]),
          { id: "poke-mute", label: muteItem.label,
            icon: poke.muted ? <Bell size={20} /> : <BellOff size={20} />,
            run: () => void poke.toggleMute() },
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
        <HubMenu
          label={pokeText.menu(name)}
          items={pokeActions}
          trigger={{
            kind: "icon",
            icon: <MoreHorizontal size={18} aria-hidden="true" />,
            size: "md",
          }}
        />
      </div>
      )}
    </div>
    </>
  );
}
