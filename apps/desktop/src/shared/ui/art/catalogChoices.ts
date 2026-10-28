import type { PlaceRef } from "../../../state/appearance/spaceArtStore";
import { EXPERIENCE_IDS, LOOKS, type ExperienceId, type LookId } from "../../theme/experiences";
import { LOOK_DEFAULT_IMAGE, catalogSet, lookSet, type CatalogImage, type CatalogImageId } from "./catalogModel";

export interface BackdropCopy {
  /** The gallery's own section titles; a set's section is titled by its experience's name. */
  sections: { look: string; shared: string };
  names: Record<string, string>;
  abstract(number: number): string;
}
/** "look": the active look's own set; an experience: that set; "shared": the look-neutral abstracts. */
export type BackdropSection = "look" | ExperienceId | "shared";
export interface BackdropChoice { key: CatalogImageId; place: PlaceRef; image: CatalogImage }
export interface BackdropGroup { section: BackdropSection; choices: readonly BackdropChoice[] }

export function catalogLabel(image: CatalogImage, copy: BackdropCopy): string {
  if (image.name !== undefined) return copy.names[image.name] ?? image.id;
  return image.kind === "abstract" ? copy.abstract(image.ordinal ?? 0) : image.id;
}

function choice(image: CatalogImage): BackdropChoice {
  return { key: image.id, place: { kind: "catalog", id: image.id }, image };
}

/**
 * The gallery, in sections: the look's own set (its default first), every other look's set, then
 * the shared abstracts (the active scheme's first). Every image is offered in every look.
 */
export function backdropGroups(look: LookId): readonly BackdropGroup[] {
  const own = lookSet(look), first = LOOK_DEFAULT_IMAGE[look], scheme = LOOKS[look].scheme;
  const mine = catalogSet(own);
  const ordered = [...mine.filter((image) => image.id === first), ...mine.filter((image) => image.id !== first)];
  const shared = [...catalogSet("shared")]
    .sort((a, b) => Number(b.scheme === scheme) - Number(a.scheme === scheme) || (a.ordinal ?? 0) - (b.ordinal ?? 0));
  return [
    { section: "look", choices: ordered.map(choice) },
    ...EXPERIENCE_IDS.filter((set) => set !== own).map((set) => ({ section: set, choices: catalogSet(set).map(choice) })),
    { section: "shared", choices: shared.map(choice) },
  ];
}
