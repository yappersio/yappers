import { invoke } from "@tauri-apps/api/core";
import {
  Ellipsis,
  Lock,
  MessageSquareText,
  ShieldCheck,
  TriangleAlert,
  UserPlus,
  Volume2,
} from "lucide-react";
import {
  memo,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type RefObject,
} from "react";
import { useNavigate } from "react-router";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import type {
  ScopedVoiceParticipant,
  ScopedVoiceSpeakers,
  ScopedVoiceState,
} from "../../bridge/scopedVoiceBridge";
import { buildSpaceChannelRoute, productLocationState } from "../../app/router/routeDescriptors";
import { StageHeaderSlot } from "../../app/shell/RegionSlots";
import { placeOfSpace } from "../../app/shell/spaceTravel";
import { useI18n } from "../../i18n/I18nProvider";
import { useDecor } from "../../shared/theme/decorSlots";
import { GameIconWithFallback } from "../../shared/ui/icons/game/GameIconWithFallback";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";
import { registerAmbientLoop } from "../../shared/ui/motion/ambientPolicy";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { StreamStage } from "../screenShare/StreamStage";
import { streamers, useLiveKeys } from "../screenShare/streamersStore";
import { useWatchState } from "../screenShare/useScreenShare";
import { watchStageShown } from "../screenShare/watchController";

import { ScopedVoiceSettingsPopover } from "./ScopedVoiceSettings";
import { ScopedVoiceStageBar } from "./ScopedVoiceStageBar";
import { ScopedVoiceStrip } from "./ScopedVoiceStrip";
import { ScopedVoiceListRow, ScopedVoiceTile } from "./ScopedVoiceTile";
import {
  SCOPED_SPACE_LIST_KEY,
  scopedChannelsKey,
  scopedVoiceParticipantsKey,
} from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "./scopedSpaceQueryStore";
import { watchVoiceTile } from "./scopedScreenShareActions";
import { scopedAuthor } from "./scopedTimelineAdapter";
import { useScopedNaming } from "./useScopedNaming";
import { joinScopedVoiceChannel, retryScopedVoiceMedia } from "./scopedVoiceActions";
import { scopedVoiceBindingLabel } from "./scopedVoiceKeyBinding";
import { scopedVoiceSpeaksIn } from "./scopedVoiceModel";
import { fetchScopedVoiceParticipants } from "./scopedVoiceParticipantsQuery";
import {
  SCOPED_VOICE_CALL_FULL_CODES,
  scopedVoiceStore,
  useScopedVoiceStore,
  type ScopedVoiceCommand,
} from "./scopedVoiceStore";
import {
  NO_VOICE_PRESENCE,
  VOICE_STAGE_ROW,
  formatVoiceClock,
  formatVoiceDuration,
  monotonicSince,
  parseVoicePresence,
  voiceChannelLiveSince,
  voiceChannelNumber,
  voiceFirstName,
  voiceOthersOnline,
  voiceParticipantName,
  voiceSlowestRoundTrip,
  voiceStageCounts,
  voiceStageCrowd,
  voiceTiles,
  type VoicePresence,
  type VoiceStageCounts,
  type VoiceTileModel,
} from "./voiceStageModel";
import { openAppSettings, refusalNeedsSettings } from "../../shared/platform/appSettings";

// ---------------------------------------------------------------------------
// This device's presence facts per Space (`scoped_space_presence`,
// backend-dto-contract "Presence"): its measured links to the members and
// who is online. Shared by the stage, the voice session and the voice panel,
// so all show the same round trips from one request. Held only while this
// device is in the channel (links exist only then); asked again when the
// channel's voice links change, and every 15 s (the contract's refresh for a
// live round trip) while the window is visible. One request per Space at a
// time: a change during a request asks once more when it lands; answers are
// kept per Space, so a request for another Space never drops this one's.

/** The contract's refresh period for a shown round-trip time. */
const PRESENCE_REFRESH_MS = 15_000;

const voicePresenceStore = createStore<{ bySpace: Readonly<Record<string, VoicePresence>> }>()(
  () => ({ bySpace: {} }),
);

/** The presence facts held for `spaceId` now (exported for its tests). */
export function voicePresenceOf(spaceId: string): VoicePresence {
  return voicePresenceStore.getState().bySpace[spaceId] ?? NO_VOICE_PRESENCE;
}

const presenceInFlight = new Map<string, { again: boolean }>();
const presenceHolders = new Map<string, number>();
let presenceTimer: ReturnType<typeof setInterval> | null = null;

