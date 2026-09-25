import { Fragment } from "react";

export interface HubKbdProps {
  /** Windows key names and glyphs, already localized ("Ctrl", "Shift", an arrow glyph). */
  keys: readonly string[];
  className?: string;
}

/** A keyboard shortcut, rendered as a `<kbd>` sequence (design-system 6.29). */
export function HubKbd({ keys, className }: HubKbdProps) {
  return (
    <kbd className={["hub-kbd", className].filter(Boolean).join(" ")} data-scope="kbd" data-part="root">
      {keys.map((key, index) => (
        <Fragment key={`${key}-${index}`}>
          {index > 0 && (
            <span data-scope="kbd" data-part="separator" aria-hidden="true">
              +
            </span>
          )}
          <span data-scope="kbd" data-part="key">
            {key}
          </span>
        </Fragment>
      ))}
    </kbd>
  );
}
