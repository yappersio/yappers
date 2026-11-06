import { anatomyClass } from "../anatomy";
import { Fragment } from "react";

export interface HubKbdProps {
  /** Windows key names and glyphs, already localized ("Ctrl", "Shift", an arrow glyph). */
  keys: readonly string[];
  className?: string;
}

/** Letters and marks that reach below the baseline: such a label keeps its ink room. */
export const DESCENDER = /[gjpqy\u00e7\u015f\u011f,;_]/u;

/**
 * A keyboard shortcut, rendered as a `<kbd>` sequence (design-system 6.29). Every cap has one
 * height; a label without descenders centres on its cap height (`data-trim`), so "K" sits in the
 * middle of its key as a badge's figure does (0.0.1 test #83).
 */
export function HubKbd({ keys, className }: HubKbdProps) {
  return (
    <kbd className={anatomyClass("kbd", "root", ["hub-kbd", className].filter(Boolean).join(" "))} data-scope="kbd" data-part="root">
      {keys.map((key, index) => (
        <Fragment key={`${key}-${index}`}>
          {index > 0 && (
            <span data-scope="kbd" data-part="separator" aria-hidden="true" className="hub-has-scope hub-scope-kbd hub-has-part hub-part-separator">
              +
            </span>
          )}
          <span data-scope="kbd" data-part="key" className="hub-has-scope hub-scope-kbd hub-has-part hub-part-key">
            <span data-scope="kbd" data-part="label" data-trim={DESCENDER.test(key) ? undefined : ""}
              className="hub-has-scope hub-scope-kbd hub-has-part hub-part-label">{key}</span>
          </span>
        </Fragment>
      ))}
    </kbd>
  );
}
