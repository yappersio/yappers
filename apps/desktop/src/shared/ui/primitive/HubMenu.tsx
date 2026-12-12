import { isMobileRuntime } from "../../platform/mobileRuntime";
import { MobileMenu, MobileContextMenu, MobileMenuSheet } from "../../../mobile/MobileMenu";
// Menu and ContextMenu (design-system 6.26, APG menu and menu button). The
// existing item contract stays (`id`, `label`, `icon`, `disabled`,
// `onSelect`, where a returned promise keeps the menu open with the item
// busy until it settles, generation-guarded); groups, checkbox and radio
// items, submenus, descriptions, shortcuts and a danger tone are added.
//
// Built on floating-ui: each menu tree is one `FloatingTree`, submenus open
// on hover through a safe polygon and on Right, Enter or Space. Rows keep
// real focus (roving), disabled rows stay focusable with `aria-disabled`, Up
// and Down wrap, typeahead is locale-aware. Every level registers with the
// layer stack: Escape closes the deepest level and returns focus to its
// opener, an outside press closes the levels it is outside of, Tab closes
// the tree. A context menu opens at the pointer (nothing highlighted) or, on
// Shift+F10 and the ContextMenu key, at the focused element's rectangle with
// its first row highlighted.

import {
  FloatingNode,
  FloatingPortal,
  FloatingTree,
  safePolygon,
  useFloatingNodeId,
  useHover,
  useInteractions,
  useMergeRefs,
} from "@floating-ui/react";
import { Check, ChevronRight, Circle } from "lucide-react";
import { BusyIcon } from "../icons/HubIcons";
import {
  createContext,
  useContext,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type KeyboardEventHandler,
  type MouseEvent,
  type MouseEventHandler,
  type PointerEventHandler,
  type ReactElement,
  type ReactNode,
  type Ref,
  cloneElement,
  isValidElement,
} from "react";

import { useLayer, type LayerHandle } from "../overlay/layerStack";
import { EMPTY_TYPEAHEAD, type Typeahead } from "../overlay/selectModel";
import { useHubFloating, type FloatingKind, type HubFloating } from "../overlay/useHubFloating";
import { useLayerRoot } from "../overlay/useLayerRoot";
import { HubButton, HubIconButton, type HubIconButtonProps } from "./HubButton";
import { HubKbd } from "./HubKbd";
import { HubSlider } from "./HubSlider";
import { targetDefersToDesktopContextMenu } from "./desktopContextMenuModel";
import {
  ariaKeyShortcuts,
  menuHasIcons,
  menuExclusivity,
  menuKey,
  menuNavItems,
  rootMenuOwnsPress,
  type HubMenuCheckboxItem,
  type HubMenuEntry,
  type HubMenuItem,
  type HubMenuRadioGroup,
  type HubMenuSliderItem,
  type HubMenuSubmenu,
} from "./menuModel";
import { anatomyProps } from "../anatomy";

export type {
  HubMenuCheckboxItem,
  HubMenuEntry,
  HubMenuGroup,
  HubMenuItem,
  HubMenuRadioGroup,
  HubMenuSeparator,
  HubMenuSliderItem,
  HubMenuSubmenu,
} from "./menuModel";

/** Hover time before a submenu opens (logic timer). */
export const SUBMENU_OPEN_DELAY_MS = 75;

export interface ContextMenuPosition {
  x: number;
  y: number;
}

export interface HubMenuTriggerProps {
  ref: Ref<HTMLButtonElement>;
  type: "button";
  "aria-haspopup": "menu";
  "aria-expanded": boolean;
  "aria-controls": string | undefined;
  "data-state": "open" | "closed";
  onClick: MouseEventHandler<HTMLButtonElement>;
  onKeyDown: KeyboardEventHandler<HTMLButtonElement>;
}

export type HubMenuTrigger =
  | {
      kind: "icon";
      icon: ReactNode;
      size?: HubIconButtonProps["size"];
      badge?: ReactNode;
    }
  | {
      kind: "custom";
      render(props: HubMenuTriggerProps): ReactElement<HubMenuTriggerProps, "button">;
    };

export interface HubContextMenuTargetProps {
  "aria-label": string;
  "aria-haspopup"?: "menu";
  "aria-expanded"?: boolean;
  "aria-controls"?: string;
  onPointerDown?: PointerEventHandler<HTMLElement>;
  onPointerMove?: PointerEventHandler<HTMLElement>;
  onPointerUp?: PointerEventHandler<HTMLElement>;
  onPointerCancel?: PointerEventHandler<HTMLElement>;
  onContextMenu?: MouseEventHandler<HTMLElement>;
  onKeyDown?: KeyboardEventHandler<HTMLElement>;
}

