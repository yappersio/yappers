// Horizon's beginning-of-channel mark (design-system 4.4, compacted in
// THEME2): a small beacon on an arc. The words sit in the timeline head, the
// same in every look.

import type { ChannelStartProps } from "../../../theme/decorSlots";
import { useLens } from "./useLens";

export function ChannelStart({ place }: ChannelStartProps) {
  const lens = useLens(place);
  return (
    <span data-scope="channel-start" data-part="root" aria-hidden="true"
      className="hub-has-scope hub-scope-channel-start hub-has-part hub-part-root"
    >
      <span data-scope="channel-start" data-part="motif" data-decor=""
        className="hub-has-scope hub-scope-channel-start hub-has-part hub-part-motif"
      >
        <svg data-part="arc" viewBox="0 0 120 40" focusable="false"
          className="hub-has-part hub-part-arc"
        >
          <path data-part="limb" d="M2 34 Q60 10 118 34"
            className="hub-has-part hub-part-limb"
          />
        </svg>
        <span data-scope="channel-start" data-part="beacon"
          className="hub-has-scope hub-scope-channel-start hub-has-part hub-part-beacon"
        >
          {lens !== null && <img src={lens} alt="" draggable={false} />}
        </span>
      </span>
    </span>
  );
}
