// A bot's profile card in a Space (docs/design/bot-accounts.md, "Commands"): the commands it
// answers with their descriptions, a Run for each that opens the command's form (or runs a command
// with no options at once) in the channel on screen, and what its roles let it do in the Space, in
// the role editor's own words.

import { useMemo, useState } from "react";
import { useLocation } from "react-router";
import { useStore } from "zustand";

import { commandErrorCode } from "../../../bridge/commandErrors";
import { scopedSendBotCommand, type BotCommand } from "../../../bridge/scopedBotCommandsBridge";
import { SCOPED_PERMISSIONS, type ScopedPermission } from "../../../bridge/scopedValidation";
import { useI18n } from "../../../i18n/I18nProvider";
import { toast } from "../../../shared/ui/overlay/toast";
import { HubButton } from "../../../shared/ui/primitive/HubButton";
import { scopedMembersKey, scopedRolesKey } from "../scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "../scopedSpaceQueryStore";
import { scopedMemberNames, type ScopedAuthorNaming } from "../scopedTimelineAdapter";

import { BotCommandDialog } from "./BotCommandDialog";
import { runnable } from "./botCommandModel";
import { useBotCommands } from "./botCommandsStore";

/** The channel on screen in `spaceId`, from the route; `null` when none is. */
export function routeChannel(pathname: string, spaceId: string): string | null {
  const match = /^\/spaces\/([0-9a-f]{64})\/channels\/([0-9a-f]{64})/u.exec(pathname);
  return match !== null && match[1] === spaceId ? match[2]! : null;
}

/** What a member's roles let it do, in the Space's permission order; `all` for an admin or the owner. */
export function botPermissions(
  roleIds: readonly string[],
  roles: readonly { roleId: string; permissions: readonly ScopedPermission[] }[],
  standing: { isAdmin: boolean; isOwner: boolean },
): ScopedPermission[] | "all" {
  if (standing.isAdmin || standing.isOwner) return "all";
  const held = new Set(roles.filter((role) => roleIds.includes(role.roleId)).flatMap((role) => role.permissions));
  return SCOPED_PERMISSIONS.filter((permission) => held.has(permission));
}

const part = (name: string) => `hub-has-scope hub-scope-bot-card hub-has-part hub-part-${name}`;

export function BotProfileCommands({ accountId, spaceId, botAccountId, botName }: {
  /** The reader's account. */
  accountId: string;
  spaceId: string;
  botAccountId: string;
  botName: string;
}) {
  const { messages } = useI18n();
  const text = messages.botCommands;
  const spaceText = messages.scopedSpaces;
  const [entry] = useBotCommands(spaceId, [botAccountId]);
  const members = useStore(scopedSpaceQueryStore, (state) => state.entries[scopedMembersKey(spaceId)]);
  const rolesEntry = useStore(scopedSpaceQueryStore, (state) => state.entries[scopedRolesKey(spaceId)]);
  const memberList = members?.kind === "members" ? members.members : null;
  const roles = rolesEntry?.kind === "roles" ? rolesEntry.roles : null;
  const channelsEntry = useStore(scopedSpaceQueryStore, (state) =>
    Object.values(state.entries).find((one) => one.kind === "channels" && one.spaceId === spaceId));
  const channels = channelsEntry?.kind === "channels" ? channelsEntry.channels : [];
  const channelId = routeChannel(useLocation().pathname, spaceId);
  const [form, setForm] = useState<BotCommand | null>(null);
  const naming = useMemo<ScopedAuthorNaming>(() => ({
    localAccountId: accountId,
    localName: null,
    youLabel: spaceText.authorYou,
    contacts: [],
    memberNames: scopedMemberNames(memberList ?? []),
  }), [accountId, memberList, spaceText.authorYou]);
  const bot = memberList?.find((member) => member.accountId === botAccountId) ?? null;
  const permissions = bot === null ? null : botPermissions(bot.roleIds, roles ?? [], bot);

  const run = (command: BotCommand) => {
    if (channelId === null) return;
    if (command.options.length > 0) {
      setForm(command);
      return;
    }
    void scopedSendBotCommand({
      spaceId, channelId, thread: null, botAccountId, name: command.name, options: [], text: `/${command.name}`,
    }).catch((error: unknown) => {
      toast.show({ tone: "danger", title: spaceText.errorMessage(commandErrorCode(error)) });
    });
  };

  const commands = entry?.status === "ready" ? entry.commands : [];
  return (
    <section data-scope="bot-card" data-part="root" aria-label={text.cardTitle} className={part("root")}>
      <h4 data-scope="bot-card" data-part="title" data-type="section-label" className={part("title")}>{text.cardTitle}</h4>
      {entry === undefined || entry.status === "loading" ? (
        <p data-scope="bot-card" data-part="status" data-type="caption" role="status" className={part("status")}>{text.cardLoading}</p>
      ) : commands.length === 0 ? (
        <p data-scope="bot-card" data-part="status" data-type="caption" className={part("status")}>
          {entry.status === "ready" || entry.status === "none" ? text.cardEmpty : text.cardUnavailable}
        </p>
      ) : (
        <ul data-scope="bot-card" data-part="commands" className={part("commands")}>
          {commands.map((command) => (
            <li key={command.name} data-scope="bot-card" data-part="command" className={part("command")}>
              <span data-scope="bot-card" data-part="command-text" className={part("command-text")}>
                <span data-scope="bot-card" data-part="command-name" className={part("command-name")}>/{command.name}</span>
                <span data-scope="bot-card" data-part="command-description" data-type="caption" className={part("command-description")}>
                  {runnable(command) ? command.description : text.cannotRun}
                </span>
              </span>
              <HubButton size="sm" variant="secondary" aria-label={text.runCommand(command.name)}
                disabled={!runnable(command) || channelId === null} onClick={() => run(command)}>
                {text.run}
              </HubButton>
            </li>
          ))}
        </ul>
      )}
      <h4 data-scope="bot-card" data-part="title" data-type="section-label" className={part("title")}>{text.permissionsTitle}</h4>
      {permissions === "all" ? (
        <p data-scope="bot-card" data-part="status" data-type="caption" className={part("status")}>{text.permissionsAll}</p>
      ) : permissions === null || permissions.length === 0 ? (
        <p data-scope="bot-card" data-part="status" data-type="caption" className={part("status")}>{text.permissionsNone}</p>
      ) : (
        <ul data-scope="bot-card" data-part="permissions" className={part("permissions")}>
          {permissions.map((permission) => (
            <li key={permission} data-type="caption">{spaceText.permissionLabel(permission)}</li>
          ))}
        </ul>
      )}
      {form !== null && channelId !== null && (
        <BotCommandDialog
          open
          bot={{ accountId: botAccountId, name: botName }}
          command={form}
          target={{ spaceId, channelId, thread: null }}
          members={memberList}
          channels={channels}
          roles={roles}
          naming={naming}
          onClose={() => setForm(null)}
        />
      )}
    </section>
  );
}