/** Asks `spaceId`'s presence again (exported for its tests). */
export function refreshVoicePresence(spaceId: string): void {
  const running = presenceInFlight.get(spaceId);
  if (running !== undefined) {
    running.again = true;
    return;
  }
  const flight = { again: false };
  presenceInFlight.set(spaceId, flight);
  void (async () => {
    let presence: VoicePresence = NO_VOICE_PRESENCE;
    try {
      presence = parseVoicePresence(await invoke<unknown>("scoped_space_presence", { spaceId }));
    } catch {
      // No presence (an older backend, a refusal): no round trips, never a guess.
    }
    presenceInFlight.delete(spaceId);
    if (presenceHolders.has(spaceId)) {
      voicePresenceStore.setState((state) => ({
        bySpace: { ...state.bySpace, [spaceId]: presence },
      }));
    }
    if (flight.again && presenceHolders.has(spaceId)) refreshVoicePresence(spaceId);
  })();
}

function refreshHeldPresence(): void {
  if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
  for (const spaceId of presenceHolders.keys()) refreshVoicePresence(spaceId);
}

function onPresenceVisibility(): void {
  if (document.visibilityState === "visible") refreshHeldPresence();
}

/** Holds `spaceId`'s presence until the returned release runs (exported for its tests). */
export function holdVoicePresence(spaceId: string): () => void {
  presenceHolders.set(spaceId, (presenceHolders.get(spaceId) ?? 0) + 1);
  if (presenceTimer === null) {
    presenceTimer = setInterval(refreshHeldPresence, PRESENCE_REFRESH_MS);
    if (typeof document !== "undefined") {
      document.addEventListener("visibilitychange", onPresenceVisibility);
    }
  }
  return () => {
    const count = (presenceHolders.get(spaceId) ?? 1) - 1;
    if (count > 0) {
      presenceHolders.set(spaceId, count);
      return;
    }
    presenceHolders.delete(spaceId);
    voicePresenceStore.setState((state) => {
      const { [spaceId]: _dropped, ...rest } = state.bySpace;
      return { bySpace: rest };
    });
    if (presenceHolders.size === 0 && presenceTimer !== null) {
      clearInterval(presenceTimer);
      presenceTimer = null;
      if (typeof document !== "undefined") {
        document.removeEventListener("visibilitychange", onPresenceVisibility);
      }
    }
  };
}

/** A string that changes whenever a participant's voice link changes, for the presence refresh. */
export function voiceLinkSignature(participants: readonly ScopedVoiceParticipant[]): string {
  return participants
    .map((participant) =>
      participant.link === null
        ? `${participant.accountId}:-`
        : `${participant.accountId}:${participant.link.state}:${
            participant.link.state === "connected" ? participant.link.path : ""
          }`,
    )
    .join(",");
}

/** `spaceId`'s presence facts while `held` (this device is in its voice channel); nothing otherwise. */
export function useVoicePresence(spaceId: string, held: boolean, signature: string): VoicePresence {
  useEffect(() => (held ? holdVoicePresence(spaceId) : undefined), [spaceId, held]);
  useEffect(() => {
    if (held) refreshVoicePresence(spaceId);
  }, [spaceId, held, signature]);
  return useStore(voicePresenceStore, (state) =>
    held ? (state.bySpace[spaceId] ?? NO_VOICE_PRESENCE) : NO_VOICE_PRESENCE,
  );
}

// ---------------------------------------------------------------------------
// Who speaks: each tile and row reads its own flag, so a speaker change
// renders only the parts whose flag changed (the speaking set moves up to
// ten times a second).

/** Whether the device `key` speaks in `channelId` of `spaceId` now. */
export function useVoiceSpeaking(spaceId: string, channelId: string, key: string): boolean {
  return useScopedVoiceStore((state) =>
    scopedVoiceSpeaksIn(state.speakers, spaceId, channelId, key),
  );
}

// ---------------------------------------------------------------------------
// One voice channel as the stage and the voice session show it.

const NO_PARTICIPANTS: readonly ScopedVoiceParticipant[] = [];
const NO_CHANNELS: readonly ScopedChannelSummary[] = [];

/** Whether the channel's participants have loaded, are loading, or failed with nothing to show. */
export type VoiceChannelStatus = "loading" | "ready" | "error";

export interface VoiceOnlineMember {
  accountId: string;
  name: string;
}

export interface VoiceChannelView {
  channel: ScopedChannelSummary | null;
  /** The channel's number among the Space's voice channels ("01"). */
  channelNumber: string | null;
  spaceName: string | null;
  /** The Space's first text channel, which the stage's Chat action opens. */
  chatChannel: ScopedChannelSummary | null;
  /** This device's voice state, `null` until the first read answers. */
  voice: ScopedVoiceState | null;
  /** Whether this device is in this channel. */
  joined: boolean;
  /** Whether a join into this channel is running. */
  joining: boolean;
  pending: ScopedVoiceCommand | null;
  status: VoiceChannelStatus;
  /** The participants read's typed refusal while `status` is `error`. */
  errorCode: string | null;
  /** Why a large call has no room for this device, while it is not in this channel. */
  refusalCode: string | null;
  tiles: VoiceTileModel[];
  counts: VoiceStageCounts;
  /** The slowest measured round trip of this device's links in the call. */
  slowestRttMs: number | null;
  /** The earliest participant's `sinceMs`, in Unix milliseconds. */
  liveSinceMs: number | null;
  /** Members presence reports online who are not in the call. */
  othersOnline: VoiceOnlineMember[];
  selfName: string | null;
}

