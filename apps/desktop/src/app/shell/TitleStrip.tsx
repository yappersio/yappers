// Title strip parts (design-system 9.4) that are not regions of their own:
// the brand node (the nav drawer's toggle below 900 px, then the `Wordmark`
// slot, which is the Home link in the layouts that ask for it) and the search
// pill, which opens the command palette and morphs into its input (M2). The
// system navigation, switcher, status and window controls are their own
// modules.

import { Menu, Search } from "lucide-react";
import { CloseIcon } from "../../shared/ui/icons/HubIcons";
import { useRef } from "react";
import { Link, useLocation } from "react-router";

import { useI18n } from "../../i18n/I18nProvider";
import { useDecor } from "../../shared/theme/decorSlots";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubKbd } from "../../shared/ui/primitive/HubKbd";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { toggleCommandPalette } from "../command/CommandSurface";
import { productLocationState, productRoutePaths } from "../router/routeDescriptors";
import { SHORTCUT_TABLE, shortcutKeyNames } from "./shortcuts";
import { useShellDrawer, useShellMetrics } from "./RegionSlots";

/**
 * The brand node. With `homeFor` (the account), the Wordmark is the Home
 * link; the drawer toggle stays a sibling button, never inside the link.
 */
export function Brand({ homeFor = null }: { homeFor?: string | null }) {
  const { messages } = useI18n();
  const { pathname } = useLocation();
  const Wordmark = useDecor("Wordmark");
  const drawer = useShellDrawer();
  const { drawer: drawerMode } = useShellMetrics();
  const home = productRoutePaths.home;
  return (
    <div data-header-cluster="left" data-scope="shell" data-part="brand" className="hub-has-scope hub-scope-shell hub-has-part hub-part-brand">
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
      {homeFor === null ? (
        <span data-scope="shell" data-part="wordmark" className="hub-has-scope hub-scope-shell hub-has-part hub-part-wordmark">
          <Wordmark size="md" />
        </span>
      ) : (
        <Link
          to={home}
          state={productLocationState(homeFor)}
          aria-label={messages.shell.routes.home}
          aria-current={pathname === home ? "page" : undefined}
          data-scope="shell"
          data-part="wordmark"
          data-link=""
          data-route-focus-fallback="" className="hub-has-scope hub-scope-shell hub-has-part hub-part-wordmark"
        >
          <Wordmark size="md" />
        </Link>
      )}
    </div>
  );
}

export function SearchPill() {
  const { messages } = useI18n();
  const { searchCopy } = useShellMetrics();
  const placeholder = {
    default: messages.shell.search.placeholder,
    search: messages.shell.search.placeholderSearch,
    jump: messages.shell.search.placeholderJump,
  }[searchCopy];
  const open = useUtilityStore((state) => state.command.status === "open");
  const pill = useRef<HTMLButtonElement>(null);
  const keys = shortcutKeyNames(SHORTCUT_TABLE.palette.display?.[0] ?? { key: "k", ctrl: true }, {
    ctrl: messages.shell.keys.ctrl,
    alt: messages.shell.keys.alt,
    shift: messages.shell.keys.shift,
    keys: messages.shell.keys.names,
  });
  return (
    <button
      ref={pill}
      type="button"
      data-scope="search-pill"
      data-part="root"
      aria-label={messages.shell.search.label}
      aria-keyshortcuts="Control+K"
      aria-expanded={open}
      aria-controls={open ? "command-palette" : undefined}
      data-focus-origin="command-shortcut"
      onClick={() => toggleCommandPalette(pill.current)} className="hub-has-scope hub-scope-search-pill hub-has-part hub-part-root"
    >
      <span data-scope="search-pill" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-search-pill hub-has-part hub-part-icon">
        <Search size={16} />
      </span>
      <span data-scope="search-pill" data-part="placeholder" data-type="caption" data-truncate="" aria-hidden="true" className="hub-has-scope hub-scope-search-pill hub-has-part hub-part-placeholder">
        {placeholder}
      </span>
      <span data-scope="search-pill" data-part="kbd" aria-hidden="true" className="hub-has-scope hub-scope-search-pill hub-has-part hub-part-kbd">
        <HubKbd keys={keys} />
      </span>
    </button>
  );
}
