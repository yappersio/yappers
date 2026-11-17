/** Threshold: a command line, a ruled row and a block cursor stepping across it. */
export function LoaderArt() {
  return (
    <>
      <rect data-part="frame" x="4" y="4" width="152" height="32" className="hub-has-part hub-part-frame" />
      <path data-part="prompt" d="M 14 14 L 22 20 L 14 26" className="hub-has-part hub-part-prompt" />
      <path data-part="line" d="M 30 20 H 146" className="hub-has-part hub-part-line" />
      <rect data-part="cursor" x="30" y="13" width="10" height="14" className="hub-has-part hub-part-cursor" />
    </>
  );
}
