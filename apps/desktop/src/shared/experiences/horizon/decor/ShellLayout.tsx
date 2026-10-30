// Horizon's world fills the window. The brand, search and captions flank a centred arc
// (design-system 4.4, 9.9); its beacons stay on the globe's limb. Smoked glass panels begin
// just below their labels, with the world visible in the 12 px gaps. The vertical system rail
// keeps its own lane beside nav, flexible stage and context. The brand is decorative: the
// rail's first tab is Home. The rail comes last in the strip, so Tab reaches the bar's
// controls before it and it before the panels. Geometry lives in
// styles/skins/shell-horizon.css.

import { HeaderContent } from "../../../../app/shell/HeaderContent";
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
        <HeaderContent brand={brand} switcher={switcher} sysnav={null} status={status}
          search={search} windowControls={windowControls} />
        {sysnav}
      </header>
      {nav}
      {stage}
      {context}
    </div>
  );
}
