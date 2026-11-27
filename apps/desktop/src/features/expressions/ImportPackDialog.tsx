import { useEffect, useRef, useState } from "react";

import {
  expressionsDelete,
  expressionsStoreSticker,
  stickerPackLinkPreview,
  stickerPackLinkSticker,
  type PackLinkPreview,
} from "../../bridge/scopedExpressionsBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import { useI18n } from "../../i18n/I18nProvider";
import { commandErrorMessage } from "../../i18n/commandErrors";
import type { Locale } from "../../i18n/locale";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubProgress } from "../../shared/ui/primitive/HubProgress";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { giphyAllowed } from "./expressionSessionStore";
import { useConnectionPrivacy } from "../connectionPrivacy/connectionPrivacyStore";
import { stickerTitle, usePersonalStickers } from "./personalStickerStore";
import { StickerImage, stickerSource, type StickerSource } from "./StickerImage";

/** The most converted sticker bytes one linked pack may add. */
export const LINKED_PACK_MAX_BYTES = 30 * 1024 * 1024;
/** How many thumbnails the preview loads. */
const PREVIEW_THUMBNAILS = 4;

/** The import dialog's states, in order. */
export type ImportPackState =
  | { kind: "link"; link: string }
  | { kind: "privacy"; link: string; host: string }
  | { kind: "loading"; link: string }
  | { kind: "preview"; link: string; preview: PackLinkPreview }
  | { kind: "adding"; link: string; preview: PackLinkPreview; done: number }
  | { kind: "done" }
  | { kind: "error"; link: string; code: string };

export type ImportPackEvent =
  | { kind: "edit"; link: string }
  /** `ask`: privacy mode is on and the host must be named first. */
  | { kind: "submit"; ask: boolean }
  | { kind: "allow" }
  | { kind: "previewed"; preview: PackLinkPreview }
  | { kind: "add" }
  | { kind: "progress"; done: number }
  | { kind: "added" }
  | { kind: "failed"; code: string }
  | { kind: "back" };

/** The host a link would contact, read without fetching anything. */
export function linkHost(link: string): string {
  try {
    const url = new URL(link.trim());
    return url.hostname.toLowerCase() === "github.com" || url.hostname.toLowerCase() === "www.github.com"
      ? "raw.githubusercontent.com"
      : url.hostname;
  } catch {
    return "";
  }
}

/** The dialog's steps (pure). */
export function importPackStep(state: ImportPackState, event: ImportPackEvent): ImportPackState {
  switch (event.kind) {
    case "edit":
      return state.kind === "link" || state.kind === "error" ? { kind: "link", link: event.link } : state;
    case "submit":
      if (state.kind !== "link" || state.link.trim() === "") return state;
      return event.ask
        ? { kind: "privacy", link: state.link, host: linkHost(state.link) }
        : { kind: "loading", link: state.link };
    case "allow":
      return state.kind === "privacy" ? { kind: "loading", link: state.link } : state;
    case "previewed":
      return state.kind === "loading" ? { kind: "preview", link: state.link, preview: event.preview } : state;
    case "add":
      return state.kind === "preview" ? { kind: "adding", link: state.link, preview: state.preview, done: 0 } : state;
    case "progress":
      return state.kind === "adding" ? { ...state, done: event.done } : state;
    case "added":
      return state.kind === "adding" ? { kind: "done" } : state;
    case "failed":
      return "link" in state ? { kind: "error", link: state.link, code: event.code } : state;
    case "back":
      return "link" in state ? { kind: "link", link: state.link } : { kind: "link", link: "" };
  }
}

/** The pack's title in `locale`, else English, else its first. */
export function linkedPackTitle(preview: PackLinkPreview, locale: Locale): string {
  const titles = new Map(preview.manifest.title);
  return titles.get(locale) ?? titles.get("en") ?? preview.manifest.title[0]?.[1] ?? preview.manifest.id;
}

/**
 * Downloads every sticker of a linked pack (the host fetches and converts
 * each), stores it and saves the pack; `signal` cancels between stickers.
 */
