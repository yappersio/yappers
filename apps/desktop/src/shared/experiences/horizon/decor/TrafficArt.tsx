/** Horizon's three low arcs. */
export function TrafficArt() {
  return (
    <svg viewBox="0 0 240 48" role="presentation">
      {[0, 1, 2].map((slot) => (
        <path key={slot} data-part="arc" data-slot={slot} d={`M ${slot * 80} 44 Q ${slot * 80 + 40} 8 ${slot * 80 + 80} 44`}
          className="hub-has-part hub-part-arc"
        />
      ))}
    </svg>
  );
}