/** Where a level puts focus when it opens. */
type InitialFocus = "first" | "last" | "content";

interface MenuTree {
  /** Closes every level; `focusOpener` returns focus to the root's opener. */
  closeAll(focusOpener: boolean): void;
  restoreFocusOnAction: boolean;
  /** A generation guard for async `onSelect`: bumped when the tree closes. */
  generation: { current: number };
}

interface MenuLevelContextValue {
  tree: MenuTree;
  parent: { current: LayerHandle | null };
}

const MenuLevelContext = createContext<MenuLevelContextValue | null>(null);

function collator(): Intl.Collator {
  return new Intl.Collator(document.documentElement.lang || undefined, { sensitivity: "base" });
}

function rowsOf(content: HTMLElement | null): HTMLElement[] {
  if (content === null) return [];
  return [...content.querySelectorAll<HTMLElement>("[data-menu-row]")].filter(
    (row) => row.closest('[data-part="content"]') === content,
  );
}

// ---------------------------------------------------------------------------
// One level: positioner, content and rows.

interface MenuLevelProps {
  id: string;
  label: string;
  entries: readonly HubMenuEntry[];
  kind: FloatingKind;
  floating: HubFloating | null;
  initialFocus: InitialFocus;
  submenu: boolean;
  /** Closes this level only (a submenu), focusing its trigger. */
  onCloseLevel(): void;
  getFloatingProps?(): Record<string, unknown>;
}