export function useVoiceChannelView(
  accountId: string,
  spaceId: string,
  channelId: string,
): VoiceChannelView {
  const channelsEntry = useScopedSpaceQuery(accountId, scopedChannelsKey(spaceId));
  const listEntry = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const participantsEntry = useScopedSpaceQuery(
    accountId,
    scopedVoiceParticipantsKey(spaceId, channelId),
  );
  const voice = useScopedVoiceStore((state) => state.voice);
  const pending = useScopedVoiceStore((state) => state.pending);
  const joiningChannelId = useScopedVoiceStore((state) => state.joiningChannelId);
  const commandError = useScopedVoiceStore((state) => state.errorCode);
  const selfName = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? (state.loadState.snapshot.account.profile?.displayName ?? null)
      : null,
  );
  const participantsMissing = participantsEntry === null;
  const live = useLiveKeys(spaceId, channelId);

  // Who is live in the channel (T13): the LIVE badges, asked again at the channel's invalidation.
  useEffect(() => {
    void streamers.fetch(spaceId, channelId);
  }, [spaceId, channelId]);

  useEffect(() => {
    if (!participantsMissing) return;
    // The stage and the session mount together: the first one's request is enough.
    const key = scopedVoiceParticipantsKey(spaceId, channelId);
    if (scopedSpaceQueryStore.getState().entries[key] !== undefined) return;
    void fetchScopedVoiceParticipants(scopedSpaceQueryStore, spaceId, channelId);
  }, [spaceId, channelId, participantsMissing]);

  const loaded = participantsEntry?.kind === "voiceParticipants" ? participantsEntry : null;
  const participants = loaded?.participants ?? NO_PARTICIPANTS;
  const joined = voice?.channel?.spaceId === spaceId && voice.channel.channelId === channelId;
  const speakingKnown = joined && voice.mediaActive;
  const joining = pending === "join" && joiningChannelId === channelId;
  const presence = useVoicePresence(spaceId, joined, voiceLinkSignature(participants));
  const naming = useScopedNaming(spaceId, participants);
  const status: VoiceChannelStatus =
    loaded === null || loaded.status === "loading"
      ? "loading"
      : loaded.status === "error" && participants.length === 0
        ? "error"
        : "ready";

  const tiles = useMemo(
    () =>
      voiceTiles(
        participants,
        speakingKnown,
        (participant) =>
          voiceParticipantName(participant, naming),
        presence.links,
        live,
      ),
    [participants, speakingKnown, naming, presence.links, live],
  );
  const othersOnline = useMemo(
    () =>
      voiceOthersOnline(presence, participants, accountId).map((member) => ({
        accountId: member,
        name: scopedAuthor(member, naming).name,
      })),
    [presence, participants, accountId, naming],
  );

  const channels = channelsEntry?.kind === "channels" ? channelsEntry.channels : NO_CHANNELS;
  const spaceName =
    listEntry?.kind === "spaceList"
      ? (listEntry.spaces.find((space) => space.spaceId === spaceId)?.name ?? null)
      : null;
  const counts = useMemo(() => voiceStageCounts(tiles), [tiles]);
  const liveSinceMs = useEarliestSeen(
    `${spaceId}/${channelId}`,
    voiceChannelLiveSince(participants),
  );

  return useMemo(
    () => ({
      channel: channels.find((candidate) => candidate.channelId === channelId) ?? null,
      channelNumber: voiceChannelNumber(channels, channelId),
      spaceName,
      chatChannel: channels.find((candidate) => candidate.channelType === "text") ?? null,
      voice,
      joined,
      joining,
      pending,
      status,
      errorCode: status === "error" ? (loaded?.errorCode ?? null) : null,
      refusalCode:
        !joined && commandError !== null && SCOPED_VOICE_CALL_FULL_CODES.includes(commandError)
          ? commandError
          : null,
      tiles,
      counts,
      slowestRttMs: voiceSlowestRoundTrip(tiles),
      liveSinceMs,
      othersOnline,
      selfName,
    }),
    [
      channels,
      channelId,
      spaceName,
      voice,
      joined,
      joining,
      pending,
      status,
      loaded,
      commandError,
      tiles,
      counts,
      liveSinceMs,
      othersOnline,
      selfName,
    ],
  );
}

// ---------------------------------------------------------------------------

/** Seconds elapsed since a `performance.now()`-relative start, ticking once a second. */
function useElapsedSeconds(since: number): number {
  const [seconds, setSeconds] = useState(() =>
    Math.max(0, Math.floor((performance.now() - since) / 1000)),
  );
  useEffect(() => {
    const tick = () => setSeconds(Math.max(0, Math.floor((performance.now() - since) / 1000)));
    tick();
    const id = setInterval(tick, 1000);
    return () => clearInterval(id);
  }, [since]);
  return seconds;
}

