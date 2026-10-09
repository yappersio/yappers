// The crop dialog (test round 1, T9): opens a picked picture, lets the reader place a square on it
// (`PhotoCropper`), then prepares the crop under the owner's limits (`encodePhoto`) and hands the
// result to the owner's `onApply`, which stays busy in this dialog until it answers. Shared by the
// profile photo and the Space icon; only the spec (formats, sides, byte limit) and the apply differ.
//
// A picture that cannot be opened -- no image, damaged, too large, too small -- shows its reason in
// place of the stage with "Choose another picture" beside it, so a wrong pick never dead-ends. A
// late read of a picture the reader has since replaced, or of a closed dialog, is dropped.

import { ImagePlus } from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import { HubFormDialog, type FormSubmitResult } from "../overlay/HubFormDialog";
import { HubFileTrigger } from "../primitive/HubFileTrigger";
import { HubSlider } from "../primitive/HubSlider";
import { HubSpinner } from "../primitive/HubSpinner";
import { MAX_ZOOM, MIN_ZOOM, type CropWindow } from "./cropModel";
import { PhotoCropper } from "./PhotoCropper";
import { canvasPhotoEncoder, cropHasTransparency } from "./photoCanvas";
import { encodePhoto, type EncodedPhoto, type PhotoSpec } from "./photoEncoding";
import { isMobileRuntime } from "../../platform/mobileRuntime";
import "../../../mobile/MobilePhotoCrop.css";
import { readPhoto, type PhotoReadError, type PhotoSource } from "./photoSource";

/** The file types the picker offers; the header sniff in `readPhoto` decides what really opens. */
export const PHOTO_ACCEPT = "image/png,image/jpeg,image/webp,image/gif,image/bmp";

type ReadState =
  | { kind: "reading" }
  | { kind: "ready"; source: PhotoSource }
  | { kind: "failed"; error: PhotoReadError };

/**
 * What applying a prepared photo came to: it worked (the dialog closes), it failed with a reason
 * the dialog shows and stays open on, or it did not happen and there is nothing to add (the reader
 * declined a question the owner asked): the dialog stays open, silently.
 */
export type PhotoApplyResult = { ok: true } | { ok: false; message: string | null };

export interface PhotoCropDialogProps {
  open: boolean;
  /** The picked file; the dialog reads it when it changes. */
  file: File | null;
  title: string;
  description?: string;
  /** The apply button's label ("Use photo"). */
  applyLabel: string;
  /** What to prepare: fixed, or chosen by whether the crop has see-through pixels. */
  spec: PhotoSpec | ((transparent: boolean) => PhotoSpec);
  /** Something to tell the reader above the stage: a warning that the target changed meanwhile. */
  notice?: ReactNode;
  /** Applies the prepared photo; the dialog waits, busy. */
  onApply(photo: EncodedPhoto): Promise<PhotoApplyResult>;
  /** The reader chose another file in the dialog. */
  onFileChange(file: File): void;
  onClose(): void;
}

