// "Search for a person or role" (#52): the picker every place that names members uses (a private
// channel's readers, a channel's Add access, the ownership transfer). With an empty query it
// offers Everyone (where it applies) and the roles; typing filters the roles and asks the backend
// for the members whose name matches, 25 at a time (`scopedSearchSpaceMembers`), with "Show more"
// for the next page. Nothing iterates the Space's members here, so a 5,000-member Space costs
// what a 5-member one does. A combobox over an inline list (the list stays in the dialog's flow,
// so nothing is clipped on a phone): arrows move, Enter picks, Escape closes.

import { Tags, Users, X } from "lucide-react";
import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent } from "react";

import type { ScopedChannelGrantee } from "../../bridge/scopedValidation";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import { scopedSearchSpaceMembers, type ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { isImeKey } from "../../shared/ui/composite/sendMorphModel";
import { useLayer } from "../../shared/ui/overlay/layerStack";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { foldForMatch } from "../../shared/ui/primitive/HubCombobox";

import { scopedGranteeKey } from "./scopedChannelAccessModel";
import { scopedAuthor } from "./scopedTimelineAdapter";
import { useScopedNaming } from "./useScopedNaming";

/** Members per search page. */
const SEARCH_PAGE = 25;
/** The most members one query holds (Show more stops there; a narrower query finds the rest). */
const MAX_RESULTS = 200;
/** Typing settles this long before the search goes out. */
const SEARCH_DELAY_MS = 200;

export interface PickedGrantee {
  grantee: ScopedChannelGrantee;
  /** The name the picker showed: what a chip or the dialog says of it. */
  label: string;
}

interface Option extends PickedGrantee {
  key: string;
  member: ScopedSpaceMember | null;
}

export function ScopedGranteePicker({
  spaceId,
  roles,
  everyone = false,
  membersOnly = false,
  exclude,
  disabled = false,
  invalid = false,
  label,
  onPick,
}: {
  spaceId: string;
  roles: readonly ScopedRoleSummary[];
  /** Offer "Everyone" first. */
  everyone?: boolean;
  /** People only, no roles (the ownership transfer). */
  membersOnly?: boolean;
  /** Grantee keys (`scopedGranteeKey`) not to offer, and a member test (the owner, Admins, the reader). */
  exclude?: { keys?: ReadonlySet<string>; member?(member: ScopedSpaceMember): boolean };
  disabled?: boolean;
  invalid?: boolean;
  /** The field's accessible name; the placeholder says the same. */
  label?: string;
  onPick(picked: PickedGrantee): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const listId = useId();
  const root = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const [query, setQuery] = useState("");
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(0);
  useLayer(open, {
    kind: "combobox", element: () => root.current,
    onDismiss: () => setOpen(false), opener: input.current,
  });
  const [found, setFound] = useState<{ query: string; members: ScopedSpaceMember[]; next: string | null; loading: boolean; failed: boolean }>(
    { query: "", members: [], next: null, loading: false, failed: false });
  const generation = useRef(0);
  const naming = useScopedNaming(null, found.members);
  const trimmed = query.trim();

  // Members: one search per settled query, the next page on Show more; a later query wins.
  useEffect(() => {
    generation.current += 1;
    const own = generation.current;
    if (trimmed === "") { setFound({ query: "", members: [], next: null, loading: false, failed: false }); return; }
    setFound((current) => ({ ...current, loading: true, failed: false }));
    const timer = window.setTimeout(() => {
      scopedSearchSpaceMembers(spaceId, trimmed, null, SEARCH_PAGE).then(
        (page) => { if (generation.current === own) setFound({ query: trimmed, members: page.members, next: page.next, loading: false, failed: false }); },
        () => { if (generation.current === own) setFound({ query: trimmed, members: [], next: null, loading: false, failed: true }); },
      );
    }, SEARCH_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [spaceId, trimmed]);

  function more() {
    if (found.next === null || found.loading) return;
    const own = generation.current;
    setFound((current) => ({ ...current, loading: true }));
    scopedSearchSpaceMembers(spaceId, found.query, found.next, SEARCH_PAGE).then(
      (page) => { if (generation.current === own) setFound((current) => ({ ...current, members: [...current.members, ...page.members].slice(0, MAX_RESULTS), next: current.members.length + page.members.length >= MAX_RESULTS ? null : page.next, loading: false })); },
      () => { if (generation.current === own) setFound((current) => ({ ...current, loading: false, failed: true })); },
    );
  }

  const options = useMemo<Option[]>(() => {
    const needle = foldForMatch(trimmed).folded;
    const keys = exclude?.keys;
    const list: Option[] = [];
    if (everyone && !membersOnly && needle === "" && keys?.has("everyone") !== true) {
      list.push({ key: "everyone", grantee: { kind: "everyone" }, label: text.granteeEveryone, member: null });
    }
    if (!membersOnly) {
      for (const role of roles) {
        const grantee: ScopedChannelGrantee = { kind: "role", roleId: role.roleId };
        const key = scopedGranteeKey(grantee);
        if (keys?.has(key) === true) continue;
        if (needle !== "" && !foldForMatch(role.name).folded.includes(needle)) continue;
        list.push({ key, grantee, label: role.name, member: null });
      }
    }
    if (needle !== "" && found.query === trimmed) {
      for (const member of found.members) {
        const grantee: ScopedChannelGrantee = { kind: "member", accountId: member.accountId, membershipOperationId: member.membershipOperationId };
        const key = scopedGranteeKey(grantee);
        if (keys?.has(key) === true || exclude?.member?.(member) === true) continue;
        list.push({ key, grantee, label: scopedAuthor(member.accountId, naming).name, member });
      }
    }
    return list;
  }, [everyone, exclude, found, membersOnly, naming, roles, text.granteeEveryone, trimmed]);

  const shownActive = Math.min(active, Math.max(options.length - 1, 0));
  function pick(option: Option) {
    onPick({ grantee: option.grantee, label: option.label });
    setQuery("");
    setActive(0);
    setOpen(false);
  }
  function keyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (isImeKey(event.nativeEvent)) return;
    if (event.key === "ArrowDown") { event.preventDefault(); setOpen(true); setActive((shownActive + 1) % Math.max(options.length, 1)); }
    else if (event.key === "ArrowUp") { event.preventDefault(); setOpen(true); setActive((shownActive - 1 + options.length) % Math.max(options.length, 1)); }
    else if (event.key === "Enter") {
      if (!open || options.length === 0) return;
      event.preventDefault();
      const option = options[shownActive];
      if (option !== undefined) pick(option);
    } else if (event.key === "Escape" && open) { event.preventDefault(); event.stopPropagation(); setOpen(false); }
    else if (event.key === "Tab") setOpen(false);
  }

  const placeholder = membersOnly ? text.searchPersonPlaceholder : text.searchPersonOrRolePlaceholder;
  const searching = trimmed !== "" && (found.loading || found.query !== trimmed);
  const status = searching ? text.searchingMembers
    : found.failed ? text.searchMembersFailed
      : options.length === 0 ? (trimmed === "" ? text.searchPersonHint : text.searchNoMatch) : null;

  return (
    <div ref={root} data-scope="grantee-picker" data-part="root" data-open={open ? "" : undefined}
      className="hub-has-scope hub-scope-grantee-picker hub-has-part hub-part-root">
      <input ref={input} type="search" role="combobox" aria-expanded={open}
        aria-controls={listId} aria-autocomplete="list"
        aria-label={label ?? placeholder} aria-invalid={invalid || undefined} placeholder={placeholder}
        aria-activedescendant={open && options.length > 0 ? `${listId}-${shownActive}` : undefined}
        value={query} disabled={disabled} autoComplete="off" spellCheck={false}
        data-invalid={invalid ? "" : undefined}
        // The look's own combobox field, so the input wears each look's field style.
        data-scope="combobox" data-part="input" className="hub-has-scope hub-scope-combobox hub-has-part hub-part-input"
        onFocus={() => setOpen(true)}
        // A tap on an option blurs the field first on a phone, and a non-focusable option reports no
        // related target: closing there unmounted the option before its click landed (m31). Close
        // only when focus really moved to another control; an outside press goes to the layer.
        onBlur={(event) => {
          const next = event.relatedTarget as Node | null;
          if (next !== null && !event.currentTarget.parentElement?.contains(next)) setOpen(false);
        }}
        onChange={(event) => { setQuery(event.target.value); setActive(0); setOpen(true); }}
        onKeyDown={keyDown} />
      {open && (
        <div data-scope="grantee-picker" data-part="panel" className="hub-has-scope hub-scope-grantee-picker hub-has-part hub-part-panel">
          <ul id={listId} role="listbox" aria-label={label ?? placeholder}
            data-scope="grantee-picker" data-part="list" className="hub-has-scope hub-scope-grantee-picker hub-has-part hub-part-list">
            {options.map((option, index) => (
              <li key={option.key} id={`${listId}-${index}`} role="option" aria-selected={index === shownActive}
                data-scope="grantee-picker" data-part="option" data-kind={option.grantee.kind}
                className="hub-has-scope hub-scope-grantee-picker hub-has-part hub-part-option"
                onMouseDown={(event) => event.preventDefault()} onMouseEnter={() => setActive(index)} onClick={() => pick(option)}>
                {option.member !== null
                  ? <HubAvatar seed={option.member.accountId} name={option.label} size="sm" standalone={false} />
                  : <span data-scope="grantee-picker" data-part="icon" className="hub-has-scope hub-scope-grantee-picker hub-has-part hub-part-icon">
                    {option.grantee.kind === "everyone" ? <Users aria-hidden="true" size={16} /> : <Tags aria-hidden="true" size={16} />}
                  </span>}
                <span data-scope="grantee-picker" data-part="name" data-user-text="" dir="auto"
                  className="hub-has-scope hub-scope-grantee-picker hub-has-part hub-part-name">{option.label}</span>
                {option.grantee.kind === "role" && <span data-scope="grantee-picker" data-part="kind" data-type="caption"
                  className="hub-has-scope hub-scope-grantee-picker hub-has-part hub-part-kind">{messages.spaceAdmin.granteeKinds.role}</span>}
              </li>
            ))}
          </ul>
          {status !== null && <p role="status" data-type="caption" data-scope="grantee-picker" data-part="status"
            className="hub-has-scope hub-scope-grantee-picker hub-has-part hub-part-status">{status}</p>}
          {found.next !== null && found.query === trimmed && !searching && (
            <button type="button" data-scope="grantee-picker" data-part="more" className="hub-has-scope hub-scope-grantee-picker hub-has-part hub-part-more"
              onMouseDown={(event) => event.preventDefault()} onClick={more}>{text.searchShowMore}</button>
          )}
        </div>
      )}
    </div>
  );
}

/** The people and roles picked so far, each a chip with its remove button (#52). */
export function ScopedGranteeChips({ items, disabled = false, onRemove }: {
  items: readonly PickedGrantee[];
  disabled?: boolean;
  onRemove(grantee: ScopedChannelGrantee): void;
}) {
  const { messages } = useI18n();
  if (items.length === 0) return null;
  return (
    <ul data-scope="grantee-chips" data-part="list" className="hub-has-scope hub-scope-grantee-chips hub-has-part hub-part-list">
      {items.map((item) => (
        <li key={scopedGranteeKey(item.grantee)} data-scope="grantee-chips" data-part="chip" data-kind={item.grantee.kind}
          className="hub-has-scope hub-scope-grantee-chips hub-has-part hub-part-chip">
          {item.grantee.kind === "member"
            ? <HubAvatar seed={item.grantee.accountId} name={item.label} size="xs" standalone={false} />
            : <Tags aria-hidden="true" size={14} />}
          <span data-user-text="" dir="auto">{item.label}</span>
          <button type="button" disabled={disabled} aria-label={messages.scopedSpaces.removeGrantee(item.label)}
            data-scope="grantee-chips" data-part="remove" className="hub-has-scope hub-scope-grantee-chips hub-has-part hub-part-remove"
            onClick={() => onRemove(item.grantee)}>
            <X aria-hidden="true" size={14} />
          </button>
        </li>
      ))}
    </ul>
  );
}
