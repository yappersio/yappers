// Night's route bar follows the owner order: brand, flexible dock/navigation,
// then search and caption controls. Space line colours still frame each region.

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
