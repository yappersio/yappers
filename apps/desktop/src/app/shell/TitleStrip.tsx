// Title strip parts (design-system 9.4) that are not regions of their own:
// the brand node (the nav drawer's toggle below 900 px, then the bird mark,
// which is the Home link in the layouts that ask for it), the search
// icon button, which opens the command palette (its shortcut lives in the tooltip), and the
// details toggle, in one place on every page (0.0.1 test #35, #138). The
// system navigation, switcher, status and window controls are their own
// modules.

import { Menu, PanelRight, PanelRightClose, Search } from "lucide-react";
import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import { useRef } from "react";
import { Link, useLocation } from "react-router";

import { useI18n } from "../../i18n/I18nProvider";
import { SyncStatusLogo } from "../../features/sync/SyncStatusLogo";
import { BrandBird, HEADER_MARK_PX } from "../../shared/ui/brand/BrandBird";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { toggleCommandPalette } from "../command/CommandSurface";
import { productLocationState, productRoutePaths } from "../router/routeDescriptors";
import { SHORTCUT_TABLE, shortcutKeyNames } from "./shortcuts";
import { useShellDrawer, useShellMetrics } from "./RegionSlots";

/**
 * The brand node: the look's bird alone, in the title bar's shared control box
 * (`titlebar-hit.css`), with no product name beside it. With `homeFor` (the
 * account), the mark is the Home link; the drawer toggle stays a sibling
 * button, never inside the link.
 */
export function Brand({ homeFor = null, accountId = null }: {
  homeFor?: string | null;
  accountId?: string | null;
}) {
  const { messages } = useI18n();
  const { pathname } = useLocation();
  const drawer = useShellDrawer();
  const { drawer: drawerMode } = useShellMetrics();
  const home = productRoutePaths.home;
  const mark = homeFor === null ? (
    <span role="img" aria-label={messages.common.appName} data-scope="shell" data-part="home-mark"
      className="hub-has-scope hub-scope-shell hub-has-part hub-part-home-mark">
      <BrandBird size={HEADER_MARK_PX} />
    </span>
  ) : (
    <Link
      to={home}
      state={productLocationState(homeFor)}
      aria-label={messages.shell.routes.home}
      aria-current={pathname === home ? "page" : undefined}
      data-scope="shell"
      data-part="home-mark"
      data-link=""
      data-route-focus-fallback="" className="hub-has-scope hub-scope-shell hub-has-part hub-part-home-mark"
    >
      <BrandBird size={HEADER_MARK_PX} />
    </Link>
  );
  return (
    <div data-header-cluster="left" data-scope="shell" data-part="brand"
      className="hub-has-scope hub-scope-shell hub-has-part hub-part-brand">
      {drawerMode && (
        <HubIconButton
          size="sm"
          label={drawer.open ? messages.shell.drawer.close : messages.shell.drawer.open}
          aria-expanded={drawer.open}
          aria-controls="hub-shell-nav"
          data-shell-part="drawer-toggle"
          icon={drawer.open ? <CloseIcon size={16} aria-hidden="true" /> : <Menu size={16} aria-hidden="true" />}
          onClick={() => drawer.setOpen(!drawer.open)}
        />
      )}
      {accountId === null ? mark : <SyncStatusLogo accountId={accountId}>{mark}</SyncStatusLogo>}
    </div>
  );
}

export function HeaderSearch() {
  const { messages } = useI18n();
  const open = useUtilityStore((state) => state.command.status === "open");
  const trigger = useRef<HTMLButtonElement>(null);
  const keys = shortcutKeyNames(SHORTCUT_TABLE.palette.display?.[0] ?? { key: "k", ctrl: true }, {
    ctrl: messages.shell.keys.ctrl,
    alt: messages.shell.keys.alt,
    shift: messages.shell.keys.shift,
    keys: messages.shell.keys.names,
  });
  return (
    <HubIconButton
      ref={trigger}
      label={messages.shell.search.label}
      shortcut={{ keys, ariaKeyShortcuts: "Control+K" }}
      icon={<Search size={16} />}
      data-shell-part="search"
      data-chrome="plain"
      aria-expanded={open}
      aria-controls={open ? "command-palette" : undefined}
      data-focus-origin="command-shortcut"
      onClick={() => toggleCommandPalette(trigger.current)}
    />
  );
}

/**
 * The details toggle, right of the search and Downloads, on every page (0.0.1 test #138): it
 * shows and hides the context column, the route's own panel where it has one, else the shell's
 * network panel (the connection, the devices, the recent activity). Its panel glyph and pressed
 * fill name the column it controls. It never comes and goes, so the title bar keeps one layout on
 * every route; on a route that draws its own control (a Space channel's room header) it leaves its
 * box empty instead.
 */
export function HeaderActivityToggle({ shown, docked, onToggle, hidden = false }: {
  shown: boolean; docked: boolean; onToggle(): void; hidden?: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.shell.context;
  if (hidden) {
    return (
      <span
        data-shell-part="context-toggle-placeholder"
        aria-hidden="true"
        data-scope="shell"
        data-part="context-toggle-placeholder"
        className="hub-has-scope hub-scope-shell hub-has-part hub-part-context-toggle-placeholder"
      />
    );
  }
  return (
    <HubIconButton
      data-shell-part="context-toggle"
      data-chrome="plain"
      label={shown ? text.hide : text.show}
      pressed={shown}
      aria-expanded={shown}
      aria-controls={shown && docked ? "hub-shell-context" : undefined}
      icon={<PanelRight size={16} aria-hidden="true" />}
      iconAlt={<PanelRightClose size={16} aria-hidden="true" />}
      onClick={onToggle}
    />
  );
}
