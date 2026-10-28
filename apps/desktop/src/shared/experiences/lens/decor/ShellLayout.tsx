import { HeaderContent } from "../../../../app/shell/HeaderContent";
// Aperture's frame-coloured title band holds the aperture mark, flexible dock/navigation,
// status and caption controls (design-system 4.3, 9.9). Below it, sidebar, stage and inspector
// share the shell gutter. Each panel owns its reading plate; the transparent sheet groups
// stage and inspector for portal travel, so both rack out and develop together. The portal's
// barrel, blades and glass bake at idle while the shell is visible.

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
        <HeaderContent brand={brand} switcher={switcher} sysnav={sysnav} status={status}
          search={search} windowControls={windowControls} />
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
