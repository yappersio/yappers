import { useState } from "react";

import { setGroupSettings, updateGroupInfo, type GroupInfo } from "../../bridge/groupsBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { HubTextArea } from "../../shared/ui/primitive/HubTextArea";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { SpaceSoundsDialog } from "../soundboard/SpaceSoundsSection";
import { refreshGroups } from "./groupData";
import { GroupPhoto, GroupPhotoEditor } from "./GroupPhoto";
import { useGroupsCopy } from "./groupsCopy";

const bytes = (text: string) => new TextEncoder().encode(text).length;

/**
 * "Group settings" (test 0.0.1 #74), compact: the photo and the name on top, the description,
 * then the group's rules as switch rows, and for an admin the group's sounds (Space settings >
 * Sounds, in a dialog). Save shows only once something changed, and saves it all.
 */
export function GroupSettingsDialog({ accountId, info, admin, isCurrent, onClose }: {
  accountId: string;
  info: GroupInfo;
  admin: boolean;
  isCurrent(): boolean;
  onClose(): void;
}) {
  const copy = useGroupsCopy();
  const { messages } = useI18n();
  const [sounds, setSounds] = useState(false);
  const [name, setName] = useState(info.name), [description, setDescription] = useState(info.description ?? "");
  const saved = { invites: info.everyoneInvites, edits: info.everyoneEdits, approval: info.requiresApproval,
    history: info.history === "full" };
  const [flags, setFlags] = useState(saved);
  const [busy, setBusy] = useState(false), [error, setError] = useState<string | null>(null);
  const nameChanged = info.canEditInfo && name.trim() !== info.name;
  const descriptionChanged = info.canEditInfo && description.trim() !== (info.description ?? "");
  const flagsChanged = admin && (Object.keys(saved) as (keyof typeof saved)[])
    .some(key => flags[key] !== saved[key]);
  // An empty name unnames the group: it goes by its members' names.
  const valid = bytes(name.trim()) <= 128 && bytes(description.trim()) <= 1024;
  async function save() {
    setBusy(true); setError(null);
    try {
      if (nameChanged || descriptionChanged) {
        await updateGroupInfo(info.groupId, nameChanged ? name.trim() : null,
          descriptionChanged ? description.trim() : null);
      }
      if (flagsChanged) {
        await setGroupSettings(info.groupId, flags.invites, flags.edits, flags.approval, flags.history);
      }
      if (!isCurrent()) return;
      refreshGroups();
      onClose();
    } catch { if (isCurrent()) setError(copy.failed); }
    finally { if (isCurrent()) setBusy(false); }
  }
  const flag = (key: keyof typeof flags) => (value: boolean) => setFlags(held => ({ ...held, [key]: value }));
  const changed = nameChanged || descriptionChanged || flagsChanged;
  return <HubDialog open onClose={onClose} title={copy.settings} closeLabel={copy.close} size="md"
    dismissLocked={busy} contentProps={{ "data-mobile-page": "" }}
    feedback={error ? <p role="alert">{error}</p> : null}
    footer={changed ? <HubButton variant="primary" disabled={busy || !valid}
      state={busy ? "busy" : "idle"} onClick={() => void save()}>{copy.save}</HubButton> : undefined}>
    <div className="group-settings">
      {info.canEditInfo && <>
        <div className="group-settings-identity">
          <GroupPhoto info={info} size="xl" />
          <GroupPhotoEditor accountId={accountId} info={info} />
        </div>
        <HubField label={copy.name}>
          <HubTextField value={name} maxLength={128} placeholder={copy.namePlaceholder} onChange={event => setName(event.target.value)} />
        </HubField>
        <HubField label={copy.description}>
          <HubTextArea value={description} maxLength={1024} rowsMin={2}
            onChange={event => setDescription(event.target.value)} />
        </HubField>
      </>}
      {admin && <div className="group-settings-rules">
        <HubSwitch label={copy.everyoneInvites} checked={flags.invites} onCheckedChange={flag("invites")} />
        <HubSwitch label={copy.everyoneEdits} checked={flags.edits} onCheckedChange={flag("edits")} />
        <HubSwitch label={copy.approval} checked={flags.approval} onCheckedChange={flag("approval")}
          description={saved.approval && !flags.approval ? copy.approvalOff : undefined} />
        <HubSwitch label={copy.fullHistory} checked={flags.history} onCheckedChange={flag("history")}
          description={flags.history ? undefined : copy.fromJoin} />
      </div>}
      {admin && <div data-scope="space-settings" data-part="setting"
        className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting">
        <span data-scope="space-settings" data-part="setting-text"
          className="hub-has-scope hub-scope-space-settings hub-has-part hub-part-setting-text">
          <b>{messages.spaceAdmin.sectionTitles.sounds}</b>
        </span>
        <HubButton type="button" variant="secondary" size="sm" disabled={busy} onClick={() => setSounds(true)}>
          {messages.voice.soundboard.manage}
        </HubButton>
      </div>}
    </div>
    {admin && <SpaceSoundsDialog spaceId={info.groupId} open={sounds} onClose={() => setSounds(false)} />}
  </HubDialog>;
}