function MenuLevel({
  id,
  label,
  entries,
  kind,
  floating,
  initialFocus,
  submenu,
  onCloseLevel,
  getFloatingProps,
}: MenuLevelProps) {
  const level = useContext(MenuLevelContext);
  const contentRef = useRef<HTMLDivElement | null>(null);
  const typeahead = useRef<Typeahead>(EMPTY_TYPEAHEAD);
  const [highlighted, setHighlighted] = useState<string | null>(null);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const rows = menuNavItems(entries);
  const staticSpecimen = floating === null;
  const status = floating?.status ?? "open";

  // Initial focus on the first frame the level shows (after positioning). A
  // submenu opened by hover leaves focus on its trigger: focus moves in when
  // the pointer reaches a row, or on Right.
  useLayoutEffect(() => {
    if (staticSpecimen || status !== "initial" || floating?.isPositioned !== true) return;
    if (submenu && initialFocus === "content") return;
    const content = contentRef.current;
    const levelRows = rowsOf(content);
    const target =
      initialFocus === "first" ? levelRows[0] : initialFocus === "last" ? levelRows.at(-1) : content;
    (target ?? content)?.focus({ preventScroll: true });
  }, [floating?.isPositioned, initialFocus, staticSpecimen, status, submenu]);

  function focusRow(index: number) {
    rowsOf(contentRef.current)[index]?.focus({ preventScroll: true });
  }

  function currentIndex(): number {
    return rowsOf(contentRef.current).findIndex((row) => row === document.activeElement);
  }

  function onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (staticSpecimen || level === null) return;
    // Keys belong to the deepest level that holds focus.
    if ((event.target as HTMLElement).closest('[data-scope="menu"][data-part="content"]') !== event.currentTarget) {
      return;
    }
    const index = currentIndex();
    const active = document.activeElement as HTMLElement | null;
    const result = menuKey(rows, event, index, {
      submenu,
      onSubmenuTrigger: active?.dataset.part === "submenu-trigger",
      typeahead: typeahead.current,
      now: performance.now(),
      collator: collator(),
    });
    typeahead.current = result.typeahead;
    switch (result.action.type) {
      case "focus":
        event.preventDefault();
        focusRow(result.action.index);
        return;
      case "open-submenu":
        event.preventDefault();
        active?.dispatchEvent(new CustomEvent("hub-menu-open-submenu"));
        return;
      case "close-submenu":
        event.preventDefault();
        onCloseLevel();
        return;
      case "close-all":
        level.tree.closeAll(true);
        return;
      case "none":
        return;
    }
  }

  function activate(key: string, run: () => void | Promise<void>) {
    if (level === null || busyKey !== null) return;
    const tree = level.tree;
    const result = run();
    if (result === undefined) {
      tree.closeAll(tree.restoreFocusOnAction);
      return;
    }
    const generation = tree.generation.current;
    setBusyKey(key);
    const settle = () => {
      if (tree.generation.current !== generation) return;
      setBusyKey(null);
      tree.closeAll(tree.restoreFocusOnAction);
    };
    void result.then(settle, settle);
  }

  const icons = menuHasIcons(entries);
  const rowProps = (key: string, disabled: boolean) => ({
    id: `${id}-row-${key}`,
    tabIndex: -1,
    "data-menu-row": "",
    "data-scope": "menu",
    "aria-disabled": disabled || busyKey !== null || undefined,
    "data-disabled": disabled ? "" : undefined,
    "data-highlighted": highlighted === key ? "" : undefined,
    onFocus: () => setHighlighted(key),
    onBlur: () => setHighlighted((current) => (current === key ? null : current)),
    onPointerMove: (event: { currentTarget: HTMLElement; pointerType: string }) => {
      if (!staticSpecimen && event.pointerType === "mouse" && document.activeElement !== event.currentTarget) {
        event.currentTarget.focus({ preventScroll: true });
      }
    },
  });

  function renderEntry(entry: HubMenuEntry): ReactNode {
    switch (entry.kind) {
      case "separator":
        return <div key={entry.id} {...anatomyProps("div", {
        "role": "separator",
        "data-scope": "menu",
        "data-part": "separator",
      })} />;
      case "group":
        return (
          <div key={entry.id} {...anatomyProps("div", {
        "role": "group",
        "aria-labelledby": entry.label === undefined ? undefined : `${id}-group-${entry.id}`,
        "data-scope": "menu",
        "data-part": "group",
      })} >
            {entry.label !== undefined && (
              <div {...anatomyProps("div", {
        "id": `${id}-group-${entry.id}`,
        "data-scope": "menu",
        "data-part": "group-label",
      })} >
                {entry.label}
              </div>
            )}
            {entry.items.map(renderEntry)}
          </div>
        );
      case "radio-group":
        return renderRadioGroup(entry);
      case "checkbox":
        return renderCheckbox(entry);
      case "slider":
        return renderSlider(entry);
      case "submenu":
        return (
          <SubmenuRow
            key={entry.id}
            entry={entry}
            levelId={id}
            icons={icons}
            rowProps={rowProps(entry.id, entry.disabled === true)}
          />
        );
      default:
        return renderItem(entry);
    }
  }

  function renderItem(item: HubMenuItem) {
    const disabled = item.disabled === true;
    const busy = busyKey === item.id;
    return (
      <button key={item.id} {...anatomyProps("button", {
        "type": "button",
        "role": "menuitem",
        ...rowProps(item.id, disabled),
        "data-part": "item",
        "data-tone": item.tone === "danger" ? "danger" : undefined,
        "data-busy": busy ? "" : undefined,
        "aria-busy": busy || undefined,
        "aria-keyshortcuts": item.keyShortcuts ?? ariaKeyShortcuts(item.shortcut),
        "onClick": () => {
          if (!disabled) activate(item.id, item.onSelect);
        },
      })} >
        <RowBody icon={item.icon} icons={icons} label={item.label} description={item.description} shortcut={item.shortcut}>
          {busy && <BusyIcon {...anatomyProps("svg", {
        "aria-hidden": "true",
        "size": 16,
        "data-scope": "menu",
        "data-part": "item-spinner",
      })} />}
        </RowBody>
      </button>
    );
  }

  function renderCheckbox(item: HubMenuCheckboxItem) {
    const disabled = item.disabled === true;
    const toggle = (keepOpen: boolean) => {
      if (disabled || busyKey !== null) return;
      item.onCheckedChange(!item.checked);
      if (!keepOpen) level?.tree.closeAll(level.tree.restoreFocusOnAction);
    };
    return (
      <button key={item.id} {...anatomyProps("button", {
        "type": "button",
        "role": "menuitemcheckbox",
        "aria-checked": item.checked,
        ...rowProps(item.id, disabled),
        "data-part": "checkbox-item",
        "data-state": item.checked ? "checked" : "unchecked",
        "aria-keyshortcuts": item.keyShortcuts ?? ariaKeyShortcuts(item.shortcut),
        "onKeyDown": (event) => {
          if (event.key !== " ") return;
          event.preventDefault();
          toggle(true);
        },
        "onClick": () => toggle(false),
      })} >
        <RowBody icon={item.icon} icons={icons} label={item.label} description={item.description}
          shortcut={item.shortcut}>
          {item.checked && <Check aria-hidden="true" size={16} />}
        </RowBody>
      </button>
    );
  }

  function renderSlider(item: HubMenuSliderItem) {
    const disabled = item.disabled === true;
    return (
      <div key={item.id} {...anatomyProps("div", {
        "data-scope": "menu",
        "data-part": "slider-item",
        "data-disabled": disabled ? "" : undefined,
        "data-highlighted": highlighted === item.id ? "" : undefined,
        "onPointerMove": (event) => {
          if (staticSpecimen || event.pointerType !== "mouse") return;
          const thumb = event.currentTarget.querySelector<HTMLElement>('[role="slider"]');
          if (thumb !== null && document.activeElement !== thumb) thumb.focus({ preventScroll: true });
        },
      })} >
        <HubSlider
          className="hub-menu-slider"
          label={item.label}
          value={item.value}
          min={item.min}
          max={item.max}
          step={item.step}
          format={item.format}
          disabled={disabled}
          onValueChange={item.onValueChange}
          onValueCommit={item.onValueCommit}
          menuRow={{
            id: `${id}-row-${item.id}`,
            onFocus: () => setHighlighted(item.id),
            onBlur: () => setHighlighted((current) => (current === item.id ? null : current)),
          }}
        />
        {item.description !== undefined && (
          <span {...anatomyProps("span", {
        "data-scope": "menu",
        "data-part": "item-description",
        "role": "status",
      })} >
            {item.description}
          </span>
        )}
      </div>
    );
  }

  function renderRadioGroup(group: HubMenuRadioGroup) {
    return (
      <div key={group.id} {...anatomyProps("div", {
        "role": "group",
        "aria-label": group.label,
        "data-scope": "menu",
        "data-part": "radio-group",
      })} >
        {group.items.map((item) => {
          const key = `${group.id}:${item.value}`;
          const disabled = item.disabled === true;
          const checked = item.value === group.value;
          const choose = (keepOpen: boolean) => {
            if (disabled || busyKey !== null) return;
            if (!checked) group.onValueChange(item.value);
            if (!keepOpen) level?.tree.closeAll(level.tree.restoreFocusOnAction);
          };
          return (
            <button key={key} {...anatomyProps("button", {
        "type": "button",
        "role": "menuitemradio",
        "aria-checked": checked,
        ...rowProps(key, disabled),
        "data-part": "radio-item",
        "data-state": checked ? "checked" : "unchecked",
        "onKeyDown": (event) => {
                if (event.key !== " ") return;
                event.preventDefault();
                choose(true);
              },
        "onClick": () => choose(false),
      })} >
              <RowBody icons={icons} label={item.label} description={item.description}>
                {checked && <Circle {...anatomyProps("svg", {
        "aria-hidden": "true",
        "size": 8,
        "data-scope": "menu",
        "data-part": "radio-dot",
      })} />}
              </RowBody>
            </button>
          );
        })}
      </div>
    );
  }

  const content = (
    <div ref={contentRef} {...anatomyProps("div", {
        "id": id,
        "role": "menu",
        "aria-label": label,
        "aria-orientation": "vertical",
        "aria-busy": busyKey !== null || undefined,
        "tabIndex": -1,
        "data-scope": "menu",
        "data-part": "content",
        "data-kind": kind,
        "data-state": "open",
        "data-status": status,
        "data-side": floating?.side ?? "bottom",
        "data-align": floating?.align ?? "start",
        "data-icons": icons ? "" : undefined,
        "onKeyDown": onKeyDown,
        "onPointerLeave": (event) => {
        if (staticSpecimen || event.pointerType !== "mouse") return;
        const content = contentRef.current;
        if (content !== null && content.contains(document.activeElement) && document.activeElement !== content) {
          const active = document.activeElement as HTMLElement;
          if (active.getAttribute("aria-expanded") !== "true") content.focus({ preventScroll: true });
        }
      },
        ...getFloatingProps?.(),
        // A portalled menu must not press or activate its owning row.
        "onPointerDown": (event) => event.stopPropagation(),
        "onClick": (event) => event.stopPropagation(),
      })} >
      {/* Rows scroll inside the viewport, so the surface (a Relay chamfer) never scrolls away. */}
      <div {...anatomyProps("div", {
        "data-scope": "menu",
        "data-part": "viewport",
      })} >
        {entries.map(renderEntry)}
      </div>
    </div>
  );

  return (
    <div {...anatomyProps("div", {
        ...(floating === null
        ? { "data-side": "bottom" as const, "data-align": "start" as const, "data-positioned": "" }
        : floating.positionerProps),
        "data-scope": "menu",
        "data-part": "positioner",
        "data-static": staticSpecimen ? "" : undefined,
      })} >
      {content}
    </div>
  );
}

