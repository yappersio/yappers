import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { canAutomaticallyDownloadPhoto, subscribeAutoDownloadPolicy } from "../../files/autoDownloadPolicy";

import { useI18n } from "../../../i18n/I18nProvider";
import { displayFileName } from "../../files/fileKind";
import { HubButton } from "../primitive/HubButton";
import { MediaPlayer } from "./MediaPlayer";
import { inlineAttachmentKind, loadInlineAttachment, releaseInlinePreview,
  type InlineAttachmentResult } from "./inlineAttachmentPreview";
import type { ViewerSource } from "./previewContent";
import { useVisibleAttachment } from "./useVisibleAttachment";
import { FileTypeIcon } from "./FileTypeIcon";
import { useAppearance } from "../../theme/useAppearance";
import { attachmentMetadataKey, type AttachmentFetchPurpose, type ExpectedAttachmentMetadata } from "../../files/attachmentSafety";
import { gifImage } from "./imagePreview";
import { permitsAutomaticDownload } from "../../files/localDownloadChoices";
import { useCurrentSession } from "../../../state/session/currentSession";

export interface InlineAttachmentBodyProps {
  source: ViewerSource;
  kind: "image" | "audio";
  preview: InlineAttachmentResult;
  failed: boolean;
  requested: boolean;
  onRequest(): void;
  onFailed(): void;
  onOpen(): void;
  children: ReactNode;
}

/**
 * The reserved media box always keeps the ordinary Download/Save card available. While the preview
 * loads, its slot holds the box; a preview that failed (an undecodable picture) gives the box up,
 * and the card stands alone, as for any file without a preview (#69).
 */
export function InlineAttachmentBody({ source, kind, preview, failed, requested, onRequest, onFailed,
  onOpen, children }: InlineAttachmentBodyProps) {
  const { messages } = useI18n();
  const ready = preview !== null && !failed;
  return (
    <div data-scope="inline-attachment" data-part="body" data-kind={kind} data-ready={ready ? "" : undefined}
      data-failed={failed ? "" : undefined}
      className="hub-has-scope hub-scope-inline-attachment hub-has-part hub-part-body"
    >
      {ready && (preview.kind === "image" ? (
        <button type="button" data-scope="inline-attachment" data-part="image-open"
          aria-label={messages.viewer.open(displayFileName(source.fileName))} onClick={onOpen}
          className="hub-has-scope hub-scope-inline-attachment hub-has-part hub-part-image-open"
        >
          <img src={preview.url} alt={displayFileName(source.fileName)} onError={onFailed} />
        </button>
      ) : (
        <MediaPlayer kind="audio" url={preview.url} fileName={source.fileName} onFailed={onFailed}
          filled={false} onFill={() => undefined} focusOnMount={false} startPlaying={requested} />
      ))}
      {!ready && kind === "audio" && !failed && (
        <HubButton variant="quiet" size="sm" onClick={onRequest} disabled={requested}>
          {messages.viewer.player.play}
        </HubButton>
      )}
      {!ready && !failed && kind === "image" && (
        <div data-scope="inline-attachment" data-part="placeholder" aria-hidden="true"
          className="hub-has-scope hub-scope-inline-attachment hub-has-part hub-part-placeholder"
        >
          <FileTypeIcon icon="image" />
        </div>
      )}
      <div data-scope="inline-attachment" data-part="file"
        className="hub-has-scope hub-scope-inline-attachment hub-has-part hub-part-file"
      >{children}</div>
    </div>
  );
}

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
  children: ReactNode;
}) {
  const identity = `${sourceIdentity}:${attachmentMetadataKey(source)}`;
  const downloadSession = useCurrentSession();
  const { reduced } = useAppearance();
  const kind = inlineAttachmentKind(source);
  const automaticDownloads = useSyncExternalStore(subscribeAutoDownloadPolicy, () => canAutomaticallyDownloadPhoto(trustedSender), () => false);
  const eligibleForAutomaticPreview = kind !== "image" || available || automaticDownloads;
  const imageReducedMotion = kind === "image" && gifImage(source) && reduced.motion;
  const root = useRef<HTMLDivElement>(null);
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
    if (!visible || !observed.current || kind === null || (kind === "audio" && !requested) || network.current.failed ||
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

  if (kind === null) return <>{children}</>;
  return (
    <div ref={root} data-scope="inline-attachment" data-part="root" data-kind={kind} data-failed={failed ? "" : undefined}
      className="hub-has-scope hub-scope-inline-attachment hub-has-part hub-part-root"
    >
      <InlineAttachmentBody source={source} kind={kind} preview={visible && observed.current ? preview : null} failed={failed}
        requested={requested} onRequest={() => setRequested(true)} onFailed={() => {
          network.current.failed = true;
          network.current.decodeFailed = true;
          releaseInlinePreview(preview);
          setPreview(null);
          setFailed(true);
        }} onOpen={onOpen}>
        {children}
      </InlineAttachmentBody>
    </div>
  );
}
