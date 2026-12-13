import { Eye } from "lucide-react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";

import type { LiveBadgeMode } from "./liveBadgeModel";
import { streamHealth, type StreamHealthCause } from "./streamHealth";

/**
 * The LIVE badge of a sharer (T13, SS5; `docs/design/screen-share.md`, "Watching"): in the channel
 * list's voice rows, the participant lists, the stage's tiles and the stream stage. What it does is
 * `mode` (`liveBadgeModel.ts`): a plain sign, or one click to watch -- a button named for the
 * person, saying "Watch" beside "Live" (in the small size only while it is hovered or focused,
 * where a row has no room for both) -- or the sign of a stream that is being reached or watched.
 * `size` "sm" is for rows, "md" for tiles and lists. `healthCause` is how the stream is doing, as
 * the colour of the dot (`streamHealth.ts`): `null` is good, a cause is weak or bad and hovering
 * the dot says what is wrong; `undefined` is a badge that knows nothing of the stream.
 */
export function LiveBadge({
  name,
  mode,
  size = "sm",
  label,
  healthCause,
  compact = false,
  onWatch,
}: {
  name: string;
  mode: LiveBadgeMode;
  size?: "sm" | "md";
  /** The sign's accessible name where "<name> is live" does not fit (this device's own share). */
  label?: string;
  healthCause?: StreamHealthCause | null;
  /** A row's small dot only; the words live in the tooltip and accessible name (test 0.0.1 #204). */
  compact?: boolean;
  onWatch?(): void;
}) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const problem =
    healthCause === undefined || healthCause === null
      ? null
      : healthCause === "catching_up" || healthCause === "reconnecting"
        ? text.viewerNotice(healthCause)
        : text.shareNotice(healthCause);
  const liveName = label ?? text.liveBadgeLabel(name);
  const dot = (
    <span data-scope="live-badge" data-part="dot" aria-hidden="true"
      data-health={healthCause === undefined ? undefined : streamHealth(healthCause)}
      className="hub-has-scope hub-scope-live-badge hub-has-part hub-part-dot"
    />
  );
  const healthDot = healthCause === undefined ? dot : (
    <HubTooltip content={problem} disabled={problem === null} revealOnPress>
      {dot}
    </HubTooltip>
  );
  const parts = compact ? healthDot : (
    <>
      {healthDot}
      <span data-scope="live-badge" data-part="label" aria-hidden="true"
        className="hub-has-scope hub-scope-live-badge hub-has-part hub-part-label"
      >
        {label ?? text.liveBadge}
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
        data-compact={compact ? "" : undefined}
        data-type="badge"
        role="img"
        aria-label={problem === null ? liveName : `${liveName}. ${problem}`}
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
        data-compact={compact ? "" : undefined}
        data-type="badge"
        role="img"
        aria-label={problem === null ? text.watchingNow(name) : `${text.watchingNow(name)}. ${problem}`}
        className="hub-has-scope hub-scope-live-badge hub-has-part hub-part-root"
      >
        {parts}
        {!compact && (
          <span data-scope="live-badge" data-part="eye" aria-hidden="true"
            className="hub-has-scope hub-scope-live-badge hub-has-part hub-part-eye"
          >
            <Eye size={size === "sm" ? 11 : 13} />
          </span>
        )}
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
        data-compact={compact ? "" : undefined}
        data-type="badge"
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
        {!compact && (
          <span data-scope="live-badge" data-part="action" aria-hidden="true"
            className="hub-has-scope hub-scope-live-badge hub-has-part hub-part-action"
          >
            {text.watch}
          </span>
        )}
      </button>
    </HubTooltip>
  );
}
