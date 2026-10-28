import { HeaderContent } from "../../../../app/shell/HeaderContent";
// Relay's shell layout (design-system 4.6 "Shell", 9.9; the mockup's
// `.stage` grid at 1440 x 900): a 40 px title bar across the top, then the
// 96 px door column, the 264 px nav column, the stage and the 272 px context
// column, with 1 px rules between them. The DOM order of 9.2 stays: the
// switcher is rendered inside the title bar and placed into the door column
// by the skin (styles/skins/shell-relay.css). The header keeps status and settings
// before search; tab order follows the DOM. Region sizes are the experience's
// tokens; the portal covers the area right of the door column and below the
// title bar, which stay live. The status line's pip breathes (the mockup's
// `pip`, 2.4 s) as an ambient loop.
// HeaderContent keeps brand, flexible middle, search and captions in the owner order.

import { useLayoutEffect, useMemo, useRef, useState, type RefObject } from "react";

import type { ShellLayoutProps } from "../../../theme/decorSlots";
import { useAmbientLoop } from "../../../ui/motion/ambientPolicy";
import { PIP_KEYS, PIP_MS } from "../portal/curves";

/** The status pill's dot inside `header`, followed across re-renders (the pill is the host's). */
function useStatusPip(header: RefObject<HTMLElement | null>): void {
  const [dot, setDot] = useState<HTMLElement | null>(null);
  useLayoutEffect(() => {
    const next = header.current?.querySelector<HTMLElement>('[data-scope="status-pill"][data-part="dot"]') ?? null;
    if (next !== dot) setDot(next);
  });
  const ref = useMemo(() => ({ current: dot }), [dot]);
  useAmbientLoop("decor", ref, (element) => [
    element.animate(
      PIP_KEYS.map((key) => ({ offset: key.at, opacity: key.opacity, easing: "ease-in-out" })),
      { duration: PIP_MS, iterations: Infinity },
    ),
  ]);
}

export function ShellLayout({
  brand,
  sysnav,
  switcher,
  search,
  status,
  windowControls,
  nav,
  stage,
  context,
  world,
  bannerLabel,
}: ShellLayoutProps) {
  const header = useRef<HTMLElement>(null);
  useStatusPip(header);
  return (
    <div data-scope="shell" data-part="layout" data-layout="relay"
      className="hub-has-scope hub-scope-shell hub-has-part hub-part-layout"
    >
      {world}
      <header ref={header} data-scope="shell" data-part="titlebar" data-region="banner" data-hub-chrome="" aria-label={bannerLabel}
        className="hub-has-scope hub-scope-shell hub-has-part hub-part-titlebar"
      >
        <div data-scope="shell" data-part="titlebar-drag" data-tauri-drag-region="" aria-hidden="true"
          className="hub-has-scope hub-scope-shell hub-has-part hub-part-titlebar-drag"
        />
        <HeaderContent brand={brand} switcher={switcher} sysnav={sysnav} status={status}
          search={search} windowControls={windowControls} />
      </header>
      {nav}
      {stage}
      {context}
    </div>
  );
}
