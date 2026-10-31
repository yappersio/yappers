import { useActiveCallOwner } from "../calls/useCallMedia";
import { CameraIconButton } from "../calls/CameraViews";
import { CallStripPortal } from "../calls/CallStripPortal";
import {
  AudioLines,
  HeadphoneOff,
  Headphones,
  Mic,
  MicOff,
  PhoneOff,
  SignalHigh,
  TriangleAlert,
  Waypoints,
} from "lucide-react";
import { useEffect, useMemo, useState, type ReactNode } from "react";
import { useNavigate } from "react-router";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import {
  scopedVoiceTryAnotherRoute,
  type ScopedVoiceCallNotice,
  type ScopedVoiceChannel,
  type ScopedVoiceParticipant,
  type ScopedVoiceState,
} from "../../bridge/scopedVoiceBridge";
import { buildSpaceChannelRoute, productLocationState } from "../../app/router/routeDescriptors";
import { SHORTCUT_TABLE, shortcutKeyNames } from "../../app/shell/shortcuts";
import { useI18n } from "../../i18n/I18nProvider";
import {
  HubButton,
  HubIconButton,
  type HubButtonShortcut,
} from "../../shared/ui/primitive/HubButton";
import { getThemePack } from "../../shared/theme/packRegistry";
import { HubKbd } from "../../shared/ui/primitive/HubKbd";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import {
  ScreenSharePanelSection,
  ShareScreenIconButton,
} from "../calls/ScreenSharePanelSection";
import { useShareScreenAvailable } from "../screenShare/useScreenShare";

import { ScopedVoiceSettingsPopover } from "./ScopedVoiceSettings";
import { VoiceClock } from "./ScopedVoiceStage";
import { useVoicePresence, voiceLinkSignature } from "./voicePresenceStore";
import { useVoiceExperience } from "./ScopedVoiceTile";
import { fetchScopedSpaceChannels } from "./scopedSpaceQueries";
import { scopedChannelsKey, scopedVoiceParticipantsKey } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "./scopedSpaceQueryStore";
import { scopedAuthor } from "./scopedTimelineAdapter";
import {
  leaveScopedVoiceChannel,
  retryScopedVoiceMedia,
  toggleScopedVoiceFlag,
} from "./scopedVoiceActions";
import { scopedVoiceBindingLabel } from "./scopedVoiceKeyBinding";
import type { ScopedVoiceGlobalShortcutStatus } from "./scopedVoicePushToTalk";
import {
  scopedVoiceStore,
  useScopedVoiceStore,
  type ScopedVoiceCommand,
} from "./scopedVoiceStore";
import {
  voiceFirstName,
  voiceJoinOrder,
  voiceTilePath,
  type VoicePeerLink,
} from "./voiceStageModel";
import { useScopedNaming } from "./useScopedNaming";
import { openAppSettings, refusalNeedsSettings } from "../../shared/platform/appSettings";

const NO_PARTICIPANTS: readonly ScopedVoiceParticipant[] = [];
/** A large call's "Reconnecting audio..." shows only once the gap outlasts this. */
const RECONNECTING_SHOWN_AFTER_MS = 1_000;

type VoiceText = ReturnType<typeof useI18n>["messages"]["voice"];

/**
 * The shell's Ctrl+Shift+M and Ctrl+Shift+D (P2A's registry runs them): the
 * localized key names shown in tooltips and key caps, and the ARIA form
 * ("Control+Shift+M") for `aria-keyshortcuts`.
 */
export function voiceShortcut(id: "mute" | "deafen", text: VoiceText): HubButtonShortcut {
  const keys = SHORTCUT_TABLE[id].display?.[0];
  if (keys === undefined) return { keys: [] };
  const aria = [
    ...(keys.ctrl === true ? ["Control"] : []),
    ...(keys.alt === true ? ["Alt"] : []),
    ...(keys.shift === true ? ["Shift"] : []),
    keys.key.toUpperCase(),
  ].join("+");
  return {
    keys: shortcutKeyNames(keys, {
      ctrl: text.modifierCtrl,
      alt: text.modifierAlt,
      shift: text.modifierShift,
      keys: { m: "M", d: "D" },
    }),
    ariaKeyShortcuts: aria,
  };
}

