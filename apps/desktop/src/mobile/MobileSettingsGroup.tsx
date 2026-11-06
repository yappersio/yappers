import type { ReactNode } from "react";

/** Mobile settings are grouped reading rows, without the desktop panel chrome. */
export function MobileSettingsGroup({ title, info, description, footer, className, children }: {
  title?: string; info?: ReactNode; description?: ReactNode; footer?: ReactNode; className?: string; children: ReactNode;
}) {
  return <section className={["mobile-settings-group", className].filter(Boolean).join(" ")} aria-label={title}>
    {title && <h3>{title}{info}</h3>}
    {description && <p className="mobile-settings-group-description">{description}</p>}
    <div className="mobile-settings-group-rows">{children}</div>
    {footer && <footer>{footer}</footer>}
  </section>;
}
