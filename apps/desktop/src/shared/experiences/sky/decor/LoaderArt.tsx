/** Open Sky: a dot flies along a dotted arc under a drifting cloud. */
export function LoaderArt() {
  return (
    <>
      <path data-part="flight" d="M 8 34 Q 80 -4 152 34" className="hub-has-part hub-part-flight" />
      <g data-part="cloud" className="hub-has-part hub-part-cloud">
        <path d="M 98 14 a 5 5 0 0 1 9 -3 a 6 6 0 0 1 11 2 a 4 4 0 0 1 0 8 h -19 a 4 4 0 0 1 -1 -7 z" />
      </g>
      <g data-part="fly" className="hub-has-part hub-part-fly">
        <circle data-part="plane" cx="8" cy="34" r="2.5" className="hub-has-part hub-part-plane" />
      </g>
    </>
  );
}
