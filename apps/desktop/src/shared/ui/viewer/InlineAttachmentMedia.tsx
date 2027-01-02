import { useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type CSSProperties,
  type ReactNode } from "react";
import { Pause, Play } from "lucide-react";
import { useObjectUrl } from "../photo/useObjectUrl";
import { canAutomaticallyDownloadPhoto, subscribeAutoDownloadPolicy } from "../../files/autoDownloadPolicy";
import { BoundedLruCache } from "../../cache/boundedLruCache";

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
import { onStopAttachmentPlayback } from "./attachmentPlayback";
import { useVisibleAttachment } from "./useVisibleAttachment";
import { FileTypeIcon } from "./FileTypeIcon";
import { useAppearance } from "../../theme/useAppearance";
import { attachmentMetadataKey, attachmentMetadataSnapshot, type AttachmentFetchPurpose, type ExpectedAttachmentMetadata } from "../../files/attachmentSafety";
import { gifImage } from "./imagePreview";
import { previewRetryDelay } from "./previewRetry";
import { permitsAutomaticDownload } from "../../files/localDownloadChoices";
import { useCurrentSession } from "../../../state/session/currentSession";
import { useAttachmentGridTile } from "./AttachmentGrid";
import { useSenderPoster, type PosterFileRef } from "./senderPoster";
import { cachedVideoPoster, takeVideoPoster, videoPosterEligible, type VideoPoster } from "./videoPoster";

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

/** A picture's frame (test 0.0.1 #118): at most this wide and tall, at least wide enough for its band. */
const IMAGE_MAX_PX = 360;
const IMAGE_MIN_WIDTH_PX = 176;
/** A picture shorter than this, or narrower than its band, keeps the band under it, not over it. */
const BAND_OVER_MIN_PX = 96;
/** The native thumbnail's longer edge (hub-app `attachment_thumbnail`): one this long was scaled down. */
const THUMBNAIL_EDGE_PX = 256;

/** Pixel size of a picture's decoded preview. */
export interface ImageSize {
  width: number;
  height: number;
}

/**
 * The sizes pictures were drawn at, by attachment identity: a picture scrolled away and back (or
 * a message re-rendered) takes its frame at once, without a jump while it decodes again.
 */
const IMAGE_SIZE_CACHE_MAX_ENTRIES = 3_000;
const imageSizes = new BoundedLruCache<ImageSize>({
  maxEntries: IMAGE_SIZE_CACHE_MAX_ENTRIES,
  maxBytes: IMAGE_SIZE_CACHE_MAX_ENTRIES * 96,
  sizeOf: () => 96,
});

/**
 * How a preview `size` big (the native thumbnail) is drawn: `image`, the picture fitted inside
 * `IMAGE_MAX_PX` square with its ratio kept and never past its source's size (a thumbnail shorter
 * than `THUMBNAIL_EDGE_PX` is the source itself, so it stays at its natural size); `frame`, the
 * box around it, never narrower than its band; and `bandBelow`, a picture too short or too narrow
 * to carry its band, which then sits under it.
 */
export function imageFrame(size: ImageSize): { image: ImageSize; frame: ImageSize; bandBelow: boolean } {
  const fit = Math.min(IMAGE_MAX_PX / size.width, IMAGE_MAX_PX / size.height);
  const scale = Math.max(size.width, size.height) >= THUMBNAIL_EDGE_PX ? fit : Math.min(1, fit);
  const image = { width: Math.round(size.width * scale), height: Math.round(size.height * scale) };
  return { image, frame: { width: Math.max(IMAGE_MIN_WIDTH_PX, image.width), height: image.height },
    bandBelow: image.height < BAND_OVER_MIN_PX || image.width < IMAGE_MIN_WIDTH_PX };
}

