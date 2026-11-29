// "Add a bot": resolve the code, show the card, and only after Add creates
// the room's targeted invite and sends the signed request. A refusal keeps
// the card and says why in one line.

import { useState } from "react";
import { Bot } from "lucide-react";

import { botAddPreview, botAddRequest, type BotAddMode, type BotAddPreview } from "../../bridge/botAddBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { useI18n } from "../../i18n/I18nProvider";
import { BotBadge } from "../people/BotBadge";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubRadioGroup } from "../../shared/ui/primitive/HubRadioGroup";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { toast } from "../../shared/ui/overlay/toast";
import { botAddSucceeded } from "./botsModel";

export function BotAddDialog({
  spaceId,
  spaceName,
  onClose,
  onAdded,
  portal,
}: {
  spaceId: string;
  spaceName: string;
  onClose(): void;
  onAdded?(): void;
  /** Static tests render the dialog in place. */
  portal?: boolean;
}) {
  const { messages, locale } = useI18n();
  const text = messages.bots;
  const [code, setCode] = useState("");
  const [preview, setPreview] = useState<BotAddPreview | null>(null);
  const [mode, setMode] = useState<BotAddMode>("standard");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function lookUp() {
    const value = code.trim();
    if (value.length === 0) return;
    setBusy(true);
    setError(null);
    try {
      const card = await botAddPreview(value);
      setPreview(card);
      setMode("standard");
    } catch (failure) {
      setError(commandErrorMessage(locale, commandErrorCode(failure)));
    } finally {
      setBusy(false);
    }
  }

  async function add() {
    if (preview === null) return;
    setBusy(true);
    setError(null);
    try {
      const answer = await botAddRequest(code.trim(), spaceId, mode, preview.bot);
      if (botAddSucceeded(answer.outcome)) {
        toast.show({
          tone: "positive",
          title: answer.outcome === "joined" ? text.add.added(preview.name) : text.outcomes.already_member,
        });
        onAdded?.();
        onClose();
        return;
      }
      setError(text.outcomes[answer.outcome]);
    } catch (failure) {
      setError(commandErrorMessage(locale, commandErrorCode(failure)));
    } finally {
      setBusy(false);
    }
  }

  const avatar = preview?.avatarPng == null ? null : `data:image/png;base64,${preview.avatarPng}`;

  return (
    <HubDialog
      open
      portal={portal}
      onClose={onClose}
      title={text.add.title}
      description={spaceName}
      size="md"
      closeLabel={messages.common.close}
      dismissLocked={busy}
      feedback={error === null ? null : <HubCallout tone="danger">{error}</HubCallout>}
      footer={
        <>
          <HubButton type="button" variant="ghost" disabled={busy} onClick={onClose}>
            {text.add.cancel}
          </HubButton>
          {preview === null ? (
            <HubButton
              type="button"
              variant="primary"
              state={busy ? "busy" : "idle"}
              disabled={busy || code.trim().length === 0}
              onClick={() => void lookUp()}
            >
              {busy ? text.add.lookingUp : text.add.lookUp}
            </HubButton>
          ) : (
            <HubButton
              type="button"
              variant="primary"
              state={busy ? "busy" : "idle"}
              disabled={busy}
              onClick={() => void add()}
            >
              {busy ? text.add.adding : text.add.add}
            </HubButton>
          )}
        </>
      }
    >
      {preview === null ? (
        <div className="bot-add-code">
          <p data-type="caption">{text.add.description}</p>
          <HubField label={text.add.codeLabel}>
            <HubTextField
              value={code}
              onChange={(event) => setCode(event.target.value)}
              placeholder={text.add.codePlaceholder}
              autoFocus
              onKeyDown={(event) => {
                if (event.key === "Enter") {
                  event.preventDefault();
                  void lookUp();
                }
              }}
            />
          </HubField>
        </div>
      ) : (
        <div className="bot-add-card">
          <header className="bot-add-identity">
            <HubAvatar
              seed={preview.bot}
              name={preview.name}
              image={avatar}
              size="2xl"
              glyph={<Bot aria-hidden="true" size={26} />}
              aria-label={text.add.avatarAlt(preview.name)}
            />
            <div>
              <h3 data-user-text="" dir="auto">
                {preview.name} {preview.automated && <BotBadge />}
              </h3>
              {preview.about !== null && <p data-user-text="" dir="auto">{preview.about}</p>}
            </div>
          </header>
          <p data-type="caption">
            {preview.policy === "public" ? text.add.policyPublic : text.add.policyOwners}
          </p>
          <section className="bot-add-commands" aria-label={text.add.commands}>
            <h4 data-type="section-label">{text.add.commands}</h4>
            {preview.commands.length === 0 ? (
              <p data-type="caption">{text.add.noCommands}</p>
            ) : (
              <ul>
                {preview.commands.slice(0, 12).map((command) => (
                  <li key={command.name}>
                    <code>/{command.name}</code> <span>{command.description}</span>
                  </li>
                ))}
              </ul>
            )}
          </section>
          <HubRadioGroup
            legend={text.add.mode}
            value={mode}
            onValueChange={(value) => setMode(value as BotAddMode)}
            options={[
              { value: "standard", label: text.add.standard },
              {
                value: "mirror",
                label: text.add.mirror,
                description: text.add.mirrorHint,
                disabled: !preview.mirrorAllowed,
              },
            ]}
          />
          <HubButton type="button" variant="ghost" size="sm" onClick={() => setPreview(null)}>
            {text.add.back}
          </HubButton>
        </div>
      )}
    </HubDialog>
  );
}