export async function addLinkedPack(
  link: string,
  preview: PackLinkPreview,
  title: string,
  onProgress: (done: number) => void,
  signal: AbortSignal,
): Promise<"added" | "cancelled"> {
  const stored: { sticker: Awaited<ReturnType<typeof expressionsStoreSticker>>; title: string; emoji: string[] }[] = [];
  try {
    let total = 0;
    for (const [index, entry] of preview.manifest.stickers.entries()) {
      if (signal.aborted) return "cancelled";
      const bytes = await stickerPackLinkSticker(link, entry.file);
      total += bytes.length;
      if (total > LINKED_PACK_MAX_BYTES) throw Object.assign(new Error("too large"), { code: "sticker_pack_too_large" });
      stored.push({ sticker: await expressionsStoreSticker(bytes), title: entry.title, emoji: entry.emoji });
      onProgress(index + 1);
    }
    if (signal.aborted) return "cancelled";
    const store = usePersonalStickers.getState();
    const packId = store.createPack(title, { source: link });
    for (const { sticker, title: name, emoji } of stored) {
      usePersonalStickers.getState().add({
        id: sticker.stickerId,
        title: stickerTitle(name),
        width: sticker.width,
        height: sticker.height,
        encodedBytes: sticker.encodedBytes,
        keywords: emoji,
      }, packId);
    }
    return "added";
  } finally {
    // Cancel, a failed fetch or an oversize pack leaves no converted file behind, and a finished
    // import keeps only what a pack now holds.
    const held = new Set(usePersonalStickers.getState().document.stickers.map((sticker) => sticker.id));
    for (const { sticker } of stored) {
      if (!held.has(sticker.stickerId)) void expressionsDelete(sticker.stickerId).catch(() => undefined);
    }
  }
}

/** The preview's first thumbnails, loading as they arrive. */
function Thumbnails({ link, preview }: { link: string; preview: PackLinkPreview }) {
  const [pictures, setPictures] = useState<StickerSource[]>([]);
  useEffect(() => {
    let live = true;
    const created: string[] = [];
    void (async () => {
      for (const entry of preview.manifest.stickers.slice(0, PREVIEW_THUMBNAILS)) {
        try {
          const bytes = await stickerPackLinkSticker(link, entry.file);
          // Closing the dialog stops the downloads; a result that lands after cleanup is never made.
          if (!live) break;
          const loaded = stickerSource(bytes);
          created.push(loaded.url);
          setPictures((current) => [...current, loaded]);
        } catch {
          if (!live) break;
          // A thumbnail that does not load leaves its place empty; Add reports it.
        }
      }
    })();
    return () => {
      live = false;
      for (const url of created) URL.revokeObjectURL(url);
    };
  }, [link, preview]);
  return (
    <div className="hub-expression-sticker-grid">
      {pictures.map((picture) => (
        <div key={picture.url} className="hub-expression-sticker-tile">
          <StickerImage source={picture} alt="" />
        </div>
      ))}
    </div>
  );
}

/**
 * Import a sticker pack from a link: paste a GitHub repository or a
 * `pack.json` link, see the pack (only its manifest and first thumbnails are
 * fetched), then Add downloads every sticker with progress and Cancel. In
 * privacy mode the dialog names the host it will contact first, as the GIF
 * flow did. `initial` is a test and preview seam.
 */