function frameStyle(size: ImageSize): CSSProperties {
  const { image, frame } = imageFrame(size);
  return { "--hub-attachment-w": `${frame.width}px`, "--hub-attachment-ratio": `${frame.width} / ${frame.height}`,
    "--hub-attachment-image-w": `${image.width}px` } as CSSProperties;
}

export interface InlineAttachmentBodyProps {
  source: ViewerSource;
  kind: "image" | "video";
  preview: InlineAttachmentResult;
  /** A video's first frame, drawn from its local file; shown behind Play until it plays. */
  poster?: VideoPoster | null;
  /** The reader pressed Play: the video is loading or loaded. */
  requested: boolean;
  /** The video begins to play once it is loaded. */
  startPlaying?: boolean;
  onPlaying?(playing: boolean): void;
  /** Play is possible: the file is here, or it may be fetched. */
  playable: boolean;
  onPlay(): void;
  onFailed(): void;
  onOpen(): void;
  /** A picture decoded: its natural size, which sizes its frame. */
  onMeasured?(size: ImageSize): void;
  /** The file's card as a band, laid along the picture's lower edge or the video's upper one. */
  band: ReactNode;
}

/**
 * A picture or a video as the attachment itself (test 0.0.1 #105): a box of one size through
 * loading and decoding, with the file's band over it. A picture opens the viewer when pressed; a
 * video shows a Play button until it plays in place with the app's own controls.
 */
