/** Open Sky's three flight arcs. */
export function TrafficArt() {
  return (
    <svg viewBox="0 0 240 48" role="presentation">
      <path data-part="arc" data-slot="0" d="M 0 40 Q 60 4 120 40"
        className="hub-has-part hub-part-arc"
      />
      <path data-part="arc" data-slot="1" d="M 40 44 Q 100 10 160 44"
        className="hub-has-part hub-part-arc"
      />
      <path data-part="arc" data-slot="2" d="M 100 40 Q 170 4 240 40"
        className="hub-has-part hub-part-arc"
      />
    </svg>
  );
}
