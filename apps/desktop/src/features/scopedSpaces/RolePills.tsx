import { useLayoutEffect, useRef, useState, type MouseEvent } from "react";

import type { MessageCatalog } from "../../i18n/types";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import type { MemberView } from "./memberSections";

/** One pill on a member's second line: their standing, the mirror mark, or a role. */
export interface RolePill {
  key: string;
  label: string;
  kind: "owner" | "admin" | "role";
  /** A role's name is the Space's own words, drawn as typed. */
  userText: boolean;
  /** What the pill means, in its tooltip (the mirror mark). */
  help?: string;
}

/** A member's pills, in order: Owner or Admin, the mirror mark, then their roles. */
export function memberRolePills(view: MemberView, text: MessageCatalog["scopedSpaces"]): RolePill[] {
  const pills: RolePill[] = [];
  if (view.isOwner) pills.push({ key: "owner", label: text.ownerBadge, kind: "owner", userText: false });
  else if (view.isAdmin) pills.push({ key: "admin", label: text.adminBadge, kind: "admin", userText: false });
  if (view.mirror === true) {
    pills.push({ key: "mirror", label: text.mirrorBadge, kind: "role", userText: false,
      help: text.mirrorBadgeHelp });
  }
  for (const role of view.roles) {
    pills.push({ key: role.roleId, label: role.name, kind: "role", userText: true });
  }
  return pills;
}

const PILL = "hub-has-scope hub-scope-space-members hub-has-part hub-part-role-chip";

/** Keep role order. A full line needs no counter, and +9 can be narrower than +10. */
export function fittingRoles(available: number, widths: readonly number[], counters: readonly number[], gap: number) {
  let used = 0;
  let fit = 0;
  for (const [index, width] of widths.entries()) {
    used += width + (index === 0 ? 0 : gap);
    if (used > available) break;
    const hidden = widths.length - index - 1;
    if (hidden === 0 || used + gap + counters[hidden - 1] <= available) fit = index + 1;
  }
  return fit;
}

function Pill({ pill }: { pill: RolePill }) {
  const node = <span data-scope="space-members" data-part="role-chip" data-role={pill.kind}
    data-user-text={pill.userText ? "" : undefined} className={PILL}>{pill.label}</span>;
  return pill.help === undefined ? node : <HubTooltip kind="description" content={pill.help}>{node}</HubTooltip>;
}

/**
 * A member's pills on one line (test 0.0.1 #145): as many as the line holds, then "+N", whose
 * tooltip (hover, focus, or a tap) and accessible name list the rest. A hidden probe measures every
 * pill and the "+N" once per change of the line's width, so the line never wraps or clips a pill.
 */
export function RolePills({ pills, moreLabel, tabIndex }: {
  pills: readonly RolePill[];
  /** The "+N" pill's accessible name, from the roles it stands for. */
  moreLabel(names: string): string;
  tabIndex: number;
}) {
  const root = useRef<HTMLSpanElement>(null);
  const probe = useRef<HTMLSpanElement>(null);
  const [fit, setFit] = useState(pills.length);
  useLayoutEffect(() => {
    const element = root.current;
    const measure = probe.current;
    if (element === null || measure === null) return undefined;
    const update = () => {
      // Layout pixels on both sides: the dock can be scaled while it opens.
      const widths = Array.from(measure.children, (child) => {
        const margin = Number.parseFloat(getComputedStyle(child).marginInlineStart) || 0;
        return (child as HTMLElement).offsetWidth + margin;
      });
      const gap = Number.parseFloat(getComputedStyle(element).columnGap) || 0;
      setFit(fittingRoles(element.clientWidth, widths.slice(0, pills.length), widths.slice(pills.length), gap));
    };
    update();
    const observer = new ResizeObserver(update);
    observer.observe(element);
    observer.observe(measure);
    return () => observer.disconnect();
  }, [pills]);
  const shown = pills.slice(0, Math.min(fit, pills.length));
  const rest = pills.slice(shown.length);
  const names = rest.map((pill) => pill.label).join(", ");
  return (
    <span ref={root} data-scope="space-members" data-part="role-chips"
      className="hub-has-scope hub-scope-space-members hub-has-part hub-part-role-chips">
      {shown.map((pill) => <Pill key={pill.key} pill={pill} />)}
      {rest.length > 0 && (
        <HubTooltip kind="description" content={names} revealOnPress>
          <span data-scope="space-members" data-part="role-more" data-role="role" role="img"
            tabIndex={tabIndex} aria-label={moreLabel(names)}
            onClick={(event: MouseEvent) => event.stopPropagation()}
            className={`${PILL} hub-part-role-more`}>
            +{rest.length}
          </span>
        </HubTooltip>
      )}
      <span ref={probe} data-scope="space-members" data-part="role-probe" aria-hidden="true" inert
        className="hub-has-scope hub-scope-space-members hub-has-part hub-part-role-probe">
        {pills.map((pill) => <span key={pill.key} data-role={pill.kind}
          data-user-text={pill.userText ? "" : undefined} className={PILL}>{pill.label}</span>)}
        {pills.slice(1).map((_, index) => (
          <span key={index} data-role="role" className={`${PILL} hub-part-role-more`}>+{index + 1}</span>
        ))}
      </span>
    </span>
  );
}
