import { invoke } from "@tauri-apps/api/core";
import { Ellipsis, MessageSquareText, UserPlus, Volume2 } from "lucide-react";
import {
  memo,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type ReactNode,
  type RefObject,
} from "react";
import { useNavigate } from "react-router";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import type { ScopedVoiceParticipant, ScopedVoiceState } from "../../bridge/scopedVoiceBridge";
import { buildSpaceChannelRoute, productLocationState } from "../../app/router/routeDescriptors";
import { StageHeaderSlot } from "../../app/shell/RegionSlots";
import { placeOfSpace } from "../../app/shell/spaceTravel";
import { useI18n } from "../../i18n/I18nProvider";
import { useDecor } from "../../shared/theme/decorSlots";
import { GameIconWithFallback } from "../../shared/ui/icons/game/GameIconWithFallback";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";
import { registerAmbientLoop } from "../../shared/ui/motion/ambientPolicy";
import { CallJoinActions, useFocusAfterJoin } from "../calls/CallJoinActions";
import { streamers, useLiveKeys } from "../screenShare/streamersStore";

import { ScopedVoiceSettingsPopover } from "./ScopedVoiceSettings";
import { ScopedVoiceListRow, ScopedVoiceTile } from "./ScopedVoiceTile";
import {
  SCOPED_SPACE_LIST_KEY,
  scopedChannelsKey,
  scopedVoiceParticipantsKey,
} from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "./scopedSpaceQueryStore";
import { watchVoiceTile } from "./scopedScreenShareActions";
import { useScopedNaming } from "./useScopedNaming";
import { joinScopedVoiceChannel } from "./scopedVoiceActions";
import { scopedVoiceSpeaksIn } from "./scopedVoiceModel";
import { fetchScopedVoiceParticipants } from "./scopedVoiceParticipantsQuery";
import {
  SCOPED_VOICE_CALL_FULL_CODES,
  scopedVoiceStore,
  useScopedVoiceStore,
  type ScopedVoiceCommand,
} from "./scopedVoiceStore";
import { callChatChannel } from "./spaceLanding";
import {
  NO_VOICE_PRESENCE,
  VOICE_STAGE_ROW,
  formatVoiceClock,
  formatVoiceDuration,
  monotonicSince,
  parseVoicePresence,
  voiceChannelLiveSince,
  voiceChannelNumber,
  voiceParticipantName,
  voiceStageCounts,
  voiceStageCrowd,
  voiceTiles,
  type VoicePresence,
  type VoiceStageCounts,
  type VoiceTileModel,
} from "./voiceStageModel";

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
/** `spaceId`'s presence while another surface holds it (the voice panel does in every call). */
export function useHeldVoicePresence(spaceId: string): VoicePresence {
  return useStore(voicePresenceStore, (state) => state.bySpace[spaceId] ?? NO_VOICE_PRESENCE);
}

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

