import type { ReactNode } from "react";
import "./MobileSettingsPage.css";

/** Full mobile pages reuse the section's command owners, never its desktop panel layout. */
export function MobileSettingsPage({ titleId, title, description, info, actions, children }: {
  titleId: string; title: string; description?: ReactNode; info?: ReactNode; actions?: ReactNode; children: ReactNode;
}) {
  return <section className="mobile-settings-page settings-page" aria-labelledby={titleId}>
    <h2 id={titleId} className="hub-visually-hidden">{title}</h2>
    {(description || info) && <div className="mobile-settings-page-description">
      {description !== undefined && <span className="mobile-settings-page-description-text">{description}</span>}
      {info}
    </div>}
    <div className="mobile-settings-page-groups">{children}</div>
    {actions && <footer className="mobile-settings-page-actions">{actions}</footer>}
  </section>;
}

/**
 * Label (one line) and description left, the control right, as on the desktop; a `wide` control
 * (segmented, slider, field) always takes the full width under its label.
 */
export function MobileSettingsRow({ label, info, htmlFor, description, wide = false, children }: {
  label: ReactNode; info?: ReactNode; htmlFor?: string; description?: ReactNode; wide?: boolean; children: ReactNode;
}) {
  return <div className="mobile-settings-row" data-row-stacked={wide ? "" : undefined}>
    <div className="mobile-settings-row-label"><span className="mobile-settings-row-heading">{htmlFor ? <label htmlFor={htmlFor}>{label}</label> : <span>{label}</span>}{info}</span>
      {description && <p>{description}</p>}
    </div>
    <div className="mobile-settings-row-control">{children}</div>
  </div>;
}
