import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { Pause, Play } from "lucide-react";
import { canAutomaticallyDownloadPhoto, subscribeAutoDownloadPolicy } from "../../files/autoDownloadPolicy";

import { useI18n } from "../../../i18n/I18nProvider";
import { displayFileName } from "../../files/fileKind";
import { HubIconButton } from "../primitive/HubButton";
import { HubSlider } from "../primitive/HubSlider";
import { HubSpinner } from "../primitive/HubSpinner";
import type { AttachmentCardVariant } from "../composite/HubAttachmentCard";
import { MediaPlayer, useMediaSnapshot } from "./MediaPlayer";
import { formatClock, hasDuration } from "./mediaModel";
import { attachmentPresentation, inlineAttachmentKind, loadInlineAttachment, releaseInlinePreview,
  type InlineAttachmentResult } from "./inlineAttachmentPreview";
import { InlineTextPreview } from "./InlineTextPreview";
import type { ViewerSource } from "./previewContent";
import { useVisibleAttachment } from "./useVisibleAttachment";
import { FileTypeIcon } from "./FileTypeIcon";
import { useAppearance } from "../../theme/useAppearance";
import { attachmentMetadataKey, attachmentMetadataSnapshot, type AttachmentFetchPurpose, type ExpectedAttachmentMetadata } from "../../files/attachmentSafety";
import { gifImage } from "./imagePreview";
import { permitsAutomaticDownload } from "../../files/localDownloadChoices";
import { useCurrentSession } from "../../../state/session/currentSession";

/**
 * What the file's card takes from the media it belongs to (`HubAttachmentCard`'s slots): a band
 * along a picture's or a video's edge, or a row that may carry an audio player or a text preview.
 */
export interface AttachmentSlots {
  variant: AttachmentCardVariant;
  lead?: ReactNode;
  detail?: ReactNode;
  tools?: ReactNode;
  below?: ReactNode;
}

export interface InlineAttachmentBodyProps {
  source: ViewerSource;
  kind: "image" | "video";
  preview: InlineAttachmentResult;
  /** The reader pressed Play: the video is loading or plays. */
  requested: boolean;
  /** Play is possible: the file is here, or it may be fetched. */
  playable: boolean;
  onPlay(): void;
  onFailed(): void;
  onOpen(): void;
  /** The file's card as a band, laid along the picture's lower edge or the video's upper one. */
  band: ReactNode;
}

/**
 * A picture or a video as the attachment itself (test 0.0.1 #105): a box of one size through
 * loading and decoding, with the file's band over it. A picture opens the viewer when pressed; a
 * video shows a Play button until it plays in place with the app's own controls.
 */
export function InlineAttachmentBody({ source, kind, preview, requested, playable, onPlay, onFailed, onOpen,
  band }: InlineAttachmentBodyProps) {
  const { messages } = useI18n();
  const ready = preview !== null;
  return (
    <div data-scope="inline-attachment" data-part="body" data-kind={kind} data-ready={ready ? "" : undefined}
      className="hub-has-scope hub-scope-inline-attachment hub-has-part hub-part-body"
    >
      {kind === "image" && (ready ? (
        <button type="button" data-scope="inline-attachment" data-part="image-open"
          aria-label={messages.viewer.open(displayFileName(source.fileName))} onClick={onOpen}
          className="hub-has-scope hub-scope-inline-attachment hub-has-part hub-part-image-open"
        >
          <img src={preview.url} alt={displayFileName(source.fileName)} decoding="async" onError={onFailed} />
        </button>
      ) : (
        <div data-scope="inline-attachment" data-part="placeholder" aria-hidden="true"
          className="hub-has-scope hub-scope-inline-attachment hub-has-part hub-part-placeholder"
        >
          <FileTypeIcon icon="image" />
        </div>
      ))}
      {kind === "video" && (ready ? (
        <MediaPlayer kind="video" url={preview.url} fileName={source.fileName} onFailed={onFailed}
          filled={false} onFill={onOpen} focusOnMount={false} startPlaying={requested} />
      ) : (
        <div data-scope="inline-attachment" data-part="placeholder"
          className="hub-has-scope hub-scope-inline-attachment hub-has-part hub-part-placeholder"
        >
          <span data-scope="inline-attachment" data-part="play"
            className="hub-has-scope hub-scope-inline-attachment hub-has-part hub-part-play"
          >
            <HubIconButton label={messages.viewer.player.play} size="lg" disabled={!playable || requested}
              aria-busy={requested || undefined}
              icon={requested ? <HubSpinner size={20} /> : <Play aria-hidden="true" />} onClick={onPlay} />
          </span>
        </div>
      ))}
      <div data-scope="inline-attachment" data-part="band"
        className="hub-has-scope hub-scope-inline-attachment hub-has-part hub-part-band"
      >{band}</div>
    </div>
  );
}

