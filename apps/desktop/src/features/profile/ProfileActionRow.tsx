// One action of a profile panel (a person's profile in the context column or the profile dialog):
// the same row for every action, so the list reads as one set of buttons. A left icon slot, a
// left-aligned label (never centred, wrapping to a second line rather than cutting mid-word), an
// optional state or chevron at the end, and the help (?) as its own trailing icon button. The row
// is a real button with the look's hover, focus and pressed states; only a destructive action
// takes the danger tone. `ProfileActionGroup` gives a few rows a small section label.

import { ChevronRight } from "lucide-react";
import type { MouseEvent, ReactNode } from "react";

const part = (name: string) =>
  `hub-has-scope hub-scope-profile-action hub-has-part hub-part-${name}`;

export function ProfileActionRow({
  icon,
  children,
  onClick,
  tip,
  state,
  chevron = false,
  tone,
  busy = false,
  disabled = false,
  ...rest
}: {
  icon: ReactNode;
  children: ReactNode;
  onClick(event: MouseEvent<HTMLButtonElement>): void;
  /** The (?) beside the row, outside the press target. */
  tip?: ReactNode;
  /** A short state at the end of the row ("Asked", "Added"). */
  state?: ReactNode;
  /** The row opens something: a chevron says so. */
  chevron?: boolean;
  tone?: "danger";
  busy?: boolean;
  disabled?: boolean;
} & Record<`data-${string}`, string | undefined>) {
  return (
    <div data-scope="profile-action" data-part="row" data-tone={tone} className={part("row")}>
      <button type="button" data-scope="profile-action" data-part="press" aria-busy={busy || undefined}
        disabled={disabled} onClick={onClick} className={part("press")} {...rest}
      >
        <span data-scope="profile-action" data-part="icon" aria-hidden="true" className={part("icon")}>{icon}</span>
        <span data-scope="profile-action" data-part="label" data-type="row-title" className={part("label")}>{children}</span>
        {state !== undefined && state !== null && (
          <span data-scope="profile-action" data-part="state" data-type="caption" className={part("state")}>{state}</span>
        )}
        {chevron && (
          <span data-scope="profile-action" data-part="chevron" aria-hidden="true" className={part("chevron")}>
            <ChevronRight focusable={false} />
          </span>
        )}
      </button>
      {tip !== undefined && <span data-scope="profile-action" data-part="tip" className={part("tip")}>{tip}</span>}
    </div>
  );
}

/** A few action rows under one small label, in place of loose dividers. */
export function ProfileActionGroup({ label, detail, children }: {
  label: string;
  detail?: string;
  children: ReactNode;
}) {
  return (
    <section data-scope="profile-action" data-part="group" aria-label={label} className={part("group")}>
      <h4 data-scope="profile-action" data-part="group-label" data-type="section-label" className={part("group-label")}>{label}</h4>
      {detail !== undefined && (
        <p data-scope="profile-action" data-part="group-detail" data-type="caption" className={part("group-detail")}>{detail}</p>
      )}
      <div data-scope="profile-action" data-part="rows" className={part("rows")}>{children}</div>
    </section>
  );
}
