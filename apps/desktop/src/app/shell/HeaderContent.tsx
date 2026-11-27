import type { ReactNode } from "react";
import type { ShellLayoutProps } from "../../shared/theme/decorSlots";

/** The fixed edges surround the only flexible header region. */
export function HeaderContent({ brand, switcher, sysnav, status, search, windowControls, divider, toolsInDock = false }:
  Pick<ShellLayoutProps, "brand" | "switcher" | "sysnav" | "status" | "search" | "windowControls"> &
  { divider?: ReactNode; toolsInDock?: boolean }) {
  // The header tools (search, details). With `toolsInDock` they follow the destinations inside
  // one dock (Sky draws that dock as a single glass pill); the box is otherwise layout-free.
  const tools = <div data-scope="shell" data-part="header-tools"
    className="hub-has-scope hub-scope-shell hub-has-part hub-part-header-tools">
    {search}
  </div>;
  return <>
    {brand}
    <div data-scope="shell" data-part="header-middle" data-header-middle=""
      className="hub-has-scope hub-scope-shell hub-has-part hub-part-header-middle">
      {divider}
      {switcher}
      <div data-scope="shell" data-part="header-nav" data-header-nav=""
        className="hub-has-scope hub-scope-shell hub-has-part hub-part-header-nav">
        {status}
        {toolsInDock ? <div data-scope="shell" data-part="header-dock"
          className="hub-has-scope hub-scope-shell hub-has-part hub-part-header-dock">
          {sysnav}
          {tools}
        </div> : sysnav}
      </div>
    </div>
    <div data-scope="shell" data-part="header-right" data-header-cluster="right"
      className="hub-has-scope hub-scope-shell hub-has-part hub-part-header-right">
      {toolsInDock ? null : tools}
      {windowControls}
    </div>
  </>;
}
