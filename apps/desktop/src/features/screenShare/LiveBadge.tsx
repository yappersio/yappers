import { Eye } from "lucide-react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";

import type { LiveBadgeMode } from "./liveBadgeModel";

/**
 * The LIVE badge of a sharer (T13, SS5; `docs/design/screen-share.md`, "Watching"): in the channel
 * list's voice rows, the participant lists, the stage's tiles and the stream stage. What it does is
 * `mode` (`liveBadgeModel.ts`): a plain sign, or one click to watch -- a button named for the
 * person, saying "Watch" beside "Live" (in the small size only while it is hovered or focused,
 * where a row has no room for both) -- or the sign of a stream that is being reached or watched.
 * `size` "sm" is for rows, "md" for tiles and lists.
 */
export function LiveBadge({
  name,
  mode,
  size = "sm",
  label,
  onWatch,
}: {
  name: string;
  mode: LiveBadgeMode;
  size?: "sm" | "md";
  /** The sign's accessible name where "<name> is live" does not fit (this device's own share). */
  label?: string;
  onWatch?(): void;
}) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const parts = (
    <>
      <span data-scope="live-badge" data-part="dot" aria-hidden="true"
        className="hub-has-scope hub-scope-live-badge hub-has-part hub-part-dot"
      />
      <span data-scope="live-badge" data-part="label" aria-hidden="true"
        className="hub-has-scope hub-scope-live-badge hub-has-part hub-part-label"
      >
        {text.liveBadge}
      </span>
    </>
  );

  if (mode === "static") {
    return (
      <span
        data-scope="live-badge"
        data-part="root"
        data-mode="static"
        data-size={size}
        role="img"
        aria-label={label ?? text.liveBadgeLabel(name)}
        className="hub-has-scope hub-scope-live-badge hub-has-part hub-part-root"
      >
        {parts}
      </span>
    );
  }

  if (mode === "watching") {
    return (
      <span
        data-scope="live-badge"
        data-part="root"
        data-mode="watching"
        data-size={size}
        role="img"
        aria-label={text.watchingNow(name)}
        className="hub-has-scope hub-scope-live-badge hub-has-part hub-part-root"
      >
        {parts}
        <span data-scope="live-badge" data-part="eye" aria-hidden="true"
          className="hub-has-scope hub-scope-live-badge hub-has-part hub-part-eye"
        >
          <Eye size={size === "sm" ? 11 : 13} />
        </span>
      </span>
    );
  }

  return (
    <HubTooltip content={text.watchLabel(name)}>
      <button
        type="button"
        data-scope="live-badge"
        data-part="root"
        data-mode={mode}
        data-size={size}
        aria-label={text.watchLabel(name)}
        aria-busy={mode === "pending" || undefined}
        aria-disabled={mode === "pending" || undefined}
        onClick={(event) => {
          // A press on the badge is a Watch, not a press on the row it sits in.
          event.stopPropagation();
          if (mode === "watch") onWatch?.();
        }}
        className="hub-has-scope hub-scope-live-badge hub-has-part hub-part-root"
      >
        {parts}
        <span data-scope="live-badge" data-part="action" aria-hidden="true"
          className="hub-has-scope hub-scope-live-badge hub-has-part hub-part-action"
        >
          {text.watch}
        </span>
      </button>
    </HubTooltip>
  );
}
