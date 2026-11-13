import { ChevronRight, Network } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";
import { useShellDrawer } from "../../app/shell/RegionSlots";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import {
  scopedSetSpaceRelayTrust, scopedSetSpaceRelays, scopedSpaceRelays, type ScopedSpaceRelayTrust,
} from "../../bridge/scopedRelayBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { useI18n } from "../../i18n/I18nProvider";
import { loadConnectionPrivacy, useConnectionPrivacy } from "../connectionPrivacy/connectionPrivacyStore";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubSkeleton, HubSkeletonGroup } from "../../shared/ui/primitive/HubSkeleton";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { spaceRelayTrustRow } from "./spaceRelayTrustModel";
import { HubInfoTip, HubTermTip } from "../../shared/ui/primitive/HubInfoTip";
import "./ScopedSpaceRelayControls.css";

/** The cover's relay key: the Space's pinned relays in the shared hover/tap card, never the settings modal. */
export function SpaceRelaysTip({ relays }: { relays: readonly string[] }) {
  const text = useI18n().messages.scopedSpaces.relays;
  return <HubInfoTip label={text.title} icon={<Network aria-hidden="true" />} placement="bottom-start"
    className="hub-scope-icon-button hub-part-root space-cover-relays">
    <ul className="space-cover-relays-list">
      {relays.map((relay, index) => <li key={`${relay}:${index}`}>
        <span dir="ltr" data-user-text="">{relay}</span>
      </li>)}
    </ul>
  </HubInfoTip>;
}

export function ScopedSpaceRelayControls({ spaceId, spaceName, canEdit, mobile = false }: {
  spaceId: string; spaceName: string; canEdit: boolean; mobile?: boolean;
}) {
  const text = useI18n().messages.scopedSpaces.relays;
  const [open, setOpen] = useState(false);
  return <>
    {mobile ? <button type="button" onClick={() => setOpen(true)} data-space-relays-open="">
      <Network size={22} aria-hidden="true" /><span>{text.title}</span><ChevronRight size={20} aria-hidden="true" />
    </button> : <div data-scope="space-settings" data-part="setting" className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting">
      <span data-scope="space-settings" data-part="setting-text" className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting-text">
        <b>{text.title}<HubTermTip term="spaceRelays" /></b>
      </span>
      <HubButton variant="secondary" size="sm" onClick={() => setOpen(true)} data-space-relays-open="">
        {canEdit ? text.change : text.view}
      </HubButton>
    </div>}
    <ScopedSpaceRelaysDialog spaceId={spaceId} spaceName={spaceName} canEdit={canEdit} open={open} onClose={() => setOpen(false)} />
  </>;
}

