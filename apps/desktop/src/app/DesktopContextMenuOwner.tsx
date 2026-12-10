import { useEffect, useMemo, useRef, useState } from "react";

import { readClipboardText } from "../bridge/clipboardTextBridge";
import { useI18n } from "../i18n/I18nProvider";
import { toast } from "../shared/ui/overlay/toast";
import {
  HubContextMenuLayer,
  type ContextMenuPosition,
  type HubMenuItem,
} from "../shared/ui/primitive/HubMenu";
import {
  applyAsyncTextIfCurrent,
  captureDesktopTextEditor,
  desktopTextActionAvailability,
  readPasteText,
  replaceSnapshotSelection,
  selectSnapshotText,
  snapshotIsCurrent,
  type DesktopTextEditorSnapshot,
} from "../shared/ui/primitive/desktopContextMenuModel";

interface EditorMenuSession {
  generation: number;
  position: ContextMenuPosition;
  /** The field a keyboard open (Shift+F10, ContextMenu key) anchors to; null for a pointer open. */
  anchor: HTMLElement | null;
  snapshot: DesktopTextEditorSnapshot;
  capabilities: {
    readClipboard: boolean;
    writeClipboard: boolean;
    undo: boolean;
  };
}

/**
 * The text-editing context menu for every input, text area and editable
 * region (design-system 6.26): Undo, Cut, Copy, Paste and Select all, at the
 * pointer or, from the keyboard, at the field. Each open captures the field's
 * state; an action applies only while that capture is still current.
 */
export function DesktopContextMenuOwner({ root }: { root: Document | HTMLElement }) {
  const { messages } = useI18n();
  const [session, setSession] = useState<EditorMenuSession | null>(null);
  const generation = useRef(0);

  function closeSession(expectedGeneration: number) {
    if (generation.current === expectedGeneration) generation.current += 1;
    setSession((current) =>
      current?.generation === expectedGeneration ? null : current,
    );
  }

  useEffect(() => {
    function invalidate() {
      generation.current += 1;
      setSession(null);
    }

    function open(
      target: EventTarget | null,
      position: ContextMenuPosition,
      anchor: HTMLElement | null,
    ) {
      const element =
        target instanceof Element
          ? target.closest<HTMLElement>("input, textarea, [contenteditable]")
          : null;
      element?.focus({ preventScroll: true });
      const snapshot = captureDesktopTextEditor(root, target);
      if (snapshot === null) {
        invalidate();
        return;
      }
      const nextGeneration = generation.current + 1;
      generation.current = nextGeneration;
      setSession({
        generation: nextGeneration,
        position,
        anchor,
        snapshot,
        capabilities: clipboardCapabilities(snapshot),
      });
    }

    function handleContextMenu(event: Event) {
      if (!(event instanceof MouseEvent)) return;
      open(event.target, { x: event.clientX, y: event.clientY }, null);
    }

    function handleKeyDown(event: Event) {
      if (!(event instanceof KeyboardEvent)) return;
      if (
        event.key !== "ContextMenu" &&
        !(event.shiftKey && event.key === "F10")
      ) {
        return;
      }
      event.preventDefault();
      const target = event.target;
      if (!(target instanceof HTMLElement)) {
        invalidate();
        return;
      }
      const rect = target.getBoundingClientRect();
      open(target, { x: rect.left, y: rect.bottom }, target);
    }

    root.addEventListener("contextmenu", handleContextMenu, { capture: true });
    root.addEventListener("keydown", handleKeyDown, { capture: true });
    return () => {
      generation.current += 1;
      root.removeEventListener("contextmenu", handleContextMenu, {
        capture: true,
      });
      root.removeEventListener("keydown", handleKeyDown, { capture: true });
    };
  }, [root]);

  const items = useMemo<HubMenuItem[]>(() => {
    if (session === null) return [];
    const available = desktopTextActionAvailability(
      session.snapshot.facts,
      session.capabilities,
    );
    const isCurrent = () =>
      generation.current === session.generation &&
      snapshotIsCurrent(root, session.snapshot);
    const clipboard = navigator.clipboard;
    return [
      {
        id: "undo",
        label: messages.common.textEditing.undo,
        shortcut: [messages.common.keys.ctrl, "Z"],
        keyShortcuts: "Control+Z",
        disabled: !available.undo,
        onSelect: () => {
          if (!isCurrent()) return;
          session.snapshot.element.focus({ preventScroll: true });
          if (safeUndoEnabled()) document.execCommand("undo");
        },
      },
      {
        id: "cut",
        label: messages.common.textEditing.cut,
        shortcut: [messages.common.keys.ctrl, "X"],
        keyShortcuts: "Control+X",
        disabled: !available.cut,
        onSelect: async () => {
          if (clipboard?.writeText === undefined || !isCurrent()) return;
          try {
            await clipboard.writeText(session.snapshot.selectedText);
            if (!isCurrent()) return;
            replaceSnapshotSelection(session.snapshot, "", "deleteByCut");
          } catch {
            // Clipboard denial leaves target and application state unchanged.
          }
        },
      },
      {
        id: "copy",
        label: messages.common.textEditing.copy,
        shortcut: [messages.common.keys.ctrl, "C"],
        keyShortcuts: "Control+C",
        disabled: !available.copy,
        onSelect: async () => {
          if (clipboard?.writeText === undefined || !isCurrent()) return;
          try {
            await clipboard.writeText(session.snapshot.selectedText);
          } catch {
            // Clipboard denial leaves target and application state unchanged.
          }
        },
      },
      {
        id: "paste",
        label: messages.common.textEditing.paste,
        shortcut: [messages.common.keys.ctrl, "V"],
        keyShortcuts: "Control+V",
        disabled: !available.paste,
        onSelect: async () => {
          try {
            await applyAsyncTextIfCurrent(
              () => readPasteText(readClipboardText, clipboard?.readText?.bind(clipboard)),
              isCurrent,
              (text) =>
                replaceSnapshotSelection(session.snapshot, text, "insertFromPaste"),
            );
          } catch {
            // A denied clipboard leaves the field untouched, and the person is told, not left guessing.
            toast.show({ tone: "warning", title: messages.common.textEditing.pasteFailed });
          }
        },
      },
      {
        id: "select-all",
        label: messages.common.textEditing.selectAll,
        shortcut: [messages.common.keys.ctrl, "A"],
        keyShortcuts: "Control+A",
        disabled: !available["select-all"],
        onSelect: () => {
          if (isCurrent()) selectSnapshotText(session.snapshot);
        },
      },
    ];
  }, [messages.common.keys.ctrl, messages.common.textEditing, root, session]);

  if (session === null) return null;
  return (
    <HubContextMenuLayer
      label={messages.common.textEditing.menuLabel}
      items={items}
      position={session.position}
      anchor={session.anchor}
      onClose={() => closeSession(session.generation)}
    />
  );
}

function clipboardCapabilities(snapshot: DesktopTextEditorSnapshot) {
  const clipboard = navigator.clipboard;
  const secure = window.isSecureContext === true;
  return {
    // The host reads the clipboard itself, so Paste is offered even where the webview's read is not.
    readClipboard: true,
    writeClipboard: secure && typeof clipboard?.writeText === "function",
    undo: !snapshot.facts.readOnly && safeUndoEnabled(),
  };
}

function safeUndoEnabled(): boolean {
  try {
    return document.queryCommandEnabled("undo");
  } catch {
    return false;
  }
}