export function InlineAttachmentBody({ source, kind, preview, poster, requested, startPlaying, playable, onPlay, onPlaying, onFailed,
  onOpen, onMeasured, band }: InlineAttachmentBodyProps) {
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
          <img src={preview.url} alt={displayFileName(source.fileName)} decoding="async" onError={onFailed}
            onLoad={(event) => {
              const { naturalWidth: width, naturalHeight: height } = event.currentTarget;
              if (width > 0 && height > 0) onMeasured?.({ width, height });
            }} />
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
          filled={false} onFill={onOpen} focusOnMount={false} startPlaying={startPlaying} onPlaying={onPlaying} />
      ) : (
        <div data-scope="inline-attachment" data-part="placeholder"
          className="hub-has-scope hub-scope-inline-attachment hub-has-part hub-part-placeholder"
          data-poster={poster != null ? "" : undefined}
        >
          {poster != null && (
            <span aria-hidden="true" data-scope="inline-attachment" data-part="poster"
              style={{ backgroundImage: `url("${poster.url}")` }}
              className="hub-has-scope hub-scope-inline-attachment hub-has-part hub-part-poster" />
          )}
          {poster?.duration != null && (
            <span data-scope="inline-attachment" data-part="duration" data-type="meta" data-numeric=""
              className="hub-has-scope hub-scope-inline-attachment hub-has-part hub-part-duration"
            >
              {formatClock(poster.duration)}
            </span>
          )}
        </div>
      ))}
      {/* One centred mark over the well, above the tile's footer: Play (a spinner while the file
        * loads or arrives), or the video glyph alone when nothing can play yet. */}
      {kind === "video" && !ready && (playable ? (
        <span data-scope="inline-attachment" data-part="play"
          className="hub-has-scope hub-scope-inline-attachment hub-has-part hub-part-play"
        >
          <HubIconButton label={messages.viewer.player.play} size="lg" disabled={requested}
            aria-busy={requested || undefined}
            icon={requested ? <HubSpinner size={20} /> : (
              <>
                <Play aria-hidden="true" />
                <HubSpinner size={20} className="hub-inline-attachment-arriving" />
              </>
            )} onClick={onPlay} />
        </span>
      ) : (
        // Decorative: the footer names the transfer, its progress and its Cancel.
        <span aria-hidden="true" data-scope="inline-attachment" data-part="glyph"
          className="hub-has-scope hub-scope-inline-attachment hub-has-part hub-part-glyph"
        >
          {poster == null && <FileTypeIcon icon="video" />}
          <span data-scope="inline-attachment" data-part="arriving"
            className="hub-has-scope hub-scope-inline-attachment hub-has-part hub-part-arriving"
          >
            <HubSpinner size={20} />
          </span>
        </span>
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
export function InlineAttachmentMedia({ identity: sourceIdentity, automaticDownloadId, source, available, downloadable, download, thumbnail, onOpen, cancelAutomaticFetch, trustedSender = true, posterFile, children }: {
  /** Account and attachment identity; another account cannot inherit the old media URL. */
  identity: string;
  automaticDownloadId: string;
  /** A friend, or a member of a Space the reader is in: the photo policy's "Friends and my Spaces". */
  trustedSender?: boolean;
  source: ViewerSource;
  available: boolean;
  downloadable: boolean;
  download(purpose: AttachmentFetchPurpose, expected: ExpectedAttachmentMetadata): Promise<boolean>;
  /** #224: stops an automatic fetch this card started when the media leaves view or unmounts. */
  cancelAutomaticFetch?(): void;
  thumbnail?(live: () => boolean, reducedMotion: boolean): Promise<string | null>;
  onOpen(): void;
  /** The picture the video's sender made for it: another file of the message, drawn before Play. */
  posterFile?: PosterFileRef;
  children(slots: AttachmentSlots): ReactNode;
}) {
  const { messages } = useI18n();
  // In a message's picture grid the tile is one equal, cover-cropped cell, never a frame of its own.
  const inGrid = useAttachmentGridTile() !== null;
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
  const retryKey = `${identity}:${available ? 1 : 0}`;
  const [requested, setRequested] = useState(false);
  // Whether the clip plays, or begins to once its bytes are in: one press of Play, until it pauses,
  // ends, leaves view or the app locks. Bytes that load again go on only with a clip that plays.
  const playing = useRef(false);
  const release = () => {
    playing.current = false;
    setRequested(false);
  };
  const visible = useVisibleAttachment(root, observed, retryKey, release);
  useEffect(() => onStopAttachmentPlayback(release), []);
  const [preview, setPreview] = useState<InlineAttachmentResult>(null);
  // A transfer may settle before the channel publishes its new availability.
  // Keep that result for this descriptor only. Never cache a remote refusal as bad bytes.
  const network = useMemo(() => ({
    available, pending: null as Promise<boolean> | null, failed: false, attempted: false,
  }), [identity, available, downloadSession, eligibleForAutomaticPreview]);
  const [failure, setFailure] = useState<typeof network | null>(null);
  const failed = failure === network;
  const [retryTick, setRetryTick] = useState(0);
  const retry = useRef({ key: "", index: 0 });
  if (retry.current.key !== retryKey) retry.current = { key: retryKey, index: 0 };
  useLayoutEffect(() => {
    release();
    setPreview(null);
  }, [identity]);
  const facts = useRef({ source, available, downloadable, download, thumbnail });
  facts.current = { source, available, downloadable, download, thumbnail };
  const visibleRef = useRef(visible);
  visibleRef.current = visible;
  // #224: whether this card's current fetch is automatic and still running; a manual download is
  // never cancelled by the card leaving view.
  const automaticFetch = useRef<(() => void) | null>(null);
  const cancelAutomaticFetchRef = useRef(cancelAutomaticFetch);
  cancelAutomaticFetchRef.current = cancelAutomaticFetch;
  function cancelAutomatic() {
    automaticFetch.current?.();
    automaticFetch.current = null;
  }
  // A real unmount cancels after the commit; StrictMode's immediate remount clears the timer first,
  // so its simulated unmount never stops a fetch the next setup reuses.
  const unmountCancel = useRef(0);
  useEffect(() => {
    window.clearTimeout(unmountCancel.current);
    return () => {
      unmountCancel.current = window.setTimeout(() => {
        if (automaticFetch.current) cancelAutomatic();
      }, 0);
    };
  }, []);
  const [seenAvailable, setSeenAvailable] = useState(available);
  if (seenAvailable !== available) {
    setSeenAvailable(available);
    setPreview(null);
    if (!available) release();
  }
  const [seenIdentity, setSeenIdentity] = useState(identity);
  if (seenIdentity !== identity) {
    setSeenIdentity(identity);
    setPreview(null);
    setRequested(false);
  }
  const [imageSize, setImageSize] = useState(() => imageSizes.get(identity) ?? null);
  const [sizedIdentity, setSizedIdentity] = useState(identity);
  if (sizedIdentity !== identity) {
    setSizedIdentity(identity);
    setImageSize(imageSizes.get(identity) ?? null);
  }
  function measured(size: ImageSize) {
    imageSizes.set(identity, size);
    setImageSize((known) => known?.width === size.width && known.height === size.height ? known : size);
  }
  const [seenMotion, setSeenMotion] = useState(imageReducedMotion);
  if (seenMotion !== imageReducedMotion) { setSeenMotion(imageReducedMotion); setPreview(null); }

  useEffect(() => {
    setPreview(null);
    if (!visible || !observed.current || kind === null || (kind !== "image" && !requested) || network.failed ||
      (!available && !downloadable) || !eligibleForAutomaticPreview) return undefined;
    let live = true;
    let held: InlineAttachmentResult = null;
    let retryTimer = 0;
    const current = facts.current;
    const scheduleRetry = () => {
      const delay = previewRetryDelay(retry.current.index);
      if (delay === null) return false;
      retry.current.index += 1;
      retryTimer = window.setTimeout(() => {
        if (live) setRetryTick((tick) => tick + 1);
      }, delay);
      return true;
    };
    const fetch = network.available ? undefined : async (purpose: AttachmentFetchPurpose, expected: ExpectedAttachmentMetadata) => {
      if (purpose === "automatic" && (kind !== "image" || !canAutomaticallyDownloadPhoto(trustedSender) ||
        !permitsAutomaticDownload(downloadSession, automaticDownloadId))) return false;
      if (network.pending !== null) return network.pending;
      if (!current.downloadable || network.attempted) return false;
      network.attempted = true;
      const stop = cancelAutomaticFetchRef.current;
      const cancel = () => {
        network.attempted = false;
        network.pending = null;
        stop?.();
      };
      if (purpose === "automatic") automaticFetch.current = cancel;
      const pending = current.download(purpose, expected).then((ok) => {
        if (ok && network.pending === pending) network.available = true;
        return ok;
      }).finally(() => {
        if (network.pending === pending) network.pending = null;
        if (automaticFetch.current === cancel) automaticFetch.current = null;
      });
      network.pending = pending;
      return network.pending;
    };
    const thumbnail = current.thumbnail === undefined ? undefined : async () =>
      current.thumbnail!(() => live && current.source.actionTarget?.isCurrent() !== false, imageReducedMotion);
    void loadInlineAttachment(current.source, fetch,
      () => live && current.source.actionTarget?.isCurrent() !== false, thumbnail).then((result) => {
      if (!live) {
        releaseInlinePreview(result);
        return;
      }
      held = result;
      setPreview(result);
      if (result !== null) retry.current.index = 0;
      if (result === null) {
        // No bytes yet (waiting for the origin, policy, a cancellation or
        // another fetch). Keep observing the mounted tile for the next update.
        if (kind === "image" && !network.available) return;
        if (kind === "image" && scheduleRetry()) return;
        network.failed = true;
        setFailure(network);
      }
    });
    return () => {
      live = false;
      window.clearTimeout(retryTimer);
      if (!visibleRef.current) {
        cancelAutomatic();
        if (!network.available) network.attempted = false;
      }
      releaseInlinePreview(held);
      setPreview(null);
    };
  }, [network, visible, identity, kind, requested, available, downloadable, imageReducedMotion, eligibleForAutomaticPreview, downloadSession, automaticDownloadId, trustedSender, retryTick]);

  // A video that is on this device shows its first frame before Play; a remote one is never
  // fetched for a poster.
  const [poster, setPoster] = useState(() => cachedVideoPoster(identity) ?? null);
  const posterUrl = useObjectUrl(poster?.blob ?? null);
  useEffect(() => {
    const known = cachedVideoPoster(identity);
    if (known !== undefined) {
      setPoster(known);
      return undefined;
    }
    setPoster(null);
    if (kind !== "video" || !visible || !observed.current || !videoPosterEligible(source, available)) return undefined;
    let live = true;
    void takeVideoPoster(identity, source, () => live).then((taken) => { if (live) setPoster(taken); });
    return () => { live = false; };
    // The poster follows the file's identity and presence, not every render of its source object.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [identity, kind, visible, available]);

  // Prefer the locally decoded frame once available.
  const senderPoster = useSenderPoster(posterFile, kind === "video" && visible && observed.current, automaticDownloads, downloadSession);
  const shownPoster = poster && posterUrl ? { ...poster, url: posterUrl } : senderPoster;

  const shown = visible && observed.current ? preview : null;
  const audioUrl = shown?.kind === "audio" ? shown.url : undefined;
  const audioUrlNow = useRef(audioUrl);
  audioUrlNow.current = audioUrl;
  // A pill that gave its bytes up pauses too: only a pause of loaded bytes is the reader's.
  const sound = useMediaSnapshot(audio, () => fail(), (now) => { if (audioUrlNow.current !== undefined) playing.current = now; });
  // The reader pressed Play before the bytes were in: the pill plays them once they are.
  // Scrolled away, the pill gives its bytes up and stops.
  useEffect(() => {
    if (audioUrl === undefined) audio.current?.pause();
    else if (playing.current) void audio.current?.play().catch(() => undefined);
  }, [audioUrl]);

  function fail() {
    network.failed = true;
    releaseInlinePreview(preview);
    setPreview(null);
    setFailure(network);
  }

  /** Inside the budget the file plays here; past it the viewer plays it, once it is on this device. */
  function play() {
    if (kind !== null) {
      playing.current = true;
      setRequested(true);
    } else if (available) onOpen();
    else if (downloadable) void download("manual", attachmentMetadataSnapshot(source));
  }

  const playable = available || downloadable;
  const sized = !inGrid && presentation === "image" && imageSize !== null;
  if (presentation === "file" || (failed && presentation !== "text" && presentation !== "video")) return <>{children({ variant: "row" })}</>;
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
        {playable ? (
          <HubIconButton label={sound.playing ? player.pause : player.play} size="md" disabled={busy}
            aria-busy={busy || undefined}
            icon={busy ? <HubSpinner size={16} /> : sound.playing ? <Pause aria-hidden="true" /> : <Play aria-hidden="true" />}
            onClick={() => {
              const element = audio.current;
              if (audioUrl === undefined || element === null) play();
              else if (element.paused || element.ended) void element.play().catch(() => undefined);
              else element.pause();
            }} />
        ) : <FileTypeIcon icon="audio" />}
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
      data-sized={sized ? "" : undefined}
      data-grid={inGrid ? "" : undefined}
      data-band={sized && imageFrame(imageSize).bandBelow ? "below" : undefined}
      style={sized ? frameStyle(imageSize) : undefined}
      className="hub-has-scope hub-scope-inline-attachment hub-has-part hub-part-root"
    >
      <InlineAttachmentBody source={source} kind={presentation} preview={shown} poster={failed ? null : shownPoster} requested={requested}
        startPlaying={playing.current} onPlaying={(now) => { playing.current = now; }}
        playable={playable && !failed} onPlay={play} onFailed={fail} onOpen={onOpen} onMeasured={measured}
        band={children({ variant: "band" })} />
    </div>
  );
}