/** `notice` as the panel shows it: a reconnect only after [`RECONNECTING_SHOWN_AFTER_MS`]. */
function useShownCallNotice(notice: ScopedVoiceCallNotice | null): ScopedVoiceCallNotice | null {
  const reconnecting = notice === "reconnecting";
  // One token per reconnect, so a later one waits its own second again.
  const reconnect = useMemo(() => (reconnecting ? {} : null), [reconnecting]);
  const [shown, setShown] = useState<object | null>(null);
  useEffect(() => {
    if (reconnect === null) return;
    const timer = setTimeout(() => setShown(reconnect), RECONNECTING_SHOWN_AFTER_MS);
    return () => clearTimeout(timer);
  }, [reconnect]);
  return reconnect !== null && shown !== reconnect ? null : notice;
}

/** How this device's voice links in its channel stand, as the panel shows them. */
export interface VoicePanelLinks {
  direct: number;
  relayed: number;
  /** The slowest measured round trip of the call's links, from presence. */
  slowestRttMs: number | null;
  /** The first relayed participant, named, with its round trip when measured. */
  relayedPeer: { name: string; rttMs: number | null } | null;
}

function panelLinks(
  participants: readonly ScopedVoiceParticipant[],
  links: ReadonlyMap<string, VoicePeerLink>,
  nameOf: (accountId: string) => string,
): VoicePanelLinks {
  let direct = 0;
  let relayed = 0;
  let slowestRttMs: number | null = null;
  let relayedPeer: VoicePanelLinks["relayedPeer"] = null;
  for (const participant of voiceJoinOrder(participants)) {
    const path = voiceTilePath(participant);
    if (path !== "direct" && path !== "relayed") continue;
    const link = links.get(participant.accountId);
    const rttMs = link !== undefined && link.path === path ? link.rttMs : null;
    if (rttMs !== null && (slowestRttMs === null || rttMs > slowestRttMs)) slowestRttMs = rttMs;
    if (path === "direct") {
      direct += 1;
    } else {
      relayed += 1;
      relayedPeer ??= { name: voiceFirstName(nameOf(participant.accountId)), rttMs };
    }
  }
  return { direct, relayed, slowestRttMs, relayedPeer };
}

/**
 * The voice panel in the nav footer (design-system 9.7, 10.3; the nav drawer on phones) while
 * a voice channel is this device's active call, on every route: reads the voice store, the
 * channel's name from its Space's cached channel list (fetched here when the
 * Space is not the one open), the channel's participants for the relay chip
 * and the link counts, and presence for the round trip (held while joined).
 * Activating the channel line opens the voice stage.
 */
export function ScopedVoicePanelContainer({
  accountId,
  spaces,
}: {
  accountId: string;
  spaces: readonly ScopedSpaceSummary[];
}) {
  const owner = useActiveCallOwner();
  if (owner?.kind !== "scoped" || owner.state.accountId !== accountId) return null;
  const { voice, channel } = owner;
  return (
    <><CallStripPortal />
      <ConnectedVoicePanel accountId={accountId} spaces={spaces} voice={voice} channel={channel} />
    </>
  );
}

