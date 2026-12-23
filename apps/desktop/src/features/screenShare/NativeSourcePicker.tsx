// Change source for a Windows native share (decision 2026-11-21): the app's own picker as a dialog
// of its own. The share controller asks with `pickNativeSource`, which opens the dialog and
// resolves with the chosen source's id, or `null` when it is closed. One pick at a time: a new
// ask closes the open one as `null`, and the share's end closes it too (`closeNativeSourcePicker`),
// so no list outlives its share. The Go Live modal shows the same list inline instead.

import { useCallback, useSyncExternalStore } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubFormDialog } from "../../shared/ui/overlay/HubFormDialog";

import { NativeSourceList } from "./NativeSourceList";

interface Pick {
  surface: "monitor" | "window";
  chosen: string | null;
  resolve(id: string | null): void;
}

let current: Pick | null = null;
const listeners = new Set<() => void>();

function notify(): void {
  for (const listener of [...listeners]) listener();
}

function settle(id: string | null): void {
  const pick = current;
  current = null;
  notify();
  pick?.resolve(id);
}

/** Opens the picker for `surface`; resolves with the chosen id, or `null` when closed. */
export function pickNativeSource(surface: "monitor" | "window"): Promise<string | null> {
  settle(null);
  return new Promise((resolve) => {
    current = { surface, chosen: null, resolve };
    notify();
  });
}

/** Closes an open pick as `null`: the share it was for ended. */
export function closeNativeSourcePicker(): void {
  settle(null);
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => void listeners.delete(listener);
}

/** The open pick's state, a fresh object per change. */
function snapshot(): Pick | null {
  return current;
}

/** The dialog of the open pick, if any; mounted once in the shell. */
export function NativeSourcePickerHost() {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const pick = useSyncExternalStore(subscribe, snapshot, snapshot);
  const choose = useCallback((id: string | null) => {
    if (current === null || current.chosen === id) return;
    current = { ...current, chosen: id };
    notify();
  }, []);
  if (pick === null) return null;
  return (
    <HubFormDialog
      open
      size="lg"
      title={text.changeSource}
      description={text.changeSourceLabel}
      submitLabel={text.shareThis}
      submitDisabled={pick.chosen === null}
      onClose={() => settle(null)}
      onSubmit={() => {
        settle(pick.chosen);
        return { ok: true };
      }}
      contentProps={{ "data-dialog": "native-source-picker" }}
    >
      <NativeSourceList surface={pick.surface} active value={pick.chosen} onChange={choose} />
    </HubFormDialog>
  );
}
