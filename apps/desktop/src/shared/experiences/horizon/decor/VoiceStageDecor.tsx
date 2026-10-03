// Horizon's voice stage floor (design-system 4.4 "Voice pods"; the mockup's
// `.floor-glow` and `svg.floor`): a soft atmosphere glow where the pods stand
// and a thin horizon line of sunlight bowing under them. The pods themselves
// are the screen's tiles, standing on a shallow arc (the skin); nothing here
// reflects them (`-webkit-box-reflect` is banned) and nothing moves.

import type { DecorSlotProps } from "../../../theme/decorSlots";

export function VoiceStageDecor(_props: DecorSlotProps["VoiceStageDecor"]) {
  return (
    <div data-scope="voice-stage-decor" data-part="root" data-decor="" aria-hidden="true"
      className="hub-has-scope hub-scope-voice-stage-decor hub-has-part hub-part-root"
    >
      <div data-scope="voice-stage-decor" data-part="glow"
        className="hub-has-scope hub-scope-voice-stage-decor hub-has-part hub-part-glow"
      />
      <svg data-scope="voice-stage-decor" data-part="floor" viewBox="0 0 776 700" focusable="false"
        className="hub-has-scope hub-scope-voice-stage-decor hub-has-part hub-part-floor"
      >
        <defs>
          <linearGradient id="horizon-floor-line" x1="0" x2="776" y1="0" y2="0" gradientUnits="userSpaceOnUse">
            <stop data-part="line-edge" offset="0"
              className="hub-has-part hub-part-line-edge"
            />
            <stop data-part="line-mid" offset="0.5"
              className="hub-has-part hub-part-line-mid"
            />
            <stop data-part="line-edge" offset="1"
              className="hub-has-part hub-part-line-edge"
            />
          </linearGradient>
        </defs>
        <path data-part="line" d="M-20 478 Q388 394 796 478"
          className="hub-has-part hub-part-line"
        />
      </svg>
    </div>
  );
}
