import { useEffect, useRef, useState } from "react";

import type { StickerPackRef } from "../../bridge/backend";
import {
  expressionsStoreSticker,
  stickerPackCopy,
  stickerPackCopyCancel,
  stickerPackCopyProgress,
  stickerPackPreview,
  type StickerPackSource,
} from "../../bridge/scopedExpressionsBridge";
import { currentSessions } from "../../state/session/currentSession";
import { commandErrorCode } from "../../bridge/commandErrors";
import { useI18n } from "../../i18n/I18nProvider";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubProgress } from "../../shared/ui/primitive/HubProgress";
import { stickerTitle, usePersonalStickers } from "./personalStickerStore";
import { StickerImage, type StickerSource } from "./StickerImage";

/**
 * Stores a received sticker's checked bytes as the person's own sticker, in
 * their default pack, keeping the title it arrived with.
 */
export async function addReceivedSticker(bytes: Uint8Array, title: string): Promise<string> {
  const stored = await expressionsStoreSticker(bytes);
  usePersonalStickers.getState().add({
    id: stored.stickerId,
    title,
    width: stored.width,
    height: stored.height,
    encodedBytes: stored.encodedBytes,
  });
  return stored.stickerId;
}

/** "Add pack" on a received sticker's sheet, as it goes. */
export type PackCopyState =
  | { kind: "idle" }
  | { kind: "copying"; done: number; total: number }
  | { kind: "failed"; code: string };

export type PackCopyEvent =
  | { kind: "start" }
  | { kind: "progress"; done: number; total: number }
  | { kind: "done" }
  | { kind: "failed"; code: string }
  | { kind: "cancel" };

/** How often the sheet asks the host how far a copy is. */
export const PACK_COPY_POLL_MS = 300;

/** The sheet's "Add pack" steps (pure): a cancel or a success returns to idle. */
export function packCopyStep(state: PackCopyState, event: PackCopyEvent): PackCopyState {
  switch (event.kind) {
    case "start":
      return state.kind === "copying" ? state : { kind: "copying", done: 0, total: 0 };
    case "progress":
      return state.kind === "copying" ? { kind: "copying", done: event.done, total: event.total } : state;
    case "failed":
      return state.kind === "copying" ? { kind: "failed", code: event.code } : state;
    case "done":
    case "cancel":
      return { kind: "idle" };
  }
}

/** A short form of an account id, for an author this app has no name for. */
export function shortAccountId(accountId: string): string {
  return accountId.slice(0, 8);
}

/** The pack line before the manifest arrives, once it has, or when it cannot be read. */
export type PackPreviewState =
  | { kind: "loading" }
  | { kind: "ready"; title: string; stickerCount: number }
  | { kind: "failed"; code: string };

/**
 * Copies the public pack `source` names into a new pack of the person's own:
 * the host verifies the signed manifest and every sticker by hash, and keeps
 * serving the copy to later copiers.
 */
export async function addPublicPack(source: StickerPackSource, copyId: string, current = () => true): Promise<string | null> {
  const session = currentSessions.getSnapshot();
  if (session === null || !current()) return null;
  const copied = await stickerPackCopy(source, copyId);
  const stickers = copied.stickers.map(({ sticker, keywords }) => ({
      createdAtMs: Date.now(),
      id: sticker.stickerId,
      title: stickerTitle(sticker.title),
      width: sticker.width,
      height: sticker.height,
      encodedBytes: sticker.encodedBytes,
      keywords: [...new Intl.Segmenter(undefined, { granularity: "grapheme" }).segment(keywords)]
        .map((segment) => segment.segment),
    }));
  if (!current() || !session.current()) return null;
  return usePersonalStickers.getState().installCopy(copied.title, copied.manifestHash, stickers);
}

/**
 * The small sheet a tap on a received sticker opens: the sticker, its title,
 * and "Add to my stickers"; for a sticker sent from a public pack also the
 * pack and "Add pack", with progress and Cancel. `portal={false}` renders it
 * in place (tests); `initialCopy` is a test seam.
 */
