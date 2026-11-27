import type { ReactNode } from "react";
import type { ShellLayoutProps } from "../../shared/theme/decorSlots";

/** The fixed edges surround the only flexible header region. */
export function HeaderContent({ brand, switcher, sysnav, status, search, windowControls, divider }:
  Pick<ShellLayoutProps, "brand" | "switcher" | "sysnav" | "status" | "search" | "windowControls"> &
  { divider?: ReactNode }) {
  return <>
    {brand}
    <div data-scope="shell" data-part="header-middle" data-header-middle=""
      className="hub-has-scope hub-scope-shell hub-has-part hub-part-header-middle">
      {divider}
      {switcher}
      <div data-scope="shell" data-part="header-nav" data-header-nav=""
        className="hub-has-scope hub-scope-shell hub-has-part hub-part-header-nav">
        {status}
        {sysnav}
      </div>
    </div>
    <div data-scope="shell" data-part="header-right" data-header-cluster="right"
      className="hub-has-scope hub-scope-shell hub-has-part hub-part-header-right">
      {/* The header tools (search, details). No box of their own unless a look gives them one,
          as Sky does: its own glass pill beside the destinations and the window controls. */}
      <div data-scope="shell" data-part="header-tools"
        className="hub-has-scope hub-scope-shell hub-has-part hub-part-header-tools">
        {search}
      </div>
      {windowControls}
    </div>
  </>;
}
