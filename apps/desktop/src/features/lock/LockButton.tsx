// The lock button beside Settings in the identity strip (test round 1, T30): shown only while an
// app password is set, so a device without one looks and works exactly as it always did. Ctrl+L
// does the same.

import { Lock } from "lucide-react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { usePasswordSet } from "./appLockStore";
import { lockByHand } from "./lockRuntime";

export function LockButtonView({ visible, onLock }: { visible: boolean; onLock(): void }) {
  const { messages } = useI18n();
  if (!visible) return null;
  return (
    <HubIconButton
      size="sm"
      label={messages.lock.lockNow}
      shortcut={{ keys: [messages.shell.keys.ctrl, "L"], ariaKeyShortcuts: "Control+L" }}
      icon={<Lock size={15} aria-hidden="true" />}
      onClick={onLock}
    />
  );
}

export function LockButton() {
  const passwordSet = usePasswordSet();
  return <LockButtonView visible={passwordSet} onLock={() => void lockByHand()} />;
}
