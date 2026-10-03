import { useRef } from "react";

import { useFocusWhenIdle } from "./useFocusWhenIdle";

/** Plain text, wrapped, in a scrolling region the keyboard can reach. */
export function TextView({ text, label }: { text: string; label: string }) {
  const root = useRef<HTMLDivElement | null>(null);
  useFocusWhenIdle(root);
  return (
    <div
      ref={root}
      data-scope="viewer-text"
      data-part="root"
      role="region"
      aria-label={label}
      tabIndex={0}
      className="hub-has-scope hub-scope-viewer-text hub-has-part hub-part-root"
    >
      <pre data-scope="viewer-text" data-part="text" dir="auto" data-selectable=""
        className="hub-has-scope hub-scope-viewer-text hub-has-part hub-part-text"
      >
        {text}
      </pre>
    </div>
  );
}
