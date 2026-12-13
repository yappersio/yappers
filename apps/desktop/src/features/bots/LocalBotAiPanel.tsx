import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { commandErrorCode } from "../../bridge/commandErrors";
import {
  localBotMcpAudit, localBotMcpDecide, localBotMcpDisable, localBotMcpEnable,
  localBotMcpRotate, localBotMcpSet, localBotMcpStatus, parseAuditLine,
  type McpKey, type McpStatus, type McpSwitches,
} from "../../bridge/localBotMcpBridge";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { formatDateTime } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import { shortId } from "../../shared/format/shortId";
import { writeClipboardText } from "../../shared/browser/writeClipboardText";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { PermissionsSection } from "./PermissionsSection";
import { toSwitches, type ScopePerson } from "./scopeModel";

const POLL_MS = 5_000;
const AUDIT_LINES = 100;

/** The ready snippets shown with a new key: Claude Code, Claude Desktop (through mcp-remote), any HTTP client. */
export function snippets(name: string, key: McpKey & { url: string }) {
  const server = `yappers-${name}`;
  const auth = `Bearer ${key.token}`;
  const json = (value: unknown) => JSON.stringify(value, null, 2);
  return [
    ["claudeCode", `claude mcp add --transport http ${server} ${key.url} --header "Authorization: ${auth}"`],
    ["claudeDesktop", json({ mcpServers: { [server]: {
      command: "npx",
      args: ["-y", "mcp-remote", key.url, "--header", "Authorization:${AUTH}"],
      env: { AUTH: auth },
    } } })],
    ["anyClient", json({ mcpServers: { [server]: {
      type: "http", url: key.url, headers: { Authorization: auth },
    } } })],
  ] as const;
}

/**
 * "What this bot may do": connects an AI agent to one local bot over MCP and holds every switch
 * the owner controls. The key shown after connecting lives only in this panel's state.
 */
