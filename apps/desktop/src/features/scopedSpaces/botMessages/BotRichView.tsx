// A bot's embeds and components under its message (docs/design/bot-accounts.md, "Embeds and
// components"): cards in the active look's own dialect (a coloured edge, the title, the
// description in the message markup, a grid of fields, the footer and time, and a thumbnail that
// is one of the message's own attachments), then rows of buttons or a select menu. Nothing here
// loads anything remote: a card's link and a link button open only through the external-link
// confirmation, and a description's links never grow previews. A press is one at a time per
// message, shown busy while it waits; the bot's private answer shows only to this reader, and a
// bot that does not answer within five seconds reads "<bot> didn't respond".

import { Component, useMemo, useState, type CSSProperties, type ReactNode } from "react";

import {
  scopedPressBotComponent,
  type BotComponentRow,
  type BotEmbed,
  type BotRich,
  type BotSelect,
} from "../../../bridge/scopedBotMessagesBridge";
import { useI18n } from "../../../i18n/I18nProvider";
import { HubButton, type HubButtonVariant } from "../../../shared/ui/primitive/HubButton";
import { HubCheckbox } from "../../../shared/ui/primitive/HubCheckbox";
import { HubSelect } from "../../../shared/ui/overlay/HubSelect";
import { useLinkOpener } from "../../messageBody/linkOpen";
import { useMessageBody } from "../../messageBody/useMessageBody";

import {
  IDLE,
  dismissEphemeral,
  embedEdge,
  fieldRows,
  finishPress,
  selectReady,
  startPress,
  type BotInteractionState,
} from "./botInteractionModel";

const BUTTON_VARIANT: Record<string, HubButtonVariant> = {
  primary: "primary",
  secondary: "secondary",
  success: "primary",
  danger: "danger",
  link: "link",
};

function part(name: string, extra: Record<string, string | undefined> = {}) {
  return {
    "data-scope": "bot-message",
    "data-part": name,
    className: `hub-has-scope hub-scope-bot-message hub-has-part hub-part-${name}`,
    ...extra,
  };
}

/** A bot's text in the message markup: mentions and links as the message text draws them. */
function BotMarkup({ text, accountId }: { text: string; accountId: string }) {
  const body = useMessageBody(text, accountId);
  return <>{body.body === undefined ? text : body.body(null)}</>;
}

export interface BotEmbedCardProps {
  embed: BotEmbed;
  accountId: string;
  /** Draws the message's attachment `index` as the thumbnail; null when it has none. */
  renderThumbnail?: (index: number) => ReactNode;
}

export function BotEmbedCard({ embed, accountId, renderThumbnail }: BotEmbedCardProps) {
  const { messages, localeTag } = useI18n();
  const text = messages.botMessages;
  const openLink = useLinkOpener(accountId);
  const edge = embedEdge(embed.color);
  const thumbnail = embed.thumbnail === undefined ? null : renderThumbnail?.(embed.thumbnail) ?? null;
  const at = embed.timestampMs === undefined ? null : new Date(embed.timestampMs);
  const time = at === null || !Number.isFinite(at.getTime())
    ? null
    : new Intl.DateTimeFormat(localeTag, { dateStyle: "medium", timeStyle: "short" }).format(at);
  return (
    <section
      {...part("embed", { "data-edge": edge === undefined ? undefined : "" })}
      aria-label={embed.title ?? text.card}
      style={edge === undefined ? undefined : ({ "--bot-embed-edge": edge } as CSSProperties)}
    >
      <div {...part("embed-main")}>
        {embed.title !== undefined && (
          <h3 {...part("embed-title")}>
            {embed.url === undefined ? (
              embed.title
            ) : (
              <button
                type="button"
                {...part("embed-link")}
                aria-label={text.openLink(embed.url)}
                onClick={() => void openLink(embed.url as string, embed.title)}
              >
                {embed.title}
              </button>
            )}
          </h3>
        )}
        {embed.description !== undefined && (
          <div {...part("embed-description")}>
            <BotMarkup text={embed.description} accountId={accountId} />
          </div>
        )}
        {embed.fields.length > 0 && (
          <dl {...part("embed-fields")} aria-label={text.fields}>
            {fieldRows(embed.fields).map((row, rowIndex) => (
              <div key={rowIndex} {...part("embed-field-row", { "data-columns": String(row.length) })}>
                {row.map((field, index) => (
                  <div key={`${field.name}-${index}`} {...part("embed-field")}>
                    <dt {...part("embed-field-name")}>{field.name}</dt>
                    <dd {...part("embed-field-value")}>
                      <BotMarkup text={field.value} accountId={accountId} />
                    </dd>
                  </div>
                ))}
              </div>
            ))}
          </dl>
        )}
        {(embed.footer !== undefined || time !== null) && (
          <p {...part("embed-footer")} data-type="micro">
            {embed.footer}
            {embed.footer !== undefined && time !== null && " · "}
            {time !== null && at !== null && <time dateTime={at.toISOString()}>{time}</time>}
          </p>
        )}
      </div>
      {thumbnail !== null && (
        <figure {...part("embed-thumbnail")} aria-label={text.thumbnail}>
          {thumbnail}
        </figure>
      )}
    </section>
  );
}

