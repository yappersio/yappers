// The attachment viewer (decision, 2026-09-29: "a downloaded file must open a
// preview"): a draggable modal window over `HubDialog` that shows one
// downloaded attachment by its kind -- text, code, an image, audio, video --
// or, for anything else, a card with its type, size and Save. The header
// holds the file name (shortened in the middle), Save and Close; Escape
// closes, Tab stays inside and focus returns to the opener (the dialog's
// layer does all three). The window has one size per kind, so loading,
// failing and showing never resize it. The bytes come from the owner
// (`ViewerSource.load`) and are wrapped as `previewContent.ts` says.

import { ChevronLeft, ChevronRight, Download, FolderOpen } from "lucide-react";
import { useEffect, useMemo, useRef, useState, type ReactElement, type ReactNode } from "react";

import { formatBytes } from "../../../i18n/format";
import { useI18n } from "../../../i18n/I18nProvider";
import type { MessageCatalog } from "../../../i18n/types";
import { detectFileKind, type FileKindInfo } from "../../files/fileKind";
import { attachmentHandoffMime, attachmentMetadataKey, attachmentPreviewInfo, inspectedAttachmentDangerous, visibleAttachmentName, type AttachmentSafety, type ExpectedAttachmentMetadata } from "../../files/attachmentSafety";
import { toast } from "../overlay/toast";
import { useConfirm } from "../overlay/useConfirm";
import { HubDialog } from "../overlay/HubDialog";
import { HubButton, HubIconButton } from "../primitive/HubButton";
import { HubSpinner } from "../primitive/HubSpinner";
import { CodeView, canColour } from "./CodeView";
import { FileNameText } from "./FileNameText";
import { ImageView } from "./ImageView";
import { MediaPlayer } from "./MediaPlayer";
import { OtherView, type ViewerTransfer } from "./OtherView";
import { TextView } from "./TextView";
import { TEXT_PREVIEW_MAX_BYTES, type PreviewContent, type ViewerSource } from "./previewContent";
import { useAttachmentPreview, type PreviewState } from "./useAttachmentPreview";
import { revealAttachmentSafely, saveAttachmentSafely, type AttachmentSaveResult } from "./attachmentActions";
import { AttachmentSafetyNotice } from "./AttachmentSafetyNotice";
import { useAppearance } from "../../theme/useAppearance";
import { HubContextMenu } from "../primitive/HubMenu";
import type { HubMenuEntry } from "../primitive/menuModel";
import { isMobileRuntime } from "../../platform/mobileRuntime";
import "../../../mobile/MobileViewer.css";

/** How a Save went: where it landed (null when the user cancelled the picker), or why not. */
export type ViewerSaveResult = AttachmentSaveResult;

export interface AttachmentViewerProps {
  open: boolean;
  onClose(): void;
  source: ViewerSource;
  /** Another account supplied this attachment; own uploads need no received-source reminder. */
  received?: boolean;
  /**
   * Saves the file outside the app (the owner's export); the window shows how it went. Without
   * it the window offers no Save: a picture fetched for a link's embed has no file to export.
   */
  onSave?(expected: ExpectedAttachmentMetadata): Promise<ViewerSaveResult>;
  /** Fresh authenticated export to the native handler, never preview bytes. */
  /** `mime`: the type the other app is handed, from the inspected bytes (G6). */
  onSystemOpen?(expected: ExpectedAttachmentMetadata, mime: string): Promise<void>;
  /** Where focus goes when the opener is gone. */
  focusFallback?(): HTMLElement | null;
  /** The file's menu (copy, save, open with, forward), opened over the content; built on open. */
  menu?(): HubMenuEntry[];
  /** The picture is one of a message's grid: steps to its neighbours (Arrow keys too). */
  gallery?: { onPrevious?(): void; onNext?(): void };
  /** Set while the file is not on this device; its preview loads once this is gone. */
  transfer?: ViewerTransfer;
}

export interface ViewerBodyProps {
  source: ViewerSource;
  info: FileKindInfo;
  state: PreviewState;
  /** The picture or media could not be decoded here. */
  undecodable: boolean;
  /** The window fills the screen (a video's full-screen fallback). */
  filled: boolean;
  saving: boolean;
  onUndecodable(): void;
  onFill(filled: boolean): void;
  /** Absent when the window offers no Save. */
  onSave?(): void;
  onRetry(): void;
  onDismiss?(): void;
  transfer?: ViewerTransfer;
}

