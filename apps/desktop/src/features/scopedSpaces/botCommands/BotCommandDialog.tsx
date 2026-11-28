// A bot command's option form (docs/design/bot-accounts.md, "Commands"): one field per typed
// option -- a member, channel or role picker, a choice list, a yes/no choice, or text checked as an
// integer or a number -- required options marked and checked before anything is sent. The
// composer's slash menu and the bot's profile card open the same form. Sending runs the command
// in the channel as one structured message with its readable `/name …` text.

import { useMemo, useState } from "react";

import { commandErrorCode } from "../../../bridge/commandErrors";
import type { BotCommand, BotCommandOption } from "../../../bridge/scopedBotCommandsBridge";
import { scopedSendBotCommand } from "../../../bridge/scopedBotCommandsBridge";
import type { ScopedRoleSummary } from "../../../bridge/scopedRolesBridge";
import type { ScopedChannelSummary, ScopedSpaceMember } from "../../../bridge/scopedSpacesBridge";
import { useI18n } from "../../../i18n/I18nProvider";
import { HubDialog } from "../../../shared/ui/overlay/HubDialog";
import { HubSelect } from "../../../shared/ui/overlay/HubSelect";
import { HubButton } from "../../../shared/ui/primitive/HubButton";
import { HubField } from "../../../shared/ui/primitive/HubField";
import { HubTextField } from "../../../shared/ui/primitive/HubTextField";
import { scopedAuthor, type ScopedAuthorNaming } from "../scopedTimelineAdapter";

import { fallbackText, formProblems, runInputs, type OptionProblem, type OptionValues } from "./botCommandModel";

export interface BotCommandTarget {
  spaceId: string;
  channelId: string;
  thread: string | null;
}

export interface BotCommandDialogProps {
  open: boolean;
  bot: { accountId: string; name: string };
  command: BotCommand;
  target: BotCommandTarget;
  members: readonly ScopedSpaceMember[] | null;
  channels: readonly ScopedChannelSummary[];
  roles: readonly ScopedRoleSummary[] | null;
  naming: ScopedAuthorNaming;
  onClose(): void;
  /** The command ran: the dialog closes. */
  onSent?(): void;
}

/** The name the readable text shows a picked member, channel or role by. */
function shownValue(
  option: BotCommandOption,
  value: string,
  props: Pick<BotCommandDialogProps, "channels" | "roles" | "naming">,
): string {
  switch (option.kind) {
    case "user":
      return `@${scopedAuthor(value, props.naming).name}`;
    case "channel":
      return `#${props.channels.find((channel) => channel.channelId === value)?.name ?? value.slice(0, 12)}`;
    case "role":
      return `@${props.roles?.find((role) => role.roleId === value)?.name ?? value.slice(0, 12)}`;
    default:
      return option.choices.find((choice) => choice.value === value)?.name ?? value;
  }
}

export function BotCommandDialog(props: BotCommandDialogProps) {
  const { open, bot, command, target, members, channels, roles, naming, onClose, onSent } = props;
  const { messages } = useI18n();
  const text = messages.botCommands;
  const [values, setValues] = useState<OptionValues>({});
  const [checked, setChecked] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const problems = useMemo(() => formProblems(command, values), [command, values]);
  const problemText = (problem: OptionProblem): string => text.problem[problem];

  const memberOptions = useMemo(
    () => (members ?? []).map((member) => ({ value: member.accountId, label: scopedAuthor(member.accountId, naming).name })),
    [members, naming],
  );
  const channelOptions = useMemo(
    () => channels.map((channel) => ({ value: channel.channelId, label: `#${channel.name}` })),
    [channels],
  );
  const roleOptions = useMemo(
    () => (roles ?? []).map((role) => ({ value: role.roleId, label: role.name })),
    [roles],
  );

  const set = (name: string, value: string) => setValues((current) => ({ ...current, [name]: value }));

  const send = async () => {
    setChecked(true);
    if (Object.keys(problems).length > 0) return;
    setBusy(true);
    setFailure(null);
    try {
      await scopedSendBotCommand({
        spaceId: target.spaceId,
        channelId: target.channelId,
        thread: target.thread,
        botAccountId: bot.accountId,
        name: command.name,
        options: runInputs(command, values),
        text: fallbackText(command, values, (option, value) => shownValue(option, value, props)),
      });
      setValues({});
      setChecked(false);
      onSent?.();
      onClose();
    } catch (error) {
      setFailure(messages.scopedSpaces.errorMessage(commandErrorCode(error)));
    } finally {
      setBusy(false);
    }
  };

  const field = (option: BotCommandOption) => {
    const value = values[option.name] ?? "";
    const error = checked && problems[option.name] !== undefined ? problemText(problems[option.name]!) : null;
    const select = (options: readonly { value: string; label: string }[]) => (
      <HubSelect label={option.name} labelVisibility="hidden" value={value === "" ? null : value}
        onValueChange={(next) => set(option.name, next)} options={options} placeholder={text.pick}
        invalid={error !== null} width="match" />
    );
    let control;
    if (option.choices.length > 0) {
      control = select(option.choices.map((choice) => ({ value: choice.value, label: choice.name })));
    } else {
      switch (option.kind) {
        case "boolean":
          control = select([{ value: "true", label: text.yes }, { value: "false", label: text.no }]);
          break;
        case "user":
          control = select(memberOptions);
          break;
        case "channel":
          control = select(channelOptions);
          break;
        case "role":
          control = select(roleOptions);
          break;
        default:
          control = (
            <HubTextField value={value} onChange={(event) => set(option.name, event.currentTarget.value)}
              inputMode={option.kind === "integer" ? "numeric" : option.kind === "number" ? "decimal" : "text"}
              spellCheck={option.kind === "string"} />
          );
      }
    }
    return (
      <HubField key={option.name} label={option.name} description={option.description} error={error}
        required={option.required} optionalLabel={text.optional}>
        {control}
      </HubField>
    );
  };

  return (
    <HubDialog
      open={open}
      onClose={onClose}
      size="sm"
      title={`/${command.name}`}
      description={command.description}
      closeLabel={messages.common.close}
      dismissLocked={busy}
      busy={busy}
      feedback={failure === null ? undefined : <span role="alert">{failure}</span>}
      footer={
        <>
          <HubButton variant="ghost" onClick={onClose} disabled={busy}>{messages.common.cancel}</HubButton>
          <HubButton variant="primary" onClick={() => void send()} state={busy ? "busy" : "idle"}>{text.run}</HubButton>
        </>
      }
    >
      <form
        data-scope="bot-command" data-part="form"
        className="hub-has-scope hub-scope-bot-command hub-has-part hub-part-form"
        onSubmit={(event) => {
          event.preventDefault();
          void send();
        }}
      >
        <p data-scope="bot-command" data-part="for" data-type="caption"
          className="hub-has-scope hub-scope-bot-command hub-has-part hub-part-for">
          {text.forBot(bot.name)}
        </p>
        {command.options.map(field)}
      </form>
    </HubDialog>
  );
}
