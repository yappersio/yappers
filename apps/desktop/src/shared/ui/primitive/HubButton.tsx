import {
  forwardRef,
  useEffect,
  useRef,
  useState,
  type ButtonHTMLAttributes,
  type CSSProperties,
  type KeyboardEvent,
  type MouseEvent,
  type ReactNode,
} from "react";

import { uiSound } from "../../../app/sounds/uiSounds";
import { AlertIcon, SuccessIcon } from "../icons/HubIcons";
import { HubKbd } from "./HubKbd";
import { HubSpinner } from "./HubSpinner";
import { HubTooltip } from "./HubTooltip";
import { anatomyProps } from "../anatomy";

// design-system 6.7: appears after --hub-delay-busy-show (120ms), stays
// visible at least 400ms once shown, so a fast round trip never flickers.
const BUSY_APPEAR_DELAY_MS = 120;
const BUSY_MIN_VISIBLE_MS = 400;

/**
 * A press on a button: refused while the button is blocked, else heard (with click sounds on, see
 * `uiSounds.ts`) and handed to the caller.
 */
export function pressButton(
  blocked: boolean,
  event: MouseEvent<HTMLButtonElement>,
  onClick: ((event: MouseEvent<HTMLButtonElement>) => void) | undefined,
): void {
  if (blocked) {
    event.preventDefault();
    return;
  }
  uiSound("click");
  onClick?.(event);
}

export type HubButtonVariant = "primary" | "secondary" | "ghost" | "quiet" | "danger" | "link";
/** "compact"/"default"/"large" are the pre-rebuild names, kept as aliases of "sm"/"md"/"lg". */
export type HubButtonSize = "xs" | "sm" | "md" | "lg" | "compact" | "default" | "large";
export type HubButtonState = "idle" | "busy" | "done" | "failed";

export interface HubButtonShortcut {
  /** Localized display keys ("Ctrl", "K"), rendered as a trailing `HubKbd`. */
  readonly keys: readonly string[];
  /** The `aria-keyshortcuts` value ("Control+K"); derived by joining `keys` with "+" when omitted. */
  readonly ariaKeyShortcuts?: string;
}

export interface HubButtonProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, "children"> {
  variant?: HubButtonVariant;
  size?: HubButtonSize;
  /** The full lifecycle state (design-system 6.7). Omitted: derived from the legacy `busy` prop. */
  state?: HubButtonState;
  /** Legacy: equivalent to `state="busy"` when `state` is not given. */
  busy?: boolean;
  icon?: ReactNode;
  /** Shown in the label stack while `state === "busy"`; the idle label stays reserved beneath it. */
  busyLabel?: ReactNode;
  /** Shown in the label stack for the "done" flash (the caller returns to `state="idle"` after, at most 900ms). */
  doneLabel?: ReactNode;
  /** For toggle buttons: `aria-pressed` and `data-pressed`. */
  pressed?: boolean;
  shortcut?: HubButtonShortcut;
  /** A trailing part (a count, a chevron); rendered after `shortcut`, if both are given. */
  trailing?: ReactNode;
  /** `0..1`: shows the `progress` part's determinate fill. */
  progress?: number;
  children: ReactNode;
}

