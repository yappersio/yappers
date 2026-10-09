// The pre-product strip (design-system 10.13, 10.14): the fixed 40 px strip
// of every onboarding, startup, recovery and finalization screen, the same
// in every experience so no geometry below it depends on the look being
// previewed. It keeps the shell's window-strip anatomy (the drag backplate,
// the pointer allow-list, the window controls with the Alt+Space menu) and
// adds the wordmark 12 px from the start and the pre-product hooks each
// experience's strip dialect is drawn on (styles/skins/onboarding.css:
// Sky's glass pills, Night's ink band, Aperture's frame band, Horizon's
// pills, Pixel's sky band, Relay's black bar). `OnboardingRoute` registers it
// for the shell gate's frames with `registerPreProductChrome`.

import { useLayoutEffect } from "react";

import type { WindowChromeStripProps } from "../../app/shell/WindowChromeStrip";
import { WindowControls } from "../../app/shell/WindowControls";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { useDecor } from "../../shared/theme/decorSlots";

export function PreProductFrame({ actions }: WindowChromeStripProps) {
  const Wordmark = useDecor("Wordmark");
  // A phone paints its system bars from the chrome on screen: this strip, before the shell exists.
  useLayoutEffect(() => {
    if (!isMobileRuntime()) return undefined;
    const frame = requestAnimationFrame(() => window.dispatchEvent(new Event("hub:mobile-chrome-ready")));
    return () => cancelAnimationFrame(frame);
  }, []);
  return (
    <div data-scope="shell" data-part="window-strip" data-hub-chrome="" data-pre-product=""
      className="hub-has-scope hub-scope-shell hub-has-part hub-part-window-strip"
    >
      <div data-scope="shell" data-part="titlebar-drag" data-tauri-drag-region="" aria-hidden="true"
        className="hub-has-scope hub-scope-shell hub-has-part hub-part-titlebar-drag"
      />
      <span data-scope="shell" data-part="wordmark"
        className="hub-has-scope hub-scope-shell hub-has-part hub-part-wordmark"
      >
        <Wordmark size="sm" />
      </span>
      {actions !== undefined && (
        <div data-scope="shell" data-part="window-strip-actions"
          className="hub-has-scope hub-scope-shell hub-has-part hub-part-window-strip-actions"
        >
          {actions}
        </div>
      )}
      <WindowControls />
    </div>
  );
}
