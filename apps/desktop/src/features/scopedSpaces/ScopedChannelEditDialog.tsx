import { useEffect, useRef, useState } from "react";

import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubFormDialog, type FormSubmitResult } from "../../shared/ui/overlay/HubFormDialog";
import { HubSelect } from "../../shared/ui/overlay/HubSelect";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextArea } from "../../shared/ui/primitive/HubTextArea";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";

import { ScopedIconField } from "./ScopedIconField";
import {
  channelChatChange,
  channelDraftChanged,
  channelHasChatSetting,
  channelDraftOf,
  channelTopicError,
  channelUpdateFor,
  type ChannelDraft,
} from "./scopedChannelEditModel";
import { CHANNEL_NAME_MAX_BYTES, channelNameError } from "./scopedCreateChannelFlow";
import { setScopedChannelChatAction, updateScopedChannelAction } from "./scopedSpaceManageActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** The chat select's value for "no chat of its own". */
const CHAT_OFF = "off";

/**
 * Edit channel (test round 1, T29b), from a channel row's menu, for an
 * account that holds `manage_channels`: the name, the topic the channel header
 * shows, and the icon shown before the name; a voice or app channel also names
 * its own chat (#214), an app channel's being the chat beside its Yapp, or none. The form opens on the channel as
 * the list showed it and sends only the fields that changed
 * (`channelUpdateFor`); saving nothing new just closes it. A refusal (the
 * permission was taken, the channel is gone) shows in the dialog and keeps
 * what was typed. The owner of the list closes the form itself when the
 * channel is deleted meanwhile.
 */
export function ScopedChannelEditDialog({
  spaceId,
  channel,
  channels,
  open,
  onClose,
}: {
  spaceId: string;
  /** The channel as the list showed it when the form opened. */
  channel: ScopedChannelSummary;
  /** The Space's channels: the text channels a voice or app channel may name as its chat. */
  channels: readonly ScopedChannelSummary[];
  open: boolean;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const manage = messages.spaceManage;
  const form = messages.createForms;
  const [draft, setDraft] = useState<ChannelDraft>(() => channelDraftOf(channel));
  const [nameError, setNameError] = useState<string | null>(null);
  const [topicError, setTopicError] = useState<string | null>(null);
  const nameRef = useRef<HTMLInputElement>(null);
  const topicRef = useRef<HTMLTextAreaElement>(null);

  // Each opening starts from the channel as it is then.
  useEffect(() => {
    if (!open) return;
    setDraft(channelDraftOf(channel));
    setNameError(null);
    setTopicError(null);
  }, [channel, open]);

  async function submit(): Promise<FormSubmitResult> {
    const nameProblem = channelNameError(draft.name, messages);
    const topicProblem = channelTopicError(draft.topic, messages);
    setNameError(nameProblem);
    setTopicError(topicProblem);
    if (nameProblem !== null) {
      nameRef.current?.focus();
      return undefined;
    }
    if (topicProblem !== null) {
      topicRef.current?.focus();
      return undefined;
    }
    const update = channelUpdateFor(channel, draft);
    if (update !== null) {
      const result = await updateScopedChannelAction(
        scopedSpaceQueryStore,
        spaceId,
        channel.channelId,
        update,
      );
      if (!result.ok) return { ok: false, message: manage.errorMessage(result.errorCode) };
    }
    const chat = channelChatChange(channel, draft);
    if (chat !== null) {
      const result = await setScopedChannelChatAction(
        scopedSpaceQueryStore,
        spaceId,
        channel.channelId,
        chat.chat,
      );
      if (!result.ok) return { ok: false, message: manage.errorMessage(result.errorCode) };
    }
    onClose();
    return { ok: true };
  }

  return (
    <HubFormDialog
      open={open}
      onClose={onClose}
      title={manage.editChannelTitle(channel.name)}
      size="md"
      initialFocus={nameRef}
      dirty={channelDraftChanged(channel, draft)}
      submitLabel={text.saveEdit}
      feedback={null}
      onSubmit={submit}
    >
      <div data-scope="create-form" data-part="fields"
        className="hub-has-scope hub-scope-create-form hub-has-part hub-part-fields"
      >
        <HubField label={text.channelNameLabel} error={nameError} messageLines={1} required>
          <HubTextField
            ref={nameRef}
            value={draft.name}
            maxLength={CHANNEL_NAME_MAX_BYTES}
            onChange={(event) => {
              const name = event.target.value;
              setDraft((current) => ({ ...current, name }));
              setNameError(null);
            }}
          />
        </HubField>
        <HubField
          label={manage.channelTopicLabel}
          description={manage.channelTopicHint}
          error={topicError}
          messageLines={1}
        >
          <HubTextArea
            ref={topicRef}
            value={draft.topic}
            rowsMin={3}
            rowsMax={8}
            onChange={(event) => {
              const topic = event.target.value;
              setDraft((current) => ({ ...current, topic }));
              setTopicError(null);
            }}
          />
        </HubField>
        <HubField
          label={form.channelIconLabel}
          messageLines={1}
        >
          <ScopedIconField
            value={draft.icon}
            onValueChange={(icon) => setDraft((current) => ({ ...current, icon }))}
            words={{
              none: form.channelIconNone,
              choose: form.channelIconChoose,
              change: form.channelIconChange,
              remove: form.channelIconRemove,
              missing: form.channelIconMissing,
            }}
          />
        </HubField>
        {channelHasChatSetting(channel) && (
          <HubField
            label={channel.channelType === "app" ? manage.channelAppChatLabel : manage.channelCallChatLabel}
            description={channel.channelType === "app" ? manage.channelAppChatHint : manage.channelCallChatHint}
            messageLines={2}
          >
            <HubSelect
              label={channel.channelType === "app" ? manage.channelAppChatLabel : manage.channelCallChatLabel}
              labelVisibility="hidden"
              value={draft.chat ?? CHAT_OFF}
              placeholder={manage.channelChatOff}
              options={[
                { value: CHAT_OFF, label: manage.channelChatOff },
                ...channels
                  .filter((candidate) => candidate.channelType === "text")
                  .map((candidate) => ({ value: candidate.channelId, label: `# ${candidate.name}` })),
              ]}
              onValueChange={(value) =>
                setDraft((current) => ({ ...current, chat: value === CHAT_OFF ? null : value }))}
            />
          </HubField>
        )}
      </div>
    </HubFormDialog>
  );
}
