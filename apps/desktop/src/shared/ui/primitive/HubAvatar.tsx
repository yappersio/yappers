import { anatomyProps } from "../anatomy";
import { memo, type HTMLAttributes, type ReactNode } from "react";
import { MicOff, Radio, VolumeX } from "lucide-react";

import { usePersonPhoto } from "../../../state/photos/personPhotos";
import { useDecor } from "../../theme/decorSlots";
import { userTextLocale } from "../../theme/userTextLang";
import { idInitials, initials } from "../art/initials";
import { AvatarArt } from "../art/AvatarArt";
import { useAvatarArt } from "../art/useAvatarArt";

/**
 * The current avatar sizes.
 */
export type HubAvatarSize = "xs" | "sm" | "md" | "lg" | "xl" | "2xl" | "3xl" | "stage";

export interface HubAvatarFlags {
  muted?: boolean;
  deafened?: boolean;
  relay?: boolean;
}

export interface HubAvatarProps extends HTMLAttributes<HTMLSpanElement> {
  /** The account id: P1D's `useAvatarArt` seed (design-system 11.7). */
  seed?: string;
  /** The display name: the default accessible name and the initials source. An explicit
   * `aria-label` names the avatar instead (a Space avatar is "Family icon", not "Family"). */
  name?: string;
  size?: HubAvatarSize;
  /** A picture URL; takes priority over the person's profile photo, which takes priority over
   * generated art, which takes priority over initials. */
  image?: string | null;
  /** A glyph shown instead of initials when there is no picture or generated art (a group icon). */
  glyph?: ReactNode;
  speaking?: boolean;
  flags?: HubAvatarFlags;
  /** The larger stage ring (the voice stage), design-system 6.27. */
  stage?: boolean;
  /**
   * A presence dot on the avatar's bottom-end corner, inside the avatar's own box and scaled
   * with it (THEME2): only what the app knows (this device's own network, a member's reported
   * state). Decorative: the owner of the avatar states the same in words.
   */
  presence?: "online" | "offline" | null;
  /** A visible name already sits next to this avatar, so the avatar itself is `aria-hidden` instead of duplicating it. Default true (standalone). */
  standalone?: boolean;
}

type NormalizedAvatarSize = "xs" | "sm" | "md" | "lg" | "xl" | "2xl" | "3xl" | "stage";

const AVATAR_PIXEL_SIZES: Record<NormalizedAvatarSize, number> = {
  xs: 16,
  sm: 20,
  md: 24,
  lg: 32,
  xl: 40,
  "2xl": 56,
  "3xl": 80,
  stage: 120,
};

/** The design-system size class the avatar renders under. */
function normalizeAvatarSize(size: HubAvatarSize): NormalizedAvatarSize {
  return size;
}

/**
 * design-system 6.27: art comes from the active pack's generator through
 * P1D's `useAvatarArt` (a `blob:` URL, or `null` while it is pending or when
 * the pack has no avatar art), seeded by the account id; the avatar shows
 * its initials meanwhile and whenever there is no art. Test round 1, T9: an
 * account with a profile photo shows it instead, through `usePersonPhoto`
 * (one shared, cached read per account, keyed by the seed), and the art or
 * initials stay the fallback while it loads or fails. Initials follow the
 * name's own language (`userTextLocale`, like Space codes), never the UI
 * locale, so a cached avatar never changes when the UI language does. The
 * speaking ring is P1A's `SpeakingRing` decor slot. Memoised: a list or nav that re-renders
 * does not re-render avatars whose props did not change.
 */
export const HubAvatar = memo(function HubAvatar({
  seed,
  name,
  image,
  glyph,
  speaking = false,
  flags,
  stage = false,
  presence = null,
  standalone = true,
  size = "md",
  className,
  ...props
}: HubAvatarProps) {
  const explicitLabel = props["aria-label"];
  const accessibleName = explicitLabel !== undefined && explicitLabel.trim() !== "" ? explicitLabel : name ?? "";
  const initialsSource = name ?? "";
  const normalizedSize = normalizeAvatarSize(size);
  const pixelSize = AVATAR_PIXEL_SIZES[size];
  const SpeakingRing = useDecor("SpeakingRing");
  const photo = usePersonPhoto(seed);
  const picture = image ?? photo;
  // Art is drawn for an avatar with no picture only.
  const artUrl = useAvatarArt({ seed: picture === null ? (seed ?? "") : "", name: initialsSource, size: pixelSize });
  const flag = flags?.deafened === true ? "deafened" : flags?.muted === true ? "muted" : flags?.relay === true ? "relay" : null;

  const initialsText = initials(initialsSource, userTextLocale(initialsSource));
  const fallbackText = initialsText !== "" ? initialsText : idInitials(seed ?? initialsSource);

  // The caller's props come first: a caller's `data-scope` or `data-part` would drop the root's
  // styles, and the absolutely placed ring would then cover the caller's row and take its clicks.
  return (
    <span
      {...anatomyProps("span", {
...(props),
"className": ["hub-avatar", className].filter(Boolean).join(" "),
"role": "img",
"aria-label": standalone ? accessibleName : undefined,
"aria-hidden": standalone ? undefined : true,
"data-scope": "avatar",
"data-part": "root",
"data-size": normalizedSize,
"data-source": picture !== null ? "photo" : artUrl !== null ? "generated" : "initials",
"data-hub-art": true
})}
    >
      {picture !== null ? (
        <img className="hub-avatar-image hub-has-scope hub-scope-avatar hub-has-part hub-part-image" data-scope="avatar" data-part="image" src={picture} alt="" draggable={false} decoding="async" />
      ) : artUrl !== null ? (
        <AvatarArt picture={artUrl} />
      ) : (
        <span className="hub-avatar-fallback hub-has-scope hub-scope-avatar hub-has-part hub-part-fallback" data-scope="avatar" data-part="fallback">
          {glyph ?? fallbackText}
        </span>
      )}
      <span data-scope="avatar" data-part="status" className="hub-has-scope hub-scope-avatar hub-has-part hub-part-status" />
      <SpeakingRing size={pixelSize} speaking={speaking} stage={stage} />
      {presence !== null && (
        <span data-scope="avatar" data-part="presence" data-presence={presence} aria-hidden="true" className="hub-has-scope hub-scope-avatar hub-has-part hub-part-presence" />
      )}
      {flag !== null && (
        <span data-scope="avatar" data-part="badge" aria-hidden="true" className="hub-has-scope hub-scope-avatar hub-has-part hub-part-badge">
          {flag === "deafened" ? <VolumeX size={10} /> : flag === "muted" ? <MicOff size={10} /> : <Radio size={10} />}
        </span>
      )}
    </span>
  );
});
