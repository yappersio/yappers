import { useEffect, useState } from "react";

import { commandErrorCode } from "../../bridge/commandErrors";
import { aiStopEverywhere } from "../../bridge/localBotMcpBridge";
import {
  localBotControl, localBotCreate, localBotDelete, localBotInstall, localBotList, localBotLogs,
  localBotOwnerApprove, localBotPairCode, localBotPendingOwners, localBotScriptPick,
  type LocalBot, type PendingOwner,
} from "../../bridge/localBotBridge";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { useI18n } from "../../i18n/I18nProvider";
import { writeClipboardText } from "../../shared/browser/writeClipboardText";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { LocalBotAiPanel } from "./LocalBotAiPanel";
import { localBotMcpMessages } from "./localBotMcpMessages";
import { SettingsGroup, SettingsLoading, SettingsRow } from "../settings/SettingsPage";

interface LocalProps {
  hasRooms: boolean;
  onJoin(name: string, account: string): void;
}

export function LocalBotsSection(props: LocalProps) {
  return isMobileRuntime() ? null : <DeviceBots {...props} />;
}

export function localBotState(status: LocalBot["status"]) {
  if (!status) return "unavailable";
  if (!status.script) return "missing";
  if (status.running) return "running";
  return status.shouldRun ? "failed" : "stopped";
}

type Panel = { kind: "setup" } | { kind: "ai" } | { kind: "logs"; lines: string[] }
  | { kind: "owners"; pending: PendingOwner[]; code: string | null };