function RowBody({
  icon,
  icons,
  label,
  description,
  shortcut,
  children,
}: {
  icon?: ReactNode;
  icons: boolean;
  label: string;
  description?: string;
  shortcut?: readonly string[];
  children?: ReactNode;
}) {
  return (
    <>
      {icons && (
        <span {...anatomyProps("span", {
        "data-scope": "menu",
        "data-part": "item-icon",
        "aria-hidden": "true",
      })} >
          {icon}
        </span>
      )}
      <span {...anatomyProps("span", {
        "data-scope": "menu",
        "data-part": "item-text",
      })} >
        <span {...anatomyProps("span", {
        "data-scope": "menu",
        "data-part": "item-label",
      })} >
          {label}
        </span>
        {description !== undefined && (
          <span {...anatomyProps("span", {
        "data-scope": "menu",
        "data-part": "item-description",
      })} >
            {description}
          </span>
        )}
      </span>
      {shortcut !== undefined && shortcut.length > 0 && (
        <span {...anatomyProps("span", {
        "data-scope": "menu",
        "data-part": "item-shortcut",
        "aria-hidden": "true",
      })} >
          <HubKbd keys={shortcut} />
        </span>
      )}
      <span {...anatomyProps("span", {
        "data-scope": "menu",
        "data-part": "item-indicator",
        "aria-hidden": "true",
      })} >
        {children}
      </span>
    </>
  );
}

