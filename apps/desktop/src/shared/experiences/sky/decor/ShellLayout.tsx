import { HeaderContent } from "../../../../app/shell/HeaderContent";
// Open Sky's shell layout (design-system 9.2, 9.9, 4.1 "Shell"; the mockup's
// `.skybar` and `.shell`): the world fills the window; the 60 px sky bar
// floats over it with glass pills (the home window 12 px from the start, a
// rule, the places row, the search pill between two flexible gaps in the
// mockup's 1 : 0.35 ratio, the destinations group and the window controls);
// the paper sheets start at y 64 with a 12 px outer gutter and 10 px gaps
// through which the world shows: nav sheet 280, stage sheet flexible,
// context sheet 258 floating as a card. The DOM follows the visual order,
// so Tab does too. The status cell is the trail gap: its pill sits centred
// in it and never covers a neighbour. The wordmark is the Home link
// (`home`), so the system navigation's own Home entry is hidden by the
// skin; the status pill shows only when there is something to say, or when
// its cell is hovered or focused. Geometry lives in styles/skins/shell-sky.css.
// HeaderContent keeps brand, flexible middle, search and captions in the owner order.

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
          search={search} windowControls={windowControls}
          divider={<span data-scope="sky-bar" data-part="rule" aria-hidden="true"
            className="hub-scope-sky-bar hub-part-rule" />} />
      </header>
      {nav}
      {stage}
      {context}
    </div>
  );
}
