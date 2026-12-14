// Default shell layout (design-system 9.2, 9.9): places the region nodes
// ShellFrame builds, in the fixed DOM order -- world, title strip (drag
// backplate, wordmark, middle (switcher, navigation, status), search, window
// controls), nav column, stage, context column -- inside one grid wrapper
// (the shell root is the container its queries measure). The grid lives in
// styles/app/shell.css; a pack's layout may wrap and place the nodes as its
// mockup needs, never reorder them. It places `brand` (a decorative
// wordmark); a layout whose wordmark is the Home link places `home` instead.
// ShellFrame owns the stable grid and regions. This slot supplies the title strip.

import type { ShellLayoutProps } from "../../../shared/theme/decorSlots";
import { HeaderContent } from "../HeaderContent";

export function ShellLayout({
  brand,
  sysnav,
  switcher,
  search,
  status,
  windowControls,
  bannerLabel,
}: ShellLayoutProps) {
  return (
    <header data-scope="shell" data-part="titlebar" data-region="banner" data-hub-chrome="" aria-label={bannerLabel}
      className="hub-has-scope hub-scope-shell hub-has-part hub-part-titlebar"
    >
      <div data-scope="shell" data-part="titlebar-drag" data-tauri-drag-region="" aria-hidden="true"
        className="hub-has-scope hub-scope-shell hub-has-part hub-part-titlebar-drag"
      />
      <HeaderContent brand={brand} switcher={switcher} sysnav={sysnav} status={status}
        search={search} windowControls={windowControls} />
    </header>
  );
}
