// Pixel City's building picker (owner 2026-10-03): which building a Space stands as on the
// skyline, chosen from the bar's library, or automatic. A radio group of tiles (arrow keys move
// the choice, the current one is checked); kept on this device per account
// (`buildingChoices.ts`).

import { Sparkles } from "lucide-react";
import { useId, useState } from "react";

import { useI18n } from "../../../../i18n/I18nProvider";
import { HubFormDialog } from "../../../ui/overlay/HubFormDialog";
import { userTextLang } from "../../../theme/userTextLang";
import { PIXEL_BUILDING_IDS, PIXEL_BUILDINGS, type PixelBuildingId } from "../art/buildings";
import { buildingChoicesStore } from "../buildingChoices";
import { PixelSprite } from "./PixelSprite";

const AUTOMATIC = "automatic";
type BuildingValue = PixelBuildingId | typeof AUTOMATIC;

/** Automatic and every building as one radio group of tiles, `value` checked. */
export function BuildingGrid({ value, onValueChange }: { value: BuildingValue; onValueChange(value: BuildingValue): void }) {
  const { messages } = useI18n();
  const text = messages.experiencePixel.building;
  const name = useId();
  const options: BuildingValue[] = [AUTOMATIC, ...PIXEL_BUILDING_IDS];
  return (
    <div data-scope="pixel-building-picker" data-part="grid" role="radiogroup" aria-label={text.choose}
      className="hub-has-scope hub-scope-pixel-building-picker hub-has-part hub-part-grid"
    >
      {options.map((option) => (
        <label key={option} data-scope="pixel-building-picker" data-part="option"
          data-checked={value === option ? "" : undefined}
          className="hub-has-scope hub-scope-pixel-building-picker hub-has-part hub-part-option"
        >
          <input type="radio" name={name} value={option} checked={value === option}
            data-scope="pixel-building-picker" data-part="input" onChange={() => onValueChange(option)}
            className="hub-has-scope hub-scope-pixel-building-picker hub-has-part hub-part-input"
          />
          <span data-scope="pixel-building-picker" data-part="art" aria-hidden="true"
            className="hub-has-scope hub-scope-pixel-building-picker hub-has-part hub-part-art"
          >
            {option === AUTOMATIC ? <span data-part="automatic"
              className="hub-has-part hub-part-automatic"
            ><Sparkles size={22} aria-hidden="true" /></span> : <PixelSprite sprite={PIXEL_BUILDINGS[option]} />}
          </span>
          <span data-scope="pixel-building-picker" data-part="name" data-type="caption"
            className="hub-has-scope hub-scope-pixel-building-picker hub-has-part hub-part-name"
          >
            {option === AUTOMATIC ? text.automatic : text.names[option]}
          </span>
        </label>
      ))}
    </div>
  );
}

export function BuildingPicker({ accountId, spaceId, spaceName, onClose }: {
  accountId: string; spaceId: string; spaceName: string; onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.experiencePixel.building;
  const initial = buildingChoicesStore.getState().accountId === accountId
    ? (buildingChoicesStore.getState().choices[spaceId] ?? AUTOMATIC) : AUTOMATIC;
  const [value, setValue] = useState<BuildingValue>(initial);
  return (
    <HubFormDialog open onClose={onClose} title={<span lang={userTextLang(spaceName)}>{text.title(spaceName)}</span>}
      description={text.description} size="lg" submitLabel={text.use} dirty={value !== initial}
      onSubmit={() => {
        buildingChoicesStore.getState().activate(accountId);
        if (!buildingChoicesStore.getState().choose(accountId, spaceId, value === AUTOMATIC ? null : value)) {
          return { ok: false, message: text.failed };
        }
        onClose();
        return { ok: true };
      }}>
      <BuildingGrid value={value} onValueChange={setValue} />
    </HubFormDialog>
  );
}