function ConnectedVoicePanel({
  accountId,
  spaces,
  voice,
  channel,
}: {
  accountId: string;
  spaces: readonly ScopedSpaceSummary[];
  voice: ScopedVoiceState;
  channel: ScopedVoiceChannel;
}) {
  const pending = useScopedVoiceStore((state) => state.pending);
  const errorCode = useScopedVoiceStore((state) => state.errorCode);
  const shortcut = useScopedVoiceStore((state) => state.shortcut);
  const globalShortcutStatus = useScopedVoiceStore((state) => state.globalShortcutStatus);
  const speaking = useScopedVoiceStore(
    (state) =>
      state.speakers.spaceId === channel.spaceId &&
      state.speakers.channelId === channel.channelId &&
      state.speakers.speakers.length > 0,
  );
  const { messages } = useI18n();
  const navigate = useNavigate();
  const channelsEntry = useScopedSpaceQuery(accountId, scopedChannelsKey(channel.spaceId));
  const participantsEntry = useScopedSpaceQuery(
    accountId,
    scopedVoiceParticipantsKey(channel.spaceId, channel.channelId),
  );
  const channelsMissing = channelsEntry === null;
  const participants =
    participantsEntry?.kind === "voiceParticipants"
      ? participantsEntry.participants
      : NO_PARTICIPANTS;
  const presence = useVoicePresence(
    channel.spaceId,
    channel.channelId,
    true,
    voiceLinkSignature(participants),
  );
  const naming = useScopedNaming(channel.spaceId, participants);
  const links = useMemo(
    () => panelLinks(participants, presence.links, (member) => scopedAuthor(member, naming).name),
    [participants, presence.links, naming],
  );

  useEffect(() => {
    if (!channelsMissing) return;
    void fetchScopedSpaceChannels(scopedSpaceQueryStore, channel.spaceId);
  }, [channel.spaceId, channelsMissing]);

  const channels = channelsEntry?.kind === "channels" ? channelsEntry.channels : [];
  const self = participants.find((participant) => participant.isLocal);
  const channelName = channels.find((item) => item.channelId === channel.channelId)?.name ?? null;
  const openStage = () =>
    void navigate(buildSpaceChannelRoute(channel.spaceId, channel.channelId), {
      state: productLocationState(accountId),
    });
  const shareText = messages.screenShare;
  const canStream = channel.canShare;
  const shareDescription =
    channelName === null ? shareText.goLiveHere : shareText.goLiveIn(channelName);
  // Horizon's dock keeps its keys on one row (the concept's `.vd-ctrls`), Share screen among them,
  // so the channel list keeps its height in a call.
  const experience = useVoiceExperience();
  const shareAvailable = useShareScreenAvailable();
  const dockedShare = getThemePack(experience).voiceSharePlacement === "controls" && shareAvailable;
  return (
    <ScopedVoicePanel
      voice={voice}
      channel={channel}
      channelName={channelName}
      spaceName={spaces.find((space) => space.spaceId === channel.spaceId)?.name ?? null}
      pending={pending}
      errorCode={errorCode}
      pushToTalkKey={scopedVoiceBindingLabel(shortcut.binding, messages.voice)}
      globalShortcutStatus={shortcut.global ? globalShortcutStatus : "inactive"}
      links={links}
      speaking={speaking}
      selfSinceMs={self?.sinceMs ?? null}
      screenShare={
        <ScreenSharePanelSection
          description={shareDescription}
          canShare={pending !== "join" && canStream}
          nameOf={(member) => scopedAuthor(member, naming).name}
          sharerName={(sharer) => scopedAuthor(sharer.accountId, naming).name}
          onOpenStage={openStage}
          shareButton={!dockedShare}
        />
      }
      cameraKey={
        <><CameraIconButton voicePart="panel-camera" mayStream={canStream}
          disabled={pending !== null || !voice.mediaActive} />
        {dockedShare ? (
          <ShareScreenIconButton
            size="md"
            part="panel-share"
            voicePart="panel-share"
            canShare={pending !== "join" && canStream}
            description={shareDescription}
          />
        ) : null}</>
      }
      onOpenStage={openStage}
      onToggleMute={() =>
        void toggleScopedVoiceFlag(scopedVoiceStore, scopedSpaceQueryStore, "mute")
      }
      onToggleDeafen={() =>
        void toggleScopedVoiceFlag(scopedVoiceStore, scopedSpaceQueryStore, "deafen")
      }
      onLeave={(fromFocus) => void leaveFromPanel(fromFocus)}
      onRetryMedia={() => void retryScopedVoiceMedia(scopedVoiceStore)}
      onTryAnotherRoute={() => void scopedVoiceTryAnotherRoute().catch(() => false)}
    />
  );
}

/**
 * Leaves from the panel. The panel goes with the call, so when its Leave had
 * keyboard focus, focus moves to the channel's row in the channel list (8.2
 * D), unless something else took it meanwhile.
 */