export const HubButton = forwardRef<HTMLButtonElement, HubButtonProps>(function HubButton(
  {
    variant = "secondary",
    size = "default",
    state,
    busy = false,
    icon,
    busyLabel,
    doneLabel,
    pressed,
    shortcut,
    trailing,
    progress,
    className,
    disabled,
    onClick,
    onKeyDown,
    children,
    ...props
  },
  ref,
) {
  const effectiveState: HubButtonState = state ?? (busy ? "busy" : "idle");
  const showBusyIndicator = useDelayedBusyIndicator(effectiveState);
  const blocked = effectiveState === "busy" || disabled === true;

  const handleClick = (event: MouseEvent<HTMLButtonElement>) => pressButton(blocked, event, onClick);
  const handleKeyDown = (event: KeyboardEvent<HTMLButtonElement>) => {
    if (blocked && (event.key === "Enter" || event.key === " ")) {
      event.preventDefault();
      return;
    }
    onKeyDown?.(event);
  };

  const hasIcon = icon !== undefined;
  const indicator =
    effectiveState === "failed" ? (
      <AlertIcon aria-hidden="true" size={16} />
    ) : effectiveState === "done" ? (
      <SuccessIcon aria-hidden="true" size={16} />
    ) : showBusyIndicator ? (
      <HubSpinner size={16} />
    ) : null;
  // Without an icon the indicator overlays the label stack (design-system
  // 6.7), so the button keeps its box in every state (8.1 invariant 2).
  const overlay = !hasIcon && indicator !== null;
  const activeLabel: ButtonLabelPart =
    effectiveState === "busy" && busyLabel !== undefined
      ? "busy-label"
      : effectiveState === "done" && doneLabel !== undefined
        ? "done-label"
        : "label";
  const labelProps = (part: ButtonLabelPart) => ({
    "data-scope": "button",
    "data-part": part,
    "data-type": "button",
    // A label never wraps (THEME2): a width that really forces it ends it with an ellipsis, and
    // the full label then shows as a truncation tooltip.
    "data-truncate": "",
    "data-inactive": part === activeLabel ? undefined : "",
    // Only a label another label replaces leaves the accessible name; the
    // active one stays named even while the indicator covers it.
    "aria-hidden": part === activeLabel ? undefined : true,
  });

  const button = (
    <button ref={ref} {...anatomyProps("button", {
        "type": "button",
        "className": [
        "hub-button",
        // Legacy classnames, kept alongside the new anatomy hooks so a
        // feature stylesheet still unmigrated from hub.legacy (design-system
        // 2.5) keeps whatever positioning it layered on top of them.
        `hub-button-${variant}`,
        `hub-button-${size}`,
        className,
      ]
        .filter(Boolean)
        .join(" "),
        "data-scope": "button",
        "data-part": "root",
        "data-variant": variant === "quiet" ? "ghost" : variant,
        "data-size": normalizeButtonSize(size),
        "data-state": effectiveState,
        "data-pressed": pressed === true ? "" : undefined,
        "data-indicator": overlay ? "" : undefined,
        "aria-pressed": pressed,
        "aria-busy": effectiveState === "busy" ? true : undefined,
        "aria-disabled": blocked ? true : undefined,
        "aria-keyshortcuts": shortcut?.ariaKeyShortcuts ?? shortcut?.keys.join("+"),
        "onClick": handleClick,
        "onKeyDown": handleKeyDown,
        ...props,
      })} >
      {hasIcon && (
        <span {...anatomyProps("span", {
        "data-scope": "button",
        "data-part": "icon",
        "aria-hidden": "true",
      })} >
          {indicator ?? icon}
        </span>
      )}
      <span {...anatomyProps("span", {
        "data-scope": "button",
        "data-part": "label-stack",
      })} >
        <span {...anatomyProps("span", {
        ...labelProps("label"),
      })} >{children}</span>
        {busyLabel !== undefined && <span {...anatomyProps("span", {
        ...labelProps("busy-label"),
      })} >{busyLabel}</span>}
        {doneLabel !== undefined && <span {...anatomyProps("span", {
        ...labelProps("done-label"),
      })} >{doneLabel}</span>}
        {overlay && (
          <span {...anatomyProps("span", {
        "data-scope": "button",
        "data-part": "indicator",
        "aria-hidden": "true",
      })} >
            {indicator}
          </span>
        )}
      </span>
      {(shortcut !== undefined || trailing !== undefined) && (
        <span {...anatomyProps("span", {
        "data-scope": "button",
        "data-part": "trailing",
        "aria-hidden": "true",
      })} >
          {shortcut !== undefined && <HubKbd keys={shortcut.keys} />}
          {trailing}
        </span>
      )}
      {progress !== undefined && (
        <span {...anatomyProps("span", {
        "data-scope": "button",
        "data-part": "progress",
        "aria-hidden": "true",
        "style": { "--p": Math.min(1, Math.max(0, progress)) } as CSSProperties,
      })} />
      )}
    </button>
  );
  // Only a plain-text label can be repeated in a tooltip; the tooltip opens only when it is cut.
  return typeof children === "string" ? (
    <HubTooltip kind="truncation" content={children}>
      {button}
    </HubTooltip>
  ) : (
    button
  );
});

type ButtonLabelPart = "label" | "busy-label" | "done-label";

function normalizeButtonSize(size: HubButtonSize): "sm" | "md" | "lg" | "xs" {
  if (size === "compact") return "sm";
  if (size === "default") return "md";
  if (size === "large") return "lg";
  return size;
}

