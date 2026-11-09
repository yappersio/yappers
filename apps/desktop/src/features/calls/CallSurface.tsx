import { useEffect, useMemo, useRef, useState } from "react";
import { useI18n } from "../../i18n/I18nProvider";
import { StreamStage } from "./StreamStage";
import { useCamera } from "./cameraHooks";
import { useWatchState } from "../screenShare/useScreenShare";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import type { VoiceTileModel } from "../scopedSpaces/voiceStageModel";
import type { VoiceTileVideo } from "../scopedSpaces/ScopedVoiceTile";
import { useCallMedia, useCallMediaStage } from "./useCallMedia";
import { callMediaRuntime } from "./callMediaRuntime";
import type { CameraWatch } from "./callMediaModel";
import { useCallStrip, type CallStripModel } from "./useCallStrip";
import { CallSummary } from "./CallStrip";
import { callLayout, callListed } from "./callPeopleModel";
import { CallFocusCard, CallParticipant } from "./CallParticipant";
import { CallStageBar } from "./CallStageBar";
import { CallStageHandle } from "./CallStageHandle";
import { PeerCameraPicture, SelfCameraControls, SelfCameraPicture } from "./CameraViews";
import { useDmCallSpeakers } from "../messages/calls/useDmCallSpeakers";
import "./call-media.css";

/**
 * How long a collapsing stage stays mounted: no time without motion (the app's setting or the
 * system's), else just past the 180 ms slide out, for a collapse whose `transitionend` never
 * comes (one before the opening frame ran). `transitionend` unmounts it sooner.
 */
export function stageUnmountDelay(appMotion: string | undefined, systemReduced: boolean) {
  return appMotion === "reduced" || systemReduced ? 0 : 250;
}

export function CallSurface() {
  const model = useCallStrip(), expanded = model?.expanded === true;
  const [open, setOpen] = useState(false), [mounted, setMounted] = useState(expanded);
  useEffect(() => {
    if (expanded) setMounted(true);
    const wait = expanded ? null : stageUnmountDelay(document.documentElement.dataset.hubMotion,
      matchMedia("(prefers-reduced-motion: reduce)").matches);
    const timer = wait === null ? null : setTimeout(() => setMounted(false), wait);
    const frame = requestAnimationFrame(() => setOpen(expanded));
    return () => { cancelAnimationFrame(frame); if (timer !== null) clearTimeout(timer); };
  }, [expanded]);
  useCallMediaStage(model?.key ?? null, expanded);
  return model && <>
    {!isMobileRuntime() && <CallPlaceBar model={model} />}
    <div className="call-expansion" data-call-expansion="" data-expanded={open}
      inert={!expanded || undefined} aria-hidden={!expanded || undefined}
      onTransitionEnd={event => {
        if (!expanded && event.target === event.currentTarget.firstElementChild) setMounted(false);
      }}>
      <div className="call-expansion-inner">{mounted && <CallStage model={model} />}</div>
    </div>
  </>;
}

/**
 * The call's own row in its own place (0.0.1 test #140): the conversation, the group chat or the
 * voice channel already says whose call it is, so the row shows the people, the state and the
 * time, and expands or collapses the stage under it. Collapsed, it is the place's compact way
 * back into the call; the strip over other pages never shows here.
 */
function CallPlaceBar({ model }: { model: CallStripModel }) {
  return <div className="call-place-bar" data-call-place="" data-expanded={model.expanded}>
    <CallSummary model={model} named={false} />
  </div>;
}

/**
 * Escape returns an enlarged picture to the grid, unless an open layer (a menu, a dialog; the
 * layer stack takes the key first) or a field holds it.
 */
