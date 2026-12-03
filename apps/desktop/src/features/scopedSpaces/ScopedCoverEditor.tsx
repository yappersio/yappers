import { ImagePlus, Trash2 } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import type { ScopedCoverSummary, ScopedCoverWrite } from "../../bridge/scopedCoverBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { PHOTO_ACCEPT } from "../../shared/ui/photo/PhotoCropDialog";
import type { ImageSnapshot } from "../../shared/ui/photo/imageLoader";
import { readPhoto, type PhotoSource } from "../../shared/ui/photo/photoSource";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubFileTrigger } from "../../shared/ui/primitive/HubFileTrigger";

import { CoverFocalPicker } from "./CoverFocalPicker";
import {
  canvasCoverEncoder,
  CENTER_FOCAL,
  coverBase64,
  coverCrop,
  encodeCover,
  focalInCrop,
  type CoverFocal,
} from "./coverEncoding";
import type { ScopedActionResult } from "./scopedSpaceActions";

/** A picture chosen to become the cover: decoded here, with a preview URL, and where it is kept in view. */
interface Pending {
  source: PhotoSource;
  previewUrl: string;
  focal: CoverFocal;
}

type Busy = "reading" | "preparing" | "saving" | "removing";

/**
 * The editor of a Space banner or a channel cover (the parent decides who sees it): the picture
 * with its focal point, Choose or Replace image, Save, and Remove behind a confirmation. A new
 * picture is decoded here, cropped to a 4:1 band around the focal point and re-encoded as a JPEG
 * of at most 1600 x 400 and 400 KB, so nothing of the original file but its pixels is sent
 * (`coverEncoding.ts`). With no new picture, moving the focal point alone saves without sending
 * an image. The parent keys it by Space or channel, so nothing pending carries over to another.
 */
