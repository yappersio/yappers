import { Server } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import type { MailboxTestResult } from "../../bridge/mailboxSettingsBridge";
import type { ServerLinkApplied } from "../../bridge/serverLinkBridge";
import { openExternalUrl } from "../../bridge/linkOpenerBridge";
import { formatNumber } from "../../i18n/format";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import { SERVER_GUIDE_URL } from "../../shared/links/externalLinks";
import { AlertIcon } from "../../shared/ui/icons/HubIcons";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextArea } from "../../shared/ui/primitive/HubTextArea";
import { toast } from "../../shared/ui/overlay/toast";
import { singleFlight, useNetworkRestartGuard } from "./networkRestart";
import { relayHost } from "./relaySettingsModel";
import {
  applyServerLinkText,
  IDLE_SERVER_LINK_TEST,
  readServerLinkText,
  serverLinkHosts,
  serverLinkTestFor,
  testServerLinkText,
  type ServerLinkApplyOutcome,
  type ServerLinkTest,
  type ServerRelayTest,
} from "./serverLinkModel";
import { SettingsGroup, SettingsResult } from "./SettingsPage";

/**
 * The network section's "Add your server" (self-hosting, 2026-10-14): the server link an
 * operator's install script printed, its relays and mailbox tested as the sections above test
 * them, then applied as both custom choices with one network restart. Before it applies, one
 * question names the relay and mailbox hosts and, while the network runs, the restart (test
 * round 1, T39); the backend probes every relay and the mailbox again and changes nothing if one
 * is silent. `applies` is false on the local-only network, which restarts nothing.
 */
export function SettingsServerLinkGroup({
  applies,
  onApplied,
}: {
  applies: boolean;
  /** The relay and mailbox settings the link left, for the section above. */
  onApplied(applied: ServerLinkApplied): void;
}) {
  const [text, setText] = useState("");
  const [test, setTest] = useState<ServerLinkTest>(IDLE_SERVER_LINK_TEST);
  const [applying, setApplying] = useState(false);
  const [outcome, setOutcome] = useState<ServerLinkApplyOutcome | null>(null);
  const mounted = useRef(false);
  const actionGeneration = useRef(0);
  /** An apply is under way, a question to the person included: a second click starts nothing. */
  const [once] = useState(singleFlight);
  const guard = useNetworkRestartGuard();
  const [hosts, setHosts] = useState<string[]>([]);
  const copy = useI18n().messages.network;

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      actionGeneration.current += 1;
    };
  }, []);

  async function runTest() {
    if (serverLinkTestFor(test, text).kind === "testing") return;
    const tested = text;
    setTest({ kind: "testing", text: tested });
    const result = await testServerLinkText(tested);
    if (mounted.current) setTest(result);
  }

  async function apply() {
    await once(async () => {
      const generation = actionGeneration.current + 1;
      actionGeneration.current = generation;
      const current = () => actionGeneration.current === generation;
      const applied = text;
      // A link that does not read is named before the question.
      const read = await readServerLinkText(applied);
      if (!current()) return;
      if (!read.ok) {
        setOutcome({ kind: "invalid", error: read.error });
        return;
      }
      const named = serverLinkHosts(read.link);
      const relayHosts = read.link.relays.map(relayHost);
      const network = guard.text;
      const restarts = applies && guard.running();
      const answer = await guard.confirm<ServerLinkApplyOutcome>({
        title: copy.serverConfirmTitle,
        description: !restarts
          ? copy.serverConfirmDescription
          : guard.inCall()
            ? network.restartInCallDescription
            : network.restartDescription,
        details: (
          <ul data-scope="settings-network" data-part="server-link-hosts"
            className={
              "hub-has-scope hub-scope-settings-network " +
              "hub-has-part hub-part-server-link-hosts"
            }
          >
            <li>{copy.serverConfirmRelays(named.relays.join(", "))}</li>
            <li>{copy.serverConfirmMailbox(named.mailbox.join(", "))}</li>
          </ul>
        ),
        confirmLabel: copy.serverUse,
        tone: "neutral",
        target: {
          key: "server-link",
          isCurrent: current,
          invalidatedMessage: network.restartStale,
        },
        action: async () => {
          if (!current()) return { ok: false, message: network.restartStale };
          setApplying(true);
          setOutcome(null);
          try {
            return { ok: true, value: await applyServerLinkText(applied) };
          } finally {
            if (current()) setApplying(false);
          }
        },
      });
      if (answer.status !== "confirmed" || answer.value === undefined || !current()) return;
      setHosts(relayHosts);
      setOutcome(answer.value);
      if (answer.value.kind === "applied") {
        onApplied(answer.value.applied);
        setText("");
        toast.show({ tone: "positive", title: copy.serverApplied, owner: "settings-save" });
      }
    });
  }

  return (
    <ServerLinkGroupView
      text={text}
      test={serverLinkTestFor(test, text)}
      applying={applying}
      outcome={outcome}
      relayHosts={hosts}
      onEdit={(next) => {
        setText(next);
        setOutcome(null);
      }}
      onTest={() => void runTest()}
      onApply={() => void apply()}
    />
  );
}

