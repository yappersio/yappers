/** Night Transit's line and three stations. */
export function TrafficArt() {
  return (
    <svg viewBox="0 0 240 48" role="presentation">
      <path data-part="rail" d="M 0 24 L 240 24"
        className="hub-has-part hub-part-rail"
      />
      {[0, 1, 2].map((slot) => (
        <circle key={slot} data-part="station" data-slot={slot} cx={40 + slot * 80} cy="24" r="4"
          className="hub-has-part hub-part-station"
        />
      ))}
    </svg>
  );
}