// ---------------------------------------------------------------------------
// Submenus.

function SubmenuRow({
  entry,
  levelId,
  icons,
  rowProps,
}: {
  entry: HubMenuSubmenu;
  levelId: string;
  icons: boolean;
  rowProps: Record<string, unknown>;
}) {
  const level = useContext(MenuLevelContext);
  const [open, setOpen] = useState(false);
  const [initialFocus, setInitialFocus] = useState<InitialFocus>("content");
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const nodeId = useFloatingNodeId();
  const disabled = entry.disabled === true;
  const root = useLayerRoot("floating");
  const floating = useHubFloating("submenu", {
    open,
    onOpenChange: (next) => setOpen(next && !disabled),
    nodeId,
  });
  const hover = useHover(floating.context, {
    enabled: !disabled,
    handleClose: safePolygon({ blockPointerEvents: false }),
    delay: { open: SUBMENU_OPEN_DELAY_MS },
  });
  const { getReferenceProps, getFloatingProps } = useInteractions([hover]);
  const handle = useLayer(open, {
    kind: "menu",
    parent: level?.parent.current ?? null,
    element: () => floating.refs.floating.current,
    inside: (target) => triggerRef.current?.contains(target) ?? false,
    onDismiss: () => setOpen(false),
    opener: triggerRef.current,
    returnFocus: () => floating.refs.floating.current?.contains(document.activeElement) ?? false,
    focusFallback: () => triggerRef.current,
  });

  // Right, Enter and Space open the submenu with its first row focused.
  useEffect(() => {
    const trigger = triggerRef.current;
    if (trigger === null) return;
    const openFromKeyboard = () => {
      if (disabled) return;
      setInitialFocus("first");
      setOpen(true);
    };
    trigger.addEventListener("hub-menu-open-submenu", openFromKeyboard);
    return () => trigger.removeEventListener("hub-menu-open-submenu", openFromKeyboard);
  }, [disabled]);

  const mergedRef = useMergeRefs<HTMLButtonElement>([triggerRef, floating.refs.setReference]);
  const id = `${levelId}-sub-${entry.id}`;
  return (
    <>
      <button
        type="button"
        role="menuitem"
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={open ? id : undefined}
        {...anatomyProps("button", { ...getReferenceProps({
          ...rowProps,
          onPointerEnter: () => setInitialFocus("content"),
        }), "data-part": "submenu-trigger" })}
        ref={mergedRef}
        data-part="submenu-trigger"
        data-state={open ? "open" : "closed"}
        onClick={() => {
          if (disabled) return;
          setInitialFocus("first");
          setOpen(true);
        }}
        onKeyDown={(event) => {
          if (event.key !== "Enter" && event.key !== " ") return;
          event.preventDefault();
          if (disabled) return;
          setInitialFocus("first");
          setOpen(true);
        }}
      >
        <RowBody icon={entry.icon} icons={icons} label={entry.label}>
          <ChevronRight {...anatomyProps("svg", {
        "aria-hidden": "true",
        "size": 16,
        "data-scope": "menu",
        "data-part": "submenu-indicator",
      })} />
        </RowBody>
      </button>
      {floating.mounted && level !== null && (
        <FloatingNode id={nodeId}>
          <FloatingPortal root={root}>
            <MenuLevelContext.Provider value={{ tree: level.tree, parent: handle }}>
              <MenuLevel
                id={id}
                label={entry.label}
                entries={entry.items}
                kind="submenu"
                floating={floating}
                initialFocus={initialFocus}
                submenu
                onCloseLevel={() => {
                  setOpen(false);
                  triggerRef.current?.focus({ preventScroll: true });
                }}
                getFloatingProps={getFloatingProps}
              />
            </MenuLevelContext.Provider>
          </FloatingPortal>
        </FloatingNode>
      )}
    </>
  );
}

