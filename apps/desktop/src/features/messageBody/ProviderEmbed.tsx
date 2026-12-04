import { Square } from "lucide-react";
import { useEffect, useState, type ReactNode } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";

import { frameProvider, providerEmbedUrl, type EmbedPlan } from "./embedModel";
import { LinkPlayerPoster } from "./LinkPlayerPoster";
import { useLinkVideoBrowser } from "./linkVideoWindow";

/** The sender-embedded preview of the card's own link: its title and its picture. */
export interface ProviderEmbedPoster {
  title: string | null;
  thumbnailNode: ReactNode | null;
}

export interface ProviderEmbedViewProps {
  plan: EmbedPlan;
  playing: boolean;
  poster?: ProviderEmbedPoster;
  origin?: string;
  /** macOS opens YouTube in the system browser, with no application IPC. */
  browser?: boolean;
  onPlay(): void;
  onStop(): void;
  onOpenLink(href: string): void;
}

export function ProviderEmbedView({ plan, playing, poster = { title: null, thumbnailNode: null },
  origin = typeof window === "undefined" ? "" : window.location.origin, browser = false,
  onPlay, onStop, onOpenLink,
}: ProviderEmbedViewProps) {
  const { messages } = useI18n();
  const text = messages.messageBody.embed;
  const provider = frameProvider(plan);
  const url = providerEmbedUrl(plan, origin);
  const active = playing && !browser && url !== null;
  const spotify = plan.kind === "provider" && plan.provider === "spotify";
  return (
    <div data-scope="link-embed" data-part="root" data-kind={plan.kind}
      data-player-card="" data-state={active ? "playing" : "card"}
      className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-root"
    >
      <div data-scope="link-embed" data-part="frame"
        className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-frame"
      >
        {active ? (
          <iframe src={url}
            aria-label={text.providerPlayer(provider.label)}
            allow="autoplay; encrypted-media; picture-in-picture; fullscreen" allowFullScreen
            referrerPolicy="strict-origin-when-cross-origin"
            sandbox="allow-scripts allow-same-origin allow-presentation"
            data-scope="link-embed" data-part="player"
            className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-player"
          />
        ) : (
          <LinkPlayerPoster title={poster.title ?? text.providerTitle(provider.label)}
            provider={provider.label} glyph={provider.glyph} thumbnailNode={poster.thumbnailNode}
            label={browser ? text.openInBrowser : spotify ? text.loadPlayer : text.playVideo}
            disabled={url === null} onPlay={browser ? () => onOpenLink(plan.href) : onPlay} />
        )}
      </div>
      <span data-scope="link-embed" data-part="side"
        className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-side"
      >
        {active && <HubButton type="button" variant="link" size="xs"
          icon={<Square aria-hidden="true" />} onClick={onStop}>{text.stopVideo}</HubButton>}
        {!browser && <HubButton type="button" variant="link" size="xs"
          onClick={() => onOpenLink(plan.href)}>
          {text.openInBrowser}
        </HubButton>}
      </span>
      {(url === null || spotify) && <p data-scope="link-embed" data-part="note" data-type="caption"
        className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-note"
      >
        {url === null ? text.twitchUnsupported : text.spotifyManualPlay}
      </p>}
    </div>
  );
}

export function ProviderEmbed({ plan, poster, onOpenLink }: {
  plan: EmbedPlan; poster?: ProviderEmbedPoster; onOpenLink(href: string): void;
}) {
  const [playing, setPlaying] = useState(false);
  useEffect(() => setPlaying(false), [plan.href]);
  const browser = useLinkVideoBrowser() && plan.kind === "youtube";
  return <div data-scope="link-embed-observer"
    className="hub-has-scope hub-scope-link-embed-observer"
  >
    <ProviderEmbedView plan={plan} playing={playing} browser={browser} poster={poster}
      onPlay={() => setPlaying(true)} onStop={() => setPlaying(false)} onOpenLink={onOpenLink} />
  </div>;
}
