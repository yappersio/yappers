import { HeaderContent } from "../../../../app/shell/HeaderContent";
// Night Transit shell layout (design-system 4.2 Shell, 9.9; the mockup's
// `.routebar` and `.shell`): the route bar across the top of the world --
// ring mark and wordmark, the system destinations, a hairline separator,
// the stations, search, the status, window controls -- then three glass
// panels on an 8 px gutter: the nav column (272), the stage and the context
// column (264). The DOM order is the one of 9.2. The current Space's line
// colour (`--space-accent`, `--night-line`) is set on the title strip and on
// a box-less wrapper around each region, so every skin rides on the same
// line while the world behind them never restyles when it changes.
// HeaderContent keeps brand, flexible middle, search and captions in the owner order.

import type { CSSProperties } from "react";
import { useLocation } from "react-router";

import { spaceIdOfPath } from "../../../../app/shell/spaceTravel";
import type { ShellLayoutProps } from "../../../theme/decorSlots";
import { lineColor } from "../palettes";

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
  const { pathname } = useLocation();
  const spaceId = spaceIdOfPath(pathname);
  const line = spaceId === null ? null : lineColor(spaceId);
  const style = line === null ? undefined : ({ "--space-accent": line, "--night-line": line } as CSSProperties);
  return (
    <div data-scope="shell" data-part="layout" data-layout="night"
      className="hub-has-scope hub-scope-shell hub-has-part hub-part-layout"
    >
      {world}
      <header
        data-scope="shell"
        data-part="titlebar"
        data-region="banner"
        data-hub-chrome=""
        aria-label={bannerLabel}
        style={style}
        className="hub-has-scope hub-scope-shell hub-has-part hub-part-titlebar"
      >
        <div data-scope="shell" data-part="titlebar-drag" data-tauri-drag-region="" aria-hidden="true"
          className="hub-has-scope hub-scope-shell hub-has-part hub-part-titlebar-drag"
        />
        <HeaderContent brand={brand} switcher={switcher} sysnav={sysnav} status={status}
          search={search} windowControls={windowControls}
          divider={<span data-scope="night-route" data-part="separator" aria-hidden="true"
            className="hub-scope-night-route hub-part-separator" />} />
      </header>
      <div data-scope="night-line" data-part="region" style={style}
        className="hub-has-scope hub-scope-night-line hub-has-part hub-part-region"
      >
        {nav}
      </div>
      <div data-scope="night-line" data-part="region" style={style}
        className="hub-has-scope hub-scope-night-line hub-has-part hub-part-region"
      >
        {stage}
      </div>
      <div data-scope="night-line" data-part="region" style={style}
        className="hub-has-scope hub-scope-night-line hub-has-part hub-part-region"
      >
        {context}
      </div>
    </div>
  );
}
