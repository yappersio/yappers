// Night Transit station sign (design-system 4.2 "Station sign"; the
// mockup's `.spacecard`): the Space's place as a banner under a shade, the
// glass chip "End-to-end encrypted" at its top (true: Space channel messages
// are end-to-end encrypted) with the Space menu's own glass chevron beside
// it (from `menu`), the line badge with the Space's two-character code and
// the name in condensed 28, and under the name the online, member and
// syncing facts the app can prove, where the mockup's facts line sits. The
// rail of the channel line starts under the badge. A failed load offers
// Retry beside the glass chip.

import { ChevronDown, RotateCcw, ShieldCheck } from "lucide-react";
import type { CSSProperties } from "react";

import { SCOPED_SPACE_LIST_KEY } from "../../../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "../../../../features/scopedSpaces/scopedSpaceQueryStore";
import { SpaceImageLayer } from "../../../../features/scopedSpaces/SpaceImageLayer";
import { SpaceHeaderPhoto } from "../../../../features/scopedSpaces/SpaceHeaderPhoto";
import { useI18n } from "../../../../i18n/I18nProvider";
import type { SpaceHeaderProps } from "../../../theme/decorSlots";
import { spaceCodes } from "../../../ui/art/spaceCode";
import { HubButton, HubIconButton } from "../../../ui/primitive/HubButton";
import { HubMenu } from "../../../ui/primitive/HubMenu";
import { HubSpinner } from "../../../ui/primitive/HubSpinner";
import { lineColor } from "../palettes";
import { NightPlace } from "./WorldBackdrop";
import { isMobileRuntime } from "../../../platform/mobileRuntime";

/**
 * A Space's line code, two characters as the mockup's badges (TK, IS): unique
 * among the account's Spaces and remembered per device (`hub.space-codes.v1`),
 * so it never changes while the Space keeps its name.
 */
export function lineCode(spaceId: string, name: string): string {
  const entry = scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY];
  const known =
    entry?.kind === "spaceList" ? entry.spaces.map((item) => ({ id: item.spaceId, name: item.name })) : [];
  const spaces = known.some((item) => item.id === spaceId) ? known : [...known, { id: spaceId, name }];
  return spaceCodes(spaces, { length: 2 }).get(spaceId) ?? "";
}

export function SpaceHeader({ space, place, status, facts, onRetry, menu }: SpaceHeaderProps) {
  const { localeTag, messages } = useI18n();
  const shellText = messages.shell.spaceHeader;
  const format = new Intl.NumberFormat(localeTag);
  const online = facts?.online ?? null;
  const members = facts?.members ?? null;
  const syncing = facts?.syncing ?? null;
  const retrying = status === "error" && onRetry !== undefined;
  const mobile = isMobileRuntime();
  return (
    <div
      data-scope="space-header"
      data-part="root"
      data-status={status}
      style={{ "--night-line": lineColor(space.id) } as CSSProperties}
      className="hub-has-scope hub-scope-space-header hub-has-part hub-part-root"
    >
      <div data-scope="space-header" data-part="banner" aria-hidden="true"
        className="hub-has-scope hub-scope-space-header hub-has-part hub-part-banner"
      >
        <NightPlace place={place} use="banner" live={!isMobileRuntime()} />
        <SpaceHeaderPhoto spaceId={space.id} />
      </div>
      <div data-scope="space-header" data-part="shade" aria-hidden="true"
        className="hub-has-scope hub-scope-space-header hub-has-part hub-part-shade"
      />
      <div data-scope="space-header" data-part="top"
        className="hub-has-scope hub-scope-space-header hub-has-part hub-part-top"
      >
        <span data-scope="space-header" data-part="e2ee"
          role="img"
          aria-label={messages.experienceNight.spaceCard.e2ee}
          data-compact={retrying && mobile ? "" : undefined}
          className="hub-has-scope hub-scope-space-header hub-has-part hub-part-e2ee"
        >
          <ShieldCheck size={13} aria-hidden="true" />
          {/* Retry needs the row's room: the chip then reads E2EE (a phone's, its shield alone); its
              name stays whole. */}
          {retrying && mobile ? null : retrying || mobile ? messages.scopedSpaces.e2eeShort : messages.experienceNight.spaceCard.e2ee}
        </span>
        <div data-scope="space-header" data-part="acts"
          className="hub-has-scope hub-scope-space-header hub-has-part hub-part-acts"
        >
          {status === "refreshing" && <HubSpinner size={16} label={messages.shell.switcher.refreshing} />}
          {retrying && (mobile ? (
            <HubIconButton label={shellText.retry} icon={<RotateCcw aria-hidden="true" />} onClick={onRetry} />
          ) : (
            <HubButton variant="quiet" size="xs" onClick={onRetry}>
              {shellText.retry}
            </HubButton>
          ))}
          {menu !== undefined && menu.items.length > 0 && (
            <HubMenu
              label={menu.label}
              items={menu.items}
              trigger={{ kind: "icon", icon: <ChevronDown aria-hidden="true" size={15} /> }}
            />
          )}
        </div>
      </div>
      <div data-scope="space-header" data-part="id"
        className="hub-has-scope hub-scope-space-header hub-has-part hub-part-id"
      >
        <span
          data-scope="space-header"
          data-part="code"
          aria-hidden="true"
          data-user-text=""
          className="hub-has-scope hub-scope-space-header hub-has-part hub-part-code"
        >
          {lineCode(space.id, space.name)}
          <SpaceImageLayer spaceId={space.id} />
        </span>
        <div data-scope="space-header" data-part="text"
          className="hub-has-scope hub-scope-space-header hub-has-part hub-part-text"
        >
          <h2 data-scope="space-header" data-part="name" data-truncate="" data-user-text=""
            className="hub-has-scope hub-scope-space-header hub-has-part hub-part-name"
          >
            {space.name}
          </h2>
          <p data-scope="space-header" data-part="meta" data-numeric=""
            className="hub-has-scope hub-scope-space-header hub-has-part hub-part-meta"
          >
            {syncing !== null && (
              <span data-scope="space-header" data-part="syncing"
                className="hub-has-scope hub-scope-space-header hub-has-part hub-part-syncing"
              >
                {shellText.syncing[syncing]}
              </span>
            )}
            {syncing !== null && (online !== null || members !== null) && (
              <span data-scope="space-header" data-part="sep" aria-hidden="true"
                className="hub-has-scope hub-scope-space-header hub-has-part hub-part-sep"
              >
                {"\u00b7"}
              </span>
            )}
            {online !== null && (
              <span data-scope="space-header" data-part="online"
                className="hub-has-scope hub-scope-space-header hub-has-part hub-part-online"
              >
                <span data-scope="space-header" data-part="online-dot" aria-hidden="true"
                  className="hub-has-scope hub-scope-space-header hub-has-part hub-part-online-dot"
                />
                {shellText.online(format.format(online))}
              </span>
            )}
            {online !== null && members !== null && (
              <span data-scope="space-header" data-part="sep" aria-hidden="true"
                className="hub-has-scope hub-scope-space-header hub-has-part hub-part-sep"
              >
                {"\u00b7"}
              </span>
            )}
            {members !== null && (
              <span data-scope="space-header" data-part="members"
                className="hub-has-scope hub-scope-space-header hub-has-part hub-part-members"
              >
                {shellText.members(members, format.format(members))}
              </span>
            )}
          </p>
        </div>
      </div>
    </div>
  );
}