// ---------------------------------------------------------------------------
// Roots.

interface RootOptions {
  kind: "menu" | "context-menu";
  open: boolean;
  setOpen(open: boolean): void;
  restoreFocusOnAction: boolean;
  trigger: { current: HTMLElement | null };
  focusFallback?(): HTMLElement | null;
  nodeId?: string;
}

/** The root level's floating, layer and tree wiring, shared by the menu button and the context menu. */
function useMenuRoot({ kind, open, setOpen, restoreFocusOnAction, trigger, focusFallback, nodeId }: RootOptions) {
  const returnOnClose = useRef(false);
  const generation = useRef(0);
  const floating = useHubFloating(kind, {
    open,
    onOpenChange: (next) => {
      if (!next) returnOnClose.current = false;
      setOpen(next);
    },
    nodeId,
    // A context menu is positioned at a point; its target is what scrolls.
    scrollAnchor: trigger,
  });
  const handle = useLayer(open, {
    kind,
    element: () => floating.refs.floating.current,
    inside: (target) => rootMenuOwnsPress(kind, trigger.current, target),
    onDismiss: (reason) => {
      returnOnClose.current = reason === "escape";
      setOpen(false);
    },
    opener: trigger.current,
    returnFocus: () => returnOnClose.current,
    focusFallback: () => focusFallback?.() ?? trigger.current,
  });

  useEffect(() => {
    if (!open) generation.current += 1;
  }, [open]);

  // Opening this menu closes any other root menu that is open.
  const setOpenRef = useRef(setOpen);
  setOpenRef.current = setOpen;
  useLayoutEffect(() => {
    if (!open) return undefined;
    return menuExclusivity.claim(() => setOpenRef.current(false));
  }, [open]);

  const tree: MenuTree = {
    closeAll(focusOpener) {
      generation.current += 1;
      returnOnClose.current = focusOpener;
      setOpen(false);
      if (focusOpener) trigger.current?.focus({ preventScroll: true });
    },
    restoreFocusOnAction,
    generation,
  };
  return { floating, handle, tree };
}

function requiredCustomTrigger(
  element: ReactElement<HubMenuTriggerProps, "button">,
  props: HubMenuTriggerProps,
) {
  if (!isValidElement(element) || element.type !== "button") {
    throw new Error("HubMenu custom trigger must render one button");
  }
  return cloneElement(element, props);
}

/** A menu button: the trigger and its menu. */
function DesktopHubMenu({
  label,
  items,
  trigger: triggerKind,
  portal = true,
  defaultOpen = false,
}: {
  label: string;
  items: readonly HubMenuEntry[];
  trigger?: HubMenuTrigger;
  /** `false`: a static specimen (galleries, markup tests), rendered in place; with `defaultOpen`, open. */
  portal?: boolean;
  defaultOpen?: boolean;
}) {
  return (
    <FloatingTree>
      <MenuButton label={label} items={items} trigger={triggerKind} portal={portal} defaultOpen={defaultOpen} />
    </FloatingTree>
  );
}

