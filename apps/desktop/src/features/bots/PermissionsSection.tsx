import { useMemo, useState, type ReactNode } from "react";

import {
  localBotMcpFolderPick, MCP_GRANT_KEYS, type McpGrantKey, type McpScope, type McpStatus,
  type McpSwitches,
} from "../../bridge/localBotMcpBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubRadioGroup } from "../../shared/ui/primitive/HubRadioGroup";
import { HubSelect } from "../../shared/ui/overlay/HubSelect";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { ScopeEditor } from "./ScopeEditor";
import { directoryFor, targetKey, withScope, type ScopePerson } from "./scopeModel";
import { useBotDirectory } from "./useBotDirectory";
import { useChipLabel } from "./useChipLabel";

/** "What this bot may do": one row per permission with its scope, and the settings beside them. */
export function PermissionsSection({ name, status, friends, busy, run, save, onStatus }: {
  name: string;
  status: McpStatus;
  friends: ScopePerson[];
  busy: boolean;
  run(action: () => Promise<void>): Promise<void>;
  save(change: Partial<McpSwitches>): Promise<void>;
  onStatus(status: McpStatus): void;
}) {
  const text = useI18n().messages.bots.ai;
  const { settings } = status;
  // Bot permissions name the bot's own Spaces and friends; the person's own DMs name theirs.
  const bot = useBotDirectory(name);
  const owner = useMemo(() => directoryFor("owner_read", bot, friends), [bot, friends]);
  const botLabel = useChipLabel(bot);
  const ownerLabel = useChipLabel(owner);
  const [editing, setEditing] = useState<McpGrantKey | null>(null);
  const history = settings.history_days === null ? "none" : String(settings.history_days);

  function asking(
    legend: string, askFirst: boolean, direct: string,
    change: (ask: boolean) => Partial<McpSwitches>,
  ): ReactNode {
    return (
      <HubRadioGroup legend={legend} disabled={busy} value={askFirst ? "ask" : "send"}
        options={[{ value: "ask", label: text.askFirst }, { value: "send", label: direct }]}
        onValueChange={(value) => void run(() => save(change(value === "ask")))} />
    );
  }

  function extras(grant: McpGrantKey): ReactNode {
    switch (grant) {
      case "wake":
        return (
          <HubSwitch checked={settings.wake_mentions_only} disabled={busy}
            label={text.wakeMentions}
            onCheckedChange={(wakeMentionsOnly) => void run(() => save({ wakeMentionsOnly }))} />
        );
      case "send_file":
        return (
          <>
            {settings.file_folders.map((folder) => (
              <div key={folder} className="my-bots-pair">
                <code className="my-bots-output">{folder}</code>
                <HubButton type="button" variant="ghost" size="sm" disabled={busy}
                  onClick={() => void run(() => save({
                    fileFolders: settings.file_folders.filter((item) => item !== folder),
                  }))}>{text.removeFolder}</HubButton>
              </div>
            ))}
            <div className="my-bots-actions">
              <HubButton type="button" variant="secondary" size="sm" disabled={busy}
                onClick={() => void run(async () => {
                  const next = await localBotMcpFolderPick(name);
                  if (next) onStatus(next);
                })}>{text.addFolder}</HubButton>
            </div>
          </>
        );
      case "create_yapp":
        return asking(text.createYappLegend, settings.create_yapp_ask_first, text.postDirect,
          (createYappAskFirst) => ({ createYappAskFirst }));
      case "owner_reply":
        return asking(text.askFirstLegend, settings.owner_reply_ask_first, text.sendDirect,
          (ownerReplyAskFirst) => ({ ownerReplyAskFirst }));
      default: return null;
    }
  }

  function chips(grant: McpGrantKey, scope: McpScope): ReactNode {
    const label = grant === "owner_read" || grant === "owner_reply" ? ownerLabel : botLabel;
    if (scope.include.length === 0) return <p data-type="caption">{text.off}</p>;
    return (
      <ul className="my-bots-chips">
        {scope.include.map((target) => (
          <li key={targetKey(target)}><HubBadge kind="label" value={label(target)} /></li>
        ))}
        {scope.exclude.map((target) => (
          <li key={`x${targetKey(target)}`}>
            <HubBadge kind="label" tone="warning" value={text.exceptChip(label(target))} />
          </li>
        ))}
      </ul>
    );
  }

  return (
    <>
      <strong data-type="row-title">{text.permissions}</strong>
      {MCP_GRANT_KEYS.map((grant) => (
        <div key={grant} className="my-bots-room">
          <strong data-type="row-title">{text.grants[grant].label}</strong>
          <p data-type="caption">{text.grants[grant].hint}</p>
          {chips(grant, settings.grants[grant])}
          <div className="my-bots-actions">
            <HubButton type="button" variant="secondary" size="sm" disabled={busy}
              onClick={() => setEditing(grant)}>{text.edit}</HubButton>
          </div>
          {extras(grant)}
        </div>
      ))}
      <HubSwitch checked={settings.approval_destructive} disabled={busy}
        label={text.destructive} description={text.destructiveHint}
        onCheckedChange={(approvalDestructive) => void run(() => save({ approvalDestructive }))} />
      <HubSelect label={text.history} value={history} disabled={busy} width="match"
        placeholder={text.history}
        options={[
          { value: "7", label: text.days7 },
          { value: "30", label: text.days30 },
          { value: "none", label: text.noLimit },
        ]}
        onValueChange={(value) => void run(() => save({
          historyDays: value === "none" ? null : Number(value),
        }))} />
      {editing && (
        <ScopeEditor grant={editing} title={text.grants[editing].label} busy={busy}
          scope={settings.grants[editing]} directory={directoryFor(editing, bot, friends)}
          onClose={() => setEditing(null)}
          onSave={(scope) => void run(async () => {
            await save({ grants: withScope(status, editing, scope) });
            setEditing(null);
          })} />
      )}
    </>
  );
}
