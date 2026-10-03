// Default voice-stage decoration (design-system 2.7, 10.3): the stage's
// plain floor in the look's sunken surface; a pack draws its place here.

import type { DecorSlotProps } from "../../../shared/theme/decorSlots";

export function VoiceStageDecor(_props: DecorSlotProps["VoiceStageDecor"]) {
  return <div data-scope="voice-stage-decor" data-part="root" data-decor="" aria-hidden="true"
    className="hub-has-scope hub-scope-voice-stage-decor hub-has-part hub-part-root"
  />;
}