export function ScopedSpaceRelaysDialog({ spaceId, spaceName, canEdit, open, onClose }: {
  spaceId: string; spaceName: string; canEdit: boolean; open: boolean; onClose(): void;
}) {
  const { messages } = useI18n();
  const drawer = useShellDrawer();
  useEffect(() => {
    if (open && !isMobileRuntime() && drawer.open) drawer.setOpen(false);
  }, [open, drawer.open, drawer.setOpen]);
  const text = messages.scopedSpaces.relays;
  const confirm = useConfirm(), formId = useId();
  const [relays, setRelays] = useState<string[] | null>(null);
  const [draft, setDraft] = useState(["", "", ""]);
  const [busy, setBusy] = useState(false);
  // R7-4: how this device trusts the Space's relays in privacy mode, saved on each change.
  const [trust, setTrust] = useState<ScopedSpaceRelayTrust>("off");
  const [trusting, setTrusting] = useState(false);
  const privacy = useConnectionPrivacy().settings;
  const trustRow = spaceRelayTrustRow(relays, trust, privacy?.connectionPrivacy ?? null);
  const generation = useRef(0), editable = useRef(canEdit);
  editable.current = canEdit;
  function refused(error: unknown) {
    const code = commandErrorCode(error);
    toast.show({ tone: "danger", title: text.title,
      description: code === "scoped_invalid_input" ? text.invalid : messages.scopedSpaces.errorMessage(code),
      owner: "space-settings" });
  }
  const [reload, setReload] = useState(0);
  useEffect(() => {
    const current = ++generation.current;
    setRelays(null); setBusy(false); setTrusting(false);
    if (open) void loadConnectionPrivacy();
    if (open) void scopedSpaceRelays(spaceId).then((value) => {
      if (current !== generation.current) return;
      const saved = value.relays;
      setRelays(saved); setTrust(value.trust); setDraft([saved[0] ?? "", saved[1] ?? "", saved[2] ?? ""]);
    }, (error: unknown) => { if (current === generation.current) { refused(error); onClose(); } });
    return () => { generation.current += 1; };
  }, [spaceId, open, reload]);

  // Trust names the relays shown here: when the Space pins others by then, it is refused and
  // the dialog reads the new ones.
  async function changeTrust(next: boolean) {
    if (trusting || relays === null) return;
    const current = generation.current;
    setTrusting(true);
    try {
      const value = await scopedSetSpaceRelayTrust(spaceId, relays, next);
      if (current === generation.current) { setRelays(value.relays); setTrust(value.trust); }
    } catch (error) {
      if (current === generation.current) {
        toast.show({ tone: "danger", title: text.trust, description: text.trustFailed, owner: "space-settings" });
        if (commandErrorCode(error) === "scoped_action_changed") setReload((count) => count + 1);
      }
    } finally { if (current === generation.current) setTrusting(false); }
  }

  async function persist(value: string[]) {
    if (busy || !editable.current) return;
    const current = generation.current;
    setBusy(true);
    try {
      await scopedSetSpaceRelays(spaceId, value);
      if (current !== generation.current) return;
      setRelays(value); onClose();
      toast.show({ tone: "positive", title: text.saved, owner: "space-settings", dedupeKey: `space-relays:${spaceId}` });
    } catch (error) { if (current === generation.current) refused(error); }
    finally { if (current === generation.current) setBusy(false); }
  }
  async function clear() {
    const current = generation.current;
    const result = await confirm({
      title: text.clearTitle, description: text.clearDescription, confirmLabel: messages.common.clear, tone: "danger",
      details: <span data-user-text="" dir="auto">{spaceName}</span>,
      target: { key: `space-relays:${spaceId}`, isCurrent: () => current === generation.current && editable.current },
    });
    if (result.status === "confirmed" && current === generation.current) await persist([]);
  }
  const next = draft.filter((value) => value !== "");
  const changed = JSON.stringify(next) !== JSON.stringify(relays ?? []);
  return (
    <HubDialog open={open} onClose={onClose} title={text.title}
      description={text.priority} closeLabel={messages.common.close} size="sm" dismissLocked={busy}
      contentProps={{ "data-space-relays-dialog": "" }}
      footer={canEdit ? <>
        <HubButton variant="ghost" disabled={busy || !relays?.length} onClick={() => void clear()}>{messages.common.clear}</HubButton>
        <HubButton type="submit" form={formId} variant="primary" busy={busy} disabled={!changed || relays === null}>{messages.common.save}</HubButton>
      </> : <HubButton className="space-relay-close" onClick={onClose}>{messages.common.close}</HubButton>}
    >
      <form id={formId} className="space-relay-fields" noValidate onSubmit={(event) => {
        event.preventDefault();
        if (!changed || busy || !canEdit) return;
        void (next.length === 0 && relays?.length ? clear() : persist(next));
      }}>
        {!canEdit && relays?.length === 0 && <p>{text.none}</p>}
        {relays === null && <HubSkeletonGroup label={messages.common.loading}><HubSkeleton shape="control" /><HubSkeleton shape="control" /></HubSkeletonGroup>}
        {(relays === null ? [] : canEdit ? draft : relays).map((value, index) => <HubField key={index} label={text.server(index + 1)}>
          {canEdit ? <HubTextField value={value} placeholder="https://relay.example.org" maxLength={512}
            readOnly={!canEdit} disabled={busy} autoCapitalize="none" autoCorrect="off" spellCheck={false}
            data-user-text="" inputMode="url" onChange={(event) => {
              const value = event.target.value; setDraft((current) => current.map((old, i) => i === index ? value : old));
            }} /> : <output className="space-relay-value" data-user-text="" dir="ltr">{value}</output>}
        </HubField>)}
        {trustRow.visible && <HubSwitch label={text.trust} checked={trustRow.checked} busy={trusting}
          description={trustRow.note === "changed" ? text.trustChanged : trustRow.note === "hint" ? text.trustHint : undefined}
          onCheckedChange={(next) => { void changeTrust(next); }} />}
      </form>
    </HubDialog>
  );
}