/** `true` from 120ms after entering "busy" until at least 400ms have passed since it first showed. */
function useDelayedBusyIndicator(state: HubButtonState): boolean {
  const [visible, setVisible] = useState(false);
  const shownAt = useRef<number | null>(null);

  useEffect(() => {
    if (state === "busy") {
      const timer = setTimeout(() => {
        shownAt.current = performance.now();
        setVisible(true);
      }, BUSY_APPEAR_DELAY_MS);
      return () => clearTimeout(timer);
    }
    if (shownAt.current === null) {
      setVisible(false);
      return;
    }
    const elapsed = performance.now() - shownAt.current;
    const timer = setTimeout(() => {
      shownAt.current = null;
      setVisible(false);
    }, Math.max(0, BUSY_MIN_VISIBLE_MS - elapsed));
    return () => clearTimeout(timer);
  }, [state]);

  return visible;
}

export interface HubIconButtonProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, "children"> {
  /** Required accessible name; also the tooltip unless `tooltipLabel` overrides it. */
  label: string;
  /** A short menu name when the accessible label also carries an unread count. */
  tooltipLabel?: string;
  /** Visible label in a measured navigation row. */
  visibleLabel?: string;
  icon?: ReactNode;
  /** The pressed glyph, stacked in the same box, crossfaded in (design-system 6.8). */
  iconAlt?: ReactNode;
  pressed?: boolean;
  tone?: "neutral" | "danger";
  /** "compact"/"default" are the pre-rebuild names, kept as aliases of "sm"/"md". */
  size?: "xs" | "sm" | "md" | "lg" | "compact" | "default";
  shortcut?: HubButtonShortcut;
  /** An absolutely positioned badge; never affects the button's own size. */
  badge?: ReactNode;
  /** Legacy: the icon, when `icon` is not given (kept so existing `<HubIconButton>{glyph}</HubIconButton>` calls still work). */
  children?: ReactNode;
}

/**
 * design-system 6.8: `label` is the accessible name and, through P1C's
 * `HubTooltip` (kind "label", aria-hidden), the automatic hover and focus
 * tooltip; a shortcut shows in the tooltip, never inside the button.
 */
export const HubIconButton = forwardRef<HTMLButtonElement, HubIconButtonProps>(function HubIconButton(
  {
    label,
    tooltipLabel,
    visibleLabel,
    icon,
    iconAlt,
    pressed,
    tone = "neutral",
    size = "default",
    shortcut,
    badge,
    className,
    children,
    disabled,
    onClick,
    onKeyDown,
    ...props
  },
  ref,
) {
  // Like HubButton: a disabled icon button stays focusable (aria-disabled)
  // and only its activation is blocked, so focus never falls to the page
  // while the command it started runs.
  const blocked = disabled === true;
  const handleClick = (event: MouseEvent<HTMLButtonElement>) => pressButton(blocked, event, onClick);
  const handleKeyDown = (event: KeyboardEvent<HTMLButtonElement>) => {
    if (blocked && (event.key === "Enter" || event.key === " ")) {
      event.preventDefault();
      return;
    }
    onKeyDown?.(event);
  };
  return (
    <HubTooltip content={tooltipLabel ?? label} shortcut={shortcut?.keys}>
      <button ref={ref} {...anatomyProps("button", {
        "type": "button",
        "className": ["hub-icon-button", `hub-icon-button-${size}`, className].filter(Boolean).join(" "),
        "data-scope": "icon-button",
        "data-part": "root",
        "data-size": normalizeIconButtonSize(size),
        "data-tone": tone,
        "data-pressed": pressed === true ? "" : undefined,
        "aria-pressed": pressed,
        "aria-label": label,
        "aria-keyshortcuts": shortcut?.ariaKeyShortcuts ?? shortcut?.keys.join("+"),
        "aria-disabled": blocked ? true : undefined,
        "onClick": handleClick,
        "onKeyDown": handleKeyDown,
        ...props,
      })} >
        <span {...anatomyProps("span", {
        "data-scope": "icon-button",
        "data-part": "icon",
        "aria-hidden": "true",
      })} >
          {icon ?? children}
        </span>
        {visibleLabel && <span data-nav-name="">{visibleLabel}</span>}
        {iconAlt !== undefined && (
          <span {...anatomyProps("span", {
        "data-scope": "icon-button",
        "data-part": "icon-alt",
        "aria-hidden": "true",
      })} >
            {iconAlt}
          </span>
        )}
        {badge !== undefined && (
          <span {...anatomyProps("span", {
        "data-scope": "icon-button",
        "data-part": "badge",
        "aria-hidden": "true",
      })} >
            {badge}
          </span>
        )}
      </button>
    </HubTooltip>
  );
});

function normalizeIconButtonSize(size: NonNullable<HubIconButtonProps["size"]>): "xs" | "sm" | "md" | "lg" {
  if (size === "compact") return "sm";
  if (size === "default") return "md";
  return size;
}