interface BotSelectMenuProps {
  select: BotSelect;
  blocked: boolean;
  busy: boolean;
  onChoose(values: string[]): void;
}

function BotSelectMenu({ select, blocked, busy, onChoose }: BotSelectMenuProps) {
  const { messages } = useI18n();
  const text = messages.botMessages;
  const [chosen, setChosen] = useState<string[]>([]);
  const placeholder = select.placeholder ?? text.choose;
  if (select.max <= 1) {
    return (
      <HubSelect
        label={placeholder}
        labelVisibility="hidden"
        value={null}
        placeholder={placeholder}
        options={select.options.map((option) => ({
          value: option.value,
          label: option.label,
          ...(option.description === undefined ? {} : { description: option.description }),
        }))}
        disabled={select.disabled || blocked}
        loading={busy}
        onValueChange={(value) => onChoose([value])}
      />
    );
  }
  const hint = select.min === select.max ? text.pickRange(select.min, select.max) : text.pickRange(Math.max(select.min, 1), select.max);
  return (
    <fieldset {...part("select-group")} disabled={select.disabled || blocked}>
      <legend {...part("select-legend")}>
        {placeholder} <span data-type="micro">{hint}</span>
      </legend>
      {select.options.map((option) => (
        <HubCheckbox
          key={option.value}
          checked={chosen.includes(option.value)}
          label={option.label}
          description={option.description}
          disabled={select.disabled || blocked}
          onCheckedChange={(checked) =>
            setChosen((held) => (checked ? [...held, option.value] : held.filter((value) => value !== option.value)))
          }
        />
      ))}
      <HubButton
        size="sm"
        variant="primary"
        state={busy ? "busy" : "idle"}
        disabled={select.disabled || blocked || !selectReady(select, chosen)}
        onClick={() => onChoose(chosen)}
      >
        {text.send}
      </HubButton>
    </fieldset>
  );
}

export interface BotComponentsProps {
  rows: BotComponentRow[];
  botName: string;
  accountId: string;
  /** Whether the message can still be interacted with (not deleted). */
  live: boolean;
  onPress(customId: string, values: string[]): void;
  state: BotInteractionState;
}

export function BotComponents({ rows, botName, accountId, live, onPress, state }: BotComponentsProps) {
  const { messages } = useI18n();
  const text = messages.botMessages;
  const openLink = useLinkOpener(accountId);
  const blocked = !live || state.pending !== null;
  return (
    <div {...part("components")} role="group" aria-label={text.actions(botName)}>
      {rows.map((row, rowIndex) => (
        <div key={rowIndex} {...part("component-row")}>
          {row.select !== undefined ? (
            <BotSelectMenu
              select={row.select}
              blocked={blocked}
              busy={state.pending === row.select.customId}
              onChoose={(values) => onPress((row.select as BotSelect).customId, values)}
            />
          ) : (
            row.buttons.map((button, index) => (
              <HubButton
                key={`${button.customId ?? button.url}-${index}`}
                size="sm"
                variant={BUTTON_VARIANT[button.style] ?? "secondary"}
                data-bot-style={button.style}
                state={button.customId !== undefined && state.pending === button.customId ? "busy" : "idle"}
                disabled={button.disabled || (button.style !== "link" && blocked)}
                aria-label={button.style === "link" && button.url !== undefined ? text.openLink(button.url) : undefined}
                onClick={() => {
                  if (button.style === "link") {
                    if (button.url !== undefined) void openLink(button.url, button.label);
                    return;
                  }
                  if (button.customId !== undefined) onPress(button.customId, []);
                }}
              >
                {button.label}
              </HubButton>
            ))
          )}
        </div>
      ))}
    </div>
  );
}