/**
 * Draws one file of a message the way its kind reads best and hands the card its slots
 * (`children`): an image or a video gets its box with the card as a band over it, audio a player
 * pill, a small text file a preview toggle, anything else a plain row. Images load on their own
 * by the photo policy; audio and video only once the reader presses Play, inside the inline
 * budget, and past it Play opens the viewer (or downloads the file first). A preview that fails
 * to decode gives its box up, and the card stands alone as a row (#69).
 */
export function InlineAttachmentMedia({ identity: sourceIdentity, automaticDownloadId, source, available, downloadable, download, thumbnail, onOpen, trustedSender = true, children }: {
  /** Account and attachment identity; another account cannot inherit the old media URL. */
  identity: string;
  automaticDownloadId: string;
  /** A friend, or a member of a Space the reader is in: the photo policy's "Friends and my Spaces". */
  trustedSender?: boolean;
  source: ViewerSource;
  available: boolean;
  downloadable: boolean;
  download(purpose: AttachmentFetchPurpose, expected: ExpectedAttachmentMetadata): Promise<boolean>;
  thumbnail?(live: () => boolean, reducedMotion: boolean): Promise<string | null>;
  onOpen(): void;
  children(slots: AttachmentSlots): ReactNode;
}) {
  const { messages } = useI18n();
  const player = messages.viewer.player;
  const identity = `${sourceIdentity}:${attachmentMetadataKey(source)}`;
  const downloadSession = useCurrentSession();
  const { reduced } = useAppearance();
  const presentation = attachmentPresentation(source);
  const kind = inlineAttachmentKind(source);
  const automaticDownloads = useSyncExternalStore(subscribeAutoDownloadPolicy, () => canAutomaticallyDownloadPhoto(trustedSender), () => false);
  const eligibleForAutomaticPreview = kind !== "image" || available || automaticDownloads;
  const imageReducedMotion = kind === "image" && gifImage(source) && reduced.motion;
  const root = useRef<HTMLDivElement>(null);
  const audio = useRef<HTMLAudioElement>(null);
  const observed = useRef(false);
  const visible = useVisibleAttachment(root, observed, identity);
  const [requested, setRequested] = useState(false);
  const [preview, setPreview] = useState<InlineAttachmentResult>(null);
  const [failed, setFailed] = useState(false);
  useLayoutEffect(() => {
    setRequested(false);
    setPreview(null);
  }, [identity]);
  const facts = useRef({ source, available, downloadable, download, thumbnail });
  facts.current = { source, available, downloadable, download, thumbnail };
  const network = useRef<{ identity: string; attempted: boolean; available: boolean;
    pending: Promise<boolean> | null; failed: boolean; decodeFailed: boolean; lastAvailable: boolean; epoch: number }>({
    identity, attempted: false, available, pending: null, failed: false, decodeFailed: false, lastAvailable: available, epoch: 0,
  });
  if (network.current.identity !== identity) {
    network.current = { identity, attempted: false, available, pending: null, failed: false,
      decodeFailed: false, lastAvailable: available, epoch: 0 };
  }
  if (network.current.lastAvailable !== available) {
    network.current.lastAvailable = available;
    network.current.available = available;
    network.current.pending = null;
    network.current.epoch += 1;
    // Manual Download can recover a failed automatic request; immutable undecodable bytes stay a card.
    if (available && !network.current.decodeFailed) network.current.failed = false;
  }
  const [seenAvailable, setSeenAvailable] = useState(available);
  if (seenAvailable !== available) {
    setSeenAvailable(available);
    setPreview(null);
    setFailed(network.current.failed);
    if (!available) setRequested(false);
  }
  const [seenIdentity, setSeenIdentity] = useState(identity);
  if (seenIdentity !== identity) {
    setSeenIdentity(identity);
    setPreview(null);
    setFailed(false);
    setRequested(false);
  }
  const [seenMotion, setSeenMotion] = useState(imageReducedMotion);
  if (seenMotion !== imageReducedMotion) { setSeenMotion(imageReducedMotion); setPreview(null); }

  useEffect(() => {
    setPreview(null);
    if (!visible || !observed.current || kind === null || (kind !== "image" && !requested) || network.current.failed ||
      (!available && !downloadable) || !eligibleForAutomaticPreview) return undefined;
    let live = true;
    let held: InlineAttachmentResult = null;
    const current = facts.current;
    const networkState = network.current;
    const epoch = networkState.epoch;
    const fetch = networkState.available ? undefined : async (purpose: AttachmentFetchPurpose, expected: ExpectedAttachmentMetadata) => {
      if (purpose === "automatic" && (kind !== "image" || !canAutomaticallyDownloadPhoto(trustedSender) ||
        !permitsAutomaticDownload(downloadSession, automaticDownloadId))) return false;
      if (networkState.pending !== null) return networkState.pending;
      if (!current.downloadable || networkState.attempted) return false;
      networkState.attempted = true;
      networkState.pending = current.download(purpose, expected).then((ok) => {
        if (ok && networkState.epoch === epoch) networkState.available = true;
        return ok;
      });
      return networkState.pending;
    };
    const thumbnail = current.thumbnail === undefined ? undefined : async () => {
      const result = await current.thumbnail!(() => live && current.source.actionTarget?.isCurrent() !== false, imageReducedMotion);
      if (result === null && live) networkState.decodeFailed = true;
      return result;
    };
    void loadInlineAttachment(current.source, fetch,
      () => live && current.source.actionTarget?.isCurrent() !== false, thumbnail).then((result) => {
      if (!live) {
        releaseInlinePreview(result);
        return;
      }
      held = result;
      setPreview(result);
      setFailed(result === null);
      if (result === null) networkState.failed = true;
    });
    return () => {
      live = false;
      releaseInlinePreview(held);
      setPreview(null);
    };
  }, [visible, identity, kind, requested, available, downloadable, imageReducedMotion, eligibleForAutomaticPreview, downloadSession, automaticDownloadId, trustedSender]);

  const shown = visible && observed.current ? preview : null;
  const audioUrl = shown?.kind === "audio" ? shown.url : undefined;
  const sound = useMediaSnapshot(audio, () => fail());
  // The reader pressed Play before the bytes were in: the pill plays them once they are.
  // Scrolled away, the pill gives its bytes up and stops.
  useEffect(() => {
    if (audioUrl === undefined) audio.current?.pause();
    else if (requested) void audio.current?.play().catch(() => undefined);
  }, [audioUrl, requested]);

  function fail() {
    network.current.failed = true;
    network.current.decodeFailed = true;
    releaseInlinePreview(preview);
    setPreview(null);
    setFailed(true);
  }

  /** Inside the budget the file plays here; past it the viewer plays it, once it is on this device. */
  function play() {
    if (kind !== null) setRequested(true);
    else if (available) onOpen();
    else if (downloadable) void download("manual", attachmentMetadataSnapshot(source));
  }

  const playable = available || downloadable;
  if (presentation === "file" || (failed && presentation !== "text")) return <>{children({ variant: "row" })}</>;
  if (presentation === "text") {
    return (
      <InlineTextPreview source={source} available={available} downloadable={downloadable} download={download}>
        {children}
      </InlineTextPreview>
    );
  }
  if (presentation === "audio") {
    const busy = requested && audioUrl === undefined;
    const known = hasDuration(sound.duration);
    const lead = (
      <>
        <audio ref={audio} src={audioUrl} preload="metadata" />
        <HubIconButton label={sound.playing ? player.pause : player.play} size="md" disabled={!playable || busy}
          aria-busy={busy || undefined}
          icon={busy ? <HubSpinner size={16} /> : sound.playing ? <Pause aria-hidden="true" /> : <Play aria-hidden="true" />}
          onClick={() => {
            const element = audio.current;
            if (audioUrl === undefined || element === null) play();
            else if (element.paused || element.ended) void element.play().catch(() => undefined);
            else element.pause();
          }} />
      </>
    );
    const detail = (
      <span data-scope="inline-attachment" data-part="seek"
        className="hub-has-scope hub-scope-inline-attachment hub-has-part hub-part-seek"
      >
        <HubSlider label={player.seek} value={known ? Math.min(sound.time, sound.duration) : 0} min={0}
          max={known ? sound.duration : 1} step={0.25} disabled={!known}
          format={(value) => player.position(formatClock(value), formatClock(sound.duration))}
          onValueChange={(seconds) => { if (audio.current !== null) audio.current.currentTime = seconds; }} />
      </span>
    );
    const tools = (
      <span data-scope="inline-attachment" data-part="time" data-type="meta" data-numeric=""
        className="hub-has-scope hub-scope-inline-attachment hub-has-part hub-part-time"
      >
        {formatClock(sound.playing || sound.time > 0 ? sound.time : sound.duration)}
      </span>
    );
    return (
      <div ref={root} data-scope="inline-attachment" data-part="root" data-kind="audio"
        className="hub-has-scope hub-scope-inline-attachment hub-has-part hub-part-root"
      >
        {children({ variant: "row", lead, detail, tools })}
      </div>
    );
  }
  return (
    <div ref={root} data-scope="inline-attachment" data-part="root" data-kind={presentation}
      className="hub-has-scope hub-scope-inline-attachment hub-has-part hub-part-root"
    >
      <InlineAttachmentBody source={source} kind={presentation} preview={shown} requested={requested}
        playable={playable} onPlay={play} onFailed={fail} onOpen={onOpen} band={children({ variant: "band" })} />
    </div>
  );
}