export function ScopedCoverEditor({ kind, cover, image, onSave, onClear, toastKey }: {
  kind: "banner" | "cover";
  /** The cover the summary holds now; `null` for none. */
  cover: ScopedCoverSummary | null;
  /** The stored picture as the loader holds it. */
  image: ImageSnapshot;
  onSave(write: ScopedCoverWrite): Promise<ScopedActionResult>;
  onClear(): Promise<ScopedActionResult>;
  toastKey: string;
}) {
  const { messages } = useI18n();
  const text = messages.covers;
  const photos = messages.photos;
  const errors = messages.scopedSpaces;
  const confirm = useConfirm();
  const banner = kind === "banner";
  const [pending, setPending] = useState<Pending | null>(null);
  const [draft, setDraft] = useState<CoverFocal | null>(null);
  const [busy, setBusy] = useState<Busy | null>(null);
  const [error, setError] = useState<string | null>(null);
  const mounted = useRef(true);
  const previewUrl = pending?.previewUrl ?? null;
  const sourceBitmap = pending?.source.bitmap ?? null;
  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);
  useEffect(() => {
    if (previewUrl === null) return undefined;
    return () => URL.revokeObjectURL(previewUrl);
  }, [previewUrl]);
  useEffect(() => {
    if (sourceBitmap === null) return undefined;
    return () => sourceBitmap.close();
  }, [sourceBitmap]);

  const stored: CoverFocal | null = cover === null ? null : { x: cover.focalX, y: cover.focalY };
  const focal = pending?.focal ?? draft ?? stored ?? CENTER_FOCAL;
  const focalDirty = pending === null && draft !== null && stored !== null && (draft.x !== stored.x || draft.y !== stored.y);
  const working = busy !== null;

  async function pick(files: FileList) {
    const file = files[0];
    if (file === undefined || working) return;
    setBusy("reading");
    setError(null);
    const read = await readPhoto(file);
    if (!mounted.current) {
      if (read.kind === "read") read.source.bitmap.close();
      return;
    }
    setBusy(null);
    if (read.kind === "failed") {
      setError(photos.readError(read.error));
      return;
    }
    setDraft(null);
    setPending({ source: read.source, previewUrl: URL.createObjectURL(file), focal: CENTER_FOCAL });
  }

  function finish(result: ScopedActionResult) {
    if (!mounted.current) return;
    setBusy(null);
    if (!result.ok) {
      setError(errors.errorMessage(result.errorCode));
      return;
    }
    setPending(null);
    setDraft(null);
    toast.show({ tone: "positive", title: text.saved(banner), dedupeKey: toastKey, owner: "space-settings" });
  }

  async function save() {
    if (working) return;
    setError(null);
    if (pending === null) {
      if (!focalDirty) return;
      setBusy("saving");
      finish(await onSave({ imageBase64: null, focalX: focal.x, focalY: focal.y }));
      return;
    }
    setBusy("preparing");
    const crop = coverCrop(pending.source.size, pending.focal);
    const encoded = await encodeCover(canvasCoverEncoder(pending.source.bitmap, crop), crop.width);
    if (!mounted.current) return;
    if (encoded.kind === "failed") {
      setBusy(null);
      setError(text.encodeError(encoded.reason));
      return;
    }
    const inCrop = focalInCrop(pending.source.size, crop, pending.focal);
    setBusy("saving");
    finish(await onSave({ imageBase64: coverBase64(encoded.bytes), focalX: inCrop.x, focalY: inCrop.y }));
  }

  async function remove() {
    if (working) return;
    setBusy("removing");
    setError(null);
    try {
      await confirm({
        title: text.removeTitle(banner),
        description: text.removeDetail(banner),
        confirmLabel: text.removeConfirm(banner),
        tone: "danger",
        action: async () => {
          const result = await onClear();
          if (!result.ok) return { ok: false, message: errors.errorMessage(result.errorCode) };
          if (mounted.current) {
            setPending(null);
            setDraft(null);
          }
          toast.show({ tone: "positive", title: text.removed(banner), dedupeKey: toastKey, owner: "space-settings" });
          return { ok: true };
        },
      });
    } finally {
      if (mounted.current) setBusy(null);
    }
  }

  const shownUrl = pending?.previewUrl ?? image.url;
  const shownSize = pending?.source.size ?? (cover === null ? null : { width: cover.pixelWidth, height: cover.pixelHeight });
  const crop = pending === null ? undefined : coverCrop(pending.source.size, pending.focal);
  const band = pending === null || crop === undefined ? undefined : {
    x: crop.x / pending.source.size.width, y: crop.y / pending.source.size.height,
    width: crop.width / pending.source.size.width, height: crop.height / pending.source.size.height,
  };
  const waiting = cover !== null && pending === null && image.url === null;
  const status = busy === "reading" ? text.opening
    : busy === "preparing" ? text.preparing
      : busy === "saving" ? text.saving
        : error !== null ? error
          : waiting ? (image.status === "failed" ? text.failed : text.loading)
            : null;

  return (
    <section data-scope="cover-editor" data-part="root" data-kind={kind} aria-busy={working || undefined}
      aria-label={banner ? text.bannerLabel : text.coverLabel}
      className="hub-has-scope hub-scope-cover-editor hub-has-part hub-part-root"
    >
      <b data-scope="cover-editor" data-part="label" className="hub-has-scope hub-scope-cover-editor hub-has-part hub-part-label">
        {banner ? text.bannerLabel : text.coverLabel}
      </b>
      <p data-scope="cover-editor" data-part="hint" data-type="caption"
        className="hub-has-scope hub-scope-cover-editor hub-has-part hub-part-hint">
        {banner ? text.bannerHint : text.coverHint}
      </p>
      {shownUrl !== null && shownSize !== null && (
        <CoverFocalPicker imageUrl={shownUrl} aspectRatio={shownSize.width / shownSize.height} focal={focal} band={band}
          label={text.focalLabel} valueText={text.focalValue(focal.x, focal.y)} help={text.focalHelp} disabled={working}
          onChange={(next) => (pending === null ? setDraft(next) : setPending({ ...pending, focal: next }))} />
      )}
      <div data-scope="cover-editor" data-part="actions" className="hub-has-scope hub-scope-cover-editor hub-has-part hub-part-actions">
        <HubFileTrigger
          label={cover === null && pending === null ? text.choose : text.replace}
          icon={<ImagePlus aria-hidden="true" size={14} />}
          size="sm"
          accept={PHOTO_ACCEPT}
          busy={working}
          onFiles={(files) => void pick(files)}
        />
        {(pending !== null || focalDirty) && (
          <HubButton type="button" variant="primary" size="sm" disabled={working} onClick={() => void save()}>
            {pending === null ? text.saveFocal : text.save}
          </HubButton>
        )}
        {(pending !== null || focalDirty) && (
          <HubButton type="button" variant="ghost" size="sm" disabled={working} onClick={() => { setPending(null); setDraft(null); setError(null); }}>
            {text.cancel}
          </HubButton>
        )}
        {cover !== null && pending === null && !focalDirty && (
          <HubButton type="button" variant="ghost" size="sm" disabled={working} onClick={() => void remove()}>
            <Trash2 aria-hidden="true" size={14} />
            {text.remove}
          </HubButton>
        )}
      </div>
      <p data-scope="cover-editor" data-part="message" data-type="caption" role={error === null ? "status" : "alert"}
        data-tone={error === null ? undefined : "danger"}
        className="hub-has-scope hub-scope-cover-editor hub-has-part hub-part-message"
      >
        {status}
      </p>
    </section>
  );
}