/** Keeps one card's render failure to that card: a short line stands in for it. */
export class BotCardBoundary extends Component<{ fallback: string; children: ReactNode }, { failed: boolean }> {
  override state = { failed: false };

  static getDerivedStateFromError(): { failed: boolean } {
    return { failed: true };
  }

  override render(): ReactNode {
    if (this.state.failed) {
      return <p {...part("failure")}>{this.props.fallback}</p>;
    }
    return this.props.children;
  }
}

/** A bot's cards and buttons, each card behind its own boundary so one can never break the channel. */
export function SafeBotRichView(props: BotRichViewProps) {
  const { messages } = useI18n();
  return (
    <BotCardBoundary fallback={messages.botMessages.cardFailed}>
      <BotRichView {...props} />
    </BotCardBoundary>
  );
}

export interface BotRichViewProps {
  rich: BotRich;
  botName: string;
  accountId: string;
  spaceId: string;
  channelId: string;
  createOperationId: string;
  live: boolean;
  renderThumbnail?: (index: number) => ReactNode;
  /** Sends a press; the default goes to the backend. */
  press?: typeof scopedPressBotComponent;
  /** The starting state, for a static render. */
  initialState?: BotInteractionState;
}

export function BotRichView({
  rich,
  botName,
  accountId,
  spaceId,
  channelId,
  createOperationId,
  live,
  renderThumbnail,
  press = scopedPressBotComponent,
  initialState = IDLE,
}: BotRichViewProps) {
  const { messages } = useI18n();
  const text = messages.botMessages;
  const [state, setState] = useState<BotInteractionState>(initialState);
  const failure = useMemo(
    () => (state.failure === null ? null : text.failed[state.failure](botName)),
    [botName, state.failure, text],
  );

  function onPress(customId: string, values: string[]) {
    const started = startPress(state, customId);
    if (started === null) return;
    setState(started);
    press(spaceId, channelId, createOperationId, customId, values)
      .catch(() => ({ kind: "failed", code: "host_unavailable" }) as const)
      .then((response) => setState((current) => finishPress(current, response)));
  }

  return (
    <div {...part("rich")}>
      {rich.embeds.map((embed, index) => (
        <BotCardBoundary key={index} fallback={text.cardFailed}>
          <BotEmbedCard embed={embed} accountId={accountId} renderThumbnail={renderThumbnail} />
        </BotCardBoundary>
      ))}
      {rich.rows.length > 0 && (
        <BotComponents
          rows={rich.rows}
          botName={botName}
          accountId={accountId}
          live={live}
          onPress={onPress}
          state={state}
        />
      )}
      <div {...part("status")} role="status" aria-live="polite">
        {state.pending !== null && <p {...part("failure")}>{text.waiting}</p>}
        {failure !== null && <p {...part("failure")}>{failure}</p>}
      </div>
      {state.ephemerals.map((note) => (
        <aside key={note.id} {...part("ephemeral")} aria-label={text.onlyYou}>
          <p {...part("ephemeral-label")} data-type="micro">
            {text.onlyYou}
          </p>
          {note.text !== undefined && (
            <div {...part("ephemeral-text")}>
              <BotMarkup text={note.text} accountId={accountId} />
            </div>
          )}
          {note.embeds.map((embed, index) => (
            <BotEmbedCard key={index} embed={embed} accountId={accountId} />
          ))}
          <HubButton size="xs" variant="ghost" onClick={() => setState((current) => dismissEphemeral(current, note.id))}>
            {text.dismiss}
          </HubButton>
        </aside>
      ))}
    </div>
  );
}