async function leaveFromPanel(fromFocus: boolean): Promise<void> {
  const row = fromFocus
    ? document.querySelector<HTMLElement>(
        '[data-scope="voice-channel"][data-part="row"][data-connected="true"]',
      )
    : null;
  await leaveScopedVoiceChannel(scopedVoiceStore, scopedSpaceQueryStore);
  if (row !== null && row.isConnected && document.activeElement === document.body) row.focus();
}

/**
 * The panel itself, presentational so it renders without the store: a card
 * with the state line ("Connecting...", "Voice connected", "Connected
 * without audio" in the panel's live token) and the call's slowest round
 * trip, the channel line ("channel / Space", a button that opens the voice
 * stage) with push to talk's key at its end, the relay chip while any link
 * is relayed, the link counts, and the controls Mute, Deafen
 * (`aria-pressed`), `cameraKey`, Voice settings and Leave. The channel line is the
 * reserved line: a notice (a media error with Try again, a large call's
 * notice, the global shortcut's failure, a refused command) takes its place,
 * in the panel's one alert region, and the panel never grows. In a call on
 * forwarders a line of its own says how many people this device relays it
 * to, or offers Try another route. Under it sits the screen sharing
 * (`screenShare`, T13): Share screen, the live section, or the stream being
 * watched. `cameraKey` carries Camera, and Share screen for a dock that keeps it among its keys.
 */
