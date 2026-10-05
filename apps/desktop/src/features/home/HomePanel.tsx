import type { ReactNode } from "react";

/**
 * One of Home's panels (THEME2): a titled card in the row under the hero --
 * your friend code, what needs you, your devices -- drawn in the look's card
 * dialect (`home-panel` parts, styles/skins/people-home.css). The panels of
 * one row share their height, so a quiet panel never reads as a hole.
 */
export function HomePanel({
  id,
  panel,
  icon,
  title,
  meta,
  headerInBody = false,
  busy = false,
  children,
}: {
  id: string;
  panel: "code" | "attention" | "devices";
  icon: ReactNode;
  title: string;
  /** A count or a link at the header's end. */
  meta?: ReactNode;
  /** Split sections own their headings together inside the body grid. */
  headerInBody?: boolean;
  /** A panel with things to show takes the whole first row (THEME2: Needs attention). */
  busy?: boolean;
  children: ReactNode;
}) {
  return (
    <section
      data-scope="home-panel"
      data-part="root"
      data-panel={panel}
      data-busy={busy ? "" : undefined}
      data-header-in-body={headerInBody ? "" : undefined}
      aria-labelledby={id}
      className="hub-has-scope hub-scope-home-panel hub-has-part hub-part-root"
    >
      {!headerInBody && <HomePanelHeader id={id} icon={icon} title={title} meta={meta} />}
      <div data-scope="home-panel" data-part="body"
        className="hub-empty-body hub-has-scope hub-scope-home-panel hub-has-part hub-part-body"
      >
        {children}
      </div>
    </section>
  );
}

export function HomePanelHeader({ id, icon, title, meta }: {
  id: string; icon: ReactNode; title: string; meta?: ReactNode;
}) {
  return <header data-scope="home-panel" data-part="header"
        className="hub-has-scope hub-scope-home-panel hub-has-part hub-part-header"
      >
        <span data-scope="home-panel" data-part="icon" aria-hidden="true"
          className="hub-has-scope hub-scope-home-panel hub-has-part hub-part-icon"
        >
          {icon}
        </span>
        <h2 id={id} data-scope="home-panel" data-part="title" data-type="section-label"
          className="hub-has-scope hub-scope-home-panel hub-has-part hub-part-title"
        >
          {title}
        </h2>
        {meta !== undefined && (
          <span data-scope="home-panel" data-part="meta"
            className="hub-has-scope hub-scope-home-panel hub-has-part hub-part-meta"
          >
            {meta}
          </span>
        )}
      </header>
  ;
}
