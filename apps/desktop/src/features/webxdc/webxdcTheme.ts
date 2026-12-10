// "Use the Yappers theme" (2026-11-30): the app's current look, read from its own resolved tokens,
// handed to the host for every Yapp except one with `[yappers] theme = "none"` (`webxdc/theme.rs`).
// Sent once at start and again whenever the applied look changes; the host passes it to an open
// themed Yapp at once. Only the fixed property set below ever leaves the window.

import { webxdcSetTheme, type YappTheme } from "../../bridge/webxdcBridge";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";

/**
 * `--yp-<name>` ← the app token it mirrors. Colours come only from tokens every look defines (the
 * 148-name colour contract in `styles/tokens/looks/*.css`): a token only the default theme in
 * `semantic.css` defines (the old `--hub-surface-canvas`, `--hub-text-muted`, `--hub-state-*`)
 * would hand every Yapp that dark teal, whatever the look. `webxdcTheme.test.ts` checks it.
 */
export const YAPP_THEME_TOKENS: Readonly<Record<string, string>> = {
  bg: "--hub-surface-reading-solid",
  surface: "--hub-surface-overlay-solid",
  "surface-muted": "--hub-surface-sunken",
  field: "--hub-field-bg",
  interactive: "--hub-action-secondary-bg",
  "interactive-hover": "--hub-action-secondary-bg-hover",
  text: "--hub-text-primary",
  "text-secondary": "--hub-text-secondary",
  "text-muted": "--hub-text-tertiary",
  accent: "--hub-action-primary-bg",
  "accent-hover": "--hub-action-primary-bg-hover",
  "accent-soft": "--hub-accent-soft",
  "on-accent": "--hub-action-primary-fg",
  "accent-text": "--hub-accent-ink",
  border: "--hub-line-subtle",
  "border-strong": "--hub-line-strong",
  focus: "--hub-focus-ring",
  danger: "--hub-danger-ink",
  "danger-soft": "--hub-danger-soft",
  success: "--hub-positive",
  warning: "--hub-warning",
  "radius-control": "--hub-radius-control",
  "radius-panel": "--hub-radius-panel",
  "radius-pill": "--hub-radius-pill",
  "font-body": "--hub-font-ui",
  "font-heading": "--hub-font-display",
  "control-height": "--hub-control-md",
  "text-size": "--hub-font-size-base",
  "space-1": "--hub-space-1",
  "space-2": "--hub-space-2",
  "space-3": "--hub-space-3",
  "space-4": "--hub-space-4",
  "space-6": "--hub-space-6",
  shadow: "--hub-shadow-raised",
};

/** A value the host keeps: plain CSS value text (the host checks again). */
function plainValue(value: string): boolean {
  return value !== "" && value.length <= 400 && !/[{};<>\\@\u0000-\u001f]/u.test(value) && !/url\(/iu.test(value);
}

/** The look as a themed Yapp sees it, from the resolved tokens of `root`. */
export function readYappTheme(
  read: (token: string) => string,
  look: string,
  scheme: "light" | "dark",
): YappTheme {
  const vars: Record<string, string> = {};
  for (const [name, token] of Object.entries(YAPP_THEME_TOKENS)) {
    const value = read(token).trim();
    if (plainValue(value)) vars[name] = value;
  }
  return { look: look.toLowerCase().replace(/[^a-z0-9-]/gu, "-").slice(0, 32) || "custom", scheme, vars };
}

/** Keeps the host's copy of the look current until the returned stop is called. */
export function startYappThemeSync(
  send: (theme: YappTheme) => Promise<void> = webxdcSetTheme,
  root: () => Element = () => document.body ?? document.documentElement,
): () => void {
  let last = "";
  const push = () => {
    const { effective } = appliedAppearanceStore.getState();
    let theme: YappTheme;
    try {
      const style = getComputedStyle(root());
      theme = readYappTheme((token) => style.getPropertyValue(token), effective.look, effective.scheme);
    } catch {
      return;
    }
    const text = JSON.stringify(theme);
    if (text === last) return;
    last = text;
    void send(theme).catch(() => {
      last = "";
    });
  };
  push();
  return appliedAppearanceStore.subscribe(push);
}
