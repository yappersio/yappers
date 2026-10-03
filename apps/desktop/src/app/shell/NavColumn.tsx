// The nav column (design-system 9.2, 9.6, 9.8): `nav-surface` paints the
// column's sheet behind the header and content, so a portal can animate the
// nav body while the footer (voice panel, identity strip) stays put; the
// header and content are the hosts routes fill through `NavSlot`; the footer
// never remounts. Its landmark is named by the route's slot, else by the
// route. Below 900 px the column is a drawer from the start edge, toggled
// from the title strip: open, it is modal (its scrim covers the stage, Tab
// stays inside, the rest of the window is inert), it takes focus, Escape and
// a press outside close it and focus returns to what opened it; the voice
// panel and identity strip move with it.

import { useLayoutEffect, useRef, type RefObject } from "react";

import type { ProfileSnapshot } from "../../bridge/backend";
import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import { useLayer } from "../../shared/ui/overlay/layerStack";
import { NavFooter } from "./NavFooter";
import { useShellDrawer, useShellMetrics, useSlotLabel } from "./RegionSlots";

export interface NavColumnParts {
  surface: RefObject<HTMLDivElement | null>;
  header: RefObject<HTMLDivElement | null>;
  content: RefObject<HTMLDivElement | null>;
  footer: RefObject<HTMLDivElement | null>;
}

/** Moves a stable host element into the region element that renders it. */
export function mountHost(host: HTMLElement | null) {
  return (element: HTMLElement | null) => {
    if (element !== null && host !== null && host.parentElement !== element) element.append(host);
  };
}

const FOCUSABLE = 'a[href], button:not([disabled]), [tabindex]:not([tabindex="-1"])';

export function NavColumn({
  accountId,
  profile,
  spaces,
  routeLabel,
  hosts,
  parts,
  focusVoice,
  opener,
}: {
  accountId: string;
  profile: ProfileSnapshot | null;
  spaces: readonly ScopedSpaceSummary[];
  routeLabel: string;
  hosts: { header: HTMLElement | null; content: HTMLElement | null };
  parts: NavColumnParts;
  /** Set when the drawer opened from the compact voice chip: focus the voice panel. */
  focusVoice: boolean;
  /** What had focus when the drawer was asked to open (the toggle or the voice chip); focus returns there. */
  opener: HTMLElement | null;
}) {
  const drawer = useShellDrawer();
  const { drawer: drawerMode } = useShellMetrics();
  const slotLabel = useSlotLabel("nav");
  const aside = useRef<HTMLElement>(null);
  const open = drawerMode && drawer.open;

  useLayer(open, {
    kind: "sheet",
    modal: true,
    opener,
    dismissOnOutsidePress: true,
    element: () => aside.current,
    inside: (target) =>
      target instanceof Element && target.closest('[data-shell-part="drawer-toggle"], [data-scope="voice-chip"]') !== null,
    onDismiss: () => drawer.setOpen(false),
    returnFocus: true,
  });

  useLayoutEffect(() => {
    if (!open || aside.current === null) return;
    const scope = focusVoice ? aside.current.querySelector<HTMLElement>('[data-part="voice-slot"]') : null;
    const target = (scope ?? aside.current).querySelector<HTMLElement>(FOCUSABLE);
    target?.focus({ preventScroll: true });
  }, [focusVoice, open]);

  return (
    <>
      {drawerMode && (
        <div data-scope="shell" data-part="nav-scrim" data-state={open ? "open" : "closed"} aria-hidden="true"
          className="hub-has-scope hub-scope-shell hub-has-part hub-part-nav-scrim"
        />
      )}
      <aside
        ref={aside}
        id="hub-shell-nav"
        data-scope="shell"
        data-part="nav"
        data-region="nav"
        data-drawer={drawerMode ? (open ? "open" : "closed") : undefined}
        aria-label={slotLabel ?? routeLabel}
        inert={drawerMode && !open ? true : undefined}
        className="hub-has-scope hub-scope-shell hub-has-part hub-part-nav"
      >
        <div ref={parts.surface} data-scope="shell" data-part="nav-surface" aria-hidden="true"
          className="hub-has-scope hub-scope-shell hub-has-part hub-part-nav-surface"
        />
        <div ref={parts.header} data-scope="shell" data-part="nav-header"
          className="hub-has-scope hub-scope-shell hub-has-part hub-part-nav-header"
        >
          <div ref={mountHost(hosts.header)} data-scope="shell" data-part="nav-header-host"
            className="hub-has-scope hub-scope-shell hub-has-part hub-part-nav-header-host"
          />
          {/* The landmark already carries the name; the visible title repeats it, not as a second heading. */}
          {slotLabel === null && (
            <p data-scope="shell" data-part="nav-title" data-type="section-label" aria-hidden="true"
              className="hub-has-scope hub-scope-shell hub-has-part hub-part-nav-title"
            >
              {routeLabel}
            </p>
          )}
        </div>
        <div ref={parts.content} data-scope="shell" data-part="nav-content"
          className="hub-has-scope hub-scope-shell hub-has-part hub-part-nav-content"
        >
          <div ref={mountHost(hosts.content)} data-scope="shell" data-part="nav-content-host"
            className="hub-has-scope hub-scope-shell hub-has-part hub-part-nav-content-host"
          />
        </div>
        <div ref={parts.footer} data-scope="shell" data-part="nav-footer"
          className="hub-has-scope hub-scope-shell hub-has-part hub-part-nav-footer"
        >
          <NavFooter accountId={accountId} profile={profile} spaces={spaces} />
        </div>
      </aside>
    </>
  );
}
