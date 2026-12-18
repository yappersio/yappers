import { useMemo, useState, type ReactNode } from "react";

import {
  localBotMcpFolderPick, MCP_GRANT_KEYS, type McpGrantKey, type McpScope, type McpStatus,
  type McpOwnerPolicy, type McpSwitches,
} from "../../bridge/localBotMcpBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubRadioGroup } from "../../shared/ui/primitive/HubRadioGroup";
import { HubSelect } from "../../shared/ui/overlay/HubSelect";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { ScopeEditor } from "./ScopeEditor";
import { directoryFor, targetKey, withScope, type ScopePerson } from "./scopeModel";
import { useBotDirectory } from "./useBotDirectory";
import { useChipLabel } from "./useChipLabel";
import { localBotMcpMessages } from "./localBotMcpMessages";

const FRESH_POLICY: McpOwnerPolicy = {
  read: { include: [], exclude: [] },
  reply: { include: [], exclude: [] },
  historyDays: 7,
  replyAskFirst: true,
  myYapps: false,
};

/** "What this bot may do": one row per permission with its scope, and the settings beside them. */
export function PermissionsSection({ name, status, friends, busy, run, save, refresh }: {
  name: string;
  status: McpStatus;
  friends: ScopePerson[];
  busy: boolean;
  run(action: () => Promise<void>): Promise<void>;
  save(change: Partial<McpSwitches>): Promise<void>;
  refresh(): Promise<void>;
}) {
  const { messages, locale } = useI18n();
  const text = messages.bots.ai;
  const { settings } = status;
  const [replacing, setReplacing] = useState(false);
  const unreadable = status.ownerPolicy === null;
  const showPersonal = status.account && (!unreadable || replacing);
  const ownerPolicy = status.ownerPolicy ?? FRESH_POLICY;
  // Bot permissions name the bot's own Spaces and friends; the person's own DMs name theirs.
  const bot = useBotDirectory(name);
  const owner = useMemo(() => directoryFor("owner_read", bot, friends), [bot, friends]);
  const botLabel = useChipLabel(bot);
  const ownerLabel = useChipLabel(owner);
  const [editing, setEditing] = useState<McpGrantKey | null>(null);

  function saveOwner(change: Partial<McpOwnerPolicy>) {
    if (!status.account || !showPersonal) return Promise.resolve();
    return save({ ownerUpdate: {
      account: status.account,
      tokenCreatedAtMs: status.tokenCreatedAtMs,
      ...(unreadable && { replaceUnreadable: true }),
      policy: { ...ownerPolicy, ...change },
    } });
  }

  function history(days: number | null, change: (days: number | null) => Promise<void>) {
    return (
      <HubSelect label={text.history} value={days === null ? "none" : String(days)}
        disabled={busy} width="match" placeholder={text.history}
        options={[
          { value: "7", label: text.days7 },
          { value: "30", label: text.days30 },
          { value: "none", label: text.noLimit },
        ]}
        onValueChange={(value) => void run(() => change(value === "none" ? null : Number(value)))} />
    );
  }

  function scopeFor(grant: McpGrantKey): McpScope {
    if (grant === "owner_read") return ownerPolicy.read;
    if (grant === "owner_reply") return ownerPolicy.reply;
    return settings.grants[grant];
  }

  function asking(
    legend: string, askFirst: boolean, direct: string,
    change: (ask: boolean) => Promise<void>,
  ): ReactNode {
    return (
      <HubRadioGroup legend={legend} disabled={busy} value={askFirst ? "ask" : "send"}
        options={[{ value: "ask", label: text.askFirst }, { value: "send", label: direct }]}
        onValueChange={(value) => void run(() => change(value === "ask"))} />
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
                  if (await localBotMcpFolderPick(name)) await refresh();
                })}>{text.addFolder}</HubButton>
            </div>
          </>
        );
      case "create_yapp":
        return asking(text.createYappLegend, settings.create_yapp_ask_first, text.postDirect,
          (createYappAskFirst) => save({ createYappAskFirst }));
      case "owner_read":
        return ownerPolicy.read.include.length > 0
          ? history(ownerPolicy.historyDays, (historyDays) => saveOwner({ historyDays })) : null;
      case "owner_reply":
        return ownerPolicy.reply.include.length > 0
          ? asking(text.askFirstLegend, ownerPolicy.replyAskFirst, text.sendDirect,
            (replyAskFirst) => saveOwner({ replyAskFirst })) : null;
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
      {status.account && unreadable && (
        <>
          <HubCallout tone="danger">{localBotMcpMessages[locale].unreadable}</HubCallout>
          <div className="my-bots-actions">
            <HubButton type="button" variant="secondary" size="sm" disabled={busy}
              onClick={() => setReplacing(!replacing)}>
              {replacing ? messages.common.cancel : localBotMcpMessages[locale].fresh}
            </HubButton>
          </div>
        </>
      )}
      {MCP_GRANT_KEYS.filter((grant) =>
        showPersonal || (grant !== "owner_read" && grant !== "owner_reply")).map((grant) => (
        <div key={grant} className="my-bots-room">
          <strong data-type="row-title">{text.grants[grant].label}</strong>
          <p data-type="caption">{grant === "yapps" ? localBotMcpMessages[locale].postYapps : text.grants[grant].hint}</p>
          {chips(grant, scopeFor(grant))}
          <div className="my-bots-actions">
            <HubButton type="button" variant="secondary" size="sm" disabled={busy}
              onClick={() => setEditing(grant)}>{text.edit}</HubButton>
          </div>
          {extras(grant)}
        </div>
      ))}
      {showPersonal && (
        <HubSwitch checked={ownerPolicy.myYapps} disabled={busy}
          label={messages.webxdc.pickerMine} description={localBotMcpMessages[locale].libraryAccess}
          onCheckedChange={(myYapps) => void run(() => saveOwner({ myYapps }))} />
      )}
      <HubSwitch checked={settings.approval_destructive} disabled={busy}
        label={text.destructive} description={text.destructiveHint}
        onCheckedChange={(approvalDestructive) => void run(() => save({ approvalDestructive }))} />
      {history(settings.history_days, (historyDays) => save({ historyDays }))}
      {editing && (
        <ScopeEditor grant={editing} title={text.grants[editing].label} busy={busy}
          scope={scopeFor(editing)} directory={directoryFor(editing, bot, friends)}
          onClose={() => setEditing(null)}
          onSave={(scope) => void run(async () => {
            if (editing === "owner_read") await saveOwner({ read: scope });
            else if (editing === "owner_reply") await saveOwner({ reply: scope });
            else await save({ grants: withScope(status, editing, scope) });
            setEditing(null);
          })} />
      )}
    </>
  );
}
