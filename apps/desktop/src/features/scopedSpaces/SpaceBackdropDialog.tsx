import { useEffect, useMemo, useRef, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { useAppearance } from "../../shared/theme/useAppearance";
import { BackdropPicker } from "../../shared/ui/art/BackdropPicker";
import { backdropChoices } from "../../shared/ui/art/catalogChoices";
export {backdropChoices} from "../../shared/ui/art/catalogChoices";
import { HubFormDialog } from "../../shared/ui/overlay/HubFormDialog";
import {
  defaultSpacePlace,
  placesEqual,
  setSpaceArt,
  useSpaceArt,
} from "../../state/appearance/spaceArtStore";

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
  const {effective:{look}}=useAppearance();
  const current = useSpaceArt(spaceId);
  const choices = useMemo(() => backdropChoices(spaceId,look), [spaceId,look]);
  const currentKey = choices.find((choice) => placesEqual(choice.place, current))?.key ?? choices[0].key;
  const [picked, setPicked] = useState(currentKey);
  const pickedRef=useRef(currentKey);

  useEffect(() => {
    if(open){pickedRef.current=currentKey;setPicked(currentKey);}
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
        const choice = choices.find((candidate) => candidate.key === pickedRef.current);
        if (choice !== undefined) {
          setSpaceArt(spaceId, placesEqual(choice.place, defaultSpacePlace(spaceId,look)) ? null : choice.place);
        }
        onClose();
      }}
    >
      <BackdropPicker key={`${spaceId}:${look}:${open}`} seed={spaceId} look={look} legend={text.backdropLegend} value={picked}
        onValueIntent={(next)=>{pickedRef.current=next;setPicked(next);}}
        onValueChange={(next)=>{if(pickedRef.current===next)setPicked(next);}}/>
    </HubFormDialog>
  );
}
