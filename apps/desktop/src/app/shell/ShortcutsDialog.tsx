// The keyboard shortcuts dialog (design-system 10.17, Ctrl+/): the shortcuts
// of 8.4 in two columns, grouped Navigation, Messages, Voice and General,
// each with its keys as Kbds in the catalog's key names. The push-to-talk
// row shows the key the user chose in Voice settings.

import { useSyncExternalStore } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { usePasswordSet } from "../../features/lock/appLockStore";
import { scopedVoiceBindingLabel } from "../../features/scopedSpaces/scopedVoiceKeyBinding";
import { useScopedVoiceStore } from "../../features/scopedSpaces/scopedVoiceStore";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubKbd } from "../../shared/ui/primitive/HubKbd";
import {
  isShortcutListed,
  SHORTCUT_GROUPS,
  SHORTCUT_IDS,
  SHORTCUT_TABLE,
  shortcutKeyNames,
  type ShortcutId,
} from "./shortcuts";

let open = false;
/** Where focus returns when the dialog's own opener is gone (the palette's opener, when opened from it). */
let returnTo: WeakRef<HTMLElement> | null = null;
const listeners = new Set<() => void>();

function setOpen(next: boolean) {
  if (open === next) return;
  open = next;
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/**
 * Opens the dialog (Ctrl+/, the palette's "Keyboard shortcuts"). `opener`
 * stands for what opened it when that is gone (the palette passes what
 * opened the palette): it takes focus first, so the dialog returns there.
 */
export function openShortcutsDialog(opener: HTMLElement | null = null): void {
  returnTo = opener === null ? null : new WeakRef(opener);
  if (opener !== null && opener.isConnected) opener.focus({ preventScroll: true });
  setOpen(true);
}

export function ShortcutsDialog() {
  const shown = useSyncExternalStore(subscribe, () => open, () => false);
  const { messages } = useI18n();
  const binding = useScopedVoiceStore((state) => state.shortcut.binding);
  const passwordSet = usePasswordSet();
  const text = messages.shell.shortcuts;
  const names = {
    ctrl: messages.shell.keys.ctrl,
    alt: messages.shell.keys.alt,
    shift: messages.shell.keys.shift,
    keys: messages.shell.keys.names,
  };

  function keysOf(id: ShortcutId): string[] {
    const entry = SHORTCUT_TABLE[id];
    if (entry.display === null) {
      // A key whose own character is hard to see on a key cap gets its name.
      const key = scopedVoiceBindingLabel(binding, messages.voice);
      const keyNames: Readonly<Record<string, string>> = names.keys;
      return [keyNames[key] ?? key];
    }
    const keys = shortcutKeyNames(entry.display[0], names);
    if (entry.range !== undefined) keys[keys.length - 1] = text.range(entry.range.from, entry.range.to);
    return keys;
  }

  return (
    <HubDialog
      open={shown}
      onClose={() => setOpen(false)}
      title={text.title}
      description={text.description}
      size="lg"
      closeLabel={messages.common.close}
      focusFallback={() => returnTo?.deref() ?? null}
      contentProps={{ "data-shell-dialog": "shortcuts" }}
    >
      <div data-scope="shortcuts" data-part="groups"
        className="hub-has-scope hub-scope-shortcuts hub-has-part hub-part-groups"
      >
        {SHORTCUT_GROUPS.map((group) => (
          <section key={group} data-scope="shortcuts" data-part="group" aria-labelledby={`shortcuts-${group}`}
            className="hub-has-scope hub-scope-shortcuts hub-has-part hub-part-group"
          >
            <h3 id={`shortcuts-${group}`} data-scope="shortcuts" data-part="group-title" data-type="section-label"
              className="hub-has-scope hub-scope-shortcuts hub-has-part hub-part-group-title"
            >
              {text.groups[group]}
            </h3>
            <dl data-scope="shortcuts" data-part="list"
              className="hub-has-scope hub-scope-shortcuts hub-has-part hub-part-list"
            >
              {SHORTCUT_IDS.filter(
                (id) => SHORTCUT_TABLE[id].group === group && isShortcutListed(id, passwordSet),
              ).map((id) => (
                <div key={id} data-scope="shortcuts" data-part="row"
                  className="hub-has-scope hub-scope-shortcuts hub-has-part hub-part-row"
                >
                  <dt data-type="body">{text.items[id]}</dt>
                  <dd>
                    <HubKbd keys={keysOf(id)} />
                  </dd>
                </div>
              ))}
            </dl>
          </section>
        ))}
      </div>
    </HubDialog>
  );
}
