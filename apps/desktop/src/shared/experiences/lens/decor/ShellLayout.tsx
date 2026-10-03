// Aperture's shell layout (design-system 4.3 "Shell", 9.9; the mockup's
// `.band`, `.side` and `.sheet` at 1440 x 900): the 44 px title band across
// the top on the frame colour (the aperture mark, the system destinations,
// the centred search, the status and the caption buttons); under it, the
// 280 px sidebar directly on the frame colour, with the lens row (the
// switcher) in its top 66 px; beside it, one white sheet from the sidebar's
// edge to 8 px from the window's right and bottom edges, radius 14, holding
// the stage and the 260 px context column split by a hairline. The band's
// three groups (`.band__left` 280 px, `.band__center`, `.band__right`) are
// the layout's own wrappers. The DOM order of 9.2 stays: the switcher is
// rendered in the title band and placed into the sidebar by the skin
// (styles/skins/shell-lens.css), so Tab follows the band first. The sheet is
// one frame around the stage and the context column: a portal animates it
// for both regions, so the sheet and what it holds rack out and develop
// together, as the mockup's `.ui` does. While the shell is on screen, the
// portal's lens parts bake at idle.

import { useCallback, useEffect } from "react";
import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { ShellLayoutProps } from "../../../theme/decorSlots";
import { textures } from "../../../ui/portal/textureCache";
import { bakeLensTexturesAtIdle } from "../portal/textures";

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
  regionFrame,
}: ShellLayoutProps) {
  // The portal's barrel, blades and glass bake at idle while the shell is on screen.
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  const dpr = useStore(appliedAppearanceStore, (state) => state.effective.dpr);
  useEffect(() => bakeLensTexturesAtIdle(look, dpr, textures), [look, dpr]);
  const sheet = useCallback(
    (element: HTMLDivElement | null) => {
      regionFrame("stage", element);
      regionFrame("context", element);
    },
    [regionFrame],
  );
  return (
    <div data-scope="shell" data-part="layout" data-layout="lens"
      className="hub-has-scope hub-scope-shell hub-has-part hub-part-layout"
    >
      {world}
      <header data-scope="shell" data-part="titlebar" data-region="banner" data-hub-chrome="" aria-label={bannerLabel}
        className="hub-has-scope hub-scope-shell hub-has-part hub-part-titlebar"
      >
        <div data-scope="shell" data-part="titlebar-drag" data-tauri-drag-region="" aria-hidden="true"
          className="hub-has-scope hub-scope-shell hub-has-part hub-part-titlebar-drag"
        />
        <div data-scope="lens-band" data-part="start"
          className="hub-has-scope hub-scope-lens-band hub-has-part hub-part-start"
        >
          {brand}
          {sysnav}
        </div>
        {switcher}
        <div data-scope="lens-band" data-part="centre"
          className="hub-has-scope hub-scope-lens-band hub-has-part hub-part-centre"
        >
          {search}
        </div>
        <div data-scope="lens-band" data-part="end"
          className="hub-has-scope hub-scope-lens-band hub-has-part hub-part-end"
        >
          {status}
          {windowControls}
        </div>
      </header>
      {nav}
      <div ref={sheet} data-scope="lens-sheet" data-part="root"
        className="hub-has-scope hub-scope-lens-sheet hub-has-part hub-part-root"
      >
        {stage}
        {context}
      </div>
    </div>
  );
}
