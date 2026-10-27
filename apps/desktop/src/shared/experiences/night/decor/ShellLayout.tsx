// Night Transit shell layout (design-system 4.2 Shell, 9.9; the mockup's
// `.routebar` and `.shell`): the route bar across the top of the world --
// ring mark and wordmark, a hairline separator, the flexible stations,
// status, search, measured destinations and window controls -- then three glass
// panels on an 8 px gutter: the nav column (272), the stage and the context
// column (264). The DOM order is the one of 9.2. The current Space's line
// colour (`--space-accent`, `--night-line`) is set on the title strip and on
// a box-less wrapper around each region, so every skin rides on the same
// line while the world behind them never restyles when it changes.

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
        <div data-header-cluster="left" className="hub-header-left">
          {brand}
          <span data-scope="night-route" data-part="separator" aria-hidden="true"
            className="hub-has-scope hub-scope-night-route hub-has-part hub-part-separator"
          />
          {switcher}
        </div>
        <span data-header-space="" aria-hidden="true" />
        {status}
        {search}
        {sysnav}
        {windowControls}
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