/** The window's content for the state of the preview. */
export function ViewerBody({
  source,
  info,
  state,
  undecodable,
  filled,
  saving,
  onUndecodable,
  onFill,
  onSave,
  onRetry,
  onDismiss,
  transfer,
}: ViewerBodyProps): ReactElement {
  const { localeTag, messages } = useI18n();
  const text = messages.viewer;
  const size = formatBytes(source.sizeBytes, localeTag, messages.common.units);
  const fileName = visibleAttachmentName(source.fileName);
  const safety: AttachmentSafety | undefined = state.status === "loading" ? undefined : state.safety;
  const dangerous = inspectedAttachmentDangerous(source.fileName, safety ?? null);
  const card = (message: string, tone: "neutral" | "danger", canSave = true, retry = false) => (
    <OtherView
      fileName={fileName}
      icon={info.icon}
      size={size}
      message={message}
      tone={dangerous ? "danger" : tone}
      safetyWarning={dangerous ? text.safety.dangerTrust : text.safety.trust}
      canSave={canSave && onSave !== undefined}
      saving={saving}
      onSave={onSave}
      onRetry={retry ? onRetry : undefined}
      transfer={transfer}
    />
  );

  if (transfer !== undefined) return card(transfer.message, transfer.tone, false);

  if (state.status === "loading") {
    return (
      <div data-scope="viewer" data-part="loading"
        className="hub-has-scope hub-scope-viewer hub-has-part hub-part-loading"
      >
        <HubSpinner size={32} label={text.opening} />
      </div>
    );
  }
  if (state.status === "failed") {
    switch (state.failure) {
      case "not_downloaded":
        return card(text.failures.notDownloaded, "danger", false);
      case "too_large":
        return card(text.failures.tooLarge, "danger");
      case "unsupported":
        return card(text.other.unsupported, "neutral");
      default:
        return card(text.failures.failed, "danger", true, true);
    }
  }
  const { content } = state;
  switch (content.kind) {
    case "text":
      return <TextView text={content.text} label={text.text.label(fileName)} />;
    case "code":
      return (
        <CodeView
          text={content.text}
          language={content.language}
          label={text.code.label(fileName)}
        />
      );
    case "image":
      return undecodable ? (
        card(text.other.unplayable, "neutral")
      ) : (
        <ImageView
          key={content.url}
          url={content.url}
          fileName={fileName}
          onFailed={onUndecodable}
          stopOnHide={content.gif === true}
          onDismiss={onDismiss}
        />
      );
    case "audio":
    case "video":
      return undecodable ? (
        card(text.other.unplayable, "neutral")
      ) : (
        <MediaPlayer
          key={content.url}
          kind={content.kind}
          url={content.url}
          fileName={fileName}
          onFailed={onUndecodable}
          filled={filled}
          onFill={onFill}
          onDismiss={onDismiss}
        />
      );
    case "other":
      return card(
        content.reason === "too_large" ? text.other.tooLarge : content.reason === "mismatch" ? text.safety.mismatch : text.other.unsupported,
        "neutral",
      );
  }
}

/**
 * The file's menu over the viewer's content, when the owner gives one: a box that takes no layout
 * of its own (`display: contents`), so the content keeps its size. The menu's event stops here, so
 * the message row behind the window does not open its own menu as well.
 */
function ViewerMenu({ label, menu, children }: { label: string; menu?: () => HubMenuEntry[]; children: ReactNode }) {
  const items = menu?.() ?? [];
  if (items.length === 0) return <>{children}</>;
  return (
    <HubContextMenu
      label={label}
      items={items}
      renderTarget={(target) => (
        <div
          {...target}
          data-scope="viewer"
          data-part="menu-target"
          className="hub-has-scope hub-scope-viewer hub-has-part hub-part-menu-target"
          onContextMenu={(event) => {
            event.stopPropagation();
            target.onContextMenu?.(event);
          }}
          onKeyDown={(event) => {
            if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) event.stopPropagation();
            target.onKeyDown?.(event);
          }}
        >
          {children}
        </div>
      )}
    />
  );
}