export function ScopedVoicePanel({
  voice,
  channel,
  channelName,
  spaceName,
  pending,
  errorCode,
  pushToTalkKey,
  globalShortcutStatus,
  links,
  speaking,
  selfSinceMs,
  screenShare,
  cameraKey,
  onOpenStage,
  onToggleMute,
  onToggleDeafen,
  onLeave,
  onRetryMedia,
  onTryAnotherRoute,
}: {
  voice: ScopedVoiceState;
  channel: ScopedVoiceChannel;
  channelName: string | null;
  spaceName: string | null;
  pending: ScopedVoiceCommand | null;
  errorCode: string | null;
  pushToTalkKey: string;
  /** The global push-to-talk shortcut's standing, `inactive` when it is not asked for. */
  globalShortcutStatus: ScopedVoiceGlobalShortcutStatus;
  links: VoicePanelLinks;
  /** Whether anyone speaks in the channel now (the signal bars move only then). */
  speaking: boolean;
  /** This device's own `sinceMs` in the channel, in Unix milliseconds, once the participants loaded. */
  selfSinceMs: number | null;
  /** The screen sharing section (T13), under the link line. */
  screenShare?: ReactNode;
  /** Camera (and a docked Share screen) as keys, between Deafen and Voice settings. */
  cameraKey?: ReactNode;
  onOpenStage(): void;
  onToggleMute(): void;
  onToggleDeafen(): void;
  /** Leaves the channel; `fromFocus` when Leave had keyboard focus. */
  onLeave(fromFocus: boolean): void;
  onRetryMedia(): void;
  /** Takes this device's audio from another forwarder of a large call. */
  onTryAnotherRoute(): void;
}) {
  const { messages } = useI18n();
  const text = messages.voice;
  const busy = pending !== null;
  const state =
    pending === "join" ? "joining" : voice.mediaError !== null ? "no_audio" : "connected";
  const place =
    channelName !== null && spaceName !== null
      ? text.channelInSpace(channelName, spaceName)
      : (channelName ?? spaceName ?? text.panelLabel);
  const callNotice = useShownCallNotice(voice.call.notice);
  const notice =
    errorCode !== null
      ? messages.scopedSpaces.errorMessage(errorCode)
      : voice.mediaError !== null
        ? text.mediaError(voice.mediaError)
        : callNotice !== null
          ? text.callNotice(callNotice)
          : voice.pushToTalk && globalShortcutStatus === "failed"
            ? text.globalShortcutFailed(pushToTalkKey)
            : null;
  const relayed = links.relayedPeer;
  // Night Transit's concept names the relayed peer and says the audio stays encrypted.
  const experience = useVoiceExperience();
  const relayHint =
    experience === "night" && relayed !== null
      ? text.panelRelayHintSealed(relayed.name)
      : text.relayChipHint;

  return (
    <section
      data-scope="voice-panel"
      data-part="root"
      data-state={state}
      aria-label={text.panelLabel}
      className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-root"
    >
      <div data-scope="voice-panel" data-part="top"
        className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-top"
      >
        <span
          data-scope="voice-panel"
          data-part="signal"
          data-speaking={speaking ? "" : undefined}
          aria-hidden="true"
          className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-signal"
        >
          <span data-scope="voice-panel" data-part="bars"
            className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-bars"
          >
            <i />
            <i />
            <i />
          </span>
        </span>
        <div data-scope="voice-panel" data-part="text"
          className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-text"
        >
          <p data-scope="voice-panel" data-part="state" data-state={state} role="status"
            className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-state"
          >
            <AudioLines aria-hidden="true" size={15} />
            {state === "joining"
              ? text.joining
              : state === "no_audio"
                ? text.connectedNoAudio
                : text.connected}
          </p>
          <div
            data-scope="voice-panel"
            data-part="where"
            data-notice={notice !== null ? "" : undefined}
            className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-where"
          >
            <HubTooltip content={place} kind="truncation">
              <button
                type="button"
                data-scope="voice-panel"
                data-part="place"
                aria-label={text.openStage(place)}
                onClick={onOpenStage}
                className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-place"
              >
                <span data-truncate="">
                  {channelName !== null && (
                    <b
                      data-scope="voice-panel"
                      data-part="channel"
                      data-user-text=""
                      className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-channel"
                    >
                      {channelName}
                    </b>
                  )}
                  {channelName !== null && spaceName !== null && (
                    <>
                      <span data-scope="voice-panel" data-part="sep-slash"
                        className={
                          "hub-has-scope " +
                          "hub-scope-voice-panel " +
                          "hub-has-part " +
                          "hub-part-sep-slash"
                        }
                      >
                        {text.placeSeparator}
                      </span>
                      <span data-scope="voice-panel" data-part="sep-dot" aria-hidden="true"
                        className={
                          "hub-has-scope " +
                          "hub-scope-voice-panel " +
                          "hub-has-part " +
                          "hub-part-sep-dot"
                        }
                      >
                        {" \u00b7 "}
                      </span>
                    </>
                  )}
                  {spaceName !== null && (
                    <span data-scope="voice-panel" data-part="space" data-user-text=""
                      className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-space"
                    >
                      {spaceName}
                    </span>
                  )}
                  {channelName === null && spaceName === null && text.panelLabel}
                </span>
              </button>
            </HubTooltip>
            {voice.pushToTalk && (
              <span
                data-scope="voice-panel"
                data-part="ptt"
                data-transmitting={voice.transmitHeld ? "" : undefined}
                className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-ptt"
              >
                <span data-scope="voice-panel" data-part="ptt-label"
                  className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-ptt-label"
                >
                  {voice.transmitHeld ? text.transmitting : text.pttShort}
                </span>
                <HubKbd keys={pushToTalkKey.split(" + ")} />
              </span>
            )}
            <HubTooltip content={notice ?? ""} kind="truncation" disabled={notice === null}>
              <span data-scope="voice-panel" data-part="notice" role="alert"
                className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-notice"
              >
                <span data-truncate="">{notice}</span>
              </span>
            </HubTooltip>
            {voice.mediaError !== null && errorCode === null && (
              <HubButton
                variant="link"
                size="xs"
                data-voice-part="media-retry"
                busy={pending === "devices"}
                disabled={isMobileRuntime() && voice.mediaError === "unsupported"}
                onClick={refusalNeedsSettings(voice.mediaError) ? openAppSettings : onRetryMedia}
              >
                {refusalNeedsSettings(voice.mediaError) ? text.openSettings : text.retryMedia}
              </HubButton>
            )}
          </div>
        </div>
        {links.slowestRttMs !== null && (
          <HubTooltip kind="description" content={text.pingHint}>
            <span
              data-scope="voice-panel"
              data-part="ping"
              role="img"
              tabIndex={0}
              aria-label={text.pingLabel(links.slowestRttMs)}
              className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-ping"
            >
              <SignalHigh aria-hidden="true" size={14} />
              <span aria-hidden="true" data-numeric="">
                {text.rttShort(links.slowestRttMs)}
              </span>
            </span>
          </HubTooltip>
        )}
        {selfSinceMs !== null && (
          <span data-scope="voice-panel" data-part="timer"
            className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-timer"
          >
            <VoiceClock sinceMs={selfSinceMs} label={text.inCallFor} />
          </span>
        )}
        {links.relayed > 0 && (
          <HubTooltip kind="description" content={relayHint}>
            <span
              data-scope="voice-panel"
              data-part="relay-chip"
              role="img"
              tabIndex={0}
              aria-label={text.relayChipLabel(links.relayed)}
              className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-relay-chip"
            >
              <TriangleAlert aria-hidden="true" size={13} />
              <span data-scope="voice-panel" data-part="relay-count" aria-hidden="true"
                className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-relay-count"
              >
                {text.relayChip(links.relayed)}
              </span>
              <span data-scope="voice-panel" data-part="relayed-count" aria-hidden="true"
                className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-relayed-count"
              >
                {text.relayedChip(links.relayed)}
              </span>
              {relayed !== null && (
                <span data-scope="voice-panel" data-part="relay-peer" aria-hidden="true"
                  className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-relay-peer"
                >
                  {text.relayPeer(relayed.name)}
                  {relayed.rttMs !== null && (
                    <span data-scope="voice-panel" data-part="relay-peer-rtt" data-numeric=""
                      className={
                        "hub-has-scope " +
                        "hub-scope-voice-panel " +
                        "hub-has-part " +
                        "hub-part-relay-peer-rtt"
                      }
                    >
                      {text.rttAfterDot(relayed.rttMs)}
                    </span>
                  )}
                </span>
              )}
            </span>
          </HubTooltip>
        )}
      </div>
      <p data-scope="voice-panel" data-part="line"
        className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-line"
      >
        {links.direct + links.relayed > 0 && (
          <span data-scope="voice-panel" data-part="links" data-numeric=""
            className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-links"
          >
            <Waypoints aria-hidden="true" size={13} />
            {text.linkCounts(links.direct, links.relayed)}
          </span>
        )}
        {voice.pushToTalk && (
          <span data-scope="voice-panel" data-part="ptt-line"
            className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-ptt-line"
          >
            {voice.transmitHeld ? text.transmitting : text.pushToTalkHint(pushToTalkKey)}
          </span>
        )}
      </p>
      {voice.call.forwarded && (
        <p data-scope="voice-panel" data-part="call-line"
          className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-call-line"
        >
          {voice.call.relayingFor > 0 ? (
            <span data-truncate="">{text.relayingFor(voice.call.relayingFor)}</span>
          ) : (
            <HubButton
              variant="link"
              size="xs"
              data-voice-part="another-route"
              onClick={onTryAnotherRoute}
            >
              {text.tryAnotherRoute}
            </HubButton>
          )}
        </p>
      )}
      {screenShare}
      <div data-scope="voice-panel" data-part="controls"
        className="hub-has-scope hub-scope-voice-panel hub-has-part hub-part-controls"
      >
        <HubIconButton
          data-voice-part="panel-mute"
          label={text.mute}
          pressed={channel.muted}
          disabled={busy}
          shortcut={voiceShortcut("mute", text)}
          icon={channel.muted ? <MicOff size={18} /> : <Mic size={18} />}
          onClick={onToggleMute}
        />
        <HubIconButton
          data-voice-part="panel-deafen"
          label={text.deafen}
          pressed={channel.deafened}
          disabled={busy}
          shortcut={voiceShortcut("deafen", text)}
          icon={channel.deafened ? <HeadphoneOff size={18} /> : <Headphones size={18} />}
          onClick={onToggleDeafen}
        />
        {cameraKey}
        <ScopedVoiceSettingsPopover part="panel-settings" />
        <HubButton
          variant="danger"
          data-voice-part="panel-leave"
          icon={<PhoneOff size={18} aria-hidden="true" />}
          disabled={busy}
          onClick={(event) => onLeave(event.currentTarget === document.activeElement)}
        >
          {text.leaveShort}
        </HubButton>
      </div>
    </section>
  );
}
