import { useEffect, useMemo, useRef, useState } from "react";

import { useI18n } from "../i18n/I18nProvider";
import {
  HubContextMenuLayer,
  type ContextMenuPosition,
  type HubMenuItem,
} from "../shared/ui/primitive/HubMenu";
import {
  applyAsyncTextIfCurrent,
  captureDesktopTextEditor,
  desktopTextActionAvailability,
  replaceSnapshotSelection,
  selectSnapshotText,
  snapshotIsCurrent,
  type DesktopTextEditorSnapshot,
} from "../shared/ui/primitive/desktopContextMenuModel";

interface EditorMenuSession {
  generation: number;
  position: ContextMenuPosition;
  snapshot: DesktopTextEditorSnapshot;
  capabilities: {
    readClipboard: boolean;
    writeClipboard: boolean;
    undo: boolean;
  };
}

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
        snapshot,
        capabilities: clipboardCapabilities(snapshot),
      });
    }

    function handleContextMenu(event: Event) {
      if (!(event instanceof MouseEvent)) return;
      open(event.target, { x: event.clientX, y: event.clientY });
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
      open(target, {
        x: rect.left + rect.width / 2,
        y: rect.top + rect.height / 2,
      });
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
        disabled: !available.paste,
        onSelect: async () => {
          if (clipboard?.readText === undefined) return;
          try {
            await applyAsyncTextIfCurrent(
              () => clipboard.readText(),
              isCurrent,
              (text) =>
                replaceSnapshotSelection(session.snapshot, text, "insertFromPaste"),
            );
          } catch {
            // Clipboard denial leaves target and application state unchanged.
          }
        },
      },
      {
        id: "select-all",
        label: messages.common.textEditing.selectAll,
        disabled: !available["select-all"],
        onSelect: () => {
          if (isCurrent()) selectSnapshotText(session.snapshot);
        },
      },
    ];
  }, [messages.common.textEditing, root, session]);

  if (session === null) return null;
  return (
    <HubContextMenuLayer
      label={messages.common.textEditing.menuLabel}
      items={items}
      position={session.position}
      onClose={() => closeSession(session.generation)}
    />
  );
}

function clipboardCapabilities(snapshot: DesktopTextEditorSnapshot) {
  const clipboard = navigator.clipboard;
  const secure = window.isSecureContext === true;
  return {
    readClipboard: secure && typeof clipboard?.readText === "function",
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