function useEscapeTo(active: boolean, back: () => void) {
  const latest = useRef(back);
  latest.current = back;
  useEffect(() => {
    if (!active) return undefined;
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      const target = event.target as HTMLElement | null;
      if (target?.closest("input, textarea, select, [contenteditable='true']")) return;
      event.preventDefault();
      latest.current();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [active]);
}

/**
 * The call's stage: one grid of the same participant cards, a card's face turning into the
 * person's camera while it shows. Pressing a camera enlarges it above the others, which stay as
 * a strip; a watched screen takes that place the same way. Escape or a second press goes back.
 */
function CallStage({ model }: { model: CallStripModel }) {
  const state = useCallMedia(), camera = useCamera(), watch = useWatchState();
  const dm = useDmCallSpeakers(model.scope.kind === "dm" ? model.scope.callId : "");
  const { messages } = useI18n(), mobile = isMobileRuntime();
  const [focus, setFocus] = useState<string | null>(null);
  const screen = state.mode === "screen";
  const list = callListed(model.people.length, mobile);
  const layout = useMemo(() => callLayout(model.people, state.cameras, camera.on,
    screen ? null : focus, list), [model.people, state.cameras, camera.on, screen, focus, list]);
  const watchedName = model.people.find(person =>
    person.accountId === watch.sharer?.accountId)?.name;
  const focused = layout.focused !== null || screen;
  useEscapeTo(focused, () => screen ? callMediaRuntime.showCameras() : setFocus(null));
  const picture = screen ? watch.size ?? watch.info : null;
  const surface = useRef<HTMLDivElement>(null);
  const video = (person: VoiceTileModel): VoiceTileVideo | undefined => {
    const watched = layout.watching.get(person.key);
    if (!watched && !(person.isLocal && camera.on)) return undefined;
    const enlarged = person === layout.focused;
    return { focused: enlarged, onFocus: () => setFocus(enlarged ? null : person.key),
      picture: <CallCameraPicture person={person} camera={watched} />,
      controls: person.isLocal ? <SelfCameraControls muted={model.muted}
        muteDisabled={model.busy || model.flagsDisabled}
        onMute={() => model.toggle("mute")} /> : undefined };
  };
  const people = [...layout.cards, ...layout.rows].map(person => person.key);
  return <><div ref={surface} className="call-surface" data-mobile={mobile || undefined}
    data-focus={focused || undefined}>
    {screen ? <StreamStage name={watchedName ?? model.name} />
      : layout.focused && <div className="call-focus">
        <CallFocusCard person={layout.focused} scope={model.scope} dm={dm}
          video={video(layout.focused)!} />
      </div>}
    <div className="call-others">
      {layout.cards.length > 0 && <ul data-call-roster=""
        className={focused ? "call-strip-list" : "call-grid"}
        aria-label={messages.voice.callPeople(model.people.length)}>
        {layout.cards.map(person => <CallParticipant key={person.key} person={person}
          scope={model.scope} dm={dm} compact={false} video={video(person)} />)}
      </ul>}
      {layout.rows.length > 0 && <ul className="hub-scope-voice-stage hub-part-list"
        data-call-rows="" aria-label={messages.voice.callPeople(model.people.length)}>
        {layout.rows.map(person => <CallParticipant key={person.key} person={person}
          scope={model.scope} dm={dm} compact />)}
      </ul>}
      <CallCameraPager />
    </div>
  </div>
  <CallStageBar model={model} />
  {!mobile && <CallStageHandle surface={surface} kind={model.scope.kind === "dm" ? "dm" : "space"}
    focus={focused} ratio={picture ? picture.width / picture.height : undefined}
    content={`${state.mode}:${list}:${layout.focused?.key}:${people}`} />}
  </>;
}

/** A card's face while the person's camera shows: their picture, or this device's own. */
function CallCameraPicture({ person, camera }: { person: VoiceTileModel; camera?: CameraWatch }) {
  return person.isLocal ? <SelfCameraPicture />
    : camera ? <PeerCameraPicture name={person.name} camera={camera} /> : null;
}

/** More cameras than this device receives at once: their pages. */
function CallCameraPager() {
  const state = useCallMedia(), { messages } = useI18n();
  if (state.pages <= 1) return null;
  return <div className="call-media-pager">
    <HubButton disabled={state.page === 0} onClick={() => callMediaRuntime.setPage(state.page - 1)}>
      {messages.voice.previousCameras}
    </HubButton>
    <span aria-live="polite">{messages.voice.cameraPage(state.page + 1, state.pages)}</span>
    <HubButton disabled={state.page + 1 === state.pages}
      onClick={() => callMediaRuntime.setPage(state.page + 1)}>
      {messages.voice.nextCameras}
    </HubButton>
  </div>;
}
