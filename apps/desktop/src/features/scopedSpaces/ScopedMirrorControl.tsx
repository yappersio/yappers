import { useEffect } from "react";
import { listenForMirrorRevoked } from "../../bridge/scopedMirrorBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { toast } from "../../shared/ui/overlay/toast";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import type { HubMenuCheckboxItem } from "../../shared/ui/primitive/menuModel";
import { mirrorSpaces, useMirrorSpaces } from "./mirrorSpacesStore";

const asking = new Set<string>();
export function useMirrorControls(accountId?: string) {
  const state = useMirrorSpaces(), { messages } = useI18n(), confirm = useConfirm();
  const text = messages.scopedSpaces;
  return (spaceId: string) => {
    const expectedAccount = accountId ?? state.binding?.accountId;
    const checked = state.requested?.spaceId === spaceId ? state.requested.enabled : state.spaces.has(spaceId);
    const disabled = state.binding === null || state.requested !== null ||
      (expectedAccount !== undefined && state.binding.accountId !== expectedAccount);
    async function change(enabled: boolean) {
      if (disabled || !mirrorSpaces.current(spaceId, expectedAccount)) return;
      const action = async () => {
        const result = await mirrorSpaces.set(spaceId, enabled, expectedAccount);
        if (result === "saved" && enabled) mirrorSpaces.explain(spaceId);
        return result === "saved" ? { ok: true as const }
          : { ok: false as const, message: result === "not_permitted" ? text.mirrorNotPermitted : text.mirrorNotSaved };
      };
      if (enabled && !mirrorSpaces.explained(spaceId)) {
        const key = `${expectedAccount}:${spaceId}`;
        if (asking.has(key)) return;
        asking.add(key);
        try {
          await confirm({
            title: text.mirrorOnDevice,
            description: text.mirrorHelp,
            confirmLabel: text.mirrorEnable,
            target: { key: `mirror:${key}`, isCurrent: () => mirrorSpaces.current(spaceId, expectedAccount) },
            action,
          });
        } finally {
          asking.delete(key);
        }
      } else {
        const result = await action();
        if (!result.ok) toast.show({ tone: "danger", title: text.mirrorOnDevice, description: result.message });
      }
    }
    return { checked, disabled, busy: state.requested !== null, failed: state.failed, change };
  };
}
export function useMirrorControl(spaceId: string, accountId?: string) { return useMirrorControls(accountId)(spaceId); }
export function mirrorMenuEntry(control: ReturnType<typeof useMirrorControl>, label: string): HubMenuCheckboxItem {
  return { kind: "checkbox", id: "mirror-on-device", label, checked: control.checked, disabled: control.disabled,
    onCheckedChange: enabled => { void control.change(enabled); } };
}
export function ScopedMirrorControl({ spaceId }: { spaceId: string }) {
  const control = useMirrorControl(spaceId), { messages } = useI18n(), text = messages.scopedSpaces;
  return <>
    <HubSwitch label={text.mirrorOnDevice} description={text.mirrorHelp} checked={control.checked}
      disabled={control.disabled} busy={control.busy} onCheckedChange={enabled => { void control.change(enabled); }} />
    {control.failed && <p role="alert">{text.mirrorNotSaved}</p>}
  </>;
}
/**
 * Bridges `scoped-mirror-revoked` to the toast deck: the local member lost the standing to mirror a
 * Space, the backend turned its mirror off for good, and this says so once. Renders nothing.
 */
export function MirrorRevokedToast() {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  useEffect(() => {
    let disposed = false, unlisten: (() => void) | null = null;
    listenForMirrorRevoked(({ spaceId, accountId }) => {
      if (!mirrorSpaces.revoked(spaceId, accountId)) return;
      toast.show({ tone: "warning", title: text.mirrorRevoked, dedupeKey: `mirror-revoked:${spaceId}` });
    }).then(stop => { if (disposed) stop(); else unlisten = stop; }).catch(() => {});
    return () => { disposed = true; unlisten?.(); };
  }, [text.mirrorRevoked]);
  return null;
}