export interface VoiceChannelView {
  channel: ScopedChannelSummary | null;
  /** The channel's number among the Space's voice channels ("01"). */
  channelNumber: string | null;
  spaceName: string | null;
  /** The call's chat (`callChatChannel`), which the stage's Chat action opens. */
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
  /** The earliest participant's `sinceMs`, in Unix milliseconds. */
  liveSinceMs: number | null;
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
      chatChannel: callChatChannel(channels),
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
      liveSinceMs,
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

// ---------------------------------------------------------------------------

/**
 * The voice stage (design-system 10.3, D9): the voice channel's own screen in
 * the stage, opened by joining and at the channel's route. Reads the stores
 * and hands `ScopedVoiceStageView` what it shows. `onInvite` opens the
 * Space's invite flow, `null` hides it; `canStream` is whether the reader
 * holds `stream` in this channel (7f), which Join with camera waits for;
 * `call` is what the stage shows once this device is in the channel.
 * Memoized: it renders again only when its props change, so the route passes
 * a stable `onInvite` and no `call` while this device is elsewhere.
 */
export const ScopedVoiceStage = memo(function ScopedVoiceStage({
  accountId,
  spaceId,
  channelId,
  onInvite,
  canStream,
  call,
}: {
  accountId: string;
  spaceId: string;
  channelId: string;
  onInvite: (() => void) | null;
  canStream: boolean;
  call: ReactNode;
}) {
  const navigate = useNavigate();
  const view = useVoiceChannelView(accountId, spaceId, channelId);
  const chatChannel = view.chatChannel;
  return (
    <ScopedVoiceStageView
      view={view}
      spaceId={spaceId}
      channelId={channelId}
      onInvite={onInvite}
      canStream={canStream}
      call={call}
      onOpenChat={
        chatChannel === null
          ? null
          : () =>
              void navigate(buildSpaceChannelRoute(spaceId, chatChannel.channelId), {
                state: productLocationState(accountId),
              })
      }
      onJoin={(video) =>
        void joinScopedVoiceChannel(scopedVoiceStore, scopedSpaceQueryStore, spaceId, channelId,
          undefined, undefined, video)
      }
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

/**
 * The stage itself, presentational apart from each tile's own speaking flag.
 * Its header (the channel, "Voice . N connected" once the participants
 * loaded, the links chip, Invite, Chat, More and a live time some dialects
 * print there) fills the stage header slot in and out of the call. Out of it
 * the body shows the pack's `VoiceStageDecor` behind a top band (the live
 * sign), a scrolling tile area (the tiles: the concept's arrangement up to
 * four, rows of at most four up to 25, then a compact list; or the empty,
 * loading and error states) and a foot with the joins. In it the body is
 * `call`, and a join that took the focused button away moves focus to the
 * heading.
 */
export function ScopedVoiceStageView({
  view,
  spaceId,
  channelId,
  onInvite,
  canStream,
  call,
  onOpenChat,
  onJoin,
  onRetryParticipants,
}: {
  view: VoiceChannelView;
  spaceId: string;
  channelId: string;
  onInvite: (() => void) | null;
  /** The reader holds `stream` in this channel: Join with camera is offered. */
  canStream: boolean;
  call: ReactNode;
  /** Opens the call's chat; `null` without one. */
  onOpenChat: (() => void) | null;
  onJoin(video: boolean): void;
  onRetryParticipants(): void;
}) {
  const { messages } = useI18n();
  const text = messages.voice;
  const VoiceStageDecor = useDecor("VoiceStageDecor");
  const titleId = useId();
  const scrollRef = useRef<HTMLDivElement>(null);
  const headingRef = useRef<HTMLHeadingElement>(null);
  const place = useMemo(() => placeOfSpace(spaceId), [spaceId]);
  const channelName = view.channel?.name ?? "";
  const loaded = view.status === "ready";
  const crowd = loaded ? voiceStageCrowd(view.tiles.length) : "empty";
  const state =
    view.status === "error"
      ? "error"
      : view.status === "loading"
        ? "loading"
        : crowd === "empty"
          ? "empty"
          : "not-joined";
  const joinDisabled = view.pending !== null && !view.joining;
  useAmbientPause(scrollRef, !view.joined && (crowd === "few" || crowd === "grid"));

  useFocusAfterJoin(view.joined, () => headingRef.current);

  const joinActions = (size: "md" | "lg") => (
    <CallJoinActions
      video={view.tiles.some((tile) => tile.video)}
      canStream={canStream}
      size={size}
      busy={view.joining}
      disabled={joinDisabled}
      onJoin={() => onJoin(false)}
      onCamera={() => onJoin(true)}
    />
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
            </p>
          </div>
          <div data-scope="voice-stage" data-part="header-actions"
            className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-header-actions"
          >
            {view.joined && view.counts.direct + view.counts.relayed > 0 && (
              <span data-scope="voice-stage" data-part="links-chip"
                className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-links-chip"
              >
                <span data-scope="voice-stage" data-part="links-dot" aria-hidden="true"
                  className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-links-dot"
                />
                <b data-numeric="">
                  {text.linkCountsList(view.counts.direct, view.counts.relayed)}
                </b>
              </span>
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
      {view.joined ? call : (
        <section
          data-scope="voice-stage"
          data-part="root"
          data-state={state}
          data-crowd={crowd}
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
                <VoiceClock sinceMs={view.liveSinceMs} label={text.liveFor} />
              </p>
            )}
          </div>
          <div ref={scrollRef} data-scope="voice-stage" data-part="scroll"
            className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-scroll"
          >
            {(crowd === "few" || crowd === "grid") && (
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
            {crowd === "list" && (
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
                actions={joinActions("md")}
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
          <div data-scope="voice-stage" data-part="foot"
            className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-foot"
          >
            {loaded && crowd !== "empty" && (
              <div data-scope="voice-stage" data-part="join"
                className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-join"
              >
                {joinActions("lg")}
                {view.refusalCode !== null && (
                  <p data-scope="voice-stage" data-part="refusal" role="alert"
                    className="hub-has-scope hub-scope-voice-stage hub-has-part hub-part-refusal"
                  >
                    {messages.scopedSpaces.errorMessage(view.refusalCode)}
                  </p>
                )}
              </div>
            )}
          </div>
        </section>
      )}
    </>
  );
}
