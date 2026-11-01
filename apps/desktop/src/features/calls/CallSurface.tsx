import { useEffect, useMemo, useRef, useState } from "react";
import { useI18n } from "../../i18n/I18nProvider";
import { StreamStage } from "./StreamStage";
import { useCamera } from "./cameraHooks";
import { useWatchState } from "../screenShare/useScreenShare";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { useCallMedia, useCallMediaStage } from "./useCallMedia";
import { useCallStrip, type CallStripModel } from "./useCallStrip";
import { callRoster } from "./callPeopleModel";
import { CallCameraPicture, CallCameraPager } from "./CallMediaViews";
import { CallParticipant } from "./CallParticipant";
import { CallStageHandle } from "./CallStageHandle";
import { useDmCallSpeakers } from "../messages/calls/useDmCallSpeakers";

/**
 * How long a collapsing stage stays mounted: no time without motion (the app's setting or the
 * system's), else just past the 180 ms collapse, for a collapse whose `transitionend` never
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
  return model && <div className="call-expansion" data-call-expansion="" data-expanded={open}
    inert={!expanded || undefined} aria-hidden={!expanded || undefined}
    onTransitionEnd={event => { if (!expanded && event.target === event.currentTarget) {
      setMounted(false);
    } }}>
    <div className="call-expansion-inner">{mounted && <CallStage model={model} />}</div>
  </div>;
}

function CallStage({ model }: { model: CallStripModel }) {
  const state = useCallMedia(), camera = useCamera(), watch = useWatchState();
  const dm = useDmCallSpeakers(model.scope.kind === "dm" ? model.scope.callId : "");
  const { messages } = useI18n(), mobile = isMobileRuntime();
  const { pictures, roster, watching, compact } = useMemo(() =>
    callRoster(model.people, state.cameras, camera.on && state.mode === "cameras"),
    [model.people, state.cameras, camera.on, state.mode]);
  const watchedName = model.people.find(person =>
    person.accountId === watch.sharer?.accountId)?.name;
  const picture = watch.size ?? watch.info;
  const list = mobile || compact || state.mode === "screen";
  const surface = useRef<HTMLDivElement>(null);
  return <><div ref={surface} className="call-surface" data-mobile={mobile || undefined}>
    {state.mode === "screen" ? <StreamStage name={watchedName ?? model.name} /> : <>
      <ul data-call-camera-grid="">
        {pictures.map(person => <CallParticipant key={person.key}
          person={person} scope={model.scope} dm={dm}
          compact={false} picture={<CallCameraPicture
            person={person} camera={watching.get(person.key)} />} />)}
      </ul>
      <CallCameraPager />
    </>}
    <ul className={`hub-scope-voice-stage ${list ? "hub-part-list" : "hub-part-tiles"}`}
      data-call-roster="" aria-label={messages.voice.callPeople(model.people.length)}>
      {roster.map(person => <CallParticipant key={person.key} person={person}
        scope={model.scope} dm={dm} compact={list} />)}
    </ul>
  </div>
  {!mobile && <CallStageHandle surface={surface} kind={model.scope.kind === "dm" ? "dm" : "space"}
    screen={state.mode === "screen"} ratio={picture ? picture.width / picture.height : undefined}
    content={`${state.mode}:${list}:${[...pictures, ...roster].map(person => person.key)}`} />}
  </>;
}
