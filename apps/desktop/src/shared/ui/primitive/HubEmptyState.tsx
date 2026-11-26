import { anatomyProps } from "../anatomy";
import type { HTMLAttributes, ReactNode } from "react";

import { useDecor, type EmptyArtKind } from "../../theme/decorSlots";

export type HubEmptyStateSize = "inline" | "panel" | "page";

export interface HubEmptyStateProps extends HTMLAttributes<HTMLDivElement> {
  /** The pack's `EmptyArt` for this kind (design-system 6.32, 11.8). */
  kind?: EmptyArtKind;
  /** The surface's own art (a QR, an app icon); shown instead of `kind` when given. */
  art?: ReactNode;
  size?: HubEmptyStateSize;
  title?: string;
  description?: string;
  /** Action buttons, shown after the description. */
  actions?: ReactNode;
  /** Content below the actions (a code field, a form). */
  body?: ReactNode;
}

/**
 * design-system 6.32: fills the reserved geometry of the region it
 * replaces. Peer-to-peer honesty: "not synced yet" is never shown through
 * this component as plain emptiness -- callers use the dedicated
 * "history-pending" kind (design-system 11.8), not `no-messages-dm` with a
 * misleading title.
 */
export function HubEmptyState({
  kind,
  art,
  size = "inline",
  title,
  description,
  actions,
  body,
  className,
  ...props
}: HubEmptyStateProps) {
  const EmptyArt = useDecor("EmptyArt");
  return (
    <div
      {...anatomyProps("div", {
"className": ["hub-empty-state", className].filter(Boolean).join(" "),
"data-scope": "empty-state",
"data-part": "root",
"data-size": size,
...(props)
})}
    >
      {art !== undefined ? (
        <span className="hub-empty-icon hub-has-scope hub-scope-empty-state hub-has-part hub-part-art" data-scope="empty-state" data-part="art" aria-hidden="true">
          {art}
        </span>
      ) : (
        kind !== undefined && (
          <span className="hub-empty-icon hub-has-scope hub-scope-empty-state hub-has-part hub-part-art" data-scope="empty-state" data-part="art" aria-hidden="true">
            <EmptyArt kind={kind} size={size} />
          </span>
        )
      )}
      {title !== undefined && (
        <strong data-scope="empty-state" data-part="title" data-type="panel-title" className="hub-has-scope hub-scope-empty-state hub-has-part hub-part-title">
          {title}
        </strong>
      )}
      {description !== undefined && <p data-scope="empty-state" data-part="description" data-type="body" className="hub-has-scope hub-scope-empty-state hub-has-part hub-part-description">
        {description}
      </p>}
      {actions !== undefined && (
        <div data-scope="empty-state" data-part="actions" className="hub-has-scope hub-scope-empty-state hub-has-part hub-part-actions">
          {actions}
        </div>
      )}
      {body}
    </div>
  );
}
