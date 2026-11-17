/** Aperture's engraved scale and eight ticks. */
const MARK_COUNT = 8;

export function TrafficArt() {
  return (
    <svg viewBox="0 0 240 48" role="presentation">
      <path data-part="scale" d="M 8 24 L 232 24"
        className="hub-has-part hub-part-scale"
      />
      {Array.from({ length: MARK_COUNT }, (_, tick) => (
        <path key={tick} data-part="tick" data-slot={tick} d={`M ${8 + tick * 28} 16 L ${8 + tick * 28} 32`}
          className="hub-has-part hub-part-tick"
        />
      ))}
    </svg>
  );
}
