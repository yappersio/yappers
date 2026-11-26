// Editing and deleting a channel from the channel list (test round 1, T29b),
// for an account that holds `manage_channels`: one owner for the list, so the
// rows only ask (`edit`, `remove`) and the Edit channel form is mounted once.
//
// Deleting confirms first, through the app's confirmation service: it names
// the channel, says what disappears and that it cannot be undone, and -- for
// a voice channel this device is in -- that the call ends with it, and the
// stream too when this device shares its screen there. What can meet the
// request meanwhile is settled here: the channel deleted by someone else
// while the question is open closes it (its `target`), the call this device
// is in is ended before the channel goes (`deleteScopedChannelAction`), and a
// channel the reader has open leaves the reader on the Space's landing channel.

import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { useNavigate } from "react-router";

import { buildSpaceRoute, productLocationState } from "../../app/router/routeDescriptors";
import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import type { ConfirmActionResult, ConfirmRequest } from "../../shared/ui/overlay/confirmQueue";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { heldSpaceCall } from "../calls/callImpact";

import { ScopedChannelEditDialog } from "./ScopedChannelEditDialog";
import { deleteScopedChannelAction } from "./scopedSpaceManageActions";
import { scopedChannelsKey } from "./scopedSpaceQueryRuntime";
import {
  scopedSpaceQueryStore,
  type ScopedSpaceQueryStore,
} from "./scopedSpaceQueryStore";

/**
 * Whether the Space's last settled channel list still shows the channel.
 * Anything unsettled says nothing yet, so it holds.
 */
export function isListedScopedChannel(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
): boolean {
  const entry = store.getState().entries[scopedChannelsKey(spaceId)];
  if (entry?.kind !== "channels" || entry.status !== "ready") return true;
  return entry.channels.some((channel) => channel.channelId === channelId);
}

export interface ScopedChannelDeleteRequestInput {
  spaceId: string;
  channel: Pick<ScopedChannelSummary, "channelId" | "name" | "channelType">;
  copy: MessageCatalog["spaceManage"];
  /** Whether this device is in this channel's call now. */
  connected: boolean;
  /** Whether it shares its screen in that call. */
  sharing: boolean;
  /** Whether the channel is still listed; a question about one that is not closes itself. */
  isCurrent(): boolean;
  /** Deletes the channel; its refusal words are already the dialog's. */
  run(): Promise<ConfirmActionResult<void>>;
}

export function scopedChannelDeleteRequest(input: ScopedChannelDeleteRequestInput): ConfirmRequest {
  const { channel, copy } = input;
  return {
    title: copy.deleteChannelTitle(channel.name),
    description:
      channel.channelType === "voice" ? copy.deleteChannelVoiceDetail : copy.deleteChannelDetail,
    details: input.connected ? (
      <p>{input.sharing ? copy.deleteChannelConnectedSharing : copy.deleteChannelConnected}</p>
    ) : undefined,
    confirmLabel: copy.deleteChannelConfirm,
    tone: "danger",
    target: {
      key: `delete-channel:${channel.channelId}`,
      isCurrent: input.isCurrent,
      invalidatedMessage: copy.deleteChannelStale,
    },
    action: input.run,
  };
}

export interface ScopedChannelManagement {
  /** Opens the Edit channel form on `channel`. */
  edit(channel: ScopedChannelSummary): void;
  /** Asks whether to delete `channel`, and deletes it once confirmed. */
  remove(channel: ScopedChannelSummary): void;
  /** The Edit channel form; render it once, beside the list. */
  dialog: ReactNode;
}

export function useScopedChannelManagement({
  accountId,
  spaceId,
  channels,
  channelsSettled,
  activeChannelId,
}: {
  accountId: string;
  spaceId: string;
  channels: readonly ScopedChannelSummary[];
  /** The list has been read: an absent channel is a deleted one. */
  channelsSettled: boolean;
  /** The channel the route shows, if any. */
  activeChannelId: string | null;
}): ScopedChannelManagement {
  const { messages } = useI18n();
  const copy = messages.spaceManage;
  const confirm = useConfirm();
  const navigate = useNavigate();
  const [editing, setEditing] = useState<{ channel: ScopedChannelSummary; open: boolean } | null>(null);
  const active = useRef(activeChannelId);
  active.current = activeChannelId;

  // The channel being edited was deleted meanwhile: the form closes, and says why.
  useEffect(() => {
    if (editing === null || !editing.open || !channelsSettled) return;
    if (channels.some((channel) => channel.channelId === editing.channel.channelId)) return;
    setEditing({ ...editing, open: false });
    toast.show({ tone: "info", title: copy.channelEditGone(editing.channel.name) });
  }, [channels, channelsSettled, copy, editing]);

  const edit = useCallback((channel: ScopedChannelSummary) => setEditing({ channel, open: true }), []);

  const remove = useCallback(
    (channel: ScopedChannelSummary) => {
      // The call this device holds in this very channel; one in the Space's other channels stays.
      const held = heldSpaceCall(spaceId);
      const call = held !== null && held.channelId === channel.channelId ? held : null;
      void confirm(
        scopedChannelDeleteRequest({
          spaceId,
          channel,
          copy,
          connected: call !== null,
          sharing: call?.sharing === true,
          isCurrent: () => isListedScopedChannel(scopedSpaceQueryStore, spaceId, channel.channelId),
          run: async () => {
            // A call in the channel ends with it: the action ends it first, so no dead call stays.
            const result = await deleteScopedChannelAction(
              scopedSpaceQueryStore,
              spaceId,
              channel.channelId,
            );
            if (!result.ok) return { ok: false, message: copy.errorMessage(result.errorCode) };
            if (active.current === channel.channelId) {
              void navigate(buildSpaceRoute(spaceId), {
                replace: true,
                state: productLocationState(accountId),
              });
            }
            return { ok: true };
          },
        }),
      );
    },
    [accountId, confirm, copy, navigate, spaceId],
  );

  const dialog =
    editing === null ? null : (
      <ScopedChannelEditDialog
        spaceId={spaceId}
        channel={editing.channel}
        channels={channels}
        open={editing.open}
        onClose={() => setEditing((current) => (current === null ? null : { ...current, open: false }))}
      />
    );

  return { edit, remove, dialog };
}
