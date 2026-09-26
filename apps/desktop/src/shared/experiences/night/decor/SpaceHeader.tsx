// Night Transit station sign (design-system 4.2 "Station sign"; the
// mockup's `.spacecard`): the Space's place as a banner under a shade, the
// glass chip "End-to-end encrypted" at its top (true: Space channel messages
// are end-to-end encrypted), the line badge with the Space's two-character
// code and the name in condensed 28, placed where the mockup's name sits
// above its facts line. The rail of the channel line starts under the badge.
// The member counts are not in this slot's facts, so they are not drawn.

import { ShieldCheck } from "lucide-react";
import type { CSSProperties } from "react";

import { SCOPED_SPACE_LIST_KEY } from "../../../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "../../../../features/scopedSpaces/scopedSpaceQueryStore";
import { useI18n } from "../../../../i18n/I18nProvider";
import type { SpaceHeaderProps } from "../../../theme/decorSlots";
import { userTextLang } from "../../../theme/userTextLang";
import { spaceCodes } from "../../../ui/art/spaceCode";
import { HubSpinner } from "../../../ui/primitive/HubSpinner";
import { lineColor } from "../palettes";
import { NightPlace } from "./WorldBackdrop";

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

export function SpaceHeader({ space, place, status }: SpaceHeaderProps) {
  const { messages } = useI18n();
  const lang = userTextLang(space.name);
  return (
    <div
      data-scope="space-header"
      data-part="root"
      data-status={status}
      style={{ "--night-line": lineColor(space.id, place) } as CSSProperties}
    >
      <div data-scope="space-header" data-part="banner" aria-hidden="true">
        <NightPlace place={place} use="banner" live />
      </div>
      <div data-scope="space-header" data-part="shade" aria-hidden="true" />
      <div data-scope="space-header" data-part="top">
        <span data-scope="space-header" data-part="e2ee">
          <ShieldCheck size={13} aria-hidden="true" />
          {messages.experienceNight.spaceCard.e2ee}
        </span>
        {status === "refreshing" && <HubSpinner size={16} label={messages.shell.switcher.refreshing} />}
      </div>
      <div data-scope="space-header" data-part="id">
        <span
          data-scope="space-header"
          data-part="code"
          aria-hidden="true"
          lang={lang}
        >
          {lineCode(space.id, space.name)}
        </span>
        <div data-scope="space-header" data-part="text">
          <h2 data-scope="space-header" data-part="name" data-truncate="" lang={lang}>
            {space.name}
          </h2>
        </div>
      </div>
    </div>
  );
}