export function PhotoCropDialog({
  open,
  file,
  title,
  description,
  applyLabel,
  spec,
  notice,
  onApply,
  onFileChange,
  onClose,
}: PhotoCropDialogProps) {
  const { messages } = useI18n();
  const text = messages.photos;
  const [state, setState] = useState<ReadState>({ kind: "reading" });
  const cropRef = useRef<CropWindow | null>(null);
  const stateRef = useRef(state);
  stateRef.current = state;
  const cancelRef = useRef<AbortController | null>(null);

  // The decoded picture is freed when another replaces it and when the dialog unmounts, not when it
  // closes: the closing dialog still shows its stage while it plays its exit.
  const sourceRef = useRef<PhotoSource | null>(null);
  useEffect(
    () => () => {
      cancelRef.current?.abort();
      sourceRef.current?.bitmap.close();
      sourceRef.current = null;
    },
    [],
  );

  // Reads the picked file.
  useEffect(() => {
    if (!open || file === null) return undefined;
    let current = true;
    setState({ kind: "reading" });
    void readPhoto(file).then((result) => {
      if (!current) {
        if (result.kind === "read") result.source.bitmap.close();
        return;
      }
      sourceRef.current?.bitmap.close();
      if (result.kind === "read") {
        sourceRef.current = result.source;
        setState({ kind: "ready", source: result.source });
      } else {
        sourceRef.current = null;
        setState({ kind: "failed", error: result.error });
      }
    });
    return () => {
      current = false;
    };
  }, [open, file]);

  async function submit(): Promise<FormSubmitResult> {
    const shown = stateRef.current;
    const crop = cropRef.current;
    if (shown.kind !== "ready" || crop === null) return { ok: false, message: text.readError("unreadable") };
    const chosen = typeof spec === "function" ? spec(cropHasTransparency(shown.source.bitmap, crop)) : spec;
    const cancel = new AbortController();
    cancelRef.current = cancel;
    const prepared = await encodePhoto(canvasPhotoEncoder(shown.source.bitmap, crop), chosen, crop.side, cancel.signal);
    if (cancelRef.current === cancel) cancelRef.current = null;
    if (prepared.kind === "failed") return { ok: false, message: text.encodeError(prepared.reason) };
    const outcome = await onApply(prepared.photo);
    if (outcome.ok) {
      onClose();
      return { ok: true };
    }
    return outcome.message === null ? undefined : { ok: false, message: outcome.message };
  }

  const mobile = isMobileRuntime();
  const choosePicture = <HubFileTrigger
    label={text.chooseAnother}
    icon={<ImagePlus aria-hidden="true" size={16} />}
    variant="quiet"
    accept={PHOTO_ACCEPT}
    onFiles={(files) => { const next = files[0]; if (next !== undefined) onFileChange(next); }}
  />;
  return (
    <HubFormDialog
      open={open}
      onClose={onClose}
      title={title}
      description={description}
      size="md"
      contentProps={mobile ? { "data-mobile-photo-page": "" } : undefined}
      submitLabel={applyLabel}
      submitDisabled={state.kind !== "ready"}
      onSubmit={submit}
      secondaryActions={mobile ? undefined : choosePicture}
    >
      <div data-scope="photo-crop" data-part="root" data-state={state.kind}
        className="hub-has-scope hub-scope-photo-crop hub-has-part hub-part-root"
      >
        {mobile && <div className="mobile-photo-change">{choosePicture}</div>}
        {notice !== undefined && notice !== null && (
          <div data-scope="photo-crop" data-part="notice"
            className="hub-has-scope hub-scope-photo-crop hub-has-part hub-part-notice"
          >
            {notice}
          </div>
        )}
        {state.kind === "ready" && <PhotoCropper source={state.source} cropRef={cropRef} />}
        {state.kind === "reading" && (
          <div data-scope="photo-crop" data-part="placeholder"
            className="hub-has-scope hub-scope-photo-crop hub-has-part hub-part-placeholder"
          >
            <HubSpinner size={24} />
            <span role="status" data-type="caption">
              {text.opening}
            </span>
          </div>
        )}
        {state.kind === "failed" && (
          <div data-scope="photo-crop" data-part="placeholder" data-tone="danger"
            className="hub-has-scope hub-scope-photo-crop hub-has-part hub-part-placeholder"
          >
            <p role="alert" data-type="body">
              {text.readError(state.error)}
            </p>
          </div>
        )}
        {state.kind === "ready" ? (
          <p data-scope="photo-crop" data-part="help" data-type="caption"
            className="hub-has-scope hub-scope-photo-crop hub-has-part hub-part-help"
          >
            {text.cropHelp}
          </p>
        ) : (
          // The zoom and the help line keep their room, so the dialog does not resize when the
          // picture opens or fails.
          <div data-scope="photo-crop" data-part="reserve" aria-hidden="true"
            className="hub-has-scope hub-scope-photo-crop hub-has-part hub-part-reserve"
          >
            <HubSlider label={text.zoom} value={MIN_ZOOM} min={MIN_ZOOM} max={MAX_ZOOM} disabled />
            <p data-scope="photo-crop" data-part="help" data-type="caption"
              className="hub-has-scope hub-scope-photo-crop hub-has-part hub-part-help"
            >
              {text.cropHelp}
            </p>
          </div>
        )}
      </div>
    </HubFormDialog>
  );
}
