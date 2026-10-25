import { useEffect, useState } from "react";
import { shortcutKeyNames } from "../../app/shell/shortcuts";
import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubShortcutRecorder } from "../../shared/ui/primitive/HubShortcutRecorder";
import { useScopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";
import { bindingConflict, bindingFromEvent, WORKSPACE_COMMAND_LABELS, WORKSPACE_COMMANDS, type WorkspaceCommand } from "../workspaces/shortcuts/commands";
import { useWorkspaceShortcutState, workspaceShortcutStore } from "../workspaces/shortcuts/shortcutStore";
import { SettingsGroup, SettingsPage, SettingsRow } from "./SettingsPage";

const COPY = {
  en: { title: "Workspaces", keys: "Keyboard shortcuts", detail: "Choose the keys you use while a Workspace is open.", record: "Set shortcut", listening: "Press a key combination", clear: "Clear shortcut", reset: "Reset shortcuts", saved: "Shortcut saved", failed: "Couldn’t save shortcut", conflict: "That shortcut is already in use.", reserved: "Choose another key combination.", voice: "That shortcut is used for push-to-talk." },
  tr: { title: "Çalışma alanları", keys: "Klavye kısayolları", detail: "Çalışma alanında kullanacağın tuşları seç.", record: "Kısayol ata", listening: "Tuş birleşimine bas", clear: "Kısayolu kaldır", reset: "Kısayolları sıfırla", saved: "Kısayol kaydedildi", failed: "Kısayol kaydedilemedi", conflict: "Bu kısayol zaten kullanılıyor.", reserved: "Başka bir tuş birleşimi seç.", voice: "Bu kısayol bas konuş için kullanılıyor." },
} as const;

export function SettingsWorkspaceSection({ accountId }: { accountId: string }) {
  const { locale, messages } = useI18n(), text = COPY[locale];
  const state = useWorkspaceShortcutState(), voice = useScopedVoiceStore(value => value.shortcut.binding);
  const [rejection, setRejection] = useState<{ command: WorkspaceCommand; text: string } | null>(null);
  useEffect(() => workspaceShortcutStore.hydrate(accountId), [accountId]);
  const names = { ctrl: messages.shell.keys.ctrl, alt: messages.shell.keys.alt, shift: messages.shell.keys.shift, keys: messages.shell.keys.names };
  const report = (ok: boolean) => toast.show({ title: ok ? text.saved : text.failed, tone: ok ? "positive" : "danger", owner: "workspace-shortcuts" });
  return <SettingsPage titleId="workspace-settings-title" title={text.title}>
    <SettingsGroup title={text.keys} description={text.detail} footer={<HubButton variant="quiet" onClick={() => { setRejection(null); report(workspaceShortcutStore.resetDefaults()); }}>{text.reset}</HubButton>}>
      {WORKSPACE_COMMANDS.map(command => {
        const current = state.bindings[command];
        const conflict = current && bindingConflict(command, current, state.bindings, voice);
        const warning = rejection?.command === command ? rejection.text : conflict?.kind === "voice" ? text.voice : conflict ? text.conflict : undefined;
        return <SettingsRow key={command} label={WORKSPACE_COMMAND_LABELS[locale][command]}>
        <HubShortcutRecorder value={state.bindings[command] ? shortcutKeyNames(state.bindings[command]!, names) : null}
          disabled={!state.hydrated || state.accountId !== accountId} recordLabel={text.record} listeningLabel={text.listening} clearLabel={text.clear}
          status={warning ? "unavailable" : "idle"} statusLabel={warning}
          onCapture={event => {
            const binding = bindingFromEvent(event);
            if (!binding) { setRejection({ command, text: text.reserved }); return false; }
            const result = workspaceShortcutStore.setBinding(command, binding, voice);
            if (result.conflict) { setRejection({ command, text: result.conflict.kind === "voice" ? text.voice : result.conflict.kind === "reserved" ? text.reserved : text.conflict }); return false; }
            setRejection(null); report(result.ok); return true;
          }}
          onClear={() => { setRejection(null); report(workspaceShortcutStore.setBinding(command, null, voice).ok); }} />
      </SettingsRow>; })}
    </SettingsGroup>
  </SettingsPage>;
}