function DeviceBots({ hasRooms, onJoin }: LocalProps) {
  const { messages, locale } = useI18n();
  const text = messages.bots.local;
  const confirm = useConfirm();
  const [bots, setBots] = useState<LocalBot[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [name, setName] = useState("");
  const [selected, setSelected] = useState<string | null>(null);
  const [source, setSource] = useState("");
  const [panel, setPanel] = useState<Panel>({ kind: "setup" });
  const current = bots?.find((bot) => bot.name === selected);
  const duplicate = bots?.some((bot) => bot.name === name);
  const valid = /^[a-z0-9_-]{1,32}$/.test(name) && !duplicate;

  async function refresh() {
    const list = await localBotList();
    setBots(list);
    setError(null);
  }

  async function run(action: () => Promise<void>) {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      await action();
    } catch (failure) {
      setError(commandErrorMessage(locale, commandErrorCode(failure)));
    } finally {
      setBusy(false);
    }
  }

  useEffect(() => {
    void run(refresh);
    // Device bots are independent of the active account.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const code = panel.kind === "owners" ? panel.code : null;
  useEffect(() => {
    if (!code) return;
    const timer = window.setTimeout(() => {
      setPanel((view) => view.kind === "owners" ? { ...view, code: null } : view);
    }, 600_000);
    return () => window.clearTimeout(timer);
  }, [code]);

  function manage(bot: string | null) {
    setSelected(bot);
    setSource("");
    setPanel({ kind: "setup" });
    setError(null);
  }

  async function create() {
    if (!valid) return;
    await localBotCreate(name);
    setName("");
    manage(name);
    await refresh();
  }

  async function control(bot: string, kind: "start" | "stop" | "restart") {
    await localBotControl(bot, { kind });
    await refresh();
  }

  async function remove(bot: string) {
    const result = await confirm({
      title: text.deleteTitle(bot),
      description: text.deleteBody,
      confirmLabel: text.remove,
      tone: "danger",
      action: async () => {
        try {
          await localBotDelete(bot);
          return { ok: true };
        } catch (failure) {
          return { ok: false, message: commandErrorMessage(locale, commandErrorCode(failure)) };
        }
      },
    });
    if (result.status === "confirmed") {
      manage(null);
      setBots((list) => list?.filter((item) => item.name !== bot) ?? null);
    }
  }

  async function showLogs(bot: string) {
    setPanel({ kind: "logs", lines: await localBotLogs(bot) });
  }

  async function showOwners(bot: string) {
    setPanel({ kind: "owners", pending: await localBotPendingOwners(bot), code: null });
  }

  async function stopEverywhere() {
    const result = await confirm({
      title: messages.bots.ai.stopAllTitle,
      description: messages.bots.ai.stopAllBody,
      confirmLabel: messages.bots.ai.stopAll,
      tone: "danger",
      action: async () => {
        try {
          const { failed } = await aiStopEverywhere();
          if (failed.some(({ code }) => code === "inventory")) {
            return { ok: false, message: localBotMcpMessages[locale].inventoryFailed };
          }
          if (failed.length > 0) {
            return { ok: false, message: localBotMcpMessages[locale].stopFailed(failed.map(({ bot }) => bot).join(", ")) };
          }
          return { ok: true };
        } catch (failure) {
          return { ok: false, message: commandErrorMessage(locale, commandErrorCode(failure)) };
        }
      },
    });
    if (result.status === "confirmed") toast.show({ tone: "positive", title: messages.bots.ai.stopAllDone });
  }

  const feedback = error && <HubCallout tone="danger">{error}</HubCallout>;
  return (
    <SettingsGroup title={text.title} description={text.description}>
      <SettingsRow label={text.name} htmlFor="local-bot-name"
        description={duplicate ? text.duplicate : text.rule} wide>
        <div className="my-bots-pair">
          <HubTextField id="local-bot-name" value={name} disabled={busy} maxLength={32}
            aria-invalid={!!name && !valid}
            onChange={(event) => setName(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && !event.nativeEvent.isComposing && bots && valid) {
                event.preventDefault();
                void run(create);
              }
            }} />
          <HubButton type="button" variant="primary" disabled={busy || !bots || !valid}
            onClick={() => void run(create)}>{text.create}</HubButton>
        </div>
      </SettingsRow>
      {!current && feedback}
      {!bots && !error && <SettingsLoading label={text.title} />}
      {bots?.map(({ name: bot, status }) => (
        <SettingsRow key={bot} label={<span className="my-bots-name">{bot}</span>}
          description={text[localBotState(status)]} wide>
          <div className="my-bots-actions">
            {status?.script && (
              <HubButton type="button" variant="secondary" size="sm" disabled={busy}
                onClick={() => void run(() => control(bot, status.running ? "stop" : "start"))}>
                {status.running ? text.stop : text.start}
              </HubButton>
            )}
            {status?.running && (
              <HubButton type="button" variant="ghost" size="sm" disabled={busy}
                onClick={() => void run(() => control(bot, "restart"))}>{text.restart}</HubButton>
            )}
            {status && (
              <HubButton type="button" variant="ghost" size="sm" disabled={busy || !hasRooms}
                onClick={() => onJoin(bot, status.account)}>{messages.bots.mine.addToRoom}</HubButton>
            )}
            <HubButton type="button" variant="secondary" size="sm" disabled={busy}
              onClick={() => manage(bot)}>{text.manage}</HubButton>
          </div>
        </SettingsRow>
      ))}
      {!hasRooms && !!bots?.length && <p data-type="caption">{messages.bots.mine.noRooms}</p>}
      {(bots || error) && (
        <div className="my-bots-actions">
          <HubButton type="button" variant="ghost" size="sm" disabled={busy}
            onClick={() => void run(refresh)}>{text.refresh}</HubButton>
          <HubButton type="button" variant="danger" size="sm" disabled={busy}
            onClick={() => void run(stopEverywhere)}>{messages.bots.ai.stopAll}</HubButton>
        </div>
      )}
      {current && (
        <HubDialog open title={current.name} closeLabel={messages.common.close}
          description={panel.kind === "setup" ? text[localBotState(current.status)] : text[panel.kind]}
          size="md" dismissLocked={busy} onClose={() => manage(null)} feedback={feedback}
          footer={panel.kind === "setup" ? (
            <HubButton type="button" variant="danger" disabled={busy}
              onClick={() => void run(() => remove(current.name))}>{text.remove}</HubButton>
          ) : (
            <>
              <HubButton type="button" variant="ghost" disabled={busy}
                onClick={() => manage(current.name)}>{messages.common.back}</HubButton>
              {panel.kind !== "ai" && (
                <HubButton type="button" variant="secondary" disabled={busy}
                  onClick={() => void run(() => panel.kind === "logs"
                    ? showLogs(current.name) : showOwners(current.name))}>{text.refresh}</HubButton>
              )}
            </>
          )}>
          <div className="my-bots-room">
            {panel.kind === "setup" && current.status && (
              <>
                <p data-type="caption">{text.description}</p>
                <HubButton type="button" variant="secondary" disabled={busy} onClick={() => void run(async () => {
                  if (await localBotScriptPick(current.name)) {
                    manage(null);
                    await refresh();
                  }
                })}>{text.pick}</HubButton>
                <label htmlFor="local-bot-source" data-type="caption">{text.source}</label>
                <div className="my-bots-pair">
                  <HubTextField id="local-bot-source" value={source} disabled={busy}
                    onChange={(event) => setSource(event.target.value)} />
                  <HubButton type="button" variant="secondary" disabled={busy || !source.trim()}
                    onClick={() => void run(async () => {
                      if (await localBotInstall(current.name, source.trim())) {
                        manage(null);
                        await refresh();
                      }
                    })}>{text.install}</HubButton>
                </div>
                <div className="my-bots-pair">
                  <HubButton type="button" variant="ghost" disabled={busy}
                    onClick={() => setPanel({ kind: "ai" })}>{text.ai}</HubButton>
                  <HubButton type="button" variant="ghost" disabled={busy}
                    onClick={() => void run(() => showLogs(current.name))}>{text.logs}</HubButton>
                  <HubButton type="button" variant="ghost" disabled={busy}
                    onClick={() => void run(() => showOwners(current.name))}>{text.owners}</HubButton>
                </div>
              </>
            )}
            {panel.kind === "ai" && <LocalBotAiPanel name={current.name} />}
            {panel.kind === "logs" && (panel.lines.length === 0
              ? <p data-type="body">{text.empty}</p>
              : <pre className="my-bots-output" data-user-text="" tabIndex={0}>{panel.lines.join("\n")}</pre>)}
            {panel.kind === "owners" && (
              <>
                {code ? (
                  <>
                    <p data-type="body">{text.instructions}</p>
                    <div className="my-bots-pair">
                      <HubTextField aria-label={messages.bots.mine.codeLabel} value={code} readOnly
                        onFocus={(event) => event.target.select()} />
                      <HubButton type="button" variant="secondary" disabled={busy}
                        onClick={() => void run(async () => {
                          await writeClipboardText(code);
                          toast.show({ tone: "positive", title: messages.bots.mine.done });
                        })}>{messages.common.textEditing.copy}</HubButton>
                    </div>
                  </>
                ) : (
                  <HubButton type="button" variant="secondary" disabled={busy}
                    onClick={() => void run(async () => {
                      const token = await localBotPairCode(current.name);
                      setPanel({ ...panel, code: token });
                    })}>{text.code}</HubButton>
                )}
                <p data-type="caption">{panel.pending.length ? text.compare : text.none}</p>
                {panel.pending.map((owner) => (
                  <div key={owner.account} className="my-bots-room">
                    <code className="my-bots-output">{owner.account}</code>
                    <div className="my-bots-pair">
                      <strong dir="ltr">{owner.words}</strong>
                      <HubButton type="button" variant="primary" disabled={busy}
                        onClick={() => void run(async () => {
                          if (await localBotOwnerApprove(current.name, owner.account)) {
                            await showOwners(current.name);
                          }
                        })}>{text.approve}</HubButton>
                    </div>
                  </div>
                ))}
              </>
            )}
          </div>
        </HubDialog>
      )}
    </SettingsGroup>
  );
}
