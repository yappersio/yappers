// Night Transit shell layout (design-system 4.2 Shell, 9.9; the mockup's
// `.routebar` and `.shell`): the route bar across the top of the world -- ring
// mark and wordmark, a hairline separator, the stations, the status and the
// system destinations, then search and the window controls -- then three glass
// panels on an 8 px gutter: the nav column (272), the stage and the context
// column (264). The DOM order is the one of 9.2. The current Space's line
// colour (`--space-accent`, `--night-line`) is set on the title strip and on
// a box-less wrapper around each region, so every skin rides on the same
// line while the world behind them never restyles when it changes.

import { HeaderContent } from "../../../../app/shell/HeaderContent";
import type { ShellLayoutProps } from "../../../theme/decorSlots";

export function ShellLayout({
  regionStyle,
  brand,
  sysnav,
  switcher,
  search,
  status,
  windowControls,
  bannerLabel,
}: ShellLayoutProps) {
  return (
    <header
      data-scope="shell"
      data-part="titlebar"
      data-region="banner"
      data-hub-chrome=""
      aria-label={bannerLabel}
      style={regionStyle}
      className="hub-has-scope hub-scope-shell hub-has-part hub-part-titlebar"
    >
      <div data-scope="shell" data-part="titlebar-drag" data-tauri-drag-region="" aria-hidden="true"
        className="hub-has-scope hub-scope-shell hub-has-part hub-part-titlebar-drag"
      />
      <HeaderContent brand={brand} switcher={switcher} sysnav={sysnav} status={status}
        search={search} windowControls={windowControls}
        divider={<span data-scope="night-route" data-part="separator" aria-hidden="true"
          className="hub-has-scope hub-scope-night-route hub-has-part hub-part-separator" />} />
    </header>
  );
}