/**
 * How long the call has been live (design-system 6.40): the digits in the
 * short form ("12:49") and the departure-board form ("00:12:49"), each
 * dialect showing the one its concept prints, aria-hidden; the words for
 * assistive technology, updated once a minute.
 */
export function VoiceClock({
  sinceMs,
  label,
}: {
  sinceMs: number;
  label(minutes: number): string;
}) {
  const since = useMemo(() => monotonicSince(sinceMs), [sinceMs]);
  const seconds = useElapsedSeconds(since);
  const minutes = Math.floor(seconds / 60);
  return (
    <span data-scope="voice-clock" data-part="root"
      className="hub-has-scope hub-scope-voice-clock hub-has-part hub-part-root"
    >
      <span data-scope="voice-clock" data-part="short" data-numeric="" aria-hidden="true"
        className="hub-has-scope hub-scope-voice-clock hub-has-part hub-part-short"
      >
        {formatVoiceDuration(seconds)}
      </span>
      <span data-scope="voice-clock" data-part="long" data-numeric="" aria-hidden="true"
        className="hub-has-scope hub-scope-voice-clock hub-has-part hub-part-long"
      >
        {formatVoiceClock(seconds)}
      </span>
      <HubVisuallyHidden>{label(minutes)}</HubVisuallyHidden>
    </span>
  );
}

/** A tile that reads its own speaking flag, so one speaker change renders one tile. */
export const ConnectedVoiceTile = memo(function ConnectedVoiceTile({
  tile,
  spaceId,
  channelId,
}: {
  tile: VoiceTileModel;
  spaceId: string;
  channelId: string;
}) {
  const speaking = useVoiceSpeaking(spaceId, channelId, tile.key);
  return (
    <ScopedVoiceTile
      tile={tile}
      speaking={speaking}
      spaceId={spaceId}
      onWatch={() => watchVoiceTile(spaceId, channelId, tile)}
    />
  );
});

export const ConnectedVoiceListRow = memo(function ConnectedVoiceListRow({
  tile,
  spaceId,
  channelId,
}: {
  tile: VoiceTileModel;
  spaceId: string;
  channelId: string;
}) {
  const speaking = useVoiceSpeaking(spaceId, channelId, tile.key);
  return (
    <ScopedVoiceListRow
      tile={tile}
      speaking={speaking}
      spaceId={spaceId}
      onWatch={() => watchVoiceTile(spaceId, channelId, tile)}
    />
  );
});

/** The name the live sign shows: the first speaker who is not this device, else this device. */
function nowSpeakingName(
  speakers: ScopedVoiceSpeakers,
  spaceId: string,
  channelId: string,
  tiles: readonly VoiceTileModel[],
): string | null {
  if (speakers.spaceId !== spaceId || speakers.channelId !== channelId) return null;
  let local: string | null = null;
  for (const tile of tiles) {
    const speaks = scopedVoiceSpeaksIn(speakers, spaceId, channelId, tile.key);
    if (!speaks || tile.baseState !== "listening") continue;
    if (!tile.isLocal) return tile.name;
    local = tile.name;
  }
  return local;
}

function VoiceNowSpeaking({
  spaceId,
  channelId,
  tiles,
}: {
  spaceId: string;
  channelId: string;
  tiles: readonly VoiceTileModel[];
}) {
  const { messages } = useI18n();
  const name = useScopedVoiceStore((state) =>
    nowSpeakingName(state.speakers, spaceId, channelId, tiles),
  );
  return (
    <span data-scope="voice-stage" data-part="now" data-state={name === null ? "idle" : "speaking"}
      className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-now"
    >
      <span data-scope="voice-stage" data-part="now-label"
        className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-now-label"
      >
        {messages.voice.nowSpeaking}
      </span>
      <span
        data-scope="voice-stage"
        data-part="now-name"
        data-user-text={name === null ? undefined : ""}
        className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-now-name"
      >
        {name}
      </span>
    </span>
  );
}

// ---------------------------------------------------------------------------

/**
 * The voice stage (design-system 10.3, D9): the voice channel's own screen in
 * the stage, opened by joining and at the channel's route. Reads the stores
 * and hands `ScopedVoiceStageView` what it shows. `onInvite` opens the
 * Space's invite flow, `null` hides it; `canStream` is whether the reader
 * holds `stream` in this channel (7f), which Go Live waits for. Memoized: it renders
 * again only when its props change, so the route passes a stable `onInvite`.
 */