export function LocalBotAiPanel({ name }: { name: string }) {
  const { messages, locale, localeTag } = useI18n();
  const text = messages.bots.ai;
  const [status, setStatus] = useState<McpStatus | null>(null);
  const [audit, setAudit] = useState<string[]>([]);
  const [key, setKey] = useState<McpKey | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const working = useRef(false);
  const contacts = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.contacts : null);
  const friends = useMemo<ScopePerson[]>(() => (contacts ?? [])
    .filter((contact) => contact.state === "accepted")
    .map((contact) => ({
      account: contact.accountId,
      name: contact.profile?.displayName || shortId(contact.accountId),
    })), [contacts]);

  const load = useCallback(async () => {
    const [next, lines] = await Promise.all([
      localBotMcpStatus(name), localBotMcpAudit(name, AUDIT_LINES),
    ]);
    // A save started while this read ran has the newer answer.
    if (working.current) return;
    setStatus(next);
    setAudit(lines);
  }, [name]);

  async function run(action: () => Promise<void>) {
    if (working.current) return;
    working.current = true;
    setBusy(true);
    setError(null);
    try {
      await action();
    } catch (failure) {
      setError(commandErrorMessage(locale, commandErrorCode(failure)));
    } finally {
      working.current = false;
      setBusy(false);
    }
  }

  useEffect(() => {
    const read = () => void load().catch((failure) => {
      setError(commandErrorMessage(locale, commandErrorCode(failure)));
    });
    read();
    const timer = window.setInterval(read, POLL_MS);
    return () => window.clearInterval(timer);
  }, [load, locale]);

  async function copy(value: string) {
    await writeClipboardText(value);
    toast.show({ tone: "positive", title: messages.bots.mine.done });
  }

  async function refresh() {
    setStatus(await localBotMcpStatus(name));
  }

  async function decide(id: string, approve: boolean) {
    const result = await localBotMcpDecide(name, id, approve);
    if (result.state === "failed") setError(messages.bots.mine.error);
    await refresh();
  }

  async function save(change: Partial<McpSwitches>) {
    if (!status) return;
    setStatus(await localBotMcpSet(name, toSwitches(status, change)));
  }

  const feedback = error && <HubCallout tone="danger">{error}</HubCallout>;
  if (!status) return <div className="my-bots-room">{feedback}</div>;
  const snippetList = key?.url ? snippets(name, { ...key, url: key.url }) : [];
  const listener = key?.listener ?? status.listener;
  const url = key?.url ?? status.url;
  return (
    <div className="my-bots-room">
      {feedback}
      {!status.enabled && !key && (
        <>
          <p data-type="body">{text.privacy}</p>
          <HubButton type="button" variant="primary" disabled={busy}
            onClick={() => void run(async () => {
              setKey(await localBotMcpEnable(name));
              await refresh();
            })}>{text.connect}</HubButton>
        </>
      )}
      {(status.enabled || key) && (
        <>
          {url && listener.state === "listening"
            ? <p data-type="caption">{text.addressLabel}: <code>{url}</code></p>
            : <p data-type="caption">{text.notRunning}{listener.state === "down" && listener.error
              ? `: ${listener.error}` : ""}</p>}
          {key && (
            <>
              <div className="my-bots-pair">
                <HubTextField aria-label={text.keyLabel} value={key.token} readOnly
                  onFocus={(event) => event.target.select()} />
                <HubButton type="button" variant="secondary" disabled={busy}
                  onClick={() => void run(() => copy(key.token))}>
                  {messages.common.textEditing.copy}
                </HubButton>
              </div>
              <p data-type="caption">{text.keyNote}</p>
              {snippetList.map(([kind, value]) => (
                <div key={kind} className="my-bots-room">
                  <strong data-type="row-title">{text[kind]}</strong>
                  <pre className="my-bots-output" tabIndex={0}>{value}</pre>
                  <div className="my-bots-actions">
                    <HubButton type="button" variant="secondary" size="sm" disabled={busy}
                      onClick={() => void run(() => copy(value))}>
                      {messages.common.textEditing.copy}
                    </HubButton>
                  </div>
                </div>
              ))}
            </>
          )}
          <div className="my-bots-pair">
            <HubButton type="button" variant="secondary" disabled={busy}
              onClick={() => void run(async () => {
                setKey(await localBotMcpRotate(name));
                await refresh();
              })}>{text.newKey}</HubButton>
            <HubButton type="button" variant="ghost" disabled={busy}
              onClick={() => void run(async () => {
                setKey(null);
                setStatus(await localBotMcpDisable(name));
              })}>{text.turnOff}</HubButton>
          </div>
        </>
      )}
      {status.enabled && (
        <>
          <PermissionsSection name={name} status={status} friends={friends} busy={busy}
            run={run} save={save} onStatus={setStatus} />
          <strong data-type="row-title">{text.waiting}</strong>
          {status.approvals.length === 0 && <p data-type="caption">{text.noWaiting}</p>}
          {status.approvals.map((approval) => {
            const { account, space, text: body } = approval.targets;
            const person = typeof account === "string"
              ? friends.find((friend) => friend.account === account)?.name ?? shortId(account) : null;
            const minutes = Math.max(0, Math.ceil((approval.expires_at_ms - Date.now()) / 60_000));
            return (
              <div key={approval.approval_id} className="my-bots-room">
                <strong data-type="row-title">{approval.tool}</strong>
                {person && <p data-type="caption">{text.friend}: <span data-user-text="">{person}</span></p>}
                {typeof space === "string" && <p data-type="caption">{text.space}: <code>{shortId(space)}</code></p>}
                {approval.tool === "send_user_dm" && typeof body === "string" && (
                  <pre className="my-bots-output" data-user-text="" tabIndex={0}>{body}</pre>
                )}
                <p data-type="caption">{text.expiresIn(minutes)}</p>
                <div className="my-bots-pair">
                  <HubButton type="button" variant="primary" disabled={busy}
                    onClick={() => void run(() => decide(approval.approval_id, true))}>
                    {text.approve}</HubButton>
                  <HubButton type="button" variant="secondary" disabled={busy}
                    onClick={() => void run(() => decide(approval.approval_id, false))}>
                    {text.refuse}</HubButton>
                </div>
              </div>
            );
          })}
        </>
      )}
      <strong data-type="row-title">{text.activity}</strong>
      {audit.length === 0
        ? <p data-type="caption">{text.noActivity}</p>
        : (
          <pre className="my-bots-output" tabIndex={0}>
            {audit.flatMap((line) => parseAuditLine(line) ?? []).reverse()
              .map((entry) => [formatDateTime(entry.timeMs, localeTag), entry.what, entry.result]
                .filter(Boolean).join("  ")).join("\n")}
          </pre>
        )}
    </div>
  );
}
