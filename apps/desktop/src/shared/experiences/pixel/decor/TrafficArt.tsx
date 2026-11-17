/** Pixel City's stepped wire between two computers (the skin's pulse follows the same path). */
const PIXEL_WIRE = "M 24 20 H 80 V 28 H 160 V 20 H 216";

/** Two little computers on a stepped wire, with a junction at each step. */
export function TrafficArt() {
  return (
    <svg viewBox="0 0 240 48" role="presentation" shapeRendering="crispEdges">
      <path data-part="wire" d={PIXEL_WIRE}
        className="hub-has-part hub-part-wire"
      />
      {[80, 160].map((x) => (
        <rect key={x} data-part="junction" x={x - 3} y="21" width="6" height="6"
          className="hub-has-part hub-part-junction"
        />
      ))}
      {[4, 216].map((x) => (
        <g key={x} data-part="device"
          className="hub-has-part hub-part-device"
        >
          <rect data-part="device-screen" x={x + 1} y="13" width="18" height="12"
            className="hub-has-part hub-part-device-screen"
          />
          <rect data-part="device-stand" x={x + 6} y="28" width="8" height="2"
            className="hub-has-part hub-part-device-stand"
          />
        </g>
      ))}
    </svg>
  );
}
