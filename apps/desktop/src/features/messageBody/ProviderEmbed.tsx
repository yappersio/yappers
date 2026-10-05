import { Square } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { useStore } from "zustand";

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";

import { frameProvider, providerEmbedUrl, type FramePlan } from "./embedModel";
import { createLinkMetadataController, type LinkPosterState } from "./linkMetadataController";
import { LinkPlayerPoster } from "./LinkPlayerPoster";
import { usePreviewsEnabled } from "./linkPolicyStore";
import {
  createLinkVideoWindow,
  linkVideoWindowDependencies,
  useLinkVideoWindow,
  type LinkVideoWindow,
} from "./linkVideoWindow";
import { useSeen } from "./useSeen";

export interface ProviderEmbedViewProps {
  plan: FramePlan;
  playing: boolean;
  poster?: LinkPosterState;
  origin?: string;
  /** The video plays in a window of its own (YouTube on macOS), not in a frame here. */
  windowed?: boolean;
  onPlay(): void;
  onStop(): void;
  onOpenLink(href: string): void;
}

export function ProviderEmbedView({ plan, playing, poster = { title: null, thumbnail: null },
  origin = typeof window === "undefined" ? "" : window.location.origin, windowed = false,
  onPlay, onStop, onOpenLink,
}: ProviderEmbedViewProps) {
  const { messages } = useI18n();
  const text = messages.messageBody.embed;
  const provider = frameProvider(plan);
  const url = providerEmbedUrl(plan, origin);
  const active = playing && url !== null;
  const spotify = plan.kind === "provider" && plan.provider === "spotify";
  return (
    <div data-scope="link-embed" data-part="root" data-kind={plan.kind}
      data-player-card="" data-state={active ? "playing" : "card"}
      className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-root"
    >
      <div data-scope="link-embed" data-part="frame"
        className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-frame"
      >
        {active && windowed ? (
          <LinkPlayerPoster title={poster.title ?? text.providerTitle(provider.label)}
            provider={provider.label} glyph={provider.glyph} thumbnail={poster.thumbnail}
            label={text.playingInWindow} disabled onPlay={onPlay} />
        ) : active ? (
          <iframe src={url} title={text.providerPlayer(provider.label)}
            aria-label={text.providerPlayer(provider.label)}
            allow="autoplay; encrypted-media; picture-in-picture; fullscreen" allowFullScreen
            referrerPolicy="strict-origin-when-cross-origin"
            sandbox="allow-scripts allow-same-origin allow-presentation"
            data-scope="link-embed" data-part="player"
            className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-player"
          />
        ) : (
          <LinkPlayerPoster title={poster.title ?? text.providerTitle(provider.label)}
            provider={provider.label} glyph={provider.glyph} thumbnail={poster.thumbnail}
            label={spotify ? text.loadPlayer : text.playVideo} disabled={url === null} onPlay={onPlay} />
        )}
      </div>
      <span data-scope="link-embed" data-part="side"
        className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-side"
      >
        {active && <HubButton type="button" variant="link" size="xs"
          icon={<Square aria-hidden="true" />} onClick={onStop}>{text.stopVideo}</HubButton>}
        <HubButton type="button" variant="link" size="xs" onClick={() => onOpenLink(plan.href)}>
          {text.openInBrowser}
        </HubButton>
      </span>
      {(url === null || spotify) && <p data-scope="link-embed" data-part="note" data-type="caption"
        className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-note"
      >
        {url === null ? text.twitchUnsupported : text.spotifyManualPlay}
      </p>}
      {active && windowed && <p data-scope="link-embed" data-part="note" data-type="caption"
        className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-note"
      >
        {text.playingInWindow}
      </p>}
    </div>
  );
}

export function ProviderEmbed({ plan, onOpenLink }: {
  plan: FramePlan; onOpenLink(href: string): void;
}) {
  const { ref, seen } = useSeen<HTMLDivElement>();
  const previews = usePreviewsEnabled();
  const [playing, setPlaying] = useState(false);
  const metadata = useMemo(() => createLinkMetadataController({ href: plan.href }), [plan.href]);
  useEffect(() => metadata.load(previews && seen), [metadata, previews, seen]);
  useEffect(() => setPlaying(false), [plan.href]);
  const poster = useStore(metadata.store);
  // macOS: YouTube plays in a window of its own, which goes with this embed.
  const windowed = useLinkVideoWindow() && plan.kind === "youtube";
  const videoWindow = useRef<LinkVideoWindow | null>(null);
  useEffect(() => {
    if (!windowed) return undefined;
    const current = createLinkVideoWindow(linkVideoWindowDependencies(), () => setPlaying(false));
    videoWindow.current = current;
    return () => {
      current.dispose();
      if (videoWindow.current === current) videoWindow.current = null;
    };
  }, [windowed, plan.href]);
  const play = () => {
    if (!windowed || plan.kind !== "youtube") {
      setPlaying(true);
      return;
    }
    const current = videoWindow.current;
    if (current === null) return;
    void current.play({ videoId: plan.videoId, start: plan.start }).then((opened) => {
      if (opened) setPlaying(true);
    });
  };
  const stop = () => {
    videoWindow.current?.stop();
    setPlaying(false);
  };
  return <div ref={ref} data-scope="link-embed-observer"
    className="hub-has-scope hub-scope-link-embed-observer"
  >
    <ProviderEmbedView plan={plan} playing={playing} windowed={windowed}
      poster={previews ? poster : { title: null, thumbnail: null }}
      onPlay={play} onStop={stop} onOpenLink={onOpenLink} />
  </div>;
}
