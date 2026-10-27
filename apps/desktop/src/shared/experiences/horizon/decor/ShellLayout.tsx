// Horizon's compact header: brand and packed beacon/orbit slots on the left,
// one flexible space, then search and window controls. The system navigation
// remains a measured vertical rail; the world's globe and portal geometry stay
// independent of header fitting. Panels start one shell gutter below the bar.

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
        {switcher}
        <span data-header-space="" aria-hidden="true" />
        {status}
        {search}
        {windowControls}
        {sysnav}
      </header>
      {nav}
      {stage}
      {context}
    </div>
  );
}
