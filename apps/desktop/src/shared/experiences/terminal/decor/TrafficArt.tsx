/** Threshold's ruled log line and eight numbered cells. */
const MARK_COUNT = 8;

export function TrafficArt() {
  return (
    <svg viewBox="0 0 240 48" role="presentation">
      <path data-part="log-rule" d="M 4 40 L 236 40"
        className="hub-has-part hub-part-log-rule"
      />
      {Array.from({ length: MARK_COUNT }, (_, slot) => (
        <rect key={slot} data-part="log-cell" data-slot={slot} x={4 + slot * 29} y="10" width="24" height="20"
          className="hub-has-part hub-part-log-cell"
        />
      ))}
    </svg>
  );
}
