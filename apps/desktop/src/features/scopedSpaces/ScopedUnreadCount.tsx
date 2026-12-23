import { useI18n } from "../../i18n/I18nProvider";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";

import { scopedUnreadDisplay } from "./scopedSpaceViewModel";

/**
 * The unread circle (test round 1, T40; decision, 2026-09-29: "show how many new
 * messages a channel has in a small circle, in every look"): the count of the
 * messages a channel, or a folded category, holds that the reader has not seen,
 * capped at "100+" as the backend counts (`scopedUnreadDisplay`). One digit is
 * a circle, more make the circle a short pill. Each look draws it in its own
 * language (`styles/skins/space-manage.css`) with a fill that stands off the
 * list's surface; the circle itself is `aria-hidden` and `describe` words the
 * count for assistive technology, as the row's own name is what a reader hears.
 * A distinct "@" circle for mentions comes here once the backend counts them
 * (T18).
 */
export function ScopedUnreadCount({
  count,
  describe,
}: {
  count: number;
  /** The words that say the count aloud, given the formatted count ("12 unread"). */
  describe(display: string): string;
}) {
  const { localeTag } = useI18n();
  const display = scopedUnreadDisplay(count, localeTag);
  return (
    <>
      <span
        data-scope="unread-count"
        data-part="root"
        data-digits={display.length <= 1 ? "1" : "many"}
        aria-hidden="true"
        className="hub-has-scope hub-scope-unread-count hub-has-part hub-part-root"
      >
        <span data-scope="unread-count" data-part="label" data-numeric=""
          className="hub-has-scope hub-scope-unread-count hub-has-part hub-part-label"
        >
          {display}
        </span>
      </span>
      <HubVisuallyHidden>{describe(display)}</HubVisuallyHidden>
    </>
  );
}
