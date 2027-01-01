// Settings > Bots: the paired bots this account owns ("My bots"). Pairing
// compares four words; adding a bot to a room makes the same targeted invite
// a person would get and sends the owner's join command.

import { useEffect, useMemo, useRef, useState } from "react";
import { Plus, Radio, Unlink } from "lucide-react";

import { botOwnerBots, botOwnerConfirm, botOwnerControl, botOwnerEnterCode, botOwnerUnpair, type BotOwnerBots } from "../../bridge/botOwnerBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import { localBotControl } from "../../bridge/localBotBridge";
import { inviteToGroup, listGroups } from "../../bridge/groupsBridge";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { scopedCreateInviteLink } from "../../bridge/scopedInvitesBridge";
import { scopedListSpaces } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { BotBadge } from "../people/BotBadge";
import { LocalBotsSection } from "./LocalBotsSection";
import { SettingsGroup, SettingsLoading, SettingsPage, SettingsRow } from "../settings/SettingsPage";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { botAddableRooms, botRoomInvite, botUnpairRequest, pairingPending, type BotRoomChoice } from "./botsModel";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubEmptyState } from "../../shared/ui/primitive/HubEmptyState";
import { HubRadioGroup } from "../../shared/ui/primitive/HubRadioGroup";
import { HubSelect } from "../../shared/ui/overlay/HubSelect";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";

type RoomOption = BotRoomChoice;

type RoomDialog = { bot: string; name: string; mode: "join" | "mirror"; local?: boolean } | null;

