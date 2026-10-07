// Hub's window menu (design-system 9.4, owner decision D1): Alt+Space opens
// a menu anchored at the title strip's start -- Restore, Minimise, Maximise,
// Close, with Windows' key hint for Close -- the keyboard path to the window
// controls. It is registered with the browser-surface guard only while
// custom chrome is on, so Alt+Space is taken only then. Over an open dialog
// it opens in that dialog's modal root, a child layer of the top modal that
// stays live, as the Windows system menu works over modal dialogs.

import { Copy, Minus, Square } from "lucide-react";
import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import { useEffect, useRef, useState } from "react";

import { closeWindow, minimizeWindow, toggleMaximizeWindow } from "../../bridge/windowChromeBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { registerWindowMenu } from "../../shared/ui/overlay/browserGuard";
import { ModalLayerScope } from "../../shared/ui/overlay/LayerProvider";
import { layerStack } from "../../shared/ui/overlay/layerStack";
import { getLayerRoots, modalRootName } from "../../shared/ui/overlay/useLayerRoot";
import { HubContextMenuLayer, type HubMenuEntry } from "../../shared/ui/primitive/HubMenu";

const ICON = { size: 14, "aria-hidden": true } as const;

/**
 * The depth of the modal root holding the top open dialog (its floating
 * children stay live), or 0 without one. A modal outside the modal roots (the
 * nav drawer) keeps the floating root live, so the menu opens there.
 */
function liveModalDepth(): 0 | 1 | 2 {
  const roots = getLayerRoots();
  if (roots === null || layerStack.modalDepth() === 0) return 0;
  for (const depth of [2, 1] as const) {
    const root = roots[modalRootName(depth)];
    if (!root.inert && root.childElementCount > 0) return depth;
  }
  return 0;
}

interface MenuSession {
  x: number;
  y: number;
  anchor: HTMLElement | null;
  depth: 0 | 1 | 2;
}

export function WindowMenu({ maximized }: { maximized: boolean }) {
  const { messages } = useI18n();
  const [session, setSession] = useState<MenuSession | null>(null);
  const marker = useRef<HTMLSpanElement>(null);

  useEffect(
    () =>
      registerWindowMenu(() => {
        // The menu hangs from the strip's start, below the wordmark.
        const strip =
          marker.current?.closest<HTMLElement>('[data-part="titlebar"], [data-part="window-strip"]') ?? null;
        const start = strip?.querySelector<HTMLElement>('[data-part="wordmark"]') ?? strip;
        const rect = strip?.getBoundingClientRect();
        // Under a modal the strip is inert: the menu opens at the strip's
        // corner and focus returns into the modal, to what had it.
        const modal = layerStack.modalDepth() > 0;
        setSession({ x: rect?.left ?? 0, y: rect?.bottom ?? 0, anchor: modal ? null : start, depth: liveModalDepth() });
      }),
    [],
  );

  const text = messages.shell.window;
  const items: HubMenuEntry[] = [
    {
      id: "restore",
      label: text.restore,
      icon: <Copy {...ICON} />,
      disabled: !maximized,
      onSelect: () => void toggleMaximizeWindow(),
    },
    { id: "minimize", label: text.minimize, icon: <Minus {...ICON} />, onSelect: () => void minimizeWindow() },
    {
      id: "maximize",
      label: text.maximize,
      icon: <Square {...ICON} />,
      disabled: maximized,
      onSelect: () => void toggleMaximizeWindow(),
    },
    { kind: "separator", id: "separator" },
    {
      id: "close",
      label: text.close,
      icon: <CloseIcon {...ICON} />,
      shortcut: [messages.shell.keys.alt, "F4"],
      keyShortcuts: "Alt+F4",
      onSelect: () => void closeWindow(),
    },
  ];

  const menu = (open: MenuSession) => (
    <HubContextMenuLayer
      label={text.menu}
      items={items}
      position={{ x: open.x, y: open.y }}
      anchor={open.anchor}
      onClose={() => setSession(null)}
    />
  );

  return (
    <>
      <span ref={marker} data-scope="window-controls" data-part="menu-anchor" aria-hidden="true"
        className="hub-has-scope hub-scope-window-controls hub-has-part hub-part-menu-anchor"
      />
      {session !== null &&
        (session.depth === 0 ? (
          menu(session)
        ) : (
          <ModalLayerScope depth={session.depth}>{menu(session)}</ModalLayerScope>
        ))}
    </>
  );
}
