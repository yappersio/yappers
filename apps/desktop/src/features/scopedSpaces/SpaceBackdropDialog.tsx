import { useEffect, useMemo, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { usePlaceArt } from "../../shared/ui/art/usePlaceArt";
import { HubFormDialog } from "../../shared/ui/overlay/HubFormDialog";
import { HubChoiceCards } from "../../shared/ui/primitive/HubChoiceCards";
import {
  defaultSpacePlace,
  placesEqual,
  setSpaceArt,
  useSpaceArt,
  type PlaceRef,
} from "../../state/appearance/spaceArtStore";

const THUMB_PX = 120;
const VARIANTS = [0, 1, 2, 3] as const;

/** The six backdrops a Space can take on this device (design-system 11.2): its four scenes and the two artworks. */
export function backdropChoices(spaceId: string): readonly { key: string; place: PlaceRef }[] {
  return [
    ...VARIANTS.map((variant) => ({
      key: `scene-${variant}`,
      place: { kind: "generated", seed: spaceId, variant } as PlaceRef,
    })),
    { key: "tokyo", place: { kind: "artwork", id: "tokyo" } },
    { key: "istanbul", place: { kind: "artwork", id: "istanbul" } },
  ];
}

/**
 * "Change backdrop..." (D14, design-system 11.2): six thumbnails in the
 * current look -- the Space's four generated scenes, Tokyo and Istanbul --
 * as choice cards. Saving stores the choice in this device's own Space art
 * map, never synced ("Only on this device"); the Space's own scene 1 is
 * the default, so picking it clears the entry.
 */
export function SpaceBackdropDialog({
  spaceId,
  spaceName,
  open,
  onClose,
}: {
  spaceId: string;
  spaceName: string;
  open: boolean;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const current = useSpaceArt(spaceId);
  const choices = useMemo(() => backdropChoices(spaceId), [spaceId]);
  const currentKey = choices.find((choice) => placesEqual(choice.place, current))?.key ?? "scene-0";
  const [picked, setPicked] = useState(currentKey);

  useEffect(() => {
    if (open) setPicked(currentKey);
  }, [currentKey, open]);

  return (
    <HubFormDialog
      open={open}
      onClose={onClose}
      title={text.backdropTitle(spaceName)}
      description={text.backdropDescription}
      size="lg"
      dirty={picked !== currentKey}
      submitLabel={text.backdropSave}
      onSubmit={() => {
        const choice = choices.find((candidate) => candidate.key === picked);
        if (choice !== undefined) {
          setSpaceArt(spaceId, placesEqual(choice.place, defaultSpacePlace(spaceId)) ? null : choice.place);
        }
        onClose();
      }}
    >
      <HubChoiceCards
        legend={text.backdropLegend}
        value={picked}
        onValueChange={setPicked}
        options={choices.map((choice, index) => ({
          value: choice.key,
          label:
            choice.place.kind === "artwork"
              ? choice.place.id === "tokyo"
                ? text.backdropTokyo
                : text.backdropIstanbul
              : text.backdropScene(index + 1),
          preview: <BackdropThumb place={choice.place} />,
        }))}
      />
    </HubFormDialog>
  );
}

function BackdropThumb({ place }: { place: PlaceRef }) {
  const art = usePlaceArt({ place, kind: "thumb", size: THUMB_PX });
  return (
    <span data-scope="space-backdrop" data-part="thumb" aria-hidden="true"
      className="hub-has-scope hub-scope-space-backdrop hub-has-part hub-part-thumb"
    >
      {art.status === "url" && <img src={art.url} alt="" draggable={false} />}
    </span>
  );
}