export function ImportPackDialog({
  open,
  onClose,
  portal,
  initial,
}: {
  open: boolean;
  onClose(): void;
  portal?: boolean;
  initial?: ImportPackState;
}) {
  const { locale, messages } = useI18n();
  const text = messages.expressions.importLink;
  const { settings } = useConnectionPrivacy();
  const [state, setState] = useState<ImportPackState>(initial ?? { kind: "link", link: "" });
  const dispatch = (event: ImportPackEvent) => setState((current) => importPackStep(current, event));
  const abort = useRef<AbortController | null>(null);

  useEffect(() => {
    if (state.kind !== "loading" || initial !== undefined) return undefined;
    let live = true;
    stickerPackLinkPreview(state.link)
      .then((preview) => {
        if (live) dispatch({ kind: "previewed", preview });
      })
      .catch((error: unknown) => {
        if (live) dispatch({ kind: "failed", code: commandErrorCode(error) });
      });
    return () => {
      live = false;
    };
  }, [state.kind, initial]);

  const close = () => {
    abort.current?.abort();
    setState({ kind: "link", link: "" });
    onClose();
  };
  const add = (preview: PackLinkPreview, link: string) => {
    dispatch({ kind: "add" });
    const controller = new AbortController();
    abort.current = controller;
    addLinkedPack(link, preview, linkedPackTitle(preview, locale), (done) => dispatch({ kind: "progress", done }), controller.signal)
      .then((result) => {
        if (result === "added") {
          toast.show({ tone: "positive", title: text.done, owner: "expressions" });
          dispatch({ kind: "added" });
          close();
        }
      })
      .catch((error: unknown) => dispatch({ kind: "failed", code: commandErrorCode(error) }));
  };

  let body;
  let footer;
  switch (state.kind) {
    case "link":
    case "error":
      body = (
        <>
          <HubTextField
            type="url"
            aria-label={text.link}
            placeholder={text.placeholder}
            value={state.link}
            onChange={(event) => dispatch({ kind: "edit", link: event.target.value })}
          />
          {state.kind === "error" && (
            <p role="alert" className="hub-sticker-import-error">{commandErrorMessage(locale, state.code)}</p>
          )}
        </>
      );
      footer = (
        <>
          <HubButton type="button" variant="secondary" onClick={close}>{text.cancel}</HubButton>
          <HubButton
            type="button"
            variant="primary"
            disabled={state.link.trim() === ""}
            onClick={() => {
              if (state.kind === "error") dispatch({ kind: "back" });
              dispatch({ kind: "submit", ask: !giphyAllowed(settings) });
            }}
          >
            {state.kind === "error" ? text.retry : text.preview}
          </HubButton>
        </>
      );
      break;
    case "privacy":
      body = (
        <>
          <p className="hub-sticker-import-question">{text.privacyTitle(state.host)}</p>
          <p className="hub-sticker-import-note">{text.privacyBody}</p>
        </>
      );
      footer = (
        <>
          <HubButton type="button" variant="secondary" onClick={() => dispatch({ kind: "back" })}>{text.cancel}</HubButton>
          <HubButton type="button" variant="primary" onClick={() => dispatch({ kind: "allow" })}>{text.continue}</HubButton>
        </>
      );
      break;
    case "loading":
      body = <p className="hub-sticker-import-note" aria-live="polite">{text.loading}</p>;
      footer = <HubButton type="button" variant="secondary" onClick={close}>{text.cancel}</HubButton>;
      break;
    case "preview":
    case "adding": {
      const manifest = state.preview.manifest;
      body = (
        <>
          <p className="hub-sticker-import-title" data-type="body">{linkedPackTitle(state.preview, locale)}</p>
          <p className="hub-sticker-import-note">{text.byline(manifest.author, manifest.license)}</p>
          <p className="hub-sticker-import-note">{messages.expressions.packs.count(manifest.stickers.length)}</p>
          <Thumbnails link={state.link} preview={state.preview} />
          {state.kind === "adding" ? (
            <HubProgress
              value={state.done / manifest.stickers.length}
              label={text.progress(state.done, manifest.stickers.length)}
              valueText={text.progress(state.done, manifest.stickers.length)}
            />
          ) : (
            <p className="hub-sticker-import-question">{text.confirm}</p>
          )}
        </>
      );
      footer = (
        <>
          <HubButton type="button" variant="secondary" onClick={close}>{text.cancel}</HubButton>
          {state.kind === "preview" && (
            <HubButton type="button" variant="primary" onClick={() => add(state.preview, state.link)}>{text.add}</HubButton>
          )}
        </>
      );
      break;
    }
    case "done":
      body = null;
      footer = null;
      break;
  }
  return (
    <HubDialog
      open={open}
      portal={portal}
      onClose={close}
      title={text.title}
      closeLabel={messages.common.close}
      size="sm"
      busy={state.kind === "loading" || state.kind === "adding"}
      footer={footer}
    >
      <div className="hub-sticker-import">{body}</div>
    </HubDialog>
  );
}