export function MyBotsSection() {
  const { messages, locale } = useI18n();
  const text = messages.bots.mine;
  const confirm = useConfirm();
  const [owned, setOwned] = useState<BotOwnerBots | null>(null);
  const [rooms, setRooms] = useState<RoomOption[]>([]);
  const [code, setCode] = useState("");
  const [pairing, setPairing] = useState(false);
  const [words, setWords] = useState<string[] | null>(null);
  const [waiting, setWaiting] = useState<string | null>(null);
  const reading = useRef<Promise<BotOwnerBots> | null>(null);

  function readBots() {
    reading.current ??= botOwnerBots().finally(() => { reading.current = null; });
    return reading.current;
  }

  useEffect(() => {
    if (waiting === null) return;
    const account = waiting;
    let closed = false;
    async function refresh() {
      try {
        const next = await readBots();
        if (closed) return;
        setOwned(next);
        if (!pairingPending(account, next)) {
          setWaiting(null);
          setWords(null);
          return;
        }
      } catch {
        // Retry transient read failures while the section is open.
      }
      if (!closed) timer = window.setTimeout(refresh, 3000);
    }
    let timer = window.setTimeout(refresh, 3000);
    return () => {
      closed = true;
      window.clearTimeout(timer);
    };
  }, [waiting]);
  const [dialogError, setDialogError] = useState<string | null>(null);
  const [dialog, setDialog] = useState<RoomDialog>(null);
  const [room, setRoom] = useState<string | null>(null);
  const [mode, setMode] = useState<"standard" | "mirror">("standard");
  const [mirrorOn, setMirrorOn] = useState(true);
  const [busy, setBusy] = useState(false);

  async function load() {
    try {
      const [bots, spaces, groups] = await Promise.all([
        readBots(),
        scopedListSpaces(),
        listGroups(),
      ]);
      setOwned(bots);
      setRooms(botAddableRooms(spaces, groups));
    } catch {
      toast.show({ tone: "danger", title: text.error });
      setOwned({ bots: [], pairing: [], confirm: [] });
    }
  }

  useEffect(() => {
    void load();
    // Reload only with the section, not on every render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const options = useMemo(
    () => rooms.map((candidate) => ({ value: candidate.id, label: candidate.name })),
    [rooms],
  );
  const pendingConfirm = owned?.confirm ?? [];
  const bots = owned?.bots ?? [];

  if (owned === null) {
    return (
      <SettingsPage titleId="settings-bots-title" title={text.title} description={text.description}>
        <SettingsLoading label={text.title} />
      </SettingsPage>
    );
  }

  async function pair() {
    if (code.trim().length === 0) return;
    setPairing(true);
    setWords(null);
    setWaiting(null);
    try {
      const result = await botOwnerEnterCode(code.trim());
      setWords(result.words);
      if (result.state === "paired") {
        toast.show({ tone: "positive", title: text.confirmed });
        setCode("");
        await load();
      } else {
        setWaiting(result.bot);
      }
    } catch {
      toast.show({ tone: "danger", title: text.error });
    } finally {
      setPairing(false);
    }
  }

  async function confirmPairing(bot: string) {
    try {
      await botOwnerConfirm(bot);
      toast.show({ tone: "positive", title: text.confirmed });
      await load();
    } catch {
      toast.show({ tone: "danger", title: text.error });
    }
  }

  async function unpair(bot: string) {
    const result = await confirm(
      botUnpairRequest(bot, text, messages.bots.add.cancel, async () => {
        try {
          await botOwnerUnpair(bot);
          return { ok: true };
        } catch (failure) {
          return { ok: false, message: commandErrorMessage(locale, commandErrorCode(failure)) };
        }
      }),
    );
    if (result.status === "confirmed") {
      toast.show({ tone: "positive", title: text.done });
      await load();
    }
  }

  async function runRoomAction() {
    if (dialog === null || room === null) return;
    setBusy(true);
    setDialogError(null);
    try {
      if (dialog.mode === "join") {
        const chosen = rooms.find((candidate) => candidate.id === room);
        if (chosen === undefined) return;
        const invite = await botRoomInvite(chosen, dialog.bot, {
          inviteToGroup,
          createInviteLink: scopedCreateInviteLink,
        });
        if (invite.kind === "pending") {
          setDialogError(commandErrorMessage(locale, "bot_add_pending_approval"));
          return;
        }
        const command = { kind: "join_space", invite: invite.linkText, mode } as const;
        if (dialog.local) await localBotControl(dialog.name, command);
        else await botOwnerControl(dialog.bot, command);
        toast.show({ tone: "positive", title: text.joined(chosen.name) });
      } else {
        await botOwnerControl(dialog.bot, { kind: "mirror_set", space: room, on: mirrorOn });
        toast.show({ tone: "positive", title: text.done });
      }
      setDialog(null);
    } catch (failure) {
      const code = commandErrorCode(failure);
      setDialogError(code === "forbidden" ? text.ownerOnly : commandErrorMessage(locale, code));
    } finally {
      setBusy(false);
    }
  }

  return (
    <SettingsPage
      titleId="settings-bots-title"
      title={text.title}
      description={text.description}
    >
      <SettingsGroup title={text.pairTitle} description={text.pairDescription}>
        <SettingsRow label={text.codeLabel} wide>
          <div className="my-bots-pair">
            <HubTextField
              value={code}
              onChange={(event) => setCode(event.target.value)}
              placeholder={messages.bots.add.codePlaceholder}
              onKeyDown={(event) => {
                if (event.key === "Enter") {
                  event.preventDefault();
                  void pair();
                }
              }}
            />
            <HubButton
              type="button"
              variant="primary"
              state={pairing ? "busy" : "idle"}
              disabled={pairing || code.trim().length === 0}
              onClick={() => void pair()}
            >
              {pairing ? text.pairing : text.pair}
            </HubButton>
          </div>
        </SettingsRow>
        {words !== null && (
          <HubCallout tone={waiting ? "info" : "positive"} title={words.join(" · ")}>
            {waiting ? text.waiting : text.words}
          </HubCallout>
        )}
        {pendingConfirm.map((pairing) => (
          <SettingsRow key={pairing.bot} label={text.words} wide>
            <div className="my-bots-pair">
              <span data-type="body">{pairing.words.join(" · ")}</span>
              <HubButton
                type="button"
                variant="secondary"
                onClick={() => void confirmPairing(pairing.bot)}
              >
                {text.confirm}
              </HubButton>
            </div>
          </SettingsRow>
        ))}
      </SettingsGroup>

      <SettingsGroup title={text.title}>
        {bots.length === 0 ? (
          <HubEmptyState description={text.noBots} />
        ) : (
          bots.map((bot) => (
            <SettingsRow
              key={bot.account}
              label={
                <span className="my-bots-name">
                  <HubAvatar seed={bot.account} name={bot.name ?? text.bot} size="md" standalone={false} />
                  <span data-user-text="" dir="auto">{bot.name ?? text.bot}</span>
                  <BotBadge />
                </span>
              }
              wide
            >
              <div className="my-bots-actions">
                <HubButton
                  type="button"
                  variant="secondary"
                  size="sm"
                  icon={<Plus size={15} aria-hidden="true" />}
                  disabled={rooms.length === 0}
                  onClick={() => {
                    setDialog({ bot: bot.account, name: bot.name ?? text.bot, mode: "join" });
                    setDialogError(null);
                    setRoom(rooms[0]?.id ?? null);
                    setMode("standard");
                  }}
                >
                  {text.addToRoom}
                </HubButton>
                <HubButton
                  type="button"
                  variant="ghost"
                  size="sm"
                  icon={<Radio size={15} aria-hidden="true" />}
                  disabled={rooms.length === 0}
                  onClick={() => {
                    setDialog({ bot: bot.account, name: bot.name ?? text.bot, mode: "mirror" });
                    setDialogError(null);
                    setRoom(rooms[0]?.id ?? null);
                    setMirrorOn(true);
                  }}
                >
                  {text.mirrorTitle}
                </HubButton>
                <HubButton
                  type="button"
                  variant="ghost"
                  size="sm"
                  icon={<Unlink size={15} aria-hidden="true" />}
                  onClick={() => void unpair(bot.account)}
                >
                  {text.unpair}
                </HubButton>
              </div>
            </SettingsRow>
          ))
        )}
        {rooms.length === 0 && bots.length > 0 && (
          <p data-type="caption">{text.noRooms}</p>
        )}
      </SettingsGroup>

      <LocalBotsSection
        hasRooms={rooms.length > 0}
        onJoin={(name, account) => {
          setDialog({ bot: account, name, mode: "join", local: true });
          setDialogError(null);
          setRoom(rooms[0]?.id ?? null);
          setMode("standard");
        }}
      />

      {dialog !== null && (
        <HubDialog
          open
          onClose={() => setDialog(null)}
          title={dialog.mode === "join" ? text.addToRoom : text.mirrorTitle}
          description={dialog.name}
          size="sm"
          closeLabel={messages.common.close}
          dismissLocked={busy}
          feedback={dialogError === null ? null : <HubCallout tone="danger">{dialogError}</HubCallout>}
          footer={
            <>
              <HubButton type="button" variant="ghost" disabled={busy} onClick={() => setDialog(null)}>
                {messages.bots.add.cancel}
              </HubButton>
              <HubButton
                type="button"
                variant="primary"
                state={busy ? "busy" : "idle"}
                disabled={busy || room === null}
                onClick={() => void runRoomAction()}
              >
                {dialog.mode === "join" ? (busy ? text.joining : text.join) : text.apply}
              </HubButton>
            </>
          }
        >
          <div className="my-bots-room">
            <HubSelect
              label={text.roomLabel}
              value={room}
              onValueChange={setRoom}
              options={options}
              placeholder={text.roomTitle}
              emptyLabel={text.noRooms}
            />
            {dialog.mode === "join" ? (
              <HubRadioGroup
                legend={text.mode}
                value={mode}
                onValueChange={(value) => setMode(value as "standard" | "mirror")}
                options={[
                  { value: "standard", label: text.standard },
                  { value: "mirror", label: text.mirror, description: text.mirrorHint },
                ]}
              />
            ) : (
              <HubSwitch
                checked={mirrorOn}
                onCheckedChange={setMirrorOn}
                label={mirrorOn ? text.mirrorOn : text.mirrorOff}
                description={text.mirrorDescription}
              />
            )}
          </div>
        </HubDialog>
      )}
    </SettingsPage>
  );
}
