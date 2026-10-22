import { useEffect, useRef, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { useAppearance } from "../../shared/theme/useAppearance";
import { BackdropPicker } from "../../shared/ui/art/BackdropPicker";
import { isCatalogImageId } from "../../shared/ui/art/catalogModel";
import { HubFormDialog } from "../../shared/ui/overlay/HubFormDialog";
import {
  defaultSpacePlace,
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
  const currentKey: string = current.id;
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
        const id = pickedRef.current;
        if (isCatalogImageId(id)) setSpaceArt(spaceId, id === defaultSpacePlace(spaceId, look).id ? null : { kind: "catalog", id });
        onClose();
      }}
    >
      <BackdropPicker key={`${spaceId}:${look}:${open}`} look={look} legend={text.backdropLegend} value={picked}
        onValueIntent={(next)=>{pickedRef.current=next;setPicked(next);}}
        onValueChange={(next)=>{if(pickedRef.current===next)setPicked(next);}}/>
    </HubFormDialog>
  );
}