function MenuButton({
  label,
  items,
  trigger: triggerKind,
  portal,
  defaultOpen,
}: {
  label: string;
  items: readonly HubMenuEntry[];
  trigger?: HubMenuTrigger;
  portal: boolean;
  defaultOpen: boolean;
}) {
  const staticSpecimen = !portal;
  const [open, setOpen] = useState(staticSpecimen && defaultOpen);
  const [initialFocus, setInitialFocus] = useState<InitialFocus>("content");
  const trigger = useRef<HTMLButtonElement | null>(null);
  const menuId = useId();
  const nodeId = useFloatingNodeId();
  const root = useLayerRoot("floating");
  const { floating, handle, tree } = useMenuRoot({
    kind: "menu",
    open: open && !staticSpecimen,
    setOpen,
    // A menu behind an icon or custom trigger usually opens something else: focus stays with it.
    restoreFocusOnAction: triggerKind === undefined,
    trigger,
    nodeId,
  });
  const triggerRef = useMergeRefs<HTMLButtonElement>([trigger, floating.refs.setReference]);

  function openWith(focus: InitialFocus) {
    setInitialFocus(focus);
    setOpen(true);
  }

  const triggerProps: HubMenuTriggerProps = {
    ref: triggerRef,
    type: "button",
    "aria-haspopup": "menu",
    "aria-expanded": open,
    "aria-controls": open ? menuId : undefined,
    "data-state": open ? "open" : "closed",
    onClick: (event) => {
      if (staticSpecimen) return;
      if (open) {
        setOpen(false);
        return;
      }
      openWith(event.detail === 0 ? "first" : "content");
    },
    onKeyDown: (event) => {
      if (staticSpecimen) return;
      if (event.key === "Enter" || event.key === " " || event.key === "ArrowDown") {
        event.preventDefault();
        openWith("first");
      } else if (event.key === "ArrowUp") {
        event.preventDefault();
        openWith("last");
      }
    },
  };

  const triggerElement =
    triggerKind === undefined ? (
      <HubButton variant="ghost" {...triggerProps}>
        {label}
      </HubButton>
    ) : triggerKind.kind === "icon" ? (
      <HubIconButton {...triggerProps} label={label} size={triggerKind.size} badge={triggerKind.badge} icon={triggerKind.icon} />
    ) : (
      requiredCustomTrigger(triggerKind.render(triggerProps), triggerProps)
    );

  const level = (
    <MenuLevelContext.Provider value={{ tree, parent: handle }}>
      <MenuLevel
        id={menuId}
        label={label}
        entries={items}
        kind="menu"
        floating={staticSpecimen ? null : floating}
        initialFocus={initialFocus}
        submenu={false}
        onCloseLevel={() => tree.closeAll(true)}
      />
    </MenuLevelContext.Provider>
  );

  return (
    <>
      {triggerElement}
      {staticSpecimen
        ? open && level
        : floating.mounted && (
            <FloatingNode id={nodeId}>
              <FloatingPortal root={root}>{level}</FloatingPortal>
            </FloatingNode>
          )}
    </>
  );
}

const CONTEXT_FOCUSABLE =
  'button:not(:disabled), a[href], input:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex="-1"])';

/** Platform dispatch leaves the desktop menu tree and static gallery specimens intact. */
export function HubMenu(props: Parameters<typeof DesktopHubMenu>[0]) {
  return isMobileRuntime() && props.portal !== false ? <MobileMenu {...props} /> : <DesktopHubMenu {...props} />;
}

export function HubContextMenu(props: Parameters<typeof DesktopHubContextMenu>[0]) {
  return isMobileRuntime() ? <MobileContextMenu {...props} /> : <DesktopHubContextMenu {...props} />;
}

export function HubContextMenuLayer(props: Parameters<typeof DesktopHubContextMenuLayer>[0]) {
  if (isMobileRuntime()) return <MobileMenuSheet id={props.id} label={props.label} items={props.items} onClose={props.onClose} opener={props.anchor ?? (document.activeElement instanceof HTMLElement ? document.activeElement : null)} focusFallback={props.focusFallback} />;
  return <DesktopHubContextMenuLayer {...props} />;
}