export const ScopedVoiceStage = memo(function ScopedVoiceStage({
  accountId,
  spaceId,
  channelId,
  onInvite,
  canStream,
}: {
  accountId: string;
  spaceId: string;
  channelId: string;
  onInvite: (() => void) | null;
  canStream: boolean;
}) {
  const { messages } = useI18n();
  const navigate = useNavigate();
  const view = useVoiceChannelView(accountId, spaceId, channelId);
  const binding = useScopedVoiceStore((state) => state.shortcut.binding);
  const chatChannel = view.chatChannel;
  return (
    <ScopedVoiceStageView
      view={view}
      spaceId={spaceId}
      channelId={channelId}
      pushToTalkKey={scopedVoiceBindingLabel(binding, messages.voice)}
      onInvite={onInvite}
      canStream={canStream}
      onOpenChat={
        chatChannel === null
          ? null
          : () =>
              void navigate(buildSpaceChannelRoute(spaceId, chatChannel.channelId), {
                state: productLocationState(accountId),
              })
      }
      onJoin={() =>
        void joinScopedVoiceChannel(scopedVoiceStore, scopedSpaceQueryStore, spaceId, channelId)
      }
      onRetryMedia={() => void retryScopedVoiceMedia(scopedVoiceStore)}
      onRetryParticipants={() =>
        void fetchScopedVoiceParticipants(scopedSpaceQueryStore, spaceId, channelId)
      }
    />
  );
});

/**
 * Lets the ambient policy pause the tile area's decor loops (Open Sky's card
 * bob, a CSS animation its skin runs only while ambient motion is on) where
 * they are: the policy's pauses (a hidden or idle window, a portal) set
 * `data-ambient-paused` on the element, never a React render.
 */
function useAmbientPause(ref: RefObject<HTMLElement | null>, active: boolean) {
  useEffect(() => {
    const element = ref.current;
    if (!active || element === null) return undefined;
    const unregister = registerAmbientLoop({
      setPaused(paused) {
        element.toggleAttribute("data-ambient-paused", paused);
      },
    });
    return () => {
      unregister();
      element.removeAttribute("data-ambient-paused");
    };
  }, [ref, active]);
}

/**
 * The earliest value seen for `key` while it stays non-null: how long a voice
 * channel has been live never jumps back when its earliest participant leaves
 * while this device watches; it restarts once the channel empties.
 */
export function useEarliestSeen(key: string, value: number | null): number | null {
  const [seen, setSeen] = useState<{ key: string; value: number | null }>({ key, value });
  const next =
    seen.key !== key || value === null || seen.value === null || value < seen.value
      ? { key, value }
      : seen;
  if (next.key !== seen.key || next.value !== seen.value) setSeen(next);
  return next.value;
}

/** Whether an element is laid out (a dialect may hide a part with display: none). */
function isShown(element: HTMLElement | null): element is HTMLElement {
  return element !== null && element.getClientRects().length > 0;
}

/**
 * The stage itself, presentational apart from each tile's own speaking flag.
 * Its header (the channel, "Voice . N connected" once the participants
 * loaded, the links chip, Invite, Chat, More and a live time some dialects
 * print there) fills the stage header slot. The body shows the pack's
 * `VoiceStageDecor` behind a top band (the live sign), a scrolling tile area
 * (the tiles: the concept's arrangement up to four, rows of at most four up
 * to 25, then a compact list; or the empty, loading and error states) and a
 * foot (the stage bar while joined, "Join voice" otherwise). The members
 * online but not in the call, and the relay sentence, float where the
 * dialects that draw them want them. A media error shows as a plain callout
 * in space no tile uses; the voice panel carries its alert. After a join
 * from the stage, focus moves to the bar's Mute (or the heading where a
 * dialect draws no bar); after leaving from the bar, to "Join voice".
 */
