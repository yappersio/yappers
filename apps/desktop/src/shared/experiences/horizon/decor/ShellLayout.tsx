// Horizon's shell layout (design-system 9.2, 9.9, 4.4 "Shell"; the mockup's
// `.topbar`, `.stage` and `.tabbar`): the world fills the window; the 50 px
// top bar floats over it with glass pills (the wordmark at (18, 13), "Jump
// to", the new-Space pill, the status pill at the right, the caption buttons),
// the Space beacons stand on the arc across the whole window, and the smoked
// glass panels start at y 124 with the world in their 12 px gaps: the vertical
// ornament of the system navigation (52 px, at the left edge), the nav 260,
// the stage flexible and the context column 290. The wordmark is decorative
// here: the ornament's first tab is Home, as in the mockup. The DOM keeps the
// strip's parts together and the ornament last in the strip, so Tab reaches
// the pills before the ornament and the ornament before the panels. Geometry
// lives in styles/skins/shell-horizon.css.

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
        {search}
        {switcher}
        {status}
        {windowControls}
        {sysnav}
      </header>
      {nav}
      {stage}
      {context}
    </div>
  );
}
