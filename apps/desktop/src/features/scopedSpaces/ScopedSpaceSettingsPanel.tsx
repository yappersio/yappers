import { ArrowLeft } from "lucide-react";
import { useEffect, useState } from "react";

import { useShellDrawer, useSuspendContextColumn } from "../../app/shell/RegionSlots";
import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import type {
  ScopedCategorySummary,
  ScopedChannelSummary,
  ScopedSpaceAvatarSummary,
} from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubSheet } from "../../shared/ui/overlay/HubSheet";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { useMobileLayer } from "../../mobile/useMobileLayer";

import {
  ScopedSpaceSettingsSections,
  type MobileSpaceSettingsPage,
  type SpaceSettingsSectionId,
} from "./ScopedSpaceSettingsSections";
import { scopedSpaceCapabilities } from "./scopedSpaceCapabilities";
import type { ScopedQueryEntry } from "./scopedSpaceQueryStore";

/**
 * Space settings (design-system 10.5): an overlay sheet 480 px wide from the
 * end edge, non-modal with light dismiss, open while this is mounted; focus
 * moves to its title and returns to the opener, and Escape, the close button
 * or a click outside calls `onClose`. Its sections
 * (`ScopedSpaceSettingsSections`) are gated as ADR 0055 plan slices S7b2c,
 * S35d and S36b gate them. Every form that could hold typed input opens in
 * its own dialog, so the sheet itself never turns modal.
 *
 * The route still mounts this in the context slot, where it leaves nothing
 * to show: while it is open the context column is suspended (the reader's
 * choice kept), and it comes back as it was when the sheet closes.
 */
export function ScopedSpaceSettingsPanel({
  spaceId,
  spaceName,
  avatar,
  ownerAccountId,
  isOwner,
  isAdmin,
  permissions,
  channels,
  categories,
  requestsEntry,
  rolesEntry,
  membersEntry,
  initialSection,
  onClose,
}: {
  spaceId: string;
  spaceName: string;
  avatar: ScopedSpaceAvatarSummary | null;
  /** The Space summary's owner, until the member list names one. */
  ownerAccountId: string | null;
  isOwner: boolean;
  isAdmin: boolean;
  /** The local account's own permissions in this Space. */
  permissions: readonly ScopedPermission[];
  channels: readonly ScopedChannelSummary[];
  categories: readonly ScopedCategorySummary[];
  requestsEntry: ScopedQueryEntry | null;
  rolesEntry: ScopedQueryEntry | null;
  membersEntry: ScopedQueryEntry | null;
  /** A section to open at once, else the Space's own. */
  initialSection?: Exclude<SpaceSettingsSectionId, "space">;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const can = scopedSpaceCapabilities({ isOwner, permissions });
  useSuspendContextColumn(true);
  // A narrow window's nav drawer, where the Space menu opened this sheet, would keep the sheet inert
  // under it: the drawer closes as the sheet opens (found in D6's 760 px pass).
  const shellDrawer = useShellDrawer();
  useEffect(() => {
    if (!isMobileRuntime() && shellDrawer.open) shellDrawer.setOpen(false);
    // Once, as the sheet opens.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  // On a phone each section is a page pushed inside the sheet, Back left of its title (#46).
  const mobile = isMobileRuntime();
  const [page, setPage] = useState<MobileSpaceSettingsPage | null>(initialSection ?? null);
  // Android Back and the edge swipe pop a section page before they close the sheet: the page is one
  // more entry in the shell's own back order (useMobileLayer), above the sheet's.
  useMobileLayer(mobile && page !== null, () => setPage(null));
  const pageTitle = page === null ? null
    : page === "name" ? messages.scopedSpaces.spaceNameLabel : messages.spaceAdmin.sectionTitles[page];
  const menuLabel =
    spaceName.length > 0 ? messages.scopedSpaces.spaceMenu(spaceName) : messages.scopedSpaces.spaceMenuUnnamed;
  // The sheet opens from a menu item that is gone by then, so the layer's own
  // return lands on the route's fallback: once the sheet has gone, the Space
  // menu's trigger (or the Space header) takes focus back, unless the reader
  // already moved it somewhere else (a light dismiss by a click elsewhere).
  useEffect(
    () => () => {
      requestAnimationFrame(() => {
        const active = document.activeElement;
        const lost = active === null || active === document.body || active.matches("[data-route-focus-fallback]");
        if (!lost) return;
        const trigger =
          document.querySelector<HTMLElement>(`[aria-haspopup="menu"][aria-label="${CSS.escape(menuLabel)}"]`) ??
          document.querySelector<HTMLElement>('[data-scope="space-header"] :is(button, a[href])');
        trigger?.focus();
      });
    },
    [menuLabel],
  );
  return (
    <HubSheet
      presentation="overlay"
      modal={isMobileRuntime()}
      open
      onClose={onClose}
      title={pageTitle ?? messages.scopedSpaces.settingsPanelTitle}
      description={pageTitle === null && !can.manageSpace ? spaceName : undefined}
      leading={mobile && page !== null
        ? <HubIconButton label={messages.common.back} icon={<ArrowLeft aria-hidden="true" size={20} />} onClick={() => setPage(null)} />
        : undefined}
      closeLabel={mobile && page !== null ? undefined : messages.scopedSpaces.closePanel}
      width={480}
      contentProps={{ "data-space-settings": "" }}
    >
      <ScopedSpaceSettingsSections
        spaceId={spaceId}
        spaceName={spaceName}
        avatar={avatar}
        ownerAccountId={ownerAccountId}
        isOwner={isOwner}
        isAdmin={isAdmin}
        permissions={permissions}
        channels={channels}
        categories={categories}
        requestsEntry={requestsEntry}
        rolesEntry={rolesEntry}
        membersEntry={membersEntry}
        initialSection={initialSection}
        mobilePage={page}
        onMobilePage={setPage}
      />
    </HubSheet>
  );
}