export function ScopedVoiceStageView({
  view,
  spaceId,
  channelId,
  pushToTalkKey,
  onInvite,
  canStream,
  onOpenChat,
  onJoin,
  onRetryMedia,
  onRetryParticipants,
}: {
  view: VoiceChannelView;
  spaceId: string;
  channelId: string;
  pushToTalkKey: string;
  onInvite: (() => void) | null;
  /** The reader holds `stream` in this channel: Go Live is offered. */
  canStream: boolean;
  /** Opens the Space's first text channel; `null` without one. */
  onOpenChat: (() => void) | null;
  onJoin(): void;
  onRetryMedia(): void;
  onRetryParticipants(): void;
}) {
  const { messages, localeTag } = useI18n();
  const text = messages.voice;
  const VoiceStageDecor = useDecor("VoiceStageDecor");
  const titleId = useId();
  const rootRef = useRef<HTMLElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const headingRef = useRef<HTMLHeadingElement>(null);
  // Where focus goes once a join or a leave started from the keyboard lands; "left" keeps Join
  // voice focused while the participants reload and the stage's join button moves.
  const focusAfter = useRef<"join" | "leave" | "left" | null>(null);
  const place = useMemo(() => placeOfSpace(spaceId), [spaceId]);
  const channelName = view.channel?.name ?? "";
  const loaded = view.status === "ready";
  const crowd = loaded ? voiceStageCrowd(view.tiles.length) : "empty";
  const mediaError = view.joined ? (view.voice?.mediaError ?? null) : null;
  const state = view.joined
    ? "joined"
    : view.status === "error"
      ? "error"
      : view.status === "loading"
        ? "loading"
        : crowd === "empty"
          ? "empty"
          : "not-joined";
  const firstRelayed = view.tiles.find((tile) => tile.path === "relayed");
  // A stream this device watches puts the stage in focus on it (T13, SS5); the sharer's tile is
  // found by device, and a watch that ended shows its reason here while the sharer is in the call.
  const watch = useWatchState();
  const watched = watch.sharer ?? watch.ended?.sharer ?? null;
  const watchedTile =
    view.joined && watched !== null
      ? view.tiles.find(
          (tile) => tile.accountId === watched.accountId && tile.deviceId === watched.deviceId,
        )
      : undefined;
  const watching = watchedTile !== undefined && watchStageShown(watch);
  const shownOnline = view.othersOnline.slice(0, 2);
  const joinDisabled = view.pending !== null && !view.joining;
  useAmbientPause(scrollRef, crowd === "few" || crowd === "grid");

  function join(fromKeyboardFocus: boolean) {
    if (fromKeyboardFocus) focusAfter.current = "join";
    onJoin();
  }

  useLayoutEffect(() => {
    const root = rootRef.current;
    if (root === null) return;
    if (view.joined && focusAfter.current === "join") {
      focusAfter.current = null;
      const mute = root.querySelector<HTMLElement>('[data-voice-part="bar-mute"]');
      if (isShown(mute)) mute.focus();
      else headingRef.current?.focus();
      return;
    }
    if (focusAfter.current === "left" && document.activeElement !== document.body) {
      focusAfter.current = null;
    }
    if (!view.joined && (focusAfter.current === "leave" || focusAfter.current === "left")) {
      focusAfter.current = "left";
      const target = root.querySelector<HTMLElement>('[data-voice-part="join"]');
      if (isShown(target)) target.focus();
      else headingRef.current?.focus();
    }
  }, [view.joined, state, crowd]);

  const joinButton = (size: "md" | "lg") => (
    <HubButton
      variant="primary"
      size={size}
      data-voice-part="join"
      busy={view.joining}
      disabled={joinDisabled}
      onClick={(event) => join(event.currentTarget === document.activeElement)}
    >
      {text.joinVoice}
    </HubButton>
  );

  return (
    <>
      <StageHeaderSlot>
        <div data-scope="voice-stage" data-part="header"
          className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-header"
        >
          <div data-scope="voice-stage" data-part="heading"
            className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-heading"
          >
            <span data-scope="voice-stage" data-part="header-icon" aria-hidden="true"
              className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-header-icon"
            >
              <GameIconWithFallback
                id={view.channel?.icon ?? null}
                size={18}
                fallback={<Volume2 size={18} />}
              />
            </span>
            {view.channelNumber !== null && (
              <span data-scope="voice-stage" data-part="kicker" aria-hidden="true"
                className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-kicker"
              >
                <span data-scope="voice-stage" data-part="kicker-number"
                  className={
                    "hub-has-scope " +
                    "hub-scope-voice-stage " +
                    "hub-has-part " +
                    "hub-part-kicker-number"
                  }
                >
                  {text.kickerChannel(view.channelNumber)}
                </span>
                <span data-scope="voice-stage" data-part="kicker-sep"
                  className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-kicker-sep"
                />
                <span data-scope="voice-stage" data-part="kicker-kind"
                  className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-kicker-kind"
                >
                  {text.kickerVoice}
                </span>
                <span data-scope="voice-stage" data-part="kicker-sep"
                  className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-kicker-sep"
                />
                <span data-scope="voice-stage" data-part="kicker-e2ee"
                  className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-kicker-e2ee"
                >
                  <Lock size={10} />
                  {text.e2eeAudio}
                </span>
              </span>
            )}
            <h1
              ref={headingRef}
              id={titleId}
              tabIndex={-1}
              data-scope="voice-stage"
              data-part="title"
              data-truncate=""
              data-user-text=""
              className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-title"
            >
              {channelName}
            </h1>
            <p data-scope="voice-stage" data-part="meta"
              className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-meta"
            >
              <span data-scope="voice-stage" data-part="meta-count"
                className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-meta-count"
              >
                {!loaded
                  ? text.stageMetaLoading
                  : view.joined
                    ? text.stageMeta(view.counts.connected)
                    : text.stageMetaHere(view.counts.connected)}
              </span>
              {view.spaceName !== null && (
                <span data-scope="voice-stage" data-part="meta-sep" aria-hidden="true"
                  className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-meta-sep"
                >
                  {"\u00b7"}
                </span>
              )}
              {view.spaceName !== null && (
                <span
                  data-scope="voice-stage"
                  data-part="meta-space"
                  data-user-text=""
                  className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-meta-space"
                >
                  {view.spaceName}
                </span>
              )}
              <span data-scope="voice-stage" data-part="meta-e2ee-sep" aria-hidden="true"
                className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-meta-e2ee-sep"
              >
                {"\u00b7"}
              </span>
              <span data-scope="voice-stage" data-part="meta-e2ee"
                className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-meta-e2ee"
              >
                {text.e2eeTopic}
              </span>
            </p>
            <span data-scope="voice-stage" data-part="e2ee-chip"
              className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-e2ee-chip"
            >
              <Lock size={12} aria-hidden="true" />
              <span aria-hidden="true">{text.e2eeShort}</span>
              <HubVisuallyHidden>{text.e2eeLong}</HubVisuallyHidden>
            </span>
          </div>
          <div data-scope="voice-stage" data-part="header-actions"
            className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-header-actions"
          >
            {view.joined && view.counts.direct + view.counts.relayed > 0 && (
              <HubTooltip kind="description" content={text.e2eeVoiceHint}>
                <span data-scope="voice-stage" data-part="links-chip" tabIndex={0}
                  className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-links-chip"
                >
                  <span data-scope="voice-stage" data-part="links-dot" aria-hidden="true"
                    className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-links-dot"
                  />
                  <span data-scope="voice-stage" data-part="links-e2ee"
                    className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-links-e2ee"
                  >
                    {text.e2eeWord}
                    <span aria-hidden="true">{" \u00b7 "}</span>
                  </span>
                  <b data-numeric="">
                    {text.linkCountsList(view.counts.direct, view.counts.relayed)}
                  </b>
                </span>
              </HubTooltip>
            )}
            {view.liveSinceMs !== null && loaded && crowd !== "empty" && (
              <span data-scope="voice-stage" data-part="header-live"
                className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-header-live"
              >
                <span data-scope="voice-stage" data-part="header-live-label"
                  className={
                    "hub-has-scope " +
                    "hub-scope-voice-stage " +
                    "hub-has-part " +
                    "hub-part-header-live-label"
                  }
                >
                  {text.live}
                </span>
                <span data-scope="voice-stage" data-part="header-live-sep" aria-hidden="true"
                  className={
                    "hub-has-scope " +
                    "hub-scope-voice-stage " +
                    "hub-has-part " +
                    "hub-part-header-live-sep"
                  }
                />
                <VoiceClock sinceMs={view.liveSinceMs} label={text.liveFor} />
              </span>
            )}
            {onInvite !== null && (
              <HubButton
                variant="ghost"
                size="sm"
                data-voice-part="invite"
                icon={<UserPlus size={16} aria-hidden="true" />}
                onClick={onInvite}
              >
                {text.invite}
              </HubButton>
            )}
            {view.chatChannel !== null && onOpenChat !== null && (
              <HubButton
                variant="ghost"
                size="sm"
                data-voice-part="chat"
                aria-label={text.openChat(view.chatChannel.name)}
                icon={<MessageSquareText size={16} aria-hidden="true" />}
                onClick={onOpenChat}
              >
                {text.chat}
              </HubButton>
            )}
            <span data-scope="voice-stage" data-part="more"
              className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-more"
            >
              <ScopedVoiceSettingsPopover part="more">
                <Ellipsis size={18} />
              </ScopedVoiceSettingsPopover>
            </span>
          </div>
        </div>
      </StageHeaderSlot>
      <section
        ref={rootRef}
        data-scope="voice-stage"
        data-part="root"
        data-state={state}
        data-crowd={crowd}
        data-watching={watching ? "" : undefined}
        aria-labelledby={titleId}
        style={
          {
            "--voice-count": view.tiles.length,
            "--voice-row": Math.max(1, Math.min(view.tiles.length, VOICE_STAGE_ROW)),
          } as CSSProperties
        }
        className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-root"
      >
        <div data-scope="voice-stage" data-part="decor" aria-hidden="true"
          className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-decor"
        >
          <VoiceStageDecor place={place} participantsCount={view.tiles.length} />
        </div>
        <div data-scope="voice-stage" data-part="top"
          className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-top"
        >
          {view.liveSinceMs !== null && loaded && crowd !== "empty" && (
            <p data-scope="voice-stage" data-part="live"
              className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-live"
            >
              <span data-scope="voice-stage" data-part="live-dot" aria-hidden="true"
                className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-live-dot"
              />
              <span data-scope="voice-stage" data-part="live-label"
                className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-live-label"
              >
                {text.live}
              </span>
              {view.joined && (
                <VoiceNowSpeaking spaceId={spaceId} channelId={channelId} tiles={view.tiles} />
              )}
              <VoiceClock sinceMs={view.liveSinceMs} label={text.liveFor} />
            </p>
          )}
          <p data-scope="voice-stage" data-part="top-e2ee"
            className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-top-e2ee"
          >
            <ShieldCheck size={14} aria-hidden="true" />
            {text.e2eeLong}
          </p>
        </div>
        {mediaError !== null && (
          <HubCallout
            data-voice-part="media-error"
            tone="danger"
            icon={<TriangleAlert size={16} />}
            title={text.connectedNoAudio}
            actions={
              <HubButton size="sm" busy={view.pending === "devices"} disabled={isMobileRuntime() && mediaError === "unsupported"}
                onClick={refusalNeedsSettings(mediaError) ? openAppSettings : onRetryMedia}>
                {refusalNeedsSettings(mediaError) ? text.openSettings : text.retryMedia}
              </HubButton>
            }
          >
            {text.mediaError(mediaError)}
          </HubCallout>
        )}
        <div ref={scrollRef} data-scope="voice-stage" data-part="scroll"
          className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-scroll"
        >
          {watching && watchedTile !== undefined && (
            <div data-scope="stream-layout" data-part="root"
              className="hub-has-scope hub-scope-stream-layout hub-has-part hub-part-root"
            >
              <StreamStage name={watchedTile.name} />
              <ScopedVoiceStrip tiles={view.tiles} spaceId={spaceId} channelId={channelId} />
            </div>
          )}
          {!watching && (crowd === "few" || crowd === "grid") && (
            <ul
              data-scope="voice-stage"
              data-part="tiles"
              aria-label={text.participantsLabel(channelName)}
              className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-tiles"
            >
              {view.tiles.map((tile) => (
                <ConnectedVoiceTile
                  key={tile.key}
                  tile={tile}
                  spaceId={spaceId}
                  channelId={channelId}
                />
              ))}
            </ul>
          )}
          {!watching && crowd === "list" && (
            <ul
              data-scope="voice-stage"
              data-part="list"
              aria-label={text.participantsLabel(channelName)}
              className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-list"
            >
              {view.tiles.map((tile) => (
                <ConnectedVoiceListRow
                  key={tile.key}
                  tile={tile}
                  spaceId={spaceId}
                  channelId={channelId}
                />
              ))}
            </ul>
          )}
          {view.status === "ready" && crowd === "empty" && (
            <HubEmptyState
              data-voice-part="empty"
              kind="voice-empty"
              size="page"
              title={text.emptyTitle}
              description={text.emptyDescription}
              actions={joinButton("md")}
            />
          )}
          {view.status === "error" && (
            <HubEmptyState
              data-voice-part="error"
              kind="error"
              size="page"
              title={text.participantsError}
              description={messages.scopedSpaces.errorMessage(view.errorCode)}
              actions={
                <HubButton size="md" onClick={onRetryParticipants}>
                  {messages.scopedSpaces.retry}
                </HubButton>
              }
            />
          )}
        </div>
        {firstRelayed !== undefined && (
          <p data-scope="voice-stage" data-part="relay-note" aria-hidden="true"
            className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-relay-note"
          >
            <TriangleAlert size={14} />
            <span>{text.linkRelayed(firstRelayed.name)}</span>
          </p>
        )}
        {view.joined && shownOnline.length > 0 && (
          <p data-scope="voice-stage" data-part="on-line"
            className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-on-line"
          >
            <span data-scope="voice-stage" data-part="on-line-avatars" aria-hidden="true"
              className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-on-line-avatars"
            >
              {shownOnline.map((member) => (
                <HubAvatar
                  key={member.accountId}
                  seed={member.accountId}
                  name={member.name}
                  size="md"
                  standalone={false}
                />
              ))}
            </span>
            <span data-scope="voice-stage" data-part="on-line-text"
              className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-on-line-text"
            >
              {text.onThisLine(
                shownOnline.map((member) => voiceFirstName(member.name)),
                view.othersOnline.length - shownOnline.length,
                localeTag,
              )}
            </span>
          </p>
        )}
        <div data-scope="voice-stage" data-part="foot"
          className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-foot"
        >
          {view.joined && view.voice !== null && view.voice.channel !== null ? (
            <ScopedVoiceStageBar
              voice={view.voice}
              channel={view.voice.channel}
              channelName={view.channel?.name ?? null}
              pending={view.pending}
              counts={view.counts}
              pushToTalkKey={pushToTalkKey}
              canStream={canStream}
              onLeaving={(fromFocus) => {
                if (fromFocus) focusAfter.current = "leave";
              }}
            />
          ) : (
            loaded &&
            crowd !== "empty" && (
              <div data-scope="voice-stage" data-part="join"
                className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-join"
              >
                {joinButton("lg")}
                {view.refusalCode !== null && (
                  <p data-scope="voice-stage" data-part="refusal" role="alert"
                    className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-refusal"
                  >
                    {messages.scopedSpaces.errorMessage(view.refusalCode)}
                  </p>
                )}
              </div>
            )
          )}
        </div>
      </section>
    </>
  );
}