export function StickerInfoDialog({
  open,
  onClose,
  source,
  title,
  pack = null,
  spaceId = null,
  sender = null,
  authorName,
  portal,
  initialCopy,
  initialPreview,
}: {
  open: boolean;
  onClose(): void;
  source: StickerSource;
  title: string;
  pack?: StickerPackRef | null;
  spaceId?: string | null;
  /** Who sent the sticker: a holder worth asking for the pack. */
  sender?: string | null;
  /** The pack author's name as this app knows it; a short id otherwise. */
  authorName?: string;
  portal?: boolean;
  initialCopy?: PackCopyState;
  initialPreview?: PackPreviewState;
}) {
  const { locale, messages } = useI18n();
  const text = messages.expressions;
  const [adding, setAdding] = useState(false);
  const [copy, setCopy] = useState<PackCopyState>(initialCopy ?? { kind: "idle" });
  const attempt = useRef(0);
  const copyId = useRef<string | null>(null);
  const [preview, setPreview] = useState<PackPreviewState>(initialPreview ?? { kind: "loading" });
  const packSource: StickerPackSource | null = pack === null ? null : { ...pack, sender, spaceId };
  const packKey = pack === null ? null : `${pack.author}:${pack.packId}:${pack.manifest}`;
  useEffect(() => {
    if (packSource === null || initialPreview !== undefined || !open) return undefined;
    let live = true;
    setPreview({ kind: "loading" });
    stickerPackPreview(packSource)
      .then((value) => {
        if (live) setPreview({ kind: "ready", title: value.title, stickerCount: value.stickerCount });
      })
      .catch((error: unknown) => {
        if (live) setPreview({ kind: "failed", code: commandErrorCode(error) });
      });
    return () => {
      live = false;
    };
    // The key names the pack; the source object is rebuilt each render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [packKey, open, initialPreview]);
  const dispatch = (event: PackCopyEvent) => setCopy((current) => packCopyStep(current, event));
  const add = async () => {
    if (source.load === undefined) return;
    setAdding(true);
    try {
      await addReceivedSticker(await source.load(), title);
      toast.show({ tone: "positive", title: text.info.added, owner: "expressions" });
      onClose();
    } catch (error) {
      toast.show({ tone: "danger", title: commandErrorMessage(locale, commandErrorCode(error)), owner: "expressions" });
    } finally {
      setAdding(false);
    }
  };
  const addPack = (reference: StickerPackSource) => {
    const current = ++attempt.current;
    const id = crypto.randomUUID();
    copyId.current = id;
    dispatch({ kind: "start" });
    addPublicPack(reference, id, () => current === attempt.current)
      .then((installed) => {
        if (current !== attempt.current) return;
        copyId.current = null;
        if (installed === null) { dispatch({ kind: "cancel" }); return; }
        dispatch({ kind: "done" });
        toast.show({ tone: "positive", title: text.info.packAdded, owner: "expressions" });
        onClose();
      })
      .catch((error: unknown) => {
        if (current === attempt.current) dispatch({ kind: "failed", code: commandErrorCode(error) });
      });
  };
  const cancelCopy = () => {
    attempt.current += 1;
    const id = copyId.current;
    copyId.current = null;
    if (id !== null) void stickerPackCopyCancel(id).catch(() => undefined);
    dispatch({ kind: "cancel" });
  };
  // A dialog removed by a virtualised row or a route change still stops its host copy.
  useEffect(() => () => {
    const id = copyId.current;
    if (id === null) return;
    copyId.current = null;
    attempt.current += 1;
    void stickerPackCopyCancel(id).catch(() => undefined);
  }, []);
  // While a copy runs, the host's per-sticker progress, asked a few times a second.
  const copying = copy.kind === "copying";
  useEffect(() => {
    const id = copyId.current;
    if (!copying || id === null) return undefined;
    const timer = window.setInterval(() => {
      void stickerPackCopyProgress(id)
        .then((progress) => {
          if (progress !== null && copyId.current === id) dispatch({ kind: "progress", ...progress });
        })
        .catch(() => undefined);
    }, PACK_COPY_POLL_MS);
    return () => window.clearInterval(timer);
  }, [copying]);
  return (
    <HubDialog
      open={open}
      portal={portal}
      onClose={() => {
        cancelCopy();
        onClose();
      }}
      title={title === "" ? text.info.title : title}
      closeLabel={messages.common.close}
      size="sm"
      titleWrap
      busy={copy.kind === "copying"}
      footer={
        <>
          {packSource !== null && (copy.kind === "copying" ? (
            <HubButton type="button" variant="secondary" onClick={cancelCopy}>{text.importLink.cancel}</HubButton>
          ) : (
            <HubButton
              type="button"
              variant="secondary"
              disabled={preview.kind === "failed"}
              onClick={() => addPack(packSource)}
            >
              {text.info.addPack}
            </HubButton>
          ))}
          <HubButton type="button" variant="primary" disabled={adding} onClick={() => void add()}>
            {text.info.add}
          </HubButton>
        </>
      }
    >
      <div className="hub-sticker-info">
        <StickerImage source={source} alt={title} />
        {pack !== null && (
          <div className="hub-sticker-info-pack">
            <p data-type="body" className="hub-sticker-import-title">
              {preview.kind === "ready" ? preview.title : text.info.fromPack}
            </p>
            <p className="hub-sticker-import-note">
              {text.info.packBy(authorName ?? shortAccountId(pack.author))}
              {preview.kind === "ready" ? ` · ${text.packs.count(preview.stickerCount)}` : ""}
            </p>
            {preview.kind === "loading" && <p className="hub-sticker-import-note">{text.info.readingPack}</p>}
            {preview.kind === "failed" && (
              <p role="alert" className="hub-sticker-import-error">{commandErrorMessage(locale, preview.code)}</p>
            )}
          </div>
        )}
        {copy.kind === "copying" && (
          <HubProgress
            value={copy.total > 0 ? copy.done / copy.total : undefined}
            label={text.info.addingPack}
            valueText={copy.total > 0 ? text.importLink.progress(copy.done, copy.total) : text.info.addingPack}
          />
        )}
        {copy.kind === "failed" && (
          <p role="alert" className="hub-sticker-import-error">{commandErrorMessage(locale, copy.code)}</p>
        )}
      </div>
    </HubDialog>
  );
}
