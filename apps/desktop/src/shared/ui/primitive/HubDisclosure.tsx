import { anatomyClass } from "../anatomy";
import { useId, type ReactNode } from "react";

export interface HubDisclosureProps {
  open: boolean;
  onOpenChange(open: boolean): void;
  trigger: ReactNode;
  children: ReactNode;
  /** Large or unbounded content (over 150 nodes or 400px) skips the animated height and opens instantly with a fade instead (design-system 6.30). */
  heavy?: boolean;
  disabled?: boolean;
  className?: string;
}

/**
 * Replaces `<details>` (design-system 6.30). Height animates `0` to `auto`
 * via `interpolate-size` for ordinary content, 200ms `--hub-ease-settle`;
 * `heavy` content opens instantly with a 120ms fade instead. Both are CSS,
 * keyed on `data-heavy` and `data-state`.
 */
export function HubDisclosure({ open, onOpenChange, trigger, children, heavy = false, disabled = false, className }: HubDisclosureProps) {
  const contentId = useId();
  const triggerId = useId();
  return (
    <div
      className={anatomyClass("disclosure", "root", ["hub-disclosure", className].filter(Boolean).join(" "))}
      data-scope="disclosure"
      data-part="root"
      data-state={open ? "open" : "closed"}
    >
      <button
        type="button"
        id={triggerId}
        aria-expanded={open}
        aria-controls={contentId}
        disabled={disabled}
        data-scope="disclosure"
        data-part="trigger"
        onClick={() => onOpenChange(!open)} className="hub-has-scope hub-scope-disclosure hub-has-part hub-part-trigger"
      >
        <span data-scope="disclosure" data-part="indicator" aria-hidden="true" className="hub-has-scope hub-scope-disclosure hub-has-part hub-part-indicator">
          <ChevronGlyph />
        </span>
        <span data-type="row-title">{trigger}</span>
      </button>
      <div
        id={contentId}
        role="region"
        aria-labelledby={triggerId}
        hidden={!open}
        data-scope="disclosure"
        data-part="content"
        data-heavy={heavy ? "" : undefined} className="hub-has-scope hub-scope-disclosure hub-has-part hub-part-content"
      >
        <div data-scope="disclosure" data-part="content-inner" className="hub-has-scope hub-scope-disclosure hub-has-part hub-part-content-inner">
          {children}
        </div>
      </div>
    </div>
  );
}

export function ChevronGlyph() {
  return (
    <svg width="12" height="12" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <path d="M4 6l4 4 4-4" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}
