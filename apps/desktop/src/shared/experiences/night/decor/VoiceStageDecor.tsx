// Night Transit voice stage decoration (design-system 4.2 "Voice as a line";
// the mockup's `.vstage__place` and `.vstage__platform`): the Space's place
// at the stage framing, masked to fade from the top, under a veil, above a
// platform that darkens into the reading surface. The rail, the stations
// and the departure board are the voice stage's own (P5).

import type { DecorSlotProps } from "../../../theme/decorSlots";
import { NightPlace } from "./WorldBackdrop";

export function VoiceStageDecor({ place }: DecorSlotProps["VoiceStageDecor"]) {
  return (
    <div data-scope="voice-stage-decor" data-part="root" data-decor="" aria-hidden="true"
      className="hub-has-scope hub-scope-voice-stage-decor hub-has-part hub-part-root"
    >
      <div data-scope="voice-stage-decor" data-part="place"
        className="hub-has-scope hub-scope-voice-stage-decor hub-has-part hub-part-place"
      >
        <NightPlace place={place} use="stage" live />
      </div>
      <div data-scope="voice-stage-decor" data-part="platform"
        className="hub-has-scope hub-scope-voice-stage-decor hub-has-part hub-part-platform"
      />
    </div>
  );
}