/** The line under the content: what was cut or left uncoloured, or how to use the picture. */
export function viewerNote(
  content: PreviewContent,
  copy: MessageCatalog["viewer"],
  units: MessageCatalog["common"]["units"],
  localeTag: string,
): string | null {
  switch (content.kind) {
    case "text":
    case "code":
      if (content.truncated) {
        return copy.text.truncated(formatBytes(TEXT_PREVIEW_MAX_BYTES, localeTag, units));
      }
      return content.kind === "code" &&
        content.language !== null &&
        !canColour(content.text, content.language)
        ? copy.code.plainLarge
        : null;
    case "image":
      if (content.still === true) return copy.image.stillGif;
      // Scroll-wheel wording; on a touch screen pinch and drag are self-evident, so no caption.
      return isMobileRuntime() ? null : copy.image.hint;
    default:
      return null;
  }
}

/** The same inspected type labels the header and the fallback card. */
export function viewerFileInfo(source: ViewerSource, state: PreviewState): FileKindInfo {
  return attachmentPreviewInfo(source.fileName, source.mediaType, state.status === "loading" ? null : state.safety ?? null);
}

export function AttachmentViewer({
  open,
  onClose,
  source,
  onSave,
  onSystemOpen,
  focusFallback,
  received = true,
  menu,
  gallery,
  transfer,
}: AttachmentViewerProps) {
  const { localeTag, messages, locale } = useI18n();
  const confirm = useConfirm();
  const text = messages.viewer;
  const layoutInfo = useMemo(
    () => detectFileKind(source.fileName, source.mediaType),
    [source.fileName, source.mediaType],
  );
  const [attempt, setAttempt] = useState(0);
  const { reduced } = useAppearance();
  const state = useAttachmentPreview(source, open && transfer === undefined, attempt, reduced.motion);
  const info = viewerFileInfo(source, state);
  const [undecodable, setUndecodable] = useState(false);
  const [filled, setFilled] = useState(false);
  const [saving, setSaving] = useState(false);
  const [note, setNote] = useState<{ tone: "positive" | "danger"; text: string } | null>(null);
  const [savedDestination, setSavedDestination] = useState<string | null>(null);
  const generation = useRef(0);
  const busy = useRef(false);
  const identity = `${source.actionTarget?.key ?? "attachment"}:${attachmentMetadataKey(source)}`;
  const live = useRef({ open, identity });
  live.current = { open, identity };
  const target = { key: identity, isCurrent: () => live.current.open && live.current.identity === identity && source.actionTarget?.isCurrent() !== false };

  // Every opening starts from a clean window (in the same render, so a stale frame is never
  // painted); closing leaves it as it is until the exit has played.
  const [wasOpen, setWasOpen] = useState({ open, identity });
  if (wasOpen.open !== open || wasOpen.identity !== identity) {
    setWasOpen({ open, identity });
    generation.current += 1;
    busy.current = false;
    if (open || wasOpen.identity !== identity) {
      setUndecodable(false);
      setFilled(false);
      setNote(null);
      setSaving(false);
      setSavedDestination(null);
    }
  }

  const stepPrevious = gallery?.onPrevious;
  const stepNext = gallery?.onNext;
  useEffect(() => {
    if (!open || (stepPrevious === undefined && stepNext === undefined)) return undefined;
    const onKey = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey) return;
      const target = event.target;
      if (target instanceof HTMLElement && target.closest("input, textarea, select, [role=slider], audio, video") !== null) return;
      const step = event.key === "ArrowLeft" ? stepPrevious : event.key === "ArrowRight" ? stepNext : undefined;
      if (step === undefined) return;
      event.preventDefault();
      step();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, stepNext, stepPrevious]);

  async function save() {
    if (busy.current || onSave === undefined || !target.isCurrent()) return;
    busy.current = true;
    generation.current += 1;
    const mine = generation.current;
    setSaving(true);
    setNote(null);
    const result = await saveAttachmentSafely({ source, confirm, text: text.safety, save: onSave, target,
      previewUnavailable: undecodable || state.status !== "ready" || state.content.kind === "other" });
    if (mine !== generation.current) return;
    setSaving(false);
    busy.current = false;
    if (!result.ok) setNote({ tone: "danger", text: result.message });
    else if (result.destination !== null) {
      // A success is a toast (#23); the viewer's line keeps the file's own facts.
      toast.show({ tone: "positive", title: isMobileRuntime() ? text.mobileSaved : text.saved(result.destination),
        description: received ? text.safety.trust : undefined, dedupeKey: "attachment-saved", owner: "viewer" });
      setSavedDestination(result.destination);
    }
  }

  async function openSystem() {
    if (busy.current || !onSystemOpen || !target.isCurrent()) return;
    busy.current = true;
    const mine = ++generation.current;
    setSaving(true); setNote(null);
    const result = await saveAttachmentSafely({ source, confirm, target, previewUnavailable: true, handoff: true,
      text: { ...text.safety, saveTitle: text.openSystemTitle, confirmSave: text.openSystem },
      save: async (expected, inspected) => {
        try { await onSystemOpen(expected, attachmentHandoffMime(expected.mediaType, inspected)); return { ok: true, destination: null }; }
        catch { return { ok: false, message: text.openSystemFailed }; }
      },
    });
    if (mine !== generation.current) return;
    busy.current = false; setSaving(false);
    if (!result.ok) setNote({ tone: "danger", text: result.message });
  }

  const size = formatBytes(source.sizeBytes, localeTag, messages.common.units);
  const safety = state.status === "loading" ? null : state.safety ?? null;
  const dangerous = inspectedAttachmentDangerous(source.fileName, safety);
  const saveable = transfer === undefined && !(state.status === "failed" && state.failure === "not_downloaded");
  const line =
    note !== null
      ? note.text
      : state.status === "ready"
        ? viewerNote(state.content, text, messages.common.units, localeTag)
        : null;

  return (
    <HubDialog
      open={open}
      onClose={onClose}
      title={<FileNameText name={source.fileName} full />}
      description={<>{text.meta(text.kinds[info.icon], size)}<AttachmentSafetyNotice fileName={source.fileName} safety={safety} /></>}
      size="xl"
      closeLabel={messages.common.close}
      draggable={!isMobileRuntime()}
      headerActions={
        onSave === undefined && onSystemOpen === undefined && stepPrevious === undefined && stepNext === undefined ? undefined : (<>
          {stepPrevious !== undefined && <HubIconButton label={text.galleryPrevious} icon={<ChevronLeft aria-hidden="true" />} onClick={stepPrevious} />}
          {stepNext !== undefined && <HubIconButton label={text.galleryNext} icon={<ChevronRight aria-hidden="true" />} onClick={stepNext} />}
          {/* A phone's top bar: icon actions beside the title, like Photos and Telegram (#6). */}
          {isMobileRuntime() && onSystemOpen !== undefined && <HubIconButton label={text.openSystem} icon={<FolderOpen aria-hidden="true" />}
            disabled={!saveable || saving} onClick={() => void openSystem()} />}
          {isMobileRuntime() && onSave !== undefined && <HubIconButton label={saving ? text.saving : text.save} icon={<Download aria-hidden="true" />}
            aria-busy={saving || undefined} disabled={!saveable || saving} onClick={() => void save()} />}
          {!isMobileRuntime() && onSave !== undefined &&
          <HubButton
            variant="secondary"
            size="sm"
            icon={<Download aria-hidden="true" />}
            state={saving ? "busy" : "idle"}
            busyLabel={text.saving}
            disabled={!saveable}
            onClick={() => void save()}
          >
            {text.save}
          </HubButton>}
          {!isMobileRuntime() && savedDestination !== null && <HubButton variant="secondary" size="sm" icon={<FolderOpen aria-hidden="true" />}
            onClick={() => { void revealAttachmentSafely({ source, destination: savedDestination, confirm, text: text.safety, dangerous: dangerous || safety?.mismatch === true, target, locale,
              onFailure: (message) => { if (target.isCurrent()) setNote({ tone: "danger", text: message }); } }); }}>
            {text.safety.reveal}
          </HubButton>}
        </>)
      }
      feedback={
        line === null ? null : (
          <p data-scope="dialog" data-part="feedback-notice" data-tone={note?.tone}
            className="hub-has-scope hub-scope-dialog hub-has-part hub-part-feedback-notice"
          >
            {line}
          </p>
        )
      }
      focusFallback={focusFallback}
      contentProps={{ "data-viewer": layoutInfo.kind, "data-mobile-viewer": isMobileRuntime() ? "" : undefined, "data-filled": filled ? "" : undefined }}
    >
      <ViewerMenu label={messages.forward.fileActions} menu={menu}>
        <ViewerBody
          source={source}
          info={info}
          state={state}
          undecodable={undecodable}
          filled={filled}
          saving={saving}
          onUndecodable={() => setUndecodable(true)}
          onFill={setFilled}
          onDismiss={isMobileRuntime() ? onClose : undefined}
          onSave={onSave === undefined ? undefined : () => void save()}
          transfer={transfer}
          onRetry={() => {
            setUndecodable(false);
            setAttempt((count) => count + 1);
          }}
        />
      </ViewerMenu>
    </HubDialog>
  );
}
