import { anatomyProps } from "../anatomy";
import type { HTMLAttributes, ReactNode } from "react";

import { useDecor, type EmptyArtKind } from "../../theme/decorSlots";

export type HubEmptyStateSize = "inline" | "panel" | "page";

export interface HubEmptyStateProps extends HTMLAttributes<HTMLDivElement> {
  /** Legacy: a manual icon, used when `kind` is not given. */
  icon?: ReactNode;
  /** The pack's `EmptyArt` for this kind (design-system 6.32, 11.8); supersedes `icon` when given. */
  kind?: EmptyArtKind;
  size?: HubEmptyStateSize;
  title?: string;
  description?: string;
  /** Action buttons, shown after the description. */
  actions?: ReactNode;
  /** Legacy slot, rendered after `actions`. */
  children?: ReactNode;
}

/**
 * design-system 6.32: fills the reserved geometry of the region it
 * replaces. Peer-to-peer honesty: "not synced yet" is never shown through
 * this component as plain emptiness -- callers use the dedicated
 * "history-pending" kind (design-system 11.8), not `no-messages-dm` with a
 * misleading title.
 */
export function HubEmptyState({
  icon,
  kind,
  size = "inline",
  title,
  description,
  actions,
  children,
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
      {kind !== undefined ? (
        <span className="hub-empty-icon hub-has-scope hub-scope-empty-state hub-has-part hub-part-art" data-scope="empty-state" data-part="art" aria-hidden="true">
          <EmptyArt kind={kind} size={size} />
        </span>
      ) : (
        icon !== undefined && (
          <span className="hub-empty-icon hub-has-scope hub-scope-empty-state hub-has-part hub-part-art" data-scope="empty-state" data-part="art" aria-hidden="true">
            {icon}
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
      {children}
    </div>
  );
}