/** The group as it renders one state; see {@link SettingsServerLinkGroup}. */
export function ServerLinkGroupView({
  text,
  test,
  applying,
  outcome,
  relayHosts,
  onEdit,
  onTest,
  onApply,
}: {
  text: string;
  /** The test of `text`, or idle. */
  test: ServerLinkTest;
  applying: boolean;
  outcome: ServerLinkApplyOutcome | null;
  /** The hosts of the relays of the link last applied, for a relay that did not answer. */
  relayHosts: readonly string[];
  onEdit(text: string): void;
  onTest(): void;
  onApply(): void;
}) {
  const { localeTag, messages } = useI18n();
  const copy = messages.network;
  const testing = test.kind === "testing";
  const empty = text.trim() === "";
  const fieldError =
    outcome?.kind === "invalid"
      ? copy.serverLinkError(outcome.error)
      : test.kind === "refused"
        ? copy.serverLinkError(test.error)
        : null;
  return (
    <SettingsGroup title={copy.serverTitle} description={<>
      {copy.serverHint}{" "}
      <HubButton type="button" variant="link" size="sm"
        onClick={() => void openExternalUrl(SERVER_GUIDE_URL).catch(() => undefined)}
      >
        {copy.serverGuide}
      </HubButton>
    </>}>
      <div data-scope="settings-network" data-part="server-link"
        className="hub-has-scope hub-scope-settings-network hub-has-part hub-part-server-link"
      >
        <HubField label={copy.serverLinkLabel} error={fieldError}>
          <HubTextArea
            value={text}
            rowsMin={2}
            rowsMax={6}
            placeholder={copy.serverLinkPlaceholder}
            disabled={applying}
            onChange={(event) => onEdit(event.target.value)}
          />
        </HubField>
        <div data-scope="settings-network" data-part="server-link-actions"
          className={
            "hub-has-scope hub-scope-settings-network " +
            "hub-has-part hub-part-server-link-actions"
          }
        >
          <HubButton type="button" size="sm" state={Boolean(testing) ? "busy" : "idle"} disabled={applying || empty}
            onClick={onTest}>
            {testing ? copy.testing : copy.test}
          </HubButton>
          <HubButton type="button" variant="primary" size="sm" state={Boolean(applying) ? "busy" : "idle"}
            disabled={testing || empty} icon={<Server aria-hidden="true" size={16} />}
            onClick={onApply}>
            {applying ? copy.statusApplying : copy.serverUse}
          </HubButton>
        </div>
        {test.kind === "tested" && (
          <ul data-scope="settings-network" data-part="server-link-results"
            className={
              "hub-has-scope hub-scope-settings-network " +
              "hub-has-part hub-part-server-link-results"
            }
          >
            {test.relays.map((relay) => (
              <ServerTestLine key={relay.url} {...relayLine(relay, copy, localeTag)} />
            ))}
            <ServerTestLine {...mailboxLine(test.mailbox, messages.mailbox, localeTag)} />
          </ul>
        )}
        {outcome?.kind === "relay_unreachable" && (
          <SettingsResult tone="error" icon={<AlertIcon aria-hidden="true" size={17} />}>
            {copy.serverRelayRefused(relayHosts[outcome.entry] ?? "")}
          </SettingsResult>
        )}
        {outcome?.kind === "refused" && (
          <SettingsResult tone="error" icon={<AlertIcon aria-hidden="true" size={17} />}>
            {outcome.code.startsWith("mailbox_")
              ? messages.mailbox.refusal(outcome.code, null)
              : copy.refusal(outcome.code)}
          </SettingsResult>
        )}
      </div>
    </SettingsGroup>
  );
}

interface TestLine {
  tone: "success" | "error";
  message: string;
}

function ServerTestLine({ tone, message }: TestLine) {
  return (
    <li data-scope="settings-network" data-part="server-link-result" data-tone={tone}
      className="hub-has-scope hub-scope-settings-network hub-has-part hub-part-server-link-result"
    >
      {message}
    </li>
  );
}

function relayLine(
  { url, result }: ServerRelayTest,
  text: MessageCatalog["network"],
  localeTag: string,
): TestLine {
  const host = relayHost(url);
  return result.ok
    ? {
      tone: "success",
      message: text.serverRelayConnected(host, formatNumber(result.connectMs, localeTag, 0)),
    }
    : { tone: "error", message: text.serverRelayFailed(host, result.error, result.code) };
}

function mailboxLine(
  result: MailboxTestResult,
  text: MessageCatalog["mailbox"],
  localeTag: string,
): TestLine {
  return result.ok
    ? { tone: "success", message: text.answered(formatNumber(result.connectMs, localeTag, 0)) }
    : { tone: "error", message: text.testFailed(result.error, result.code) };
}