/** A context menu for one target: right-click, Shift+F10 or the ContextMenu key. */
function DesktopHubContextMenu({
  label,
  items,
  children,
  renderTarget,
  focusFallback,
  disabled = false,
}: {
  label: string;
  items: readonly HubMenuEntry[];
  children?: ReactNode;
  renderTarget?(props: HubContextMenuTargetProps): ReactNode;
  focusFallback?(): HTMLElement | null;
  disabled?: boolean;
}) {
  const [session, setSession] = useState<{ position: ContextMenuPosition; anchor: HTMLElement | null } | null>(
    null,
  );
  const menuId = useId();
  const target = useRef<HTMLElement | null>(null);

  useLayoutEffect(() => {
    if (disabled && session !== null) setSession(null);
  }, [disabled, session]);

  function handleContextMenu(event: MouseEvent<HTMLElement>) {
    if (disabled || targetDefersToDesktopContextMenu(event.target)) return;
    event.preventDefault();
    const eventTarget =
      event.target instanceof Element ? event.target.closest<HTMLElement>(CONTEXT_FOCUSABLE) : null;
    const fallback = focusFallback?.() ?? null;
    const focusTarget =
      eventTarget !== null && event.currentTarget.contains(eventTarget)
        ? eventTarget
        : fallback !== null && event.currentTarget.contains(fallback)
          ? fallback
          : event.currentTarget;
    focusTarget.focus({ preventScroll: true });
    target.current = focusTarget;
    setSession({ position: { x: event.clientX, y: event.clientY }, anchor: null });
  }

  function handleTargetKeyDown(event: KeyboardEvent<HTMLElement>) {
    if (disabled) return;
    if (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10")) return;
    if (targetDefersToDesktopContextMenu(event.target)) return;
    event.preventDefault();
    const anchor = event.target instanceof HTMLElement ? event.target : event.currentTarget;
    target.current = anchor;
    const rect = anchor.getBoundingClientRect();
    setSession({ position: { x: rect.left, y: rect.bottom }, anchor });
  }

  const targetProps: HubContextMenuTargetProps = disabled
    ? { "aria-label": label }
    : {
        "aria-label": label,
        "aria-haspopup": "menu",
        "aria-expanded": session !== null,
        "aria-controls": session === null ? undefined : menuId,
        onContextMenu: handleContextMenu,
        onKeyDown: handleTargetKeyDown,
      };

  return (
    <>
      {renderTarget === undefined ? (
        <div {...anatomyProps("div", {
        "data-scope": "context-menu",
        "data-part": "target",
        "className": "hub-context-target",
        ...targetProps,
        "tabIndex": 0,
      })} >
          {children}
        </div>
      ) : (
        renderTarget(targetProps)
      )}
      {!disabled && session !== null && (
        <HubContextMenuLayer
          id={menuId}
          label={label}
          items={items}
          position={session.position}
          anchor={session.anchor}
          focusFallback={focusFallback}
          onClose={() => setSession(null)}
        />
      )}
    </>
  );
}

/**
 * An open context menu at a viewport point (pointer opens, nothing
 * highlighted) or at an element (`anchor`: keyboard opens, first row
 * highlighted). Unmount it to close; `onClose` asks the owner to.
 */
function DesktopHubContextMenuLayer({
  id,
  label,
  items,
  position,
  anchor = null,
  focusFallback,
  onClose,
}: {
  id?: string;
  label: string;
  items: readonly HubMenuEntry[];
  position: ContextMenuPosition;
  anchor?: HTMLElement | null;
  focusFallback?(): HTMLElement | null;
  onClose(): void;
}) {
  return (
    <FloatingTree>
      <ContextMenuRoot
        id={id}
        label={label}
        items={items}
        position={position}
        anchor={anchor}
        focusFallback={focusFallback}
        onClose={onClose}
      />
    </FloatingTree>
  );
}

function ContextMenuRoot({
  id,
  label,
  items,
  position,
  anchor,
  focusFallback,
  onClose,
}: {
  id?: string;
  label: string;
  items: readonly HubMenuEntry[];
  position: ContextMenuPosition;
  anchor: HTMLElement | null;
  focusFallback?(): HTMLElement | null;
  onClose(): void;
}) {
  const generatedId = useId();
  const menuId = id ?? generatedId;
  const nodeId = useFloatingNodeId();
  const opener = useRef<HTMLElement | null>(null);
  const [open, setOpenState] = useState(true);
  const root = useLayerRoot("floating");
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  const { floating, handle, tree } = useMenuRoot({
    kind: "context-menu",
    open,
    setOpen: setOpenState,
    restoreFocusOnAction: true,
    trigger: opener,
    focusFallback,
    nodeId,
  });

  // The owner unmounts the layer once its exit has played.
  useEffect(() => {
    if (!open && !floating.mounted) onCloseRef.current();
  }, [floating.mounted, open]);

  useLayoutEffect(() => {
    opener.current = anchor ?? (document.activeElement instanceof HTMLElement ? document.activeElement : null);
    floating.refs.setPositionReference(
      anchor ?? {
        getBoundingClientRect: () => new DOMRect(position.x, position.y, 0, 0),
      },
    );
  }, [anchor, floating.refs, position.x, position.y]);

  return (
    floating.mounted && (
      <FloatingNode id={nodeId}>
        <FloatingPortal root={root}>
          <MenuLevelContext.Provider value={{ tree, parent: handle }}>
            <MenuLevel
              id={menuId}
              label={label}
              entries={items}
              kind="context-menu"
              floating={floating}
              initialFocus={anchor === null ? "content" : "first"}
              submenu={false}
              onCloseLevel={() => tree.closeAll(true)}
            />
          </MenuLevelContext.Provider>
        </FloatingPortal>
      </FloatingNode>
    )
  );
}
