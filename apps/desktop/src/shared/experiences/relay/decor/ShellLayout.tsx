// Relay's titlebar has a compact brand, flexible labelled navigation, then
// search and caption controls. The dock remains in its vertical rail.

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
        {brand}
        <div data-header-middle="" className="hub-header-middle">
          {switcher}
          {sysnav}
          {status}
        </div>
        <div data-header-cluster="right" className="hub-header-right">
          {search}
          {windowControls}
        </div>
      </header>
      {nav}
      {stage}
      {context}
    </div>
  );
}
