import { useEffect, useRef, useState } from "react";

import { connectLinkVideo, canLoadVideo, type VideoControl } from "../../bridge/linkVideoBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { useCurrentSession } from "../../state/session/currentSession";
import { loadConnectionPrivacy, useConnectionPrivacy } from "../connectionPrivacy/connectionPrivacyStore";
import { VIDEO_WRAPPER_ORIGIN } from "../messageBody/embedModel";
import { videoObservation, videoSource, videoAccess, videoAccessKey, answerVideoAccess, wrapperUrl, type VideoSource, type VideoState } from "./videoSource";
import { webxdcTrust } from "./webxdcTrust";

const empty = { position: 0, duration: 0, rate: 1, seekable: false, adjustable: false };
type Load = { id: number; source: VideoSource };

/** This is a sibling of the native child. No remote frame ever lives in the Yapp. */
export function WebxdcVideo({ instance, hash }: { instance: string; hash: string }) {
  const { messages } = useI18n();
  const text = messages.webxdc;
  const session = useCurrentSession();
  const { settings, error } = useConnectionPrivacy();
  const [load, setLoad] = useState<Load | null>(null);
  const [started, setStarted] = useState<Load | null>(null);
  const [failed, setFailed] = useState(false);
  const [decision, setDecision] = useState<boolean>();
  const frame = useRef<HTMLIFrameElement>(null);
  const active = useRef<Load | null>(null);
  const ready = useRef(false);
  const commands = useRef(new Map<string, VideoControl>());
  const channel = useRef<ReturnType<typeof connectLinkVideo> | null>(null);

  const privateMode = error !== null || settings?.connectionPrivacy !== "standard" || settings.readFailed;
  const accessKey = load ? videoAccessKey(hash, load.source) : null;
  const access = session && load && accessKey !== null && (settings || error)
    ? videoAccess(session, accessKey, privateMode, webxdcTrust.hasVideoNotice(hash)) : null;
  const directHostName = load?.source.kind === "direct" ? new URL(load.source.source).hostname : null;
  function answer(allow: boolean) {
    if (!session?.current() || accessKey === null) return;
    answerVideoAccess(session, accessKey, allow, privateMode);
    setDecision(allow);
  }
  function post(command: VideoControl) {
    frame.current?.contentWindow?.postMessage({ type: "watch-control", ...command }, VIDEO_WRAPPER_ORIGIN);
  }

  useEffect(() => {
    if (!session) return;
    const link = connectLinkVideo(instance, ({ id, command }) => {
      if (!session.current()) return;
      if (command.action === "load" || command.action === "close") {
        if (command.action === "close" && active.current?.id !== id) return;
        ready.current = false;
        commands.current.clear();
        setStarted(null);
        setFailed(false);
        const source = command.action === "load" ? videoSource(command.url) : null;
        active.current = source ? { source, id } : null;
        setLoad(active.current);
        if (!source && command.action === "load") link.state(id, { ...empty, phase: "invalid" });
        return;
      }
      if (id !== active.current?.id) return;
      if (ready.current) post(command);
      else commands.current.set(command.action === "play" || command.action === "pause" ? "transport" : command.action, command);
    });
    channel.current = link;
    return () => {
      link.close();
      channel.current = null;
      active.current = null;
      commands.current.clear();
      ready.current = false;
    };
  }, [instance, session]);

  useEffect(() => {
    if (load && !settings && !error) void loadConnectionPrivacy();
  }, [load, settings, error]);

  useEffect(() => {
    if (!load || !access || !session?.current() || load !== active.current) return;
    const report = (state: VideoState) => {
      if (session.current() && active.current === load) channel.current?.state(load.id, state);
    };
    if (access === "deny") {
      report({ ...empty, phase: "denied" });
      setLoad(null);
      return;
    }
    if (access !== "allow") return;
    let live = true;
    const fail = () => {
      if (!live || !session.current() || active.current !== load) return;
      live = false;
      window.clearTimeout(timeout);
      report({ ...empty, phase: "unavailable" });
      ready.current = false;
      setFailed(true);
      setStarted(null);
    };
    const timeout = window.setTimeout(fail, 25_000);
    const receive = (event: MessageEvent) => {
      if (!live || active.current !== load || !session.current()) return;
      const observation = videoObservation(event, frame.current?.contentWindow ?? null);
      if (!observation) return;
      if (observation.phase === "unavailable") { fail(); return; }
      if (observation.phase === "ready") {
        window.clearTimeout(timeout);
        ready.current = true;
        for (const command of commands.current.values()) post(command);
        commands.current.clear();
      }
      report(observation);
    };
    window.addEventListener("message", receive);
    // Even the wrapper probe waits for consent. A failed probe never opens an external browser.
    const directHost = load.source.kind === "direct" ? new URL(load.source.source).hostname : null;
    void canLoadVideo(directHost).then((available) => {
      if (!live || !session.current() || active.current !== load) return;
      if (available) setStarted(load);
      else fail();
    });
    return () => {
      live = false;
      window.clearTimeout(timeout);
      window.removeEventListener("message", receive);
    };
  }, [load, session, access, decision]);

  if (!load || !session || load !== active.current || access === "deny") return null;
  return (
    <div data-scope="webxdc-pane" data-part="video" className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-video">
      {access === "ask" ? (
        <div className="hub-has-scope hub-scope-webxdc-pane hub-has-part hub-part-download">
          <p data-type="caption">{directHostName !== null ? text.videoNoticeHost(directHostName) : text.videoNotice}</p>
          <HubButton size="sm" variant="primary" onClick={() => answer(true)}>{text.videoAllow}</HubButton>
          <HubButton size="sm" variant="secondary" onClick={() => answer(false)}>{messages.common.cancel}</HubButton>
        </div>
      ) : failed ? <p role="alert">{text.videoFailed}</p> :
        started === load && access === "allow" ? (
          <iframe key={load.id} title={messages.messageBody.embed.providerPlayer("Yappers")}
            src={wrapperUrl(load.source.kind)} allow="autoplay; encrypted-media; picture-in-picture; fullscreen"
            allowFullScreen sandbox="allow-scripts allow-same-origin allow-presentation"
            referrerPolicy="strict-origin-when-cross-origin"
            onLoad={() => {
              if (session.current() && active.current === load) {
                frame.current?.contentWindow?.postMessage({
                  type: "watch-control", action: "load", source: load.source.source,
                }, VIDEO_WRAPPER_ORIGIN);
              }
            }} ref={frame} />
        ) : <p role="status">{messages.common.loading}</p>}
    </div>
  );
}
