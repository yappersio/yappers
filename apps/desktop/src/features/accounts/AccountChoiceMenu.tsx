// A quiet account list inside a screen that has no Utility Layer of its own
// (#156): the lock screen and the startup error screen. It is an inline
// disclosure, not a portal, because the lock covers every layer root; rows are
// labels and avatars only, with no state dot and no message data.

import { useEffect, useId, useRef, useState } from "react";

import type { AccountSlotEntry } from "../../bridge/accountsBridge";
import type { MessageCatalog } from "../../i18n/types";
import { AccountAvatar } from "../../shared/ui/account/AccountAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { accountLabel } from "./accountActions";

type AccountText = MessageCatalog["accounts"];

export interface AccountChoiceMenuProps {
  label: string;
  entries: readonly AccountSlotEntry[];
  text: AccountText;
  onSelect(entry: AccountSlotEntry): void;
  /** Leave the open account out (`Use another account`). */
  onlyInactive?: boolean;
  variant?: "quiet" | "secondary";
  /** Opens over the trigger (the lock's own control sits at the screen's foot). */
  placement?: "above" | "below";
  /** Open at mount (the markup tests read the list without pressing the trigger). */
  defaultOpen?: boolean;
}

/** The quiet account chooser; nothing renders without a second account to pick. */
export function AccountChoiceMenu({
  label,
  entries,
  text,
  onSelect,
  onlyInactive = false,
  variant = "quiet",
  placement = "below",
  defaultOpen = false,
}: AccountChoiceMenuProps) {
  const [open, setOpen] = useState(defaultOpen);
  const root = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const id = useId();
  const rows = entries.filter((entry) => !onlyInactive || !entry.active);

  useEffect(() => {
    if (!open) return undefined;
    panel.current?.querySelector<HTMLElement>("[data-account-choice-row]")?.focus({ preventScroll: true });
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      setOpen(false);
      trigger.current?.focus({ preventScroll: true });
    };
    const onPointerDown = (event: PointerEvent) => {
      if (event.target instanceof Node && root.current?.contains(event.target) === true) return;
      setOpen(false);
    };
    document.addEventListener("keydown", onKeyDown);
    document.addEventListener("pointerdown", onPointerDown);
    return () => {
      document.removeEventListener("keydown", onKeyDown);
      document.removeEventListener("pointerdown", onPointerDown);
    };
  }, [open]);

  if (rows.length === 0) return null;
  return (
    <div ref={root} data-scope="accounts" data-part="choice" data-placement={placement}
      className="hub-has-scope hub-scope-accounts hub-has-part hub-part-choice"
    >
      <HubButton
        ref={trigger}
        variant={variant}
        size="sm"
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={open ? id : undefined}
        data-account-switch=""
        onClick={() => setOpen((value) => !value)}
      >
        {label}
      </HubButton>
      {open && (
        <div ref={panel} id={id} role="menu" aria-label={label}
          data-scope="accounts" data-part="choice-panel"
          className="hub-has-scope hub-scope-accounts hub-has-part hub-part-choice-panel"
        >
          {rows.map((entry) => {
            const name = accountLabel(entry, text);
            return (
              <button
                key={entry.slot}
                type="button"
                role="menuitemradio"
                aria-checked={entry.active}
                data-account-choice-row=""
                data-user-text={entry.label === "" && entry.displayName === null ? undefined : ""}
                translate={entry.label === "" && entry.displayName === null ? undefined : "no"}
                dir="auto"
                onClick={() => {
                  setOpen(false);
                  onSelect(entry);
                }}
                className="hub-scope-accounts hub-part-choice-row"
              >
                <AccountAvatar entry={entry} name={name} showState={false} />
                <span className="hub-scope-accounts hub-part-choice-label">{name}</span>
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}
