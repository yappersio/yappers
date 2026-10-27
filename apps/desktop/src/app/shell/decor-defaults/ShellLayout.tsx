// Default shell layout (design-system 9.2, 9.9): places the region nodes
// ShellFrame builds, in the fixed DOM order -- world, title strip (drag
// backplate, wordmark, middle (switcher, navigation, status), search, window
// controls), nav column, stage, context column -- inside one grid wrapper
// (the shell root is the container its queries measure). The grid lives in
// styles/app/shell.css; a pack's layout may wrap and place the nodes as its
// mockup needs, never reorder them. It places `brand` (a decorative
// wordmark); a layout whose wordmark is the Home link places `home` instead.
// `nav`, `stage` and `context` are placeholders that adopt the regions'
// stable hosts, so replacing the layout never remounts region content.

import type { ShellLayoutProps } from "../../../shared/theme/decorSlots";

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
    <div data-scope="shell" data-part="layout"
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
