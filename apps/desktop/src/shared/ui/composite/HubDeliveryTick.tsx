// Delivery tick (design-system 6.48): a fixed 16 px box holding the active
// experience's `DeliveryTickArt` glyph for one state. The accessible name and
// description come from the catalogs through props ("Sent"; "Delivered to a
// device of another person"), never "read". A state change after mount
// replays the glyph's in-place morph; the first render never animates, so a
// long timeline mounts still. A label tooltip repeats the name and the
// description for pointer users (the tick itself is not a tab stop; its
// name and description reach assistive technology through the row).

import { useId, useRef } from "react";

import { useDecor } from "../../theme/decorSlots";
import { HubTooltip } from "../primitive/HubTooltip";
import { tickHasDot, type DeliveryTickState } from "./deliveryTickModel";

export interface HubDeliveryTickProps {
  state: DeliveryTickState;
  /** The accessible name, from the catalogs. */
  label: string;
  /** An optional accessible description (what the state means). */
  description?: string;
}

export function HubDeliveryTick({ state, label, description }: HubDeliveryTickProps) {
  const TickArt = useDecor("DeliveryTickArt");
  const descriptionId = useId();
  const mountedState = useRef(state);
  const changed = mountedState.current !== state;
  return (
    <HubTooltip
      content={
        description === undefined ? (
          label
        ) : (
          <>
            {label}
            <br />
            {description}
          </>
        )
      }
    >
      <span
        data-scope="delivery-tick"
        data-part="root"
        data-state={state}
        data-changed={changed ? "" : undefined}
        role="img"
        aria-label={label}
        aria-describedby={description === undefined ? undefined : descriptionId}
        className="hub-has-scope hub-scope-delivery-tick hub-has-part hub-part-root"
      >
        <span data-scope="delivery-tick" data-part="box" key={state} aria-hidden="true"
          className="hub-has-scope hub-scope-delivery-tick hub-has-part hub-part-box"
        >
          <TickArt state={state} />
          {tickHasDot(state) && <span data-scope="delivery-tick" data-part="dot"
            className="hub-has-scope hub-scope-delivery-tick hub-has-part hub-part-dot"
          />}
        </span>
        {description !== undefined && (
          <span id={descriptionId} data-scope="delivery-tick" data-part="description" hidden
            className="hub-has-scope hub-scope-delivery-tick hub-has-part hub-part-description"
          >
            {description}
          </span>
        )}
      </span>
    </HubTooltip>
  );
}
