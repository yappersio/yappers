// Open Sky's shell layout (design-system 9.2, 9.9, 4.1 "Shell"; the mockup's
// `.skybar` and `.shell`): the world fills the window; the sky bar floats over
// it with glass pills: the home window, a rule and the places row, then the
// destinations, search and the window controls at the end. The paper sheets
// start below it with the world showing through the gutters: nav sheet, stage
// sheet and the context sheet as a floating card. The DOM follows the visual
// order, so Tab does too. The wordmark is the Home link (`home`), so the skin
// hides the system navigation's own Home entry; the status pill shows only
// when there is something to say, or when its cell is hovered or focused.
// Geometry lives in styles/skins/shell-sky.css.

import { HeaderContent } from "../../../../app/shell/HeaderContent";
import type { ShellLayoutProps } from "../../../theme/decorSlots";

export function ShellLayout({
  home,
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
    <div data-scope="shell" data-part="layout" data-layout="sky"
      className="hub-has-scope hub-scope-shell hub-has-part hub-part-layout"
    >
      {world}
      <header data-scope="shell" data-part="titlebar" data-region="banner" data-hub-chrome="" aria-label={bannerLabel}
        className="hub-has-scope hub-scope-shell hub-has-part hub-part-titlebar"
      >
        <div data-scope="shell" data-part="titlebar-drag" data-tauri-drag-region="" aria-hidden="true"
          className="hub-has-scope hub-scope-shell hub-has-part hub-part-titlebar-drag"
        />
        <HeaderContent brand={home} switcher={switcher} sysnav={sysnav} status={status}
          search={search} windowControls={windowControls} toolsInDock
          divider={<span data-scope="sky-bar" data-part="rule" aria-hidden="true"
            className="hub-has-scope hub-scope-sky-bar hub-has-part hub-part-rule" />} />
      </header>
      {nav}
      {stage}
      {context}
    </div>
  );
}
