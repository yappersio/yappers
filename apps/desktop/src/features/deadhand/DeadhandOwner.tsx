// The owner of the deadhand (test round 1, T44), above the shell gate like the app lock's: it follows
// the backend's deadhand status into the store, holds the panic shortcut system-wide for as long as
// the status names one -- so a press reaches Hub while the app sits in the tray, and before the shell
// has mounted, or while the app is locked -- and closes the panic prompt when the trigger goes off
// under it. It renders nothing; the prompt itself is drawn by the lock layer.

import { useEffect } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { shortcutKeys } from "./deadhandModel";
import { panicOpener, panicRegistrar, setDeadhandCopy, startDeadhand } from "./deadhandRuntime";
import { useDeadhandStore } from "./deadhandStore";
import { usePanicOpen } from "./panicStore";

export function DeadhandOwner() {
  const { messages } = useI18n();
  const text = messages.deadhand;
  const shortcut = useDeadhandStore((state) =>
    state.status !== null && state.status.available ? state.status.panicShortcut : null,
  );
  const registration = useDeadhandStore((state) => state.shortcut);
  const promptOpen = usePanicOpen();

  useEffect(() => setDeadhandCopy(text), [text]);
  useEffect(() => startDeadhand(), []);

  // Whichever shortcut the status names is the one Hub holds; none when the trigger is off, or when
  // the app password that guards it went away.
  useEffect(() => {
    panicRegistrar.sync(shortcut);
  }, [shortcut]);
  useEffect(() => () => panicRegistrar.sync(null), []);

  // The trigger went off under an open prompt (another window turned it off, or the app password was
  // removed): nothing is asked any more, and the window goes back where it was.
  useEffect(() => {
    if (!promptOpen || shortcut !== null) return;
    panicOpener.close();
    toast.show({ tone: "info", title: text.panic.turnedOff });
  }, [promptOpen, shortcut, text]);

  // A key the system would not give is said once, so a shortcut that does nothing is never silent.
  useEffect(() => {
    if (registration !== "unavailable" || shortcut === null) return;
    const keys = shortcutKeys(shortcut, messages.voice).join(" + ");
    toast.show({
      tone: "warning",
      title: text.panic.shortcutFailed(keys),
      dedupeKey: "panic-shortcut-unavailable",
    });
  }, [registration, shortcut, text, messages.voice]);

  return null;
}
