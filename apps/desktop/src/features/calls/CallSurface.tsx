import { useEffect, useMemo, useState } from "react";
import { useI18n } from "../../i18n/I18nProvider";
import { StreamStage } from "../screenShare/StreamStage";
import { useCamera } from "../screenShare/cameraHooks";
import { useWatchState } from "../screenShare/useScreenShare";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { useCallMedia, useCallMediaStage } from "./useCallMedia";
import { useCallStrip, type CallStripModel } from "./useCallStrip";
import { callRoster } from "./callPeopleModel";
import { CallCameraPicture, CallCameraPager } from "./CallMediaViews";
import { CallParticipant } from "./CallParticipant";

export function CallSurface() {
  const model = useCallStrip(), expanded = model?.expanded === true;
  const [open, setOpen] = useState(false), [mounted, setMounted] = useState(expanded);
  useEffect(() => {
    if (expanded) setMounted(true);
    const frame = requestAnimationFrame(() => setOpen(expanded));
    const timer = expanded ? null : setTimeout(() => setMounted(false), 180);
    return () => { cancelAnimationFrame(frame); if (timer !== null) clearTimeout(timer); };
  }, [expanded]);
  useCallMediaStage(model?.key ?? null, expanded);
  return model && <div className="call-expansion" data-call-expansion="" data-expanded={open}
    inert={!expanded || undefined} aria-hidden={!expanded || undefined}>
    <div className="call-expansion-inner">{mounted && <CallStage model={model} />}</div>
  </div>;
}

function CallStage({ model }: { model: CallStripModel }) {
  const state = useCallMedia(), camera = useCamera(), watch = useWatchState();
  const { messages } = useI18n(), mobile = isMobileRuntime();
  const { pictures, roster, watching, compact } = useMemo(() =>
    callRoster(model.people, state.cameras, camera.on && state.mode === "cameras"),
    [model.people, state.cameras, camera.on, state.mode]);
  const columns = mobile ? Math.min(2, Math.max(1, pictures.length)) : Math.max(1, pictures.length);
  const watchedName = model.people.find(person =>
    person.accountId === watch.sharer?.accountId)?.name;
  const list = mobile || compact || state.mode === "screen";
  return <div className="call-surface" data-mobile={mobile || undefined}>
    {state.mode === "screen" ? <StreamStage name={watchedName ?? model.name} /> : <>
      <ul className={mobile ? "mobile-voice-tiles" : "hub-scope-voice-stage hub-part-tiles"}
        style={{ maxInlineSize: "100%", flexWrap: "nowrap",
          gridAutoRows: "var(--call-picture-h)",
          gridTemplateColumns: `repeat(${columns},minmax(0,1fr))` }} data-call-camera-grid="">
        {pictures.map(person => <CallParticipant key={person.key}
          person={person} scope={model.scope}
          compact={false} picture={<CallCameraPicture
            person={person} camera={watching.get(person.key)} />} />)}
      </ul>
      <CallCameraPager />
    </>}
    <ul className={`hub-scope-voice-stage ${list ? "hub-part-list" : "hub-part-tiles"}`}
        data-call-roster="" aria-label={messages.voice.callPeople(model.people.length)}>
        {roster.map(person => <CallParticipant key={person.key} person={person}
          scope={model.scope} compact={list} />)}
    </ul>
  </div>;
}
