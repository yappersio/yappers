// Horizon's brand and packed beacon dock precede search and caption controls.
// The middle fills the header; the measured system-navigation rail stays vertical.

import type { ShellLayoutProps } from "../../../theme/decorSlots";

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
  return (
    <div data-scope="shell" data-part="layout" data-layout="horizon"
      className="hub-has-scope hub-scope-shell hub-has-part hub-part-layout"
    >
      {world}
      <header data-scope="shell" data-part="titlebar" data-region="banner" data-hub-chrome="" aria-label={bannerLabel}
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
